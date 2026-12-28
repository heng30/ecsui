use core::iter::FusedIterator;

use super::{
    PlaneGeometry, PlaneMemoryLayout, PlaneMemoryRecordError, RawImageLayout, SampleLayout,
    SurfaceDescriptor, SurfaceRecordError,
};
use crate::media::{MediaPayload, MediaPayloadError, MediaSection, MediaSectionKind};
use crate::palette::ColorTableView;

/// 一个 RAW 分段 `IMAGE` 负载的借用零分配视图。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RawImageView<'a> {
    media: MediaPayload<'a>,
    surface: SurfaceDescriptor,
    plane_records: Option<MediaSection<'a>>,
    color_table: Option<ColorTableView<'a>>,
    data: MediaSection<'a>,
}

impl<'a> RawImageView<'a> {
    /// 打开 RAW `IMAGE` 负载，不假设其在外层文件中的位置。
    pub fn open(payload: &'a [u8]) -> Result<Self, RawImageViewError> {
        let media = MediaPayload::open(payload).map_err(RawImageViewError::Media)?;
        Self::from_media(media, None)
    }

    /// 打开 RAW `IMAGE` 负载，并根据其外层 MIRX 位置校验文件相对的 `DATA` 与平面对齐。
    pub fn open_at(payload: &'a [u8], payload_file_offset: u32) -> Result<Self, RawImageViewError> {
        let media = MediaPayload::open(payload).map_err(RawImageViewError::Media)?;
        Self::from_media(media, Some(payload_file_offset))
    }

