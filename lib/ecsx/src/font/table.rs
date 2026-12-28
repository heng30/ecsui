#![doc = include_str!("../../docs/representation-tables.md")]

use super::{
    FontRepresentationMatch, FontRepresentationRequest, FontRepresentations, FontSelectionError,
    GLYPH_SURFACE_RECORD_LEN, GlyphSurfaceRecord, GlyphSurfaceRecordError,
    REPRESENTATION_RECORD_LEN, RepresentationRecord, RepresentationRecordError,
};
use crate::{
    PayloadLimits,
    image::{ColorDescription, SurfaceDescriptor},
    media::MediaSectionKind,
    wire::read_u16_le,
};

mod iter;
pub use iter::RepresentationIter;

/// 借用的表示记录表，附带已校验的标量表面引用。
///
/// 选择与按序号访问都返回内联值。度量、字形映射范围、
/// 存储区段引用与样本完整性仍归完整字体面绑定校验。
#[derive(Clone, Copy, Debug)]
pub struct RepresentationTable<'a> {
    records: &'a [u8],
    surfaces: &'a [u8],
    glyph_count: usize,
}

impl<'a> RepresentationTable<'a> {
    /// 返回表示记录表的原始字节切片。
    pub(in crate::font) const fn records_bytes(self) -> &'a [u8] {
        self.records
    }

    /// 用已通过校验的各区段切片直接构造表示表，不再重新校验。
    pub(in crate::font) const fn from_validated_parts(
        records: &'a [u8],
        surfaces: &'a [u8],
        glyph_count: usize,
    ) -> Self {
        Self {
            records,
            surfaces,
            glyph_count,
        }
    }

    /// 校验精确区段正文、资源上限与所引用表示的事实。
    ///
    /// 不分配解码后的元数据数组，也不访问任何样本字节。
    pub fn open(
        records: &'a [u8],
        surfaces: &'a [u8],
        glyph_count: usize,
        limits: &PayloadLimits,
    ) -> Result<Self, RepresentationTableError> {
        u32::try_from(records.len()).map_err(|_| RepresentationTableError::SizeOverflow)?;
        for (bytes, size, kind) in [
            (
                records,
                REPRESENTATION_RECORD_LEN,
                MediaSectionKind::REPRESENTATIONS,
            ),
            (
                surfaces,
                GLYPH_SURFACE_RECORD_LEN,
                MediaSectionKind::SURFACE_GROUPS,
            ),
        ] {
            if bytes.len() % size != 0 {
                return Err(RepresentationTableError::PartialRecords {
                    kind,
                    byte_len: bytes.len(),
                });
            }
        }
        let count = records.len() / REPRESENTATION_RECORD_LEN;
        if count > limits.max_font_representations() as usize {
            return Err(RepresentationTableError::TooManyRepresentations {
                limit: limits.max_font_representations(),
                actual: count,
            });
        }
        if glyph_count > limits.max_font_glyphs() as usize {
            return Err(RepresentationTableError::TooManyGlyphs {
                limit: limits.max_font_glyphs(),
                actual: glyph_count,
            });
        }
        let surface_count = surfaces.len() / GLYPH_SURFACE_RECORD_LEN;
        if surface_count > usize::from(u16::MAX) + 1 {
            return Err(RepresentationTableError::TooManySurfaces {
                actual: surface_count,
            });
        }
        let table = Self {
            records,
            surfaces,
            glyph_count,
        };
        for index in 0..count {
            table.read(index)?;
        }
        FontRepresentations::validate_by(count, |index| {
            table.get(index).expect("validated record").representation()
        })
        .map_err(RepresentationTableError::Selection)?;
        Ok(table)
    }

    /// 返回表示记录的数量。
    pub const fn len(self) -> usize {
        self.records.len() / REPRESENTATION_RECORD_LEN
    }
    /// 判断表示记录表是否为空。
    pub const fn is_empty(self) -> bool {
        self.records.is_empty()
    }
    /// 返回绑定该表时声明的字形数量。
    pub const fn glyph_count(self) -> usize {
        self.glyph_count
    }

    /// 按记录中的表面序号解析并返回已校验的字形表面记录。
    ///
    /// # Panic
    /// 若序号越界或表面记录无效会 panic；调用前要求记录已通过校验。
    pub(super) fn surface(self, record: RepresentationRecord) -> GlyphSurfaceRecord {
        let offset = usize::from(record.surface_index()) * GLYPH_SURFACE_RECORD_LEN;
        GlyphSurfaceRecord::from_record(&self.surfaces[offset..])
            .expect("validated referenced surface")
    }

    /// 在常数时间内解析一条表示记录，与源数据对齐无关。
    pub fn get(self, index: usize) -> Option<RepresentationRecord> {
        (index < self.len()).then(|| self.read(index).expect("validated immutable records"))
    }

    /// 返回表示记录的精确长度迭代器。
    pub fn iter(self) -> RepresentationIter<'a> {
        RepresentationIter::new(self)
    }

    /// 按请求的 ppem、偏好与回退策略选择一条表示。
    ///
    /// # 参数
    /// - `request`: 字体表示选择请求
    ///
    /// # 返回值
    /// 匹配到的表示及其索引；无匹配、重复或为空时返回 `FontSelectionError`。
    pub fn select(
        self,
        request: FontRepresentationRequest,
    ) -> Result<FontRepresentationMatch, FontSelectionError> {
        request.select_by(self.len(), |index| {
            self.get(index).expect("valid ordinal").representation()
        })
    }

    /// 解析指定序号的表示记录，并校验其引用的表面记录与逻辑尺寸。
    ///
    /// # 参数
    /// - `index`: 表示记录序号
    ///
    /// # 返回值
    /// 解析并校验后的 `RepresentationRecord`；表面越界、布局非法或记录无效时返回错误。
    fn read(self, index: usize) -> Result<RepresentationRecord, RepresentationTableError> {
        let offset = index * REPRESENTATION_RECORD_LEN;
        let bytes = &self.records[offset..offset + REPRESENTATION_RECORD_LEN];
        let surface_index = read_u16_le(bytes, 10).expect("complete representation record");
        let surface_offset = usize::from(surface_index) * GLYPH_SURFACE_RECORD_LEN;
        let surface_bytes = self
            .surfaces
            .get(surface_offset..surface_offset + GLYPH_SURFACE_RECORD_LEN)
            .ok_or(RepresentationTableError::SurfaceOutOfBounds {
                representation: index,
                surface: surface_index,
            })?;
        let fail = |error| RepresentationTableError::Surface {
            index: surface_index,
            error,
        };
        let surface_record = GlyphSurfaceRecord::from_record(surface_bytes).map_err(fail)?;
        let layout = surface_record.sample_layout();
        if !layout.is_alpha() {
            return Err(fail(GlyphSurfaceRecordError::UnsupportedLayout(layout)));
        }
        let (width, height) = surface_record
            .logical_extent(self.glyph_count)
            .map_err(fail)?;
        let surface = SurfaceDescriptor::new(width, height, layout, ColorDescription::NONE)
            .expect("scalar surface layout");
        RepresentationRecord::from_record(bytes, surface)
            .map_err(|error| RepresentationTableError::Record { index, error })
    }
}

/// 表示表边界非法、标量表面绑定失败或表示身份无效。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RepresentationTableError {
    SizeOverflow,
    PartialRecords {
        kind: MediaSectionKind,
        byte_len: usize,
    },
    TooManyRepresentations {
        limit: u32,
        actual: usize,
    },
    TooManyGlyphs {
        limit: u32,
        actual: usize,
    },
    TooManySurfaces {
        actual: usize,
    },
    SurfaceOutOfBounds {
        representation: usize,
        surface: u16,
    },
    Surface {
        index: u16,
        error: GlyphSurfaceRecordError,
    },
    Record {
        index: usize,
        error: RepresentationRecordError,
    },
    Selection(FontSelectionError),
}

#[cfg(test)]
mod tests;
