use super::{BlendMode, DisposalMode, FrameSequence, FrameSequenceError};
use crate::{
    image::{Region, RegionError, SurfaceDescriptor},
    wire::{read_u32_le, write_u32_le},
};

/// 单条帧合成覆盖记录的线格式长度（字节）。
pub(crate) const FRAME_COMPOSITION_RECORD_LEN: usize = 24;
/// 标志字节中表示存在显式区域的位掩码。
const HAS_REGION: u8 = 1;

/// 一个展示帧已解析的合成状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameComposition {
    region: Option<Region>,
    blend: BlendMode,
    disposal: DisposalMode,
}

impl FrameComposition {
    /// 使用组选定的单元区域而不额外存储矩形。
    pub const fn new(blend: BlendMode, disposal: DisposalMode) -> Self {
        Self {
            region: None,
            blend,
            disposal,
        }
    }

    /// 覆盖展示后处置所影响的区域。
    pub const fn with_region(mut self, region: Region) -> Self {
        self.region = Some(region);
        self
    }

    /// `None` 表示使用该帧各组选定的精确区域。
    pub const fn region(self) -> Option<Region> {
        self.region
    }

    /// 返回该帧的混合模式。
    pub const fn blend(self) -> BlendMode {
        self.blend
    }

    /// 返回该帧展示后的处置模式。
    pub const fn disposal(self) -> DisposalMode {
        self.disposal
    }
}

/// 规范线格式输出前的一条原生稀疏覆盖记录。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameCompositionOverride {
    frame: u32,
    composition: FrameComposition,
}

impl FrameCompositionOverride {
    /// 为指定帧索引构造合成覆盖记录。
    pub const fn new(frame: u32, composition: FrameComposition) -> Self {
        Self { frame, composition }
    }

    /// 返回该记录针对的帧索引。
    pub const fn frame(self) -> u32 {
        self.frame
    }

    /// 返回该记录的合成状态。
    pub const fn composition(self) -> FrameComposition {
        self.composition
    }

    /// 将该覆盖记录编码为定长 24 字节线格式记录。
    pub(crate) fn encode_record(self) -> [u8; FRAME_COMPOSITION_RECORD_LEN] {
        let mut bytes = [0; FRAME_COMPOSITION_RECORD_LEN];
        write_u32_le(&mut bytes, 0, self.frame);
        if let Some(region) = self.composition.region {
            write_u32_le(&mut bytes, 4, region.x());
            write_u32_le(&mut bytes, 8, region.y());
            write_u32_le(&mut bytes, 12, region.width());
            write_u32_le(&mut bytes, 16, region.height());
            bytes[22] = HAS_REGION;
        }
        bytes[20] = self.composition.blend as u8;
        bytes[21] = self.composition.disposal as u8;
        bytes
    }

    /// 解析并校验一条 24 字节的帧合成覆盖记录。
    ///
    /// # 参数
    /// - `bytes`: 长度至少为 `FRAME_COMPOSITION_RECORD_LEN` 的记录字节。
    ///
    /// # 返回值
    /// 解析成功时返回覆盖记录。
    ///
    /// # 错误
    /// 出现未知标志、非零保留字节、未知混合或处置模式、非规范区域字段或区域无效时返回 `FrameCompositionError`。
    ///
    /// # Panic
    /// `bytes` 短于记录长度时会 panic。
    fn open(bytes: &[u8]) -> Result<Self, FrameCompositionError> {
        let frame = read_u32_le(bytes, 0).expect("complete composition record");
        let flags = bytes[22];
        if flags & !HAS_REGION != 0 {
            return Err(FrameCompositionError::UnknownFlags { frame, flags });
        }
        if bytes[23] != 0 {
            return Err(FrameCompositionError::NonCanonicalReserved { frame });
        }
        let blend = BlendMode::open(bytes[20]).map_err(|error| map_sequence(frame, error))?;
        let disposal = DisposalMode::open(bytes[21]).map_err(|error| map_sequence(frame, error))?;
        let fields = (
            read_u32_le(bytes, 4).expect("complete composition record"),
            read_u32_le(bytes, 8).expect("complete composition record"),
            read_u32_le(bytes, 12).expect("complete composition record"),
            read_u32_le(bytes, 16).expect("complete composition record"),
        );
        let region = if flags & HAS_REGION == 0 {
            if fields != (0, 0, 0, 0) {
                return Err(FrameCompositionError::NonCanonicalRegion { frame });
            }
            None
        } else {
            Some(
                Region::new(fields.0, fields.1, fields.2, fields.3)
                    .map_err(|error| FrameCompositionError::Region { frame, error })?,
            )
        };
        Ok(Self::new(
            frame,
            FrameComposition {
                region,
                blend,
                disposal,
            },
        ))
    }
}

