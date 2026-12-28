use super::{
    ADVANCE_RECORD_LEN, Advances, CmapIndex, CmapIndexError, FACE_RECORD_LEN, FontFace,
    FontFaceError, GLYPH_ID_RECORD_LEN, GlyphId, GlyphIds, GlyphIdsError,
    RASTER_METRICS_RECORD_LEN, RasterMetrics, RasterMetricsTable, RepresentationTable,
    RepresentationTableError, ShapingData, ShapingDataError,
};
use crate::{
    PayloadLimits,
    media::{MediaPayload, MediaPayloadError, MediaSection, MediaSectionFlags, MediaSectionKind},
    types::Fixed,
};

/// 字体媒体负载中已知字体区段的槽位数量。
const FONT_SECTION_COUNT: usize = 9;

#[derive(Clone, Copy, Debug)]
pub struct FontMetadata<'a> {
    face: FontFace,
    cmap: CmapIndex<'a>,
    glyph_ids: Option<GlyphIds<'a>>,
    advances: Option<Advances<'a>>,
    shaping: Option<ShapingData<'a>>,
    representations: RepresentationTable<'a>,
    raster_metrics: RasterMetricsTable<'a>,
}

impl<'a> FontMetadata<'a> {
    /// 打开并验证字体媒体负载，返回只读的字体元数据视图。
    ///
    /// # 参数
    /// - `bytes`: 完整的字体媒体负载字节
    /// - `limits`: 资源上限配置
    ///
    /// # 错误
    /// 媒体负载解析、必需区段缺失/重复、字形与映射数量超限、前置校验失败等情况
    /// 返回相应的 `FontMetadataError`。
    pub fn open(bytes: &'a [u8], limits: &PayloadLimits) -> Result<Self, FontMetadataError> {
        let media = MediaPayload::open(bytes).map_err(FontMetadataError::Media)?;
        Self::open_media(media, limits)
    }

    /// 从已打开的媒体负载构造并校验字体元数据。
    ///
    /// # 参数
    /// - `media`: 已解析的媒体负载
    /// - `limits`: 资源上限配置
    ///
    /// # 错误
    /// 区段缺失/重复/标志错误、计数或上限校验失败、前进量源冲突或缺失、
    /// 整形数据或表示表无效时返回相应错误。
    pub(crate) fn open_media(
        media: MediaPayload<'a>,
        limits: &PayloadLimits,
    ) -> Result<Self, FontMetadataError> {
        let sections = Sections::open(media)?;
        let face =
            FontFace::from_record(sections.required(FACE)?).map_err(FontMetadataError::Face)?;
        let glyph_count = usize::from(face.raster_count());
        if glyph_count > limits.max_font_glyphs() as usize {
            return Err(FontMetadataError::TooManyGlyphs {
                limit: limits.max_font_glyphs(),
                actual: glyph_count,
            });
        }

        let cmap = CmapIndex::open(sections.required(CMAP)?).map_err(FontMetadataError::Cmap)?;
        if cmap.len() > limits.max_font_cmap_entries() as usize {
            return Err(FontMetadataError::TooManyCmapEntries {
                limit: limits.max_font_cmap_entries(),
                actual: cmap.len(),
            });
        }

        let glyph_ids = sections
            .optional(GLYPH_IDS)
            .map(GlyphIds::open)
            .transpose()
            .map_err(FontMetadataError::GlyphIds)?;
        if let Some(glyph_ids) = glyph_ids
            && glyph_ids.len() != glyph_count
        {
            return Err(FontMetadataError::GlyphIdCount {
                expected: glyph_count,
                actual: glyph_ids.len(),
            });
        }

        let advances = sections
            .optional(ADVANCES)
            .map(Advances::open)
            .transpose()
            .map_err(FontMetadataError::Placement)?;
        let shaping = sections
            .optional(SHAPING)
            .map(ShapingData::open)
            .transpose()
            .map_err(FontMetadataError::Shaping)?;
        match (advances, shaping) {
            (Some(_), Some(_)) => return Err(FontMetadataError::ConflictingAdvanceSources),
            (None, None) => return Err(FontMetadataError::MissingAdvanceSource),
            _ => {}
        }
        if let Some(advances) = advances
            && advances.len() != glyph_count
        {
            return Err(FontMetadataError::AdvanceCount {
                expected: glyph_count,
                actual: advances.len(),
            });
        }
        if let Some(shaping) = shaping {
            shaping
                .preflight(limits)
                .map_err(FontMetadataError::Shaping)?;
            shaping
                .validate_cmap(cmap)
                .map_err(FontMetadataError::Shaping)?;
        }

        let representations = RepresentationTable::open(
            sections.required(REPRESENTATIONS)?,
            sections.required(SURFACE_GROUPS)?,
            glyph_count,
            limits,
        )
        .map_err(FontMetadataError::Representations)?;
        if representations.is_empty() {
            return Err(FontMetadataError::EmptyRepresentations);
        }
        let raster_metrics = RasterMetricsTable::open(sections.required(RASTER_METRICS)?)
            .map_err(FontMetadataError::Placement)?;
        let expected_metrics = representations
            .len()
            .checked_mul(glyph_count)
            .ok_or(FontMetadataError::SizeOverflow)?;
        if raster_metrics.len() != expected_metrics {
            return Err(FontMetadataError::RasterMetricCount {
                expected: expected_metrics,
                actual: raster_metrics.len(),
            });
        }

        let metadata = Self {
            face,
            cmap,
            glyph_ids,
            advances,
            shaping,
            representations,
            raster_metrics,
        };
        metadata.require_raster(face.default_glyph())?;
        for entry in cmap.iter() {
            metadata.require_raster(entry.glyph_id())?;
        }
        Ok(metadata)
    }

