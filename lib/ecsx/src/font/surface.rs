#![doc = include_str!("../../docs/glyph-surfaces.md")]

use super::{GlyphMap, GlyphMapError, GlyphPacking, GlyphStorageError};
use crate::image::{PlaneMemoryRecordError, SampleLayout};
use crate::media::{MediaPayload, MediaSectionFlags, MediaSectionKind};
use crate::wire::{read_u16_le, read_u32_le, write_u16_le, write_u32_le};

/// 单条字形表面记录的字节长度。
pub(in crate::font) const GLYPH_SURFACE_RECORD_LEN: usize = 24;

mod encoded;
mod raw;
pub use encoded::{EncodedGlyphError, EncodedGlyphs, GlyphGroups};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Storage {
    Raw {
        planes: Option<u16>,
    },
    Encoded {
        codings: u16,
        groups: Option<(u16, Option<u16>)>,
    },
}

/// 共享的字形几何描述，以及对公共媒体目录的引用。
///
/// RAW 物理平面与编码输入分组互斥。
/// 采样解释、区段内容与 DATA 完整性都需要绑定后才能确定。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GlyphSurfaceRecord {
    layout: SampleLayout,
    packing: GlyphPacking,
    width: u32,
    height: u32,
    data: u16,
    storage: Storage,
}

impl GlyphSurfaceRecord {
    /// 创建紧凑的 RAW 存储。未知的采样标识符仍可表示。
    /// `width` 与 `height` 分别描述单个单元格或完整图集的尺寸。
    pub(in crate::font) fn new(
        layout: SampleLayout,
        packing: GlyphPacking,
        width: u32,
        height: u32,
        data_section: u16,
    ) -> Result<Self, GlyphSurfaceRecordError> {
        SectionRef::new(data_section, MediaSectionKind::DATA)?;
        if packing == GlyphPacking::GlyphMajor {
            GlyphMap::cells(width, height, 0).map_err(GlyphSurfaceRecordError::CellMap)?;
        }
        Ok(Self {
            layout,
            packing,
            width,
            height,
            data: data_section,
            storage: Storage::Raw { planes: None },
        })
    }

    /// 附加一条共享的 RAW 分配记录；编码存储会拒绝此操作。
    pub(in crate::font) fn with_planes(
        mut self,
        section: u16,
    ) -> Result<Self, GlyphSurfaceRecordError> {
        SectionRef::new(section, MediaSectionKind::PLANES)?;
        let Storage::Raw { planes } = &mut self.storage else {
            return Err(GlyphSurfaceRecordError::ConflictingStorage);
        };
        *planes = Some(section);
        Ok(self)
    }

    /// 选择编码存储，且不带 RAW 物理分配记录。
    /// 替换编码表时已有分组保留原引用。
    pub(in crate::font) fn with_codings(
        mut self,
        section: u16,
    ) -> Result<Self, GlyphSurfaceRecordError> {
        SectionRef::new(section, MediaSectionKind::CODINGS)?;
        match &mut self.storage {
            Storage::Raw { planes: Some(_) } => {
                return Err(GlyphSurfaceRecordError::ConflictingStorage);
            }
            Storage::Raw { planes: None } => {
                self.storage = Storage::Encoded {
                    codings: section,
                    groups: None,
                };
            }
            Storage::Encoded { codings, .. } => *codings = section,
        }
        Ok(self)
    }

    /// 附加编码分组及其可选的共享索引区段。
    pub(in crate::font) fn with_groups(
        mut self,
        section: u16,
        index_section: Option<u16>,
    ) -> Result<Self, GlyphSurfaceRecordError> {
        SectionRef::new(section, MediaSectionKind::UNIT_GROUPS)?;
        if let Some(index) = index_section {
            SectionRef::new(index, MediaSectionKind::UNIT_INDEX)?;
        }
        let Storage::Encoded { groups, .. } = &mut self.storage else {
            return Err(GlyphSurfaceRecordError::MissingCodings);
        };
        *groups = Some((section, index_section));
        Ok(self)
    }

    /// 返回字形表面的采样布局。
    pub const fn sample_layout(self) -> SampleLayout {
        self.layout
    }
    /// 返回字形映射的排布方式。
    pub const fn packing(self) -> GlyphPacking {
        self.packing
    }
    /// 返回单个单元格或完整图集的宽度（像素）。
    pub const fn width(self) -> u32 {
        self.width
    }
    /// 返回单个单元格或完整图集的高度（像素）。
    pub const fn height(self) -> u32 {
        self.height
    }
    /// 返回 DATA 区段的索引。
    pub(in crate::font) const fn data_section(self) -> u16 {
        self.data
    }

