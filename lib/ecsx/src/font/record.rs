#![doc = include_str!("../../docs/font-representations.md")]

use super::{FontRepresentation, FontRepresentationError, FontRepresentationKind};
use crate::image::{SampleLayout, SurfaceDescriptor, SurfacePlanError, SurfaceRequirements};
use crate::wire::{read_u16_le, read_u32_le, write_u16_le, write_u32_le};

/// 单条字形表现记录的字节长度。
pub(in crate::font) const REPRESENTATION_RECORD_LEN: usize = 20;

/// 紧凑的表现语义描述，以及指向共享字形存储的引用。
///
/// 采样位深与解码选择开销只存在于绑定后的表面中。
/// 原生元数据在完整字面绑定时必须通过 `validate_for`。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RepresentationRecord {
    metadata: FontRepresentation,
    surface_index: u16,
    atlas_map_offset: u32,
    atlas_map_count: u32,
}

impl RepresentationRecord {
    /// 用表现元数据与表面索引构造记录，图集映射范围默认为零（即省略）。
    pub(in crate::font) const fn new(metadata: FontRepresentation, surface_index: u16) -> Self {
        Self {
            metadata,
            surface_index,
            atlas_map_offset: 0,
            atlas_map_count: 0,
        }
    }

    /// 设置图集映射范围，使用区域记录的序号；偏移与计数均为 0 时省略该映射。
    pub(in crate::font) const fn with_atlas_map_range(mut self, offset: u32, count: u32) -> Self {
        self.atlas_map_offset = offset;
        self.atlas_map_count = count;
        self
    }

    /// 返回该记录携带的表现元数据。
    pub const fn representation(self) -> FontRepresentation {
        self.metadata
    }

    /// 返回该记录引用的表面索引。
    pub const fn surface_index(self) -> u16 {
        self.surface_index
    }

    /// 返回图集映射表的起始偏移（区域记录序号）。
    pub const fn atlas_map_offset(self) -> u32 {
        self.atlas_map_offset
    }

    /// 返回图集映射表的记录条数。
    pub const fn atlas_map_count(self) -> u32 {
        self.atlas_map_count
    }

    /// 结合逻辑表面元数据解析一条记录，不读取任何采样字节。
    /// 尾部字节不会被消耗；引用的表由完整字面校验。
    pub(in crate::font) fn from_record(
        bytes: &[u8],
        surface: SurfaceDescriptor,
    ) -> Result<Self, RepresentationRecordError> {
        if bytes.len() < REPRESENTATION_RECORD_LEN {
            return Err(RepresentationRecordError::Truncated {
                needed: REPRESENTATION_RECORD_LEN,
                available: bytes.len(),
            });
        }
        if bytes[1] != 0 {
            return Err(RepresentationRecordError::ReservedNonZero { offset: 1 });
        }
        let metadata = Fields {
            class: bytes[0],
            design_ppem: read_u16_le(bytes, 2).unwrap(),
            min_ppem: read_u16_le(bytes, 4).unwrap(),
            max_ppem: read_u16_le(bytes, 6).unwrap(),
            detail: read_u16_le(bytes, 8).unwrap(),
        }
        .resolve(surface)?;
        let record = Self {
            metadata,
            surface_index: read_u16_le(bytes, 10).unwrap(),
            atlas_map_offset: read_u32_le(bytes, 12).unwrap(),
            atlas_map_count: read_u32_le(bytes, 16).unwrap(),
        };
        record.validate_atlas_map_range()?;
        Ok(record)
    }

    /// 在完整字面输出之前，拒绝过期的原生位深或开销元数据。
    pub(in crate::font) fn validate_for(
        self,
        surface: SurfaceDescriptor,
    ) -> Result<(), RepresentationRecordError> {
        let resolved = Fields::from_metadata(self.metadata).resolve(surface)?;
        match (self.metadata.kind(), resolved.kind()) {
            (
                FontRepresentationKind::Coverage { bits: actual },
                FontRepresentationKind::Coverage { bits: expected },
            )
            | (
                FontRepresentationKind::SignedDistance { bits: actual, .. },
                FontRepresentationKind::SignedDistance { bits: expected, .. },
            ) if actual != expected => {
                return Err(RepresentationRecordError::SampleDepthMismatch { expected, actual });
            }
            _ => {}
        }
        if self.metadata.decoded_bytes() != resolved.decoded_bytes() {
            return Err(RepresentationRecordError::DecodedSizeMismatch {
                expected: resolved.decoded_bytes(),
                actual: self.metadata.decoded_bytes(),
            });
        }
        Ok(())
    }