/// 带默认回退查询的借用稀疏合成覆盖表。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameCompositionTable<'a> {
    bytes: &'a [u8],
    sequence: FrameSequence,
}

impl<'a> FrameCompositionTable<'a> {
    /// 打开并校验稀疏合成覆盖表，要求记录非空、长度对齐且按帧号严格递增有效。
    ///
    /// # 参数
    /// - `bytes`: 连续的 24 字节覆盖记录区。
    /// - `sequence`: 用于校验帧号范围和默认合成模式的帧序列。
    /// - `surface`: 用于校验显式区域的表面描述符。
    ///
    /// # 错误
    /// 长度为 0 或非记录长度整数倍时返回 `FrameCompositionError::InvalidLength`；记录校验失败时返回对应的 `FrameCompositionError`。
    pub fn open(
        bytes: &'a [u8],
        sequence: FrameSequence,
        surface: SurfaceDescriptor,
    ) -> Result<Self, FrameCompositionError> {
        if bytes.is_empty() || !bytes.len().is_multiple_of(FRAME_COMPOSITION_RECORD_LEN) {
            return Err(FrameCompositionError::InvalidLength(bytes.len()));
        }
        let mut previous = None;
        for record in bytes.chunks_exact(FRAME_COMPOSITION_RECORD_LEN) {
            let record = FrameCompositionOverride::open(record)?;
            validate_record(record, sequence, surface, previous)?;
            previous = Some(record.frame);
        }
        Ok(Self { bytes, sequence })
    }

    /// 返回表中存储的覆盖记录数量。
    pub const fn len(self) -> usize {
        self.bytes.len() / FRAME_COMPOSITION_RECORD_LEN
    }

    /// 返回表是否为空；成功的打开结果至少包含一条记录，因此恒为 `false`。
    pub const fn is_empty(self) -> bool {
        false
    }

    /// 返回指定帧的合成状态；无存储覆盖时返回序列默认值，帧号越界时返回 `None`。
    pub fn get(self, frame: u32) -> Option<FrameComposition> {
        if frame >= self.sequence.frame_count() {
            return None;
        }
        let mut left = 0usize;
        let mut right = self.len();
        while left < right {
            let middle = left + (right - left) / 2;
            let record = FrameCompositionOverride::open(
                &self.bytes[middle * FRAME_COMPOSITION_RECORD_LEN..]
                    [..FRAME_COMPOSITION_RECORD_LEN],
            )
            .expect("validated composition table");
            match record.frame.cmp(&frame) {
                core::cmp::Ordering::Less => left = middle + 1,
                core::cmp::Ordering::Greater => right = middle,
                core::cmp::Ordering::Equal => return Some(record.composition),
            }
        }
        Some(FrameComposition::new(
            self.sequence.default_blend(),
            self.sequence.default_disposal(),
        ))
    }
}

/// 已校验的原生稀疏合成覆盖记录集合。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FrameCompositionAsset<'a> {
    records: &'a [FrameCompositionOverride],
}

impl<'a> FrameCompositionAsset<'a> {
    /// 校验非空覆盖记录集合，检查帧号、递增顺序、默认冗余和区域合法性。
    ///
    /// # 参数
    /// - `records`: 待校验的覆盖记录，不能为空。
    /// - `sequence`: 用于校验帧号范围和默认合成模式的帧序列。
    /// - `surface`: 用于校验显式区域的表面描述符。
    ///
    /// # 错误
    /// 记录为空时返回 `FrameCompositionError::InvalidLength`；长度溢出或记录校验失败时返回对应错误。
    pub(super) fn new(
        records: &'a [FrameCompositionOverride],
        sequence: FrameSequence,
        surface: SurfaceDescriptor,
    ) -> Result<Self, FrameCompositionError> {
        if records.is_empty() {
            return Err(FrameCompositionError::InvalidLength(0));
        }
        let mut previous = None;
        for &record in records {
            validate_record(record, sequence, surface, previous)?;
            previous = Some(record.frame);
        }
        records
            .len()
            .checked_mul(FRAME_COMPOSITION_RECORD_LEN)
            .ok_or(FrameCompositionError::SizeOverflow)?;
        Ok(Self { records })
    }

    /// 返回该覆盖集合编码后的字节长度。
    pub(super) const fn encoded_len(self) -> usize {
        self.records.len() * FRAME_COMPOSITION_RECORD_LEN
    }