    /// 返回底层媒体负载描述。
    ///
    /// # 返回值
    /// 返回构造该视图时使用的 `MediaPayload`。
    pub(crate) const fn media(self) -> MediaPayload<'a> {
        self.media
    }

    /// 返回表面描述符。
    ///
    /// # 返回值
    /// 返回图像表面的尺寸、布局与颜色描述。
    pub const fn surface(self) -> SurfaceDescriptor {
        self.surface
    }

    /// 返回表面的采样布局。
    ///
    /// # 返回值
    /// 返回由表面描述符给出的 `SampleLayout`。
    pub const fn sample_layout(self) -> SampleLayout {
        self.surface.sample_layout()
    }

    /// 返回可选的索引颜色表视图。
    ///
    /// # 返回值
    /// 索引布局返回 `Some`，非索引布局返回 `None`。
    pub const fn color_table(self) -> Option<ColorTableView<'a>> {
        self.color_table
    }

    /// 返回表面的平面数量。
    ///
    /// # 返回值
    /// 返回该采样布局包含的平面个数。
    pub const fn plane_count(self) -> u8 {
        self.surface.plane_count()
    }

    /// 返回指定索引的借用平面视图。
    ///
    /// # 参数
    /// - `index`: 平面索引。
    ///
    /// # 返回值
    /// 平面存在且内存布局有效时返回 `Some`，否则返回 `None`。
    pub fn plane(self, index: u8) -> Option<SurfacePlane<'a>> {
        let geometry = self.surface.plane(index)?;
        let memory = self.plane_memory(index, geometry).ok()?;
        let bytes = memory.bytes(self.data.bytes())?;
        Some(SurfacePlane {
            geometry,
            memory,
            bytes,
        })
    }

    /// 返回遍历所有平面的精确长度迭代器。
    ///
    /// # 返回值
    /// 返回借用该视图的 `RawImagePlanes`。
    pub fn planes(self) -> RawImagePlanes<'a> {
        RawImagePlanes {
            image: self,
            front: 0,
            back: self.plane_count(),
        }
    }

    /// 返回每个平面是否能在实际内存中的 `DATA` 地址满足其声明的对齐要求。
    pub fn data_addresses_are_aligned(self) -> bool {
        self.planes().all(|plane| plane.address_is_aligned())
    }

    /// 从媒体负载构造 RAW 图像视图并校验区段、表面、平面与颜色表。
    ///
    /// # 参数
    /// - `media`: 已打开的媒体负载。
    /// - `payload_file_offset`: 负载在外层文件中的可选起始偏移。
    ///
    /// # 返回值
    /// 校验通过时返回构造好的 `RawImageView`。
    ///
    /// # 错误
    /// 缺少必需区段、区段重复或大小不匹配、表面记录无效、颜色表无效或媒体校验失败时返回对应错误。
    pub(super) fn from_media(
        media: MediaPayload<'a>,
        payload_file_offset: Option<u32>,
    ) -> Result<Self, RawImageViewError> {
        let mut sections = super::raw_scan::RawSections::default();
        for section in media.sections() {
            sections.accept(section, section.descriptor())?;
        }

        let surface_section = sections
            .surface
            .ok_or(RawImageViewError::MissingSection(MediaSectionKind::SURFACE))?;
        let surface = super::raw_layout::parse_surface(surface_section.bytes())?;
        let data = sections
            .data
            .ok_or(RawImageViewError::MissingSection(MediaSectionKind::DATA))?;

        let color_table = surface
            .read_color_table(sections.colors.map(|section| section.bytes()))
            .map_err(RawImageViewError::from)?;
        let view = Self {
            media,
            surface,
            plane_records: sections.planes,
            color_table,
            data,
        };
        view.validate_planes(payload_file_offset)?;
        media.validate_data().map_err(RawImageViewError::Media)?;
        Ok(view)
    }

    /// 校验派生平面在数据长度与可选文件偏移下的范围与对齐。
    ///
    /// # 参数
    /// - `payload_file_offset`: 负载在外层文件中的可选起始偏移。
    ///
    /// # 返回值
    /// 平面布局有效时返回 `Ok(())`。
    ///
    /// # 错误
    /// 平面范围越界、重叠、尺寸不匹配或文件地址未对齐时返回对应错误。
    fn validate_planes(self, payload_file_offset: Option<u32>) -> Result<(), RawImageViewError> {
        let data_file_offset = match payload_file_offset {
            Some(payload_offset) => Some(
                payload_offset
                    .checked_add(self.data.descriptor().offset())
                    .ok_or(RawImageViewError::SizeOverflow)?,
            ),
            None => None,
        };
        let data_len =
            u32::try_from(self.data.bytes().len()).map_err(|_| RawImageViewError::SizeOverflow)?;
        RawImageLayout::new(
            self.surface,
            self.plane_records.map(|section| section.bytes()),
            data_len,
            data_file_offset,
        )
        .map(|_| ())
    }

    /// 计算指定平面在图像布局中的内存描述。
    ///
    /// # 参数
    /// - `index`: 平面索引。
    /// - `geometry`: 已解析的平面几何描述。
    ///
    /// # 返回值
    /// 返回该平面的内存布局。
    ///
    /// # 错误
    /// 平面记录缺失、无效或与几何不匹配时返回 `RawImageViewError`。
    fn plane_memory(
        self,
        index: u8,
        geometry: PlaneGeometry,
    ) -> Result<PlaneMemoryLayout, RawImageViewError> {
        super::raw_layout::plane_memory(
            self.surface,
            self.plane_records.map(|section| section.bytes()),
            index,
            geometry,
        )
    }
}

/// 一个借用的已解码平面及其逻辑与物理描述。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfacePlane<'a> {
    pub(super) geometry: PlaneGeometry,
    pub(super) memory: PlaneMemoryLayout,
    pub(super) bytes: &'a [u8],
}

impl<'a> SurfacePlane<'a> {
    /// 返回平面的逻辑几何描述。
    ///
    /// # 返回值
    /// 返回包含宽高、采样布局与每元素位数的几何信息。
    pub const fn geometry(self) -> PlaneGeometry {
        self.geometry
    }

    /// 返回平面的物理内存布局。
    ///
    /// # 返回值
    /// 返回包含偏移、步长、分配范围与对齐的内存布局。
    pub const fn memory(self) -> PlaneMemoryLayout {
        self.memory
    }