    /// 将该记录编码为 20 字节线格式记录。
    ///
    /// # 错误
    /// 图集映射只设置了偏移而没有计数，或偏移与计数相加溢出时返回 `RepresentationRecordError`。
    pub(in crate::font) fn encode_record(
        self,
    ) -> Result<[u8; REPRESENTATION_RECORD_LEN], RepresentationRecordError> {
        self.validate_atlas_map_range()?;
        let fields = Fields::from_metadata(self.metadata);
        let mut record = [0; REPRESENTATION_RECORD_LEN];
        record[0] = fields.class;
        write_u16_le(&mut record, 2, fields.design_ppem);
        write_u16_le(&mut record, 4, fields.min_ppem);
        write_u16_le(&mut record, 6, fields.max_ppem);
        write_u16_le(&mut record, 8, fields.detail);
        write_u16_le(&mut record, 10, self.surface_index);
        write_u32_le(&mut record, 12, self.atlas_map_offset);
        write_u32_le(&mut record, 16, self.atlas_map_count);
        Ok(record)
    }

    /// 校验图集映射偏移与计数自洽：计数为 0 时偏移必须为 0，且二者相加不得溢出。
    fn validate_atlas_map_range(self) -> Result<(), RepresentationRecordError> {
        if self.atlas_map_count == 0 {
            return if self.atlas_map_offset == 0 {
                Ok(())
            } else {
                Err(RepresentationRecordError::EmptyAtlasMapRange {
                    offset: self.atlas_map_offset,
                })
            };
        }
        self.atlas_map_offset
            .checked_add(self.atlas_map_count)
            .ok_or(RepresentationRecordError::AtlasMapRangeOverflow)?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Fields {
    class: u8,
    design_ppem: u16,
    min_ppem: u16,
    max_ppem: u16,
    detail: u16,
}

impl Fields {
    /// 从表现元数据提取线格式字段：类别、设计字号、字号范围与细节字段。
    const fn from_metadata(metadata: FontRepresentation) -> Self {
        let (class, min_ppem, max_ppem, detail) = match metadata.kind() {
            FontRepresentationKind::Coverage { .. } => (0, 0, 0, 0),
            FontRepresentationKind::SignedDistance { spread, .. } => {
                (1, metadata.min_ppem(), metadata.max_ppem(), spread)
            }
            FontRepresentationKind::Application(kind) => {
                (2, metadata.min_ppem(), metadata.max_ppem(), kind)
            }
        };
        Self {
            class,
            design_ppem: metadata.design_ppem(),
            min_ppem,
            max_ppem,
            detail,
        }
    }

    /// 结合表面采样布局将线格式字段还原为表现元数据，采样位深与解码开销均取自表面。
    ///
    /// # 错误
    /// 类别未知、覆盖率字段非规范、表面布局不是 alpha、内存规划失败或表现校验失败时返回错误。
    fn resolve(
        self,
        surface: SurfaceDescriptor,
    ) -> Result<FontRepresentation, RepresentationRecordError> {
        if self.class > 2 {
            return Err(RepresentationRecordError::UnknownClass(self.class));
        }
        if self.class == 0 && (self.min_ppem != 0 || self.max_ppem != 0 || self.detail != 0) {
            return Err(RepresentationRecordError::NonCanonicalCoverage);
        }
        let layout = surface.sample_layout();
        let bits = if self.class < 2 {
            if !layout.is_alpha() {
                return Err(RepresentationRecordError::UnsupportedLayout(layout));
            }
            surface.plane(0).expect("scalar plane").bits_per_element()
        } else {
            0
        };
        let decoded_bytes = surface
            .memory_plan(SurfaceRequirements::new())
            .map_err(RepresentationRecordError::Memory)?
            .byte_len();
        match self.class {
            0 => FontRepresentation::coverage(bits, self.design_ppem, decoded_bytes),
            1 => FontRepresentation::signed_distance(
                bits,
                self.detail,
                self.design_ppem,
                self.min_ppem,
                self.max_ppem,
                decoded_bytes,
            ),
            2 => FontRepresentation::application(
                self.detail,
                self.design_ppem,
                self.min_ppem,
                self.max_ppem,
                decoded_bytes,
            ),
            _ => unreachable!("validated representation class"),
        }
        .map_err(RepresentationRecordError::Representation)
    }
}

/// 线格式语义非法、原生表面提示不一致或输出缓冲区过短。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RepresentationRecordError {
    Truncated { needed: usize, available: usize },
    ReservedNonZero { offset: usize },
    EmptyAtlasMapRange { offset: u32 },
    AtlasMapRangeOverflow,
    UnknownClass(u8),
    NonCanonicalCoverage,
    UnsupportedLayout(SampleLayout),
    Memory(SurfacePlanError),
    Representation(FontRepresentationError),
    SampleDepthMismatch { expected: u8, actual: u8 },
    DecodedSizeMismatch { expected: u32, actual: u32 },
}

#[cfg(test)]
mod tests;