    /// 返回字面记录。
    pub const fn face(self) -> FontFace {
        self.face
    }

    /// 返回字符到字形的映射索引。
    pub const fn cmap(self) -> CmapIndex<'a> {
        self.cmap
    }

    /// 返回稀疏字形 ID 表；未提供时为 `None`。
    pub const fn glyph_ids(self) -> Option<GlyphIds<'a>> {
        self.glyph_ids
    }

    /// 返回直接前进量表；使用整形数据作为前进量源时为 `None`。
    pub const fn advances(self) -> Option<Advances<'a>> {
        self.advances
    }

    /// 返回整形数据；使用直接前进量表时为 `None`。
    pub const fn shaping_data(self) -> Option<ShapingData<'a>> {
        self.shaping
    }

    /// 返回表示表。
    pub const fn representations(self) -> RepresentationTable<'a> {
        self.representations
    }

    /// 返回栅格度量表。
    pub(in crate::font) const fn raster_metrics_table(self) -> RasterMetricsTable<'a> {
        self.raster_metrics
    }

    /// 从已校验的各组成部分组装元数据，不再重新验证。
    ///
    /// # 参数
    /// 各参数依次为字面记录、映射索引、可选稀疏字形 ID、可选前进量表、
    /// 可选整形数据、表示表与栅格度量表。
    pub(in crate::font) const fn from_validated_parts(
        face: FontFace,
        cmap: CmapIndex<'a>,
        glyph_ids: Option<GlyphIds<'a>>,
        advances: Option<Advances<'a>>,
        shaping: Option<ShapingData<'a>>,
        representations: RepresentationTable<'a>,
        raster_metrics: RasterMetricsTable<'a>,
    ) -> Self {
        Self {
            face,
            cmap,
            glyph_ids,
            advances,
            shaping,
            representations,
            raster_metrics,
        }
    }

    /// 返回已栅格化字形数量。
    pub const fn glyph_count(self) -> usize {
        self.face.raster_count() as usize
    }

    /// 将 Unicode 标量值映射为字形 ID，未命中时返回 `None`。
    pub fn map_char(self, scalar: char) -> Option<GlyphId> {
        self.cmap.lookup(scalar)
    }

    /// 将栅格序号映射为字形 ID，序号越界时返回 `None`。
    pub fn glyph_id(self, ordinal: usize) -> Option<GlyphId> {
        match self.glyph_ids {
            Some(glyph_ids) => glyph_ids.get(ordinal),
            None => u16::try_from(ordinal)
                .ok()
                .filter(|_| ordinal < usize::from(self.face.raster_count()))
                .map(GlyphId::new),
        }
    }

    /// 将字形 ID 映射为栅格序号，字形不在栅格中时返回 `None`。
    pub fn raster_ordinal(self, glyph_id: GlyphId) -> Option<usize> {
        match self.glyph_ids {
            Some(glyph_ids) => glyph_ids.ordinal(glyph_id).ok(),
            None => {
                let ordinal = usize::from(glyph_id.get());
                (ordinal < usize::from(self.face.raster_count())).then_some(ordinal)
            }
        }
    }

    /// 返回字形的水平前进量，字形无栅格或未提供前进量源时返回 `None`。
    pub fn advance(self, glyph_id: GlyphId) -> Option<Fixed> {
        self.advances?.get(self.raster_ordinal(glyph_id)?)
    }

    /// 返回指定表示与字形的栅格度量，索引越界或字形无栅格时返回 `None`。
    pub fn raster_metrics(self, representation: usize, glyph_id: GlyphId) -> Option<RasterMetrics> {
        let ordinal = self.raster_ordinal(glyph_id)?;
        let index = representation
            .checked_mul(usize::from(self.face.raster_count()))?
            .checked_add(ordinal)?;
        self.raster_metrics.get(index)
    }

    /// 校验字形 ID 存在对应的栅格条目。
    ///
    /// # 错误
    /// 字形没有栅格条目时返回 `FontMetadataError::MissingRasterGlyph`。
    fn require_raster(self, glyph_id: GlyphId) -> Result<(), FontMetadataError> {
        if self.raster_ordinal(glyph_id).is_some() {
            Ok(())
        } else {
            Err(FontMetadataError::MissingRasterGlyph(glyph_id))
        }
    }
}