    /// 返回平面借用的原始字节切片。
    ///
    /// # 返回值
    /// 返回图像 `DATA` 区段中该平面对应的字节。
    pub const fn bytes(self) -> &'a [u8] {
        self.bytes
    }

    /// 判断平面字节切片的实际地址是否满足其所需对齐。
    ///
    /// # 返回值
    /// 切片为空或地址按所需对齐整除时返回 `true`，否则返回 `false`。
    pub fn address_is_aligned(self) -> bool {
        self.bytes.is_empty()
            || (self.bytes.as_ptr() as usize).is_multiple_of(
                usize::try_from(self.memory.required_alignment().get()).expect("u32 fits usize"),
            )
    }
}

/// 遍历借用 RAW 图像平面的精确长度迭代器。
#[derive(Clone, Debug)]
pub struct RawImagePlanes<'a> {
    image: RawImageView<'a>,
    front: u8,
    back: u8,
}

impl<'a> Iterator for RawImagePlanes<'a> {
    type Item = SurfacePlane<'a>;

    /// 返回下一个平面视图。
    ///
    /// # 返回值
    /// 还有平面时返回 `Some`，否则返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        self.image.plane(index)
    }

    /// 返回剩余平面数量的上下界提示。
    ///
    /// # 返回值
    /// 返回上下界相等的 `(len, Some(len))`。
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl DoubleEndedIterator for RawImagePlanes<'_> {
    /// 从末尾返回下一个平面视图。
    ///
    /// # 返回值
    /// 还有平面时返回 `Some`，否则返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        self.image.plane(self.back)
    }
}

impl ExactSizeIterator for RawImagePlanes<'_> {
    /// 返回尚未迭代的平面数量。
    ///
    /// # 返回值
    /// 返回前端与后端游标之间的平面个数。
    fn len(&self) -> usize {
        usize::from(self.back - self.front)
    }
}

impl FusedIterator for RawImagePlanes<'_> {}

/// 打开类型化零拷贝 RAW `IMAGE` 负载时的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RawImageViewError {
    Media(MediaPayloadError),
    MissingSection(MediaSectionKind),
    DuplicateSection(MediaSectionKind),
    SectionMustBeRequired(MediaSectionKind),
    UnknownRequiredSection(MediaSectionKind),
    UnexpectedSection(MediaSectionKind),
    SectionSizeMismatch {
        kind: MediaSectionKind,
        expected: usize,
        actual: usize,
    },
    Surface(SurfaceRecordError),
    InvalidPlaneRecord {
        index: u8,
        error: PlaneMemoryRecordError,
    },
    MissingColorTable,
    UnexpectedColorTable,
    PlaneRangesOverlap {
        previous: u8,
        next: u8,
    },
    PlaneDataOutOfBounds {
        index: u8,
        offset: u32,
        size: u32,
        data_size: u32,
    },
    PlaneFileAddressUnaligned {
        index: u8,
        absolute_offset: u32,
        alignment: crate::ByteAlignment,
    },
    CanonicalDataSizeMismatch {
        expected: u32,
        actual: u32,
    },
    SizeOverflow,
}