    /// 返回底层覆盖记录切片。
    pub(crate) const fn records(self) -> &'a [FrameCompositionOverride] {
        self.records
    }

    /// 将所有覆盖记录编码写入输出缓冲区并返回所需字节数。
    ///
    /// # Panic
    /// `output` 长度小于 `encoded_len` 时会 panic。
    #[cfg(test)]
    pub(super) fn encode_into(self, output: &mut [u8]) -> usize {
        let needed = self.encoded_len();
        assert!(output.len() >= needed);
        for (index, record) in self.records.iter().copied().enumerate() {
            let start = index * FRAME_COMPOSITION_RECORD_LEN;
            output[start..start + FRAME_COMPOSITION_RECORD_LEN]
                .copy_from_slice(&record.encode_record());
        }
        needed
    }
}

/// 校验一条覆盖记录的帧号范围、递增顺序、是否与默认值重复，以及显式区域是否非空且对齐到表面。
///
/// # 参数
/// - `record`: 待校验的覆盖记录。
/// - `sequence`: 提供帧总数与默认混合、处置模式的帧序列。
/// - `surface`: 用于校验区域边界的表面描述符。
/// - `previous`: 前一条已校验记录的帧号，`None` 表示首条记录。
///
/// # 错误
/// 帧号越界返回 `FrameOutOfBounds`；顺序不递增返回 `FramesOutOfOrder`；与默认值完全相同返回 `RedundantDefault`；区域为空或无效时返回 `EmptyRegion` 或 `Region`。
fn validate_record(
    record: FrameCompositionOverride,
    sequence: FrameSequence,
    surface: SurfaceDescriptor,
    previous: Option<u32>,
) -> Result<(), FrameCompositionError> {
    if record.frame >= sequence.frame_count() {
        return Err(FrameCompositionError::FrameOutOfBounds {
            frame: record.frame,
            frame_count: sequence.frame_count(),
        });
    }
    if previous.is_some_and(|previous| record.frame <= previous) {
        return Err(FrameCompositionError::FramesOutOfOrder {
            previous: previous.unwrap(),
            next: record.frame,
        });
    }
    if record.composition.region.is_none()
        && record.composition.blend == sequence.default_blend()
        && record.composition.disposal == sequence.default_disposal()
    {
        return Err(FrameCompositionError::RedundantDefault {
            frame: record.frame,
        });
    }
    if let Some(region) = record.composition.region {
        if region.is_empty() {
            return Err(FrameCompositionError::EmptyRegion {
                frame: record.frame,
            });
        }
        surface
            .region(region.x(), region.y(), region.width(), region.height())
            .map_err(|error| FrameCompositionError::Region {
                frame: record.frame,
                error,
            })?;
        for plane in 0..surface.plane_count() {
            region
                .for_plane(surface, plane)
                .map_err(|error| FrameCompositionError::Region {
                    frame: record.frame,
                    error,
                })?;
        }
    }
    Ok(())
}

/// 将帧序列解析中的未知混合或处置模式错误映射为带帧号的合成错误。
///
/// # Panic
/// 收到非未知枚举值的 `FrameSequenceError` 时会 panic，因为合成解析只会触发这两种变体。
fn map_sequence(frame: u32, error: FrameSequenceError) -> FrameCompositionError {
    match error {
        FrameSequenceError::UnknownBlendMode(value) => {
            FrameCompositionError::UnknownBlendMode { frame, value }
        }
        FrameSequenceError::UnknownDisposalMode(value) => {
            FrameCompositionError::UnknownDisposalMode { frame, value }
        }
        _ => unreachable!("composition only parses sequence enums"),
    }
}