/// `FACE` 区段在区段槽位中的下标。
const FACE: usize = 0;
/// `CMAP_INDEX` 区段在区段槽位中的下标。
const CMAP: usize = 1;
/// `REPRESENTATIONS` 区段在区段槽位中的下标。
const REPRESENTATIONS: usize = 2;
/// `ADVANCES` 区段在区段槽位中的下标。
const ADVANCES: usize = 3;
/// `ATLAS_MAPS` 区段在区段槽位中的下标。
const ATLAS_MAPS: usize = 4;
/// `SURFACE_GROUPS` 区段在区段槽位中的下标。
const SURFACE_GROUPS: usize = 5;
/// `GLYPH_IDS` 区段在区段槽位中的下标。
const GLYPH_IDS: usize = 6;
/// `RASTER_METRICS` 区段在区段槽位中的下标。
const RASTER_METRICS: usize = 7;
/// `SHAPING` 区段在区段槽位中的下标。
const SHAPING: usize = 8;

struct Sections<'a> {
    slots: [Option<MediaSection<'a>>; FONT_SECTION_COUNT],
}

impl<'a> Sections<'a> {
    /// 遍历媒体负载的区段并按类型归位到各槽位。
    ///
    /// # 参数
    /// - `media`: 已解析的媒体负载
    ///
    /// # 错误
    /// 已知区段带非常规标志、未知区段被标记为必需、或同一槽位重复出现时返回相应错误。
    fn open(media: MediaPayload<'a>) -> Result<Self, FontMetadataError> {
        let mut sections = Self {
            slots: [None; FONT_SECTION_COUNT],
        };
        for section in media.sections() {
            let descriptor = section.descriptor();
            let kind = descriptor.kind();
            let slot = match kind {
                MediaSectionKind::FACE => Some(FACE),
                MediaSectionKind::CMAP_INDEX => Some(CMAP),
                MediaSectionKind::REPRESENTATIONS => Some(REPRESENTATIONS),
                MediaSectionKind::ADVANCES => Some(ADVANCES),
                MediaSectionKind::ATLAS_MAPS => Some(ATLAS_MAPS),
                MediaSectionKind::SURFACE_GROUPS => Some(SURFACE_GROUPS),
                MediaSectionKind::GLYPH_IDS => Some(GLYPH_IDS),
                MediaSectionKind::RASTER_METRICS => Some(RASTER_METRICS),
                MediaSectionKind::SHAPING => Some(SHAPING),
                _ => None,
            };
            let known = slot.is_some() || Self::is_storage(kind);
            if known && descriptor.flags() != MediaSectionFlags::REQUIRED {
                return Err(FontMetadataError::SectionFlags(kind));
            }
            if !known && descriptor.flags().is_required() {
                return Err(FontMetadataError::UnknownRequiredSection(kind));
            }
            if let Some(slot) = slot
                && sections.slots[slot].replace(section).is_some()
            {
                return Err(FontMetadataError::DuplicateSection(kind));
            }
        }
        Ok(sections)
    }