impl From<super::color_table::ColorTableError> for RawImageViewError {
    /// 将颜色表错误映射为 RAW 图像视图错误。
    ///
    /// # 参数
    /// - `error`: 颜色表解析错误。
    ///
    /// # 返回值
    /// 返回对应的 `RawImageViewError`。
    fn from(error: super::color_table::ColorTableError) -> Self {
        use super::color_table::ColorTableError;
        match error {
            ColorTableError::Missing => Self::MissingColorTable,
            ColorTableError::Unexpected => Self::UnexpectedColorTable,
            ColorTableError::SizeMismatch { expected, actual } => Self::SectionSizeMismatch {
                kind: MediaSectionKind::COLOR_TABLE,
                expected,
                actual,
            },
            ColorTableError::SizeOverflow => Self::SizeOverflow,
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;
    use crate::image::{ColorDescription, PLANE_RECORD_LEN, PlaneMemoryFlags, SURFACE_RECORD_LEN};
    use crate::media::{
        MEDIA_CRC_LEN, MEDIA_HEADER_LEN, MEDIA_SECTION_LEN, MEDIA_VERSION, MediaSectionFlags,
    };
    use crate::wire::{write_u16_le, write_u32_le};

    /// 编码表面描述符并返回其记录字节。
    ///
    /// # 参数
    /// - `surface`: 待编码的表面描述符。
    ///
    /// # 返回值
    /// 返回定长表面记录字节。
    fn surface_record(surface: SurfaceDescriptor) -> [u8; SURFACE_RECORD_LEN] {
        surface.encode_record()
    }

    /// 构造并编码一个平面内存记录。
    ///
    /// # 参数
    /// - `plane`: 平面几何描述。
    /// - `offset`: 平面数据在 `DATA` 区段内的字节偏移。
    /// - `alignment`: 所需对齐字节数。
    /// - `allocation_width`: 分配宽度。
    /// - `allocation_height`: 分配高度。
    /// - `stride`: 行步长字节数。
    ///
    /// # 返回值
    /// 返回定长平面记录字节。
    ///
    /// # Panic
    /// 对齐值无效或内存布局构建失败时 panic。
    fn plane_record(
        plane: PlaneGeometry,
        offset: u32,
        alignment: u32,
        allocation_width: u32,
        allocation_height: u32,
        stride: u32,
    ) -> [u8; PLANE_RECORD_LEN] {
        let memory = PlaneMemoryLayout::builder(plane)
            .with_allocation_extent(allocation_width, allocation_height)
            .with_stride(stride)
            .with_data_offset(offset)
            .with_alignment(crate::ByteAlignment::new(alignment).unwrap())
            .with_flags(PlaneMemoryFlags::from_bits_retain(0xa500))
            .build()
            .unwrap();
        memory.encode_record()
    }

    /// 组装带区段目录与校验和的测试用媒体负载。
    ///
    /// # 参数
    /// - `surface`: `SURFACE` 区段字节。
    /// - `planes`: 可选的 `PLANES` 区段字节。
    /// - `color_table`: 可选的 `COLOR_TABLE` 区段字节。
    /// - `data`: `DATA` 区段字节。
    /// - `alignment_log2`: 数据区段对齐指数的以 2 为底对数。
    ///
    /// # 返回值
    /// 返回包含四条必需区和可选区段的完整媒体负载字节。
    fn payload(
        surface: &[u8],
        planes: Option<&[u8]>,
        color_table: Option<&[u8]>,
        data: &[u8],
        alignment_log2: u8,
    ) -> Vec<u8> {
        let section_count = 2 + usize::from(planes.is_some()) + usize::from(color_table.is_some());
        let directory_end = MEDIA_HEADER_LEN + section_count * MEDIA_SECTION_LEN;
        let alignment = 1usize << alignment_log2;
        let mut bodies: Vec<(MediaSectionKind, usize, &[u8])> = Vec::new();
        let mut cursor = directory_end;
        bodies.push((MediaSectionKind::SURFACE, cursor, surface));
        cursor += surface.len();
        if let Some(planes) = planes {
            bodies.push((MediaSectionKind::PLANES, cursor, planes));
            cursor += planes.len();
        }
        if let Some(color_table) = color_table {
            bodies.push((MediaSectionKind::COLOR_TABLE, cursor, color_table));
            cursor += color_table.len();
        }
        cursor = cursor.div_ceil(alignment) * alignment;
        bodies.push((MediaSectionKind::DATA, cursor, data));
        cursor += data.len();

        let mut out = vec![0; cursor + MEDIA_CRC_LEN];
        out[0] = MEDIA_VERSION;
        write_u16_le(&mut out, 2, section_count as u16);

        for (index, (kind, offset, bytes)) in bodies.into_iter().enumerate() {
            let entry = MEDIA_HEADER_LEN + index * MEDIA_SECTION_LEN;
            write_u16_le(&mut out, entry, kind.raw());
            write_u16_le(&mut out, entry + 2, MediaSectionFlags::REQUIRED.bits());
            write_u32_le(&mut out, entry + 4, offset as u32);
            write_u32_le(&mut out, entry + 8, bytes.len() as u32);
            out[offset..offset + bytes.len()].copy_from_slice(bytes);
        }
        reseal(&mut out);
        out
    }

    /// 重新计算负载中全部校验和。
    ///
    /// # 参数
    /// - `bytes`: 待刷新区段校验和的完整负载。
    fn reseal(bytes: &mut [u8]) {
        crate::media::refresh_checksums(bytes);
    }

    /// 验证紧凑 `NV12` 图像省略平面记录并借用两个平面。
    #[test]
    fn tight_nv12_omits_plane_records_and_borrows_two_planes() {
        let surface = SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        let surface_bytes = surface_record(surface);
        let data: Vec<u8> = (0..27).collect();
        let bytes = payload(&surface_bytes, None, None, &data, 0);
        let image = RawImageView::open(&bytes).unwrap();

        assert_eq!(image.surface(), surface);
        assert_eq!(image.plane_count(), 2);
        let y = image.plane(0).unwrap();
        let uv = image.plane(1).unwrap();
        assert_eq!(y.bytes(), &data[..15]);
        assert_eq!(uv.bytes(), &data[15..]);
        assert_eq!(uv.geometry().width(), 3);
        assert_eq!(uv.memory().stride(), 6);
        assert_eq!(
            y.bytes().as_ptr(),
            image
                .media()
                .section(MediaSectionKind::DATA)
                .unwrap()
                .bytes()
                .as_ptr()
        );
    }

    /// 验证索引图像要求并借用精确大小的颜色表。
    #[test]
    fn indexed_image_requires_and_borrows_exact_color_table() {
        let surface =
            SurfaceDescriptor::new(5, 3, SampleLayout::I4, ColorDescription::SRGB).unwrap();
        let surface_bytes = surface_record(surface);
        let colors = [0x44; 64];
        let data = [0x12; 9];
        let bytes = payload(&surface_bytes, None, Some(&colors), &data, 0);
        let image = RawImageView::open(&bytes).unwrap();
        let table = image.color_table().unwrap();
        assert_eq!(table.len(), 16);
        assert_eq!(
            table.as_bytes().as_ptr(),
            image
                .media()
                .section(MediaSectionKind::COLOR_TABLE)
                .unwrap()
                .bytes()
                .as_ptr()
        );

        let missing = payload(&surface_bytes, None, None, &data, 0);
        assert_eq!(
            RawImageView::open(&missing),
            Err(RawImageViewError::MissingColorTable)
        );
    }

    /// 验证显式 GPU 平面保留填充、步长与对齐信息，并拒绝未对齐的文件地址。
    #[test]
    fn explicit_gpu_plane_retains_padding_stride_and_alignment() {
        let surface =
            SurfaceDescriptor::new(319, 181, SampleLayout::RGBA8888, ColorDescription::SRGB)
                .unwrap();
        let surface_bytes = surface_record(surface);
        let record = plane_record(surface.plane(0).unwrap(), 0, 64, 320, 192, 1_280);
        let data = vec![0; 245_760];
        let bytes = payload(&surface_bytes, Some(&record), None, &data, 6);
        let image = RawImageView::open_at(&bytes, 0).unwrap();
        let plane = image.plane(0).unwrap();
        assert_eq!(plane.memory().allocation_width(), 320);
        assert_eq!(plane.memory().allocation_height(), 192);
        assert_eq!(plane.memory().stride(), 1_280);
        assert_eq!(plane.memory().required_alignment(), 64);
        let metadata =
            RawImageLayout::new(surface, Some(&record), data.len() as u32, Some(64)).unwrap();
        assert_eq!(metadata.plane(0), Some(plane.memory()));
        assert!(matches!(
            RawImageLayout::new(surface, Some(&record), data.len() as u32, Some(65)),
            Err(RawImageViewError::PlaneFileAddressUnaligned { .. })
        ));
        for len in 0..record.len() {
            assert!(matches!(
                RawImageLayout::new(surface, Some(&record[..len]), data.len() as u32, None),
                Err(RawImageViewError::SectionSizeMismatch { .. })
            ));
        }
    }

    /// 验证显式平面记录拒绝重叠与数据越界。
    #[test]
    fn explicit_planes_reject_overlap_and_out_of_bounds() {
        let surface =
            SurfaceDescriptor::new(4, 4, SampleLayout::RGB565_A8, ColorDescription::SRGB).unwrap();
        let surface_bytes = surface_record(surface);
        let first = plane_record(surface.plane(0).unwrap(), 0, 1, 4, 4, 8);
        let overlapping = plane_record(surface.plane(1).unwrap(), 16, 1, 4, 4, 4);
        let mut records = Vec::from(first);
        records.extend_from_slice(&overlapping);
        let data = [0; 48];
        let bytes = payload(&surface_bytes, Some(&records), None, &data, 0);
        assert_eq!(
            RawImageView::open(&bytes),
            Err(RawImageViewError::PlaneRangesOverlap {
                previous: 0,
                next: 1
            })
        );

        let outside = plane_record(surface.plane(1).unwrap(), 48, 1, 4, 4, 4);
        records[PLANE_RECORD_LEN..].copy_from_slice(&outside);
        let bytes = payload(&surface_bytes, Some(&records), None, &data, 0);
        assert_eq!(
            RawImageView::open(&bytes),
            Err(RawImageViewError::PlaneDataOutOfBounds {
                index: 1,
                offset: 48,
                size: 16,
                data_size: 48,
            })
        );
    }

    /// 验证相对位置的 `open` 不声明文件对齐，而 `open_at` 会检查。
    #[test]
    fn relative_open_does_not_claim_file_alignment() {
        let surface =
            SurfaceDescriptor::new(16, 4, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let surface_bytes = surface_record(surface);
        let record = plane_record(surface.plane(0).unwrap(), 0, 64, 16, 4, 16);
        let data = [0; 64];
        let bytes = payload(&surface_bytes, Some(&record), None, &data, 6);
        assert!(RawImageView::open(&bytes).is_ok());
        assert!(matches!(
            RawImageView::open_at(&bytes, 4),
            Err(RawImageViewError::PlaneFileAddressUnaligned { .. })
        ));
    }

    /// 验证规范数据大小必须与所有派生平面的总大小一致。
    #[test]
    fn canonical_data_size_must_match_every_derived_plane() {
        let surface = SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::I420,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        let surface_bytes = surface_record(surface);
        let short = [0; 26];
        let bytes = payload(&surface_bytes, None, None, &short, 0);
        assert_eq!(
            RawImageView::open(&bytes),
            Err(RawImageViewError::PlaneDataOutOfBounds {
                index: 2,
                offset: 21,
                size: 6,
                data_size: 26,
            })
        );

        let long = [0; 28];
        let bytes = payload(&surface_bytes, None, None, &long, 0);
        assert_eq!(
            RawImageView::open(&bytes),
            Err(RawImageViewError::CanonicalDataSizeMismatch {
                expected: 27,
                actual: 28,
            })
        );
    }

    /// 验证区段数量、编码与必需标志的严格校验。
    #[test]
    fn section_cardinality_coding_and_required_flags_are_strict() {
        let surface =
            SurfaceDescriptor::new(1, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let surface_bytes = surface_record(surface);
        let mut bytes = payload(&surface_bytes, None, None, &[0], 0);

        write_u16_le(
            &mut bytes,
            MEDIA_HEADER_LEN,
            MediaSectionKind::CODINGS.raw(),
        );
        reseal(&mut bytes);
        assert_eq!(
            RawImageView::open(&bytes),
            Err(RawImageViewError::UnexpectedSection(
                MediaSectionKind::CODINGS
            ))
        );

        write_u16_le(
            &mut bytes,
            MEDIA_HEADER_LEN,
            MediaSectionKind::SURFACE.raw(),
        );
        write_u16_le(&mut bytes, MEDIA_HEADER_LEN + 2, 0);
        reseal(&mut bytes);
        assert_eq!(
            RawImageView::open(&bytes),
            Err(RawImageViewError::SectionMustBeRequired(
                MediaSectionKind::SURFACE
            ))
        );
    }
}