/// 读取或输出稀疏帧合成覆盖记录时的错误。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FrameCompositionError {
    InvalidLength(usize),
    FrameOutOfBounds { frame: u32, frame_count: u32 },
    FramesOutOfOrder { previous: u32, next: u32 },
    UnknownBlendMode { frame: u32, value: u8 },
    UnknownDisposalMode { frame: u32, value: u8 },
    UnknownFlags { frame: u32, flags: u8 },
    NonCanonicalReserved { frame: u32 },
    NonCanonicalRegion { frame: u32 },
    RedundantDefault { frame: u32 },
    EmptyRegion { frame: u32 },
    Region { frame: u32, error: RegionError },
    SizeOverflow,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{ColorDescription, SampleLayout};

    /// 构造 16x12 的 RGBA8888 sRGB 测试表面。
    fn surface() -> SurfaceDescriptor {
        SurfaceDescriptor::new(16, 12, SampleLayout::RGBA8888, ColorDescription::SRGB).unwrap()
    }

    /// 构造含 5 帧的测试帧序列。
    fn sequence() -> FrameSequence {
        FrameSequence::new(5, 1_000, 40).unwrap()
    }

    /// 验证稀疏覆盖记录往返一致，未覆盖帧回退到序列默认值。
    #[test]
    fn sparse_overrides_roundtrip_and_missing_frames_use_defaults() {
        let region = surface().region(4, 2, 8, 6).unwrap();
        let records = [
            FrameCompositionOverride::new(
                1,
                FrameComposition::new(BlendMode::SourceOver, DisposalMode::Keep),
            ),
            FrameCompositionOverride::new(
                4,
                FrameComposition::new(BlendMode::Replace, DisposalMode::Clear).with_region(region),
            ),
        ];
        let asset = FrameCompositionAsset::new(&records, sequence(), surface()).unwrap();
        let mut bytes = [0; FRAME_COMPOSITION_RECORD_LEN * 2];
        asset.encode_into(&mut bytes);
        let table = FrameCompositionTable::open(&bytes, sequence(), surface()).unwrap();
        assert_eq!(
            table.get(0),
            Some(FrameComposition::new(
                BlendMode::Replace,
                DisposalMode::Keep
            ))
        );
        assert_eq!(table.get(1), Some(records[0].composition()));
        assert_eq!(table.get(4), Some(records[1].composition()));
        assert_eq!(table.get(5), None);
    }

    /// 验证冗余默认、乱序和越界帧号的记录会被拒绝。
    #[test]
    fn redundant_out_of_order_and_out_of_bounds_records_are_rejected() {
        let default = FrameCompositionOverride::new(
            1,
            FrameComposition::new(BlendMode::Replace, DisposalMode::Keep),
        );
        assert_eq!(
            FrameCompositionAsset::new(&[default], sequence(), surface()),
            Err(FrameCompositionError::RedundantDefault { frame: 1 })
        );
        let changed = FrameComposition::new(BlendMode::SourceOver, DisposalMode::Keep);
        assert_eq!(
            FrameCompositionAsset::new(
                &[
                    FrameCompositionOverride::new(2, changed),
                    FrameCompositionOverride::new(1, changed),
                ],
                sequence(),
                surface(),
            ),
            Err(FrameCompositionError::FramesOutOfOrder {
                previous: 2,
                next: 1
            })
        );
        assert_eq!(
            FrameCompositionAsset::new(
                &[FrameCompositionOverride::new(5, changed)],
                sequence(),
                surface(),
            ),
            Err(FrameCompositionError::FrameOutOfBounds {
                frame: 5,
                frame_count: 5
            })
        );
    }

    /// 验证显式区域必须非空且位于表面范围内。
    #[test]
    fn explicit_regions_must_be_nonempty_and_inside_the_surface() {
        let empty = Region::new(0, 0, 0, 1).unwrap();
        let record = FrameCompositionOverride::new(
            2,
            FrameComposition::new(BlendMode::Replace, DisposalMode::Clear).with_region(empty),
        );
        assert_eq!(
            FrameCompositionAsset::new(&[record], sequence(), surface()),
            Err(FrameCompositionError::EmptyRegion { frame: 2 })
        );

        let outside = Region::new(15, 0, 2, 1).unwrap();
        let record = FrameCompositionOverride::new(
            2,
            FrameComposition::new(BlendMode::Replace, DisposalMode::Clear).with_region(outside),
        );
        assert_eq!(
            FrameCompositionAsset::new(&[record], sequence(), surface()),
            Err(FrameCompositionError::Region {
                frame: 2,
                error: RegionError::OutOfBounds
            })
        );
    }

    /// 验证显式 YUV 区域不能拆分色度采样单元。
    #[test]
    fn explicit_yuv_regions_cannot_split_chroma_samples() {
        let surface = SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        let record = [FrameCompositionOverride::new(
            1,
            FrameComposition::new(BlendMode::Replace, DisposalMode::Clear)
                .with_region(surface.region(1, 0, 2, 2).unwrap()),
        )];
        assert!(matches!(
            FrameCompositionAsset::new(&record, sequence(), surface),
            Err(FrameCompositionError::Region {
                frame: 1,
                error: RegionError::UnalignedPlaneRegion { index: 1, .. },
            })
        ));
    }

    /// 验证未知标志位和非零保留字节会被拒绝。
    #[test]
    fn malformed_flags_and_reserved_fields_are_rejected() {
        let record = FrameCompositionOverride::new(
            1,
            FrameComposition::new(BlendMode::SourceOver, DisposalMode::Keep),
        );
        let records = [record];
        let asset = FrameCompositionAsset::new(&records, sequence(), surface()).unwrap();
        let mut bytes = [0; FRAME_COMPOSITION_RECORD_LEN];
        asset.encode_into(&mut bytes);

        let mut unknown = bytes;
        unknown[22] = 2;
        assert_eq!(
            FrameCompositionTable::open(&unknown, sequence(), surface()),
            Err(FrameCompositionError::UnknownFlags { frame: 1, flags: 2 })
        );
        unknown = bytes;
        unknown[23] = 1;
        assert_eq!(
            FrameCompositionTable::open(&unknown, sequence(), surface()),
            Err(FrameCompositionError::NonCanonicalReserved { frame: 1 })
        );
    }
}