    /// 返回必需区段的字节内容。
    ///
    /// # 参数
    /// - `slot`: 区段槽位下标
    ///
    /// # 错误
    /// 该槽位缺失时返回 `FontMetadataError::MissingSection`。
    fn required(&self, slot: usize) -> Result<&'a [u8], FontMetadataError> {
        self.optional(slot)
            .ok_or(FontMetadataError::MissingSection(section_kind(slot)))
    }

    /// 返回可选区段的字节内容，缺失时返回 `None`。
    fn optional(&self, slot: usize) -> Option<&'a [u8]> {
        self.slots[slot].map(MediaSection::bytes)
    }

    /// 判断区段类型是否属于存储/完整性区段（而非元数据区段）。
    fn is_storage(kind: MediaSectionKind) -> bool {
        matches!(
            kind,
            MediaSectionKind::PLANES
                | MediaSectionKind::CODINGS
                | MediaSectionKind::UNIT_GROUPS
                | MediaSectionKind::UNIT_INDEX
                | MediaSectionKind::DATA
                | MediaSectionKind::INTEGRITY
        )
    }
}

/// 将槽位下标映射回对应的媒体区段类型。
///
/// # Panic
/// `slot` 必须为 `0..FONT_SECTION_COUNT`，否则数组索引会 panic。
fn section_kind(slot: usize) -> MediaSectionKind {
    [
        MediaSectionKind::FACE,
        MediaSectionKind::CMAP_INDEX,
        MediaSectionKind::REPRESENTATIONS,
        MediaSectionKind::ADVANCES,
        MediaSectionKind::ATLAS_MAPS,
        MediaSectionKind::SURFACE_GROUPS,
        MediaSectionKind::GLYPH_IDS,
        MediaSectionKind::RASTER_METRICS,
        MediaSectionKind::SHAPING,
    ][slot]
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FontMetadataError {
    Media(MediaPayloadError),
    Face(FontFaceError),
    Cmap(CmapIndexError),
    GlyphIds(GlyphIdsError),
    Placement(super::PlacementError),
    Shaping(ShapingDataError),
    Representations(RepresentationTableError),
    MissingSection(MediaSectionKind),
    DuplicateSection(MediaSectionKind),
    UnknownRequiredSection(MediaSectionKind),
    SectionFlags(MediaSectionKind),
    TooManyGlyphs { limit: u32, actual: usize },
    TooManyCmapEntries { limit: u32, actual: usize },
    GlyphIdCount { expected: usize, actual: usize },
    AdvanceCount { expected: usize, actual: usize },
    RasterMetricCount { expected: usize, actual: usize },
    MissingAdvanceSource,
    ConflictingAdvanceSources,
    MissingRasterGlyph(GlyphId),
    EmptyRepresentations,
    SizeOverflow,
}

/// 编译期断言记录长度常量与格式固定值一致，修改格式时在此处暴露不匹配。
const _: () = {
    assert!(FACE_RECORD_LEN == 20);
    assert!(ADVANCE_RECORD_LEN == 4);
    assert!(GLYPH_ID_RECORD_LEN == 2);
    assert!(RASTER_METRICS_RECORD_LEN == 8);
};

#[cfg(test)]
mod tests;