    /// 返回 RAW 平面区段的索引，编码存储时为 `None`。
    pub(in crate::font) const fn planes_section(self) -> Option<u16> {
        match self.storage {
            Storage::Raw { planes } => planes,
            Storage::Encoded { .. } => None,
        }
    }

    /// 返回编码表区段的索引，RAW 存储时为 `None`。
    pub(in crate::font) const fn codings_section(self) -> Option<u16> {
        match self.storage {
            Storage::Raw { .. } => None,
            Storage::Encoded { codings, .. } => Some(codings),
        }
    }

    /// 返回编码分组表区段的索引，未设置时为 `None`。
    pub(in crate::font) const fn groups_section(self) -> Option<u16> {
        match self.storage {
            Storage::Encoded {
                groups: Some((groups, _)),
                ..
            } => Some(groups),
            _ => None,
        }
    }

    /// 返回共享单元索引区段的索引，未设置时为 `None`。
    pub(in crate::font) const fn index_section(self) -> Option<u16> {
        match self.storage {
            Storage::Encoded {
                groups: Some((_, index)),
                ..
            } => index,
            _ => None,
        }
    }

    /// 通过共享的已校验字形映射几何推导逻辑尺寸。
    /// 图集尺寸不依赖于字形数量。
    pub(in crate::font) fn logical_extent(
        self,
        glyph_count: usize,
    ) -> Result<(u32, u32), GlyphSurfaceRecordError> {
        match self.packing {
            GlyphPacking::GlyphMajor => {
                let map = GlyphMap::cells(self.width, self.height, glyph_count)
                    .map_err(GlyphSurfaceRecordError::CellMap)?;
                Ok((map.width(), map.height()))
            }
            GlyphPacking::Atlas2D => Ok((self.width, self.height)),
        }
    }

    /// 读取一段规范的 24 字节前缀，不解析区段引用。
    pub(in crate::font) fn from_record(bytes: &[u8]) -> Result<Self, GlyphSurfaceRecordError> {
        if bytes.len() < GLYPH_SURFACE_RECORD_LEN {
            return Err(GlyphSurfaceRecordError::Truncated {
                needed: GLYPH_SURFACE_RECORD_LEN,
                available: bytes.len(),
            });
        }
        for offset in [3, 22, 23] {
            if bytes[offset] != 0 {
                return Err(GlyphSurfaceRecordError::ReservedNonZero { offset });
            }
        }
        let packing = match bytes[2] {
            0 => GlyphPacking::GlyphMajor,
            1 => GlyphPacking::Atlas2D,
            value => return Err(GlyphSurfaceRecordError::UnknownPacking(value)),
        };
        let mut record = Self::new(
            SampleLayout::new(read_u16_le(bytes, 0).unwrap()),
            packing,
            read_u32_le(bytes, 4).unwrap(),
            read_u32_le(bytes, 8).unwrap(),
            read_u16_le(bytes, 12).unwrap(),
        )?;
        let planes = read_u16_le(bytes, 14).unwrap();
        let codings = read_u16_le(bytes, 16).unwrap();
        let groups = read_u16_le(bytes, 18).unwrap();
        let index = read_u16_le(bytes, 20).unwrap();
        if planes != u16::MAX {
            record = record.with_planes(planes)?;
        }
        if codings != u16::MAX {
            record = record.with_codings(codings)?;
        }
        if groups != u16::MAX {
            record = record.with_groups(groups, (index != u16::MAX).then_some(index))?;
        } else if index != u16::MAX {
            return Err(GlyphSurfaceRecordError::MissingGroups);
        }
        Ok(record)
    }

    /// 将该记录编码为 24 字节线格式记录。
    pub(in crate::font) fn encode_record(self) -> [u8; GLYPH_SURFACE_RECORD_LEN] {
        let mut bytes = [0; GLYPH_SURFACE_RECORD_LEN];
        write_u16_le(&mut bytes, 0, self.layout.raw());
        bytes[2] = match self.packing {
            GlyphPacking::GlyphMajor => 0,
            GlyphPacking::Atlas2D => 1,
        };
        write_u32_le(&mut bytes, 4, self.width);
        write_u32_le(&mut bytes, 8, self.height);
        write_u16_le(&mut bytes, 12, self.data);
        write_u16_le(&mut bytes, 14, self.planes_section().unwrap_or(u16::MAX));
        write_u16_le(&mut bytes, 16, self.codings_section().unwrap_or(u16::MAX));
        write_u16_le(&mut bytes, 18, self.groups_section().unwrap_or(u16::MAX));
        write_u16_le(&mut bytes, 20, self.index_section().unwrap_or(u16::MAX));
        bytes
    }

    /// 校验记录引用的所有区段都存在、类型匹配且带有 `REQUIRED` 标志。
    ///
    /// # 参数
    /// - `media`: 供查找区段的媒体负载
    ///
    /// # 错误
    /// 区段越界、类型不符或标志不为 `REQUIRED` 时返回对应的 `GlyphSurfaceRecordError`。
    pub(crate) fn validate_sections(
        self,
        media: MediaPayload<'_>,
    ) -> Result<(), GlyphSurfaceRecordError> {
        for (index, kind) in [
            (Some(self.data), MediaSectionKind::DATA),
            (self.planes_section(), MediaSectionKind::PLANES),
            (self.codings_section(), MediaSectionKind::CODINGS),
            (self.groups_section(), MediaSectionKind::UNIT_GROUPS),
            (self.index_section(), MediaSectionKind::UNIT_INDEX),
        ] {
            if let Some(index) = index {
                SectionRef { index, kind }.validate(media)?;
            }
        }
        Ok(())
    }
}

struct SectionRef {
    index: u16,
    kind: MediaSectionKind,
}

impl SectionRef {
    /// 创建区段引用，并拒绝保留索引 `u16::MAX`。
    ///
    /// # 参数
    /// - `index`: 媒体目录中的区段索引
    /// - `kind`: 期望的区段类型
    ///
    /// # 错误
    /// 索引为 `u16::MAX` 时返回 `GlyphSurfaceRecordError::ReservedSection`。
    fn new(index: u16, kind: MediaSectionKind) -> Result<Self, GlyphSurfaceRecordError> {
        if index == u16::MAX {
            return Err(GlyphSurfaceRecordError::ReservedSection { kind });
        }
        Ok(Self { index, kind })
    }

    /// 校验该引用指向存在、类型正确且带 `REQUIRED` 标志的区段。
    ///
    /// # 参数
    /// - `media`: 供查找区段的媒体负载
    ///
    /// # 错误
    /// 区段越界、类型不符或标志不为 `REQUIRED` 时返回对应的 `GlyphSurfaceRecordError`。
    fn validate(self, media: MediaPayload<'_>) -> Result<(), GlyphSurfaceRecordError> {
        let section = media
            .get(usize::from(self.index))
            .ok_or(GlyphSurfaceRecordError::SectionOutOfBounds { index: self.index })?;
        let descriptor = section.descriptor();
        if descriptor.kind() != self.kind {
            return Err(GlyphSurfaceRecordError::SectionKind {
                index: self.index,
                expected: self.kind,
                actual: descriptor.kind(),
            });
        }
        if descriptor.flags() != MediaSectionFlags::REQUIRED {
            return Err(GlyphSurfaceRecordError::SectionFlags {
                index: self.index,
                flags: descriptor.flags(),
            });
        }
        Ok(())
    }
}

/// 字形几何、线格式默认值、存储组合或区段引用非法。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GlyphSurfaceRecordError {
    Truncated {
        needed: usize,
        available: usize,
    },
    ReservedNonZero {
        offset: usize,
    },
    UnknownPacking(u8),
    CellMap(GlyphMapError),
    ReservedSection {
        kind: MediaSectionKind,
    },
    ConflictingStorage,
    MissingCodings,
    MissingGroups,
    SectionOutOfBounds {
        index: u16,
    },
    SectionKind {
        index: u16,
        expected: MediaSectionKind,
        actual: MediaSectionKind,
    },
    SectionFlags {
        index: u16,
        flags: MediaSectionFlags,
    },
    ExpectedRawStorage,
    RasterMapMismatch,
    UnsupportedLayout(SampleLayout),
    PlaneRecordLength {
        actual: usize,
    },
    Plane(PlaneMemoryRecordError),
    Storage(GlyphStorageError),
}

#[cfg(test)]
mod tests;
