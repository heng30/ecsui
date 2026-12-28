use super::{
    EncodedGlyphError, EncodedGlyphs, FontMetadata, FontMetadataError, FontRepresentationRequest,
    GLYPH_SURFACE_RECORD_LEN, GlyphId, GlyphMap, GlyphPacking, GlyphSurfaceRecord,
    GlyphSurfaceRecordError, RasterMetrics, RawGlyphs, RepresentationRecord, RepresentationTable,
    ShapingData,
};
use crate::{
    ByteAlignment, PayloadLimits,
    image::{
        ATLAS_REGION_LEN, AtlasMap, AtlasMapError, CoverageBudget, CoverageError,
        EncodedImageError, RasterPreflight,
    },
    media::{MediaPayload, MediaPayloadError, MediaSection, MediaSectionKind},
};

/// 单个 FONT 字面的借用元数据与所引用样本存储。
/// 打开时不扫描 DATA，也不确立标量编解码器支持。
#[derive(Clone, Copy, Debug)]
pub struct FontView<'a> {
    media: MediaPayload<'a>,
    metadata: FontMetadata<'a>,
    surfaces: &'a [u8],
    maps: &'a [u8],
    map_record_count: usize,
    file_offset: Option<u32>,
    metadata_work: u64,
    checksum_bytes: u32,
}

/// [`FontView`] 的预校验、无生命周期字节范围索引。
///
/// 在完整不可信输入校验后通过 [`FontView::index`] 创建一次，
/// 之后用 [`Self::reopen`] 在 `O(1)` 内重新打开，零循环、零重扫、
/// 零 `unsafe`。
#[derive(Clone, Copy, Debug)]
pub struct FontViewIndex {
    payload_len: usize,
    header_bytes: [u8; crate::media::MEDIA_HEADER_LEN],
    header: crate::media::MediaHeader,
    directory: (usize, usize),
    integrity: Option<(usize, usize)>,
    face: super::FontFace,
    cmap: (usize, usize),
    glyph_ids: Option<(usize, usize)>,
    advances: Option<(usize, usize)>,
    shaping: Option<((usize, usize), u16)>,
    representations: (usize, usize),
    surfaces: (usize, usize),
    raster_metrics: (usize, usize),
    maps: (usize, usize),
    map_record_count: usize,
    file_offset: Option<u32>,
    metadata_work: u64,
    checksum_bytes: u32,
}

impl FontViewIndex {
    /// 计算子切片相对于基础切片起点的字节范围；空子切片返回 `(0, 0)`。
    ///
    /// # 参数
    /// - `base`: 包含子切片的基础切片
    /// - `sub`: 从 `base` 中切出的子切片
    ///
    /// # 返回值
    /// 子切片在 `base` 中的 `(start, end)` 范围。
    ///
    /// # Panic
    /// 若 `sub` 不在 `base` 的地址范围内，指针地址相减可能下溢。
    fn range_in(base: &[u8], sub: &[u8]) -> (usize, usize) {
        if sub.is_empty() {
            return (0, 0);
        }
        let start = sub.as_ptr() as usize - base.as_ptr() as usize;
        (start, start + sub.len())
    }

    /// 按字节范围从基础切片中取出子切片，范围越界时返回 `None`。
    ///
    /// # 参数
    /// - `base`: 原始负载切片
    /// - `range`: 半开区间 `(start, end)`
    ///
    /// # 返回值
    /// 范围有效时返回对应切片，否则返回 `None`。
    fn slice(base: &[u8], range: (usize, usize)) -> Option<&[u8]> {
        base.get(range.0..range.1)
    }

    /// 在完全相同的负载切片上以 `O(1)` 重建已验证的 [`FontView`]。
    ///
    /// 负载长度或媒体头部不匹配时返回 `None`。
    pub fn reopen<'a>(&self, payload: &'a [u8]) -> Option<FontView<'a>> {
        if payload.len() != self.payload_len
            || payload.get(..crate::media::MEDIA_HEADER_LEN) != Some(&self.header_bytes[..])
        {
            return None;
        }
        let directory = Self::slice(payload, self.directory)?;
        let integrity = match self.integrity {
            Some(r) => Some(crate::media::IntegrityTable::from_validated_bytes(
                Self::slice(payload, r)?,
            )),
            None => None,
        };
        let media = MediaPayload::from_validated_parts(payload, self.header, directory, integrity);
        let cmap = super::CmapIndex::from_validated_bytes(Self::slice(payload, self.cmap)?);
        let glyph_ids = match self.glyph_ids {
            Some(r) => Some(super::GlyphIds::from_validated_bytes(Self::slice(
                payload, r,
            )?)),
            None => None,
        };
        let advances = match self.advances {
            Some(r) => Some(super::Advances::from_validated_bytes(Self::slice(
                payload, r,
            )?)),
            None => None,
        };
        let shaping = match self.shaping {
            Some((r, table_count)) => Some(ShapingData::from_validated_bytes(
                Self::slice(payload, r)?,
                table_count,
            )),
            None => None,
        };
        let surfaces = Self::slice(payload, self.surfaces)?;
        let representations = RepresentationTable::from_validated_parts(
            Self::slice(payload, self.representations)?,
            surfaces,
            usize::from(self.face.raster_count()),
        );
        let raster_metrics = super::RasterMetricsTable::from_validated_bytes(Self::slice(
            payload,
            self.raster_metrics,
        )?);
        let metadata = FontMetadata::from_validated_parts(
            self.face,
            cmap,
            glyph_ids,
            advances,
            shaping,
            representations,
            raster_metrics,
        );
        let maps = Self::slice(payload, self.maps)?;
        Some(FontView {
            media,
            metadata,
            surfaces,
            maps,
            map_record_count: self.map_record_count,
            file_offset: self.file_offset,
            metadata_work: self.metadata_work,
            checksum_bytes: self.checksum_bytes,
        })
    }
}

impl<'a> FontView<'a> {
    /// 返回底层媒体负载的完整字节切片。
    pub(crate) const fn payload_bytes(self) -> &'a [u8] {
        self.media.payload_bytes()
    }
    /// 捕获预校验的 [`FontViewIndex`]，使拥有型字体提供者能在 `O(1)` 内
    /// 重新打开此视图，而无需重跑完整不可信输入校验。
    pub fn index(self) -> FontViewIndex {
        let base = self.media.payload_bytes();
        let mut header_bytes = [0u8; crate::media::MEDIA_HEADER_LEN];
        header_bytes.copy_from_slice(&base[..crate::media::MEDIA_HEADER_LEN]);
        FontViewIndex {
            payload_len: base.len(),
            header_bytes,
            header: self.media.header(),
            directory: FontViewIndex::range_in(base, self.media.directory_bytes()),
            integrity: self
                .media
                .integrity()
                .map(|t| FontViewIndex::range_in(base, t.as_bytes())),
            face: self.metadata.face(),
            cmap: FontViewIndex::range_in(base, self.metadata.cmap().as_bytes()),
            glyph_ids: self
                .metadata
                .glyph_ids()
                .map(|g| FontViewIndex::range_in(base, g.as_bytes())),
            advances: self
                .metadata
                .advances()
                .map(|a| FontViewIndex::range_in(base, a.as_bytes())),
            shaping: self
                .metadata
                .shaping_data()
                .map(|s| (FontViewIndex::range_in(base, s.as_bytes()), s.table_count())),
            representations: FontViewIndex::range_in(
                base,
                self.metadata.representations().records_bytes(),
            ),
            surfaces: FontViewIndex::range_in(base, self.surfaces),
            raster_metrics: FontViewIndex::range_in(
                base,
                self.metadata.raster_metrics_table().as_bytes(),
            ),
            maps: FontViewIndex::range_in(base, self.maps),
            map_record_count: self.map_record_count,
            file_offset: self.file_offset,
            metadata_work: self.metadata_work,
            checksum_bytes: self.checksum_bytes,
        }
    }

    /// 打开并校验字体视图，检查元数据、字形映射、表面区段与所有存储引用。
    ///
    /// # 参数
    /// - `bytes`: 完整的 MIRX 字体负载切片
    /// - `limits`: 负载资源上限
    ///
    /// # 返回值
    /// 校验通过的 `FontView`；媒体、元数据、映射或对齐校验失败时返回对应 `FontError`。
    pub fn open(bytes: &'a [u8], limits: &PayloadLimits) -> Result<Self, FontError> {
        Self::open_inner(bytes, None, limits)
    }

    /// 独立于实际切片地址，检查声明的文件/Flash 放置位置。
    ///
    /// `offset` 为负载在文件或 Flash 中的起始地址，位置不对齐或产生溢出时返回错误。
    pub fn open_at(
        bytes: &'a [u8],
        offset: u32,
        limits: &PayloadLimits,
    ) -> Result<Self, FontError> {
        Self::open_inner(bytes, Some(offset), limits)
    }

    /// 内部打开流程：解析媒体负载与元数据，并在提供文件偏移时校验放置约束。
    ///
    /// # 参数
    /// - `bytes`: 完整的 MIRX 字体负载切片
    /// - `file_offset`: 负载在文件或 Flash 中的起始偏移
    /// - `limits`: 负载资源上限
    ///
    /// # 返回值
    /// 校验通过的 `FontView`；任一步失败时返回对应 `FontError`。
    fn open_inner(
        bytes: &'a [u8],
        file_offset: Option<u32>,
        limits: &PayloadLimits,
    ) -> Result<Self, FontError> {
        let media = MediaPayload::open(bytes).map_err(FontError::Media)?;
        if media.header().flags().unknown_bits() != 0 {
            return Err(FontError::UnknownMediaFlags);
        }
        if let Some(offset) = file_offset {
            offset
                .checked_add(bytes.len() as u32)
                .ok_or(FontError::SizeOverflow)?;
        }
        let mut budget = CoverageBudget::new(limits.max_raster_work());
        budget
            .spend_many(u64::from(media.header().section_count()))
            .map_err(FontError::Work)?;
        let metadata = FontMetadata::open_media(media, limits).map_err(FontError::Metadata)?;
        let glyph_count = metadata.glyph_count();
        let representation_count = metadata.representations().len();
        let surfaces = media
            .section(MediaSectionKind::SURFACE_GROUPS)
            .expect("metadata requires surface groups")
            .bytes();
        let maps = media
            .section(MediaSectionKind::ATLAS_MAPS)
            .map_or(&[][..], MediaSection::bytes);
        if maps.is_empty() && media.section(MediaSectionKind::ATLAS_MAPS).is_some() {
            return Err(FontError::EmptyAtlasMapSection);
        }
        if maps.len() % ATLAS_REGION_LEN != 0 {
            return Err(FontError::PartialAtlasMapRecords {
                byte_len: maps.len(),
            });
        }
        let map_record_count = maps.len() / ATLAS_REGION_LEN;
        let surface_count = surfaces.len() / GLYPH_SURFACE_RECORD_LEN;
        if surface_count > representation_count {
            return Err(FontError::UnreferencedSurface);
        }
        let glyphs = glyph_count as u64;
        let representations = representation_count as u64;
        let surface_count = surface_count as u64;
        let directory_count = u64::from(media.header().section_count());
        let work = glyphs
            + representations * (glyphs + representations + surface_count + directory_count + 16)
            + directory_count * surface_count;
        budget.spend_many(work).map_err(FontError::Work)?;
        let mut view = Self {
            media,
            metadata,
            surfaces,
            maps,
            map_record_count,
            file_offset,
            metadata_work: 0,
            checksum_bytes: media
                .sections_of_kind(MediaSectionKind::DATA)
                .map(|section| section.descriptor().size())
                .sum(),
        };
        for index in 0..representation_count {
            view.resolve_representation(index)?;
        }
        if !map_record_count.is_multiple_of(glyph_count) {
            return Err(FontError::AtlasMapRecordCount {
                glyph_count,
                actual: map_record_count,
            });
        }
        let map_count = map_record_count / glyph_count;
        if map_count > representation_count {
            return Err(FontError::UnreferencedAtlasMaps);
        }
        for map_index in 0..map_count {
            let offset = map_index * glyph_count;
            if !metadata.representations().iter().any(|record| {
                record.atlas_map_offset() as usize == offset
                    && record.atlas_map_count() as usize == glyph_count
                    && metadata.representations().surface(record).packing() == GlyphPacking::Atlas2D
            }) {
                return Err(FontError::UnreferencedAtlasMaps);
            }
        }
        for index in 0..view.surface_count() {
            let representation = view
                .surface_representation(index)
                .ok_or(FontError::UnreferencedSurface)?;
            let record = representation.surface();
            record
                .validate_sections(media)
                .map_err(|error| FontError::Surface { index, error })?;
            for reference in [record.codings_section(), record.groups_section()]
                .into_iter()
                .flatten()
            {
                budget
                    .spend_many(u64::from(
                        media
                            .get(usize::from(reference))
                            .expect("validated reference")
                            .descriptor()
                            .size(),
                    ))
                    .map_err(FontError::Work)?;
            }
            let storage = representation.bind()?;
            view.check_file(index, record, storage)?;
        }
        for (index, section) in media.sections().enumerate() {
            if is_storage(section.descriptor().kind())
                && !(0..view.surface_count()).any(|surface| {
                    let record = view.surface_record(surface);
                    [
                        Some(record.data_section()),
                        record.planes_section(),
                        record.codings_section(),
                        record.groups_section(),
                        record.index_section(),
                    ]
                    .into_iter()
                    .flatten()
                    .any(|reference| usize::from(reference) == index)
                })
            {
                return Err(FontError::UnreferencedSection { index });
            }
        }
        view.metadata_work = limits.max_raster_work() - budget.remaining();
        Ok(view)
    }

    /// 返回底层媒体负载。
    pub(crate) const fn media(self) -> MediaPayload<'a> {
        self.media
    }
    /// 返回字体元数据。
    pub const fn metadata(self) -> FontMetadata<'a> {
        self.metadata
    }
    /// 返回字体面头部信息。
    pub const fn face(self) -> super::FontFace {
        self.metadata.face()
    }
    /// 返回字符映射索引。
    pub const fn cmap(self) -> super::CmapIndex<'a> {
        self.metadata.cmap()
    }
    /// 返回可选的整形数据。
    pub const fn shaping_data(self) -> Option<ShapingData<'a>> {
        self.metadata.shaping_data()
    }
    /// 返回表示记录表。
    pub const fn representations(self) -> RepresentationTable<'a> {
        self.metadata.representations()
    }
    /// 将字符标量映射为字形 ID；未收录时返回 `None`。
    pub fn map_char(self, scalar: char) -> Option<GlyphId> {
        self.metadata.map_char(scalar)
    }
    /// 按序号返回字形 ID；序号越界时返回 `None`。
    pub fn glyph_id(self, ordinal: usize) -> Option<GlyphId> {
        self.metadata.glyph_id(ordinal)
    }
    /// 将字形 ID 解析为光栅序号；该字形无光栅数据时返回 `None`。
    pub fn raster_ordinal(self, glyph_id: GlyphId) -> Option<usize> {
        self.metadata.raster_ordinal(glyph_id)
    }
    /// 返回指定字形的前进量；无前进量记录时返回 `None`。
    pub fn advance(self, glyph_id: GlyphId) -> Option<crate::types::Fixed> {
        self.metadata.advance(glyph_id)
    }
    /// 返回指定表示与字形对应的光栅度量；数据缺失或越界时返回 `None`。
    pub fn raster_metrics(self, representation: usize, glyph_id: GlyphId) -> Option<RasterMetrics> {
        self.metadata.raster_metrics(representation, glyph_id)
    }
    /// 返回字体引用的表面记录数量。
    pub const fn surface_count(self) -> usize {
        self.surfaces.len() / GLYPH_SURFACE_RECORD_LEN
    }

    /// 在元数据准入后解析样本存储，不验证 DATA。
    /// 编码样本请求通过解码计划验证其声明的完整性。
    pub fn glyphs(self, representation: usize) -> Option<FontGlyphs<'a>> {
        self.representation(representation)
            .map(FontRepresentationView::glyphs)
    }

    /// 在不解码样本的情况下验证完整 DATA 覆盖率。
    pub fn validate_data(self) -> Result<(), FontError> {
        self.media.validate_data().map_err(FontError::Media)
    }

    /// 在单一光栅预算下校验每个唯一表面，然后检查一次 DATA。
    pub fn preflight(self, limits: &PayloadLimits) -> Result<(), FontError> {
        if self.metadata.glyph_count() > limits.max_font_glyphs() as usize {
            return Err(FontError::TooManyGlyphs {
                limit: limits.max_font_glyphs(),
                actual: self.metadata.glyph_count(),
            });
        }
        if self.metadata.cmap().len() > limits.max_font_cmap_entries() as usize {
            return Err(FontError::TooManyCmapEntries {
                limit: limits.max_font_cmap_entries(),
                actual: self.metadata.cmap().len(),
            });
        }
        if self.metadata.representations().len() > limits.max_font_representations() as usize {
            return Err(FontError::TooManyRepresentations {
                limit: limits.max_font_representations(),
                actual: self.metadata.representations().len(),
            });
        }
        if let Some(shaping) = self.metadata.shaping_data() {
            shaping.preflight(limits).map_err(FontError::Shaping)?;
        }
        let mut preflight = RasterPreflight::new(limits, 0).map_err(FontError::Raster)?;
        self.preflight_in(&mut preflight)
    }

    /// 在共享光栅预检上下文中消耗打开阶段工作量、校验编码表面并检查 DATA。
    ///
    /// # 参数
    /// - `preflight`: 跨徽标共享的光栅预检状态
    ///
    /// # 返回值
    /// 预检通过返回 `Ok(())`，否则返回对应 `FontError`。
    pub(super) fn preflight_in(self, preflight: &mut RasterPreflight<'_>) -> Result<(), FontError> {
        preflight
            .spend(self.metadata_work)
            .map_err(FontError::Raster)?;
        for index in 0..self.surface_count() {
            let representation = self
                .surface_representation(index)
                .expect("referenced surface");
            if let FontGlyphs::Encoded(glyphs) = representation.bind()? {
                glyphs
                    .preflight_in(preflight)
                    .map_err(|error| FontError::EncodedSurface { index, error })?;
            }
        }
        preflight
            .data(self.media, self.checksum_bytes)
            .map_err(FontError::Raster)
    }

    /// 最大声明的平面/分组对齐；不保证实际后备指针地址。
    pub fn input_alignment(self) -> Result<ByteAlignment, FontError> {
        let mut alignment = ByteAlignment::ONE;
        for index in 0..self.surface_count() {
            let value = self
                .surface_representation(index)
                .expect("referenced surface")
                .bind()?;
            alignment = alignment.max(match value {
                FontGlyphs::Raw(glyphs) => glyphs.memory_layout().required_alignment(),
                FontGlyphs::Encoded(glyphs) => glyphs
                    .input_alignment()
                    .map_err(|error| FontError::Encoded { index, error })?,
            });
        }
        Ok(alignment)
    }

    /// 解析指定序号的字形表面记录。
    ///
    /// # Panic
    /// 序号越界或表面记录无效时会 panic；调用前要求已通过打开校验。
    pub(super) fn surface_record(self, index: usize) -> GlyphSurfaceRecord {
        GlyphSurfaceRecord::from_record(&self.surfaces[index * GLYPH_SURFACE_RECORD_LEN..])
            .expect("referenced valid surface")
    }

    /// 求解共享文件基址余数，然后检查每条独立的 DATA 约束。
    ///
    /// `cursor` 为容器当前游标，`container_alignment` 为容器自身对齐要求；
    /// 返回满足所有表面要求的文件偏移，无法满足时返回错误。
    pub(crate) fn aligned_file_offset(
        self,
        cursor: u32,
        container_alignment: u32,
    ) -> Result<u32, FontError> {
        let mut alignment = container_alignment;
        let mut anchor = None;
        for index in 0..self.surface_count() {
            let Some((required, offset)) = self.alignment_constraint(index)? else {
                continue;
            };
            let required = required.get().max(container_alignment);
            if anchor.is_none() || required > alignment {
                alignment = required;
                anchor = Some(offset);
            }
        }
        let alignment = u64::from(alignment);
        let remainder = (u64::from(cursor) + u64::from(anchor.unwrap_or(0))) % alignment;
        let offset = u32::try_from(u64::from(cursor) + (alignment - remainder) % alignment)
            .map_err(|_| FontError::SizeOverflow)?;
        offset
            .checked_add(self.media.payload_len() as u32)
            .ok_or(FontError::SizeOverflow)?;
        let placed = Self {
            file_offset: Some(offset),
            ..self
        };
        for index in 0..self.surface_count() {
            if let Some((required, relative)) = self.alignment_constraint(index)? {
                let absolute = offset
                    .checked_add(relative)
                    .ok_or(FontError::SizeOverflow)?;
                if absolute % required.get().max(container_alignment) != 0 {
                    return Err(FontError::FileAddressUnaligned {
                        surface: index,
                        data_offset: absolute,
                    });
                }
            }
            placed.check_file(
                index,
                self.surface_record(index),
                self.surface_representation(index)
                    .expect("referenced surface")
                    .bind()?,
            )?;
        }
        Ok(offset)
    }

    /// 计算指定表面样本数据所需的字节对齐及相对文件偏移约束。
    ///
    /// # 参数
    /// - `index`: 表面序号
    ///
    /// # 返回值
    /// 需要对齐时返回 `Some((所需对齐, 相对偏移))`；空原始或编码数据返回 `Ok(None)`。
    fn alignment_constraint(self, index: usize) -> Result<Option<(ByteAlignment, u32)>, FontError> {
        let record = self.surface_record(index);
        let glyphs = self
            .surface_representation(index)
            .expect("referenced surface")
            .bind()?;
        let data = self
            .media
            .get(usize::from(record.data_section()))
            .expect("DATA reference");
        match glyphs {
            FontGlyphs::Raw(raw) if !raw.as_bytes().is_empty() => Ok(Some((
                raw.memory_layout().required_alignment(),
                data.descriptor()
                    .offset()
                    .checked_add(raw.memory_layout().data_offset())
                    .ok_or(FontError::SizeOverflow)?,
            ))),
            FontGlyphs::Raw(_) => Ok(None),
            FontGlyphs::Encoded(encoded) if data.descriptor().size() != 0 => Ok(Some((
                encoded
                    .input_alignment()
                    .map_err(|error| FontError::Encoded { index, error })?,
                data.descriptor().offset(),
            ))),
            FontGlyphs::Encoded(_) => Ok(None),
        }
    }

    /// 返回指定序号的表示视图；序号越界时返回 `None`。
    pub fn representation(self, index: usize) -> Option<FontRepresentationView<'a>> {
        self.resolve_representation(index)
            .expect("admitted representation")
    }

    /// 解析指定序号的表示视图，校验其表面、图集映射范围与映射内容。
    ///
    /// # 参数
    /// - `index`: 表示记录序号
    ///
    /// # 返回值
    /// 序号越界返回 `Ok(None)`；映射或表面不合法时返回对应 `FontError`。
    fn resolve_representation(
        self,
        index: usize,
    ) -> Result<Option<FontRepresentationView<'a>>, FontError> {
        let Some(record) = self.metadata.representations().get(index) else {
            return Ok(None);
        };
        let surface = self.metadata.representations().surface(record);
        let map = match surface.packing() {
            GlyphPacking::GlyphMajor => {
                if record.atlas_map_offset() != 0 || record.atlas_map_count() != 0 {
                    return Err(FontError::CellAtlasMapRange {
                        representation: index,
                        offset: record.atlas_map_offset(),
                        count: record.atlas_map_count(),
                    });
                }
                GlyphMap::cells(
                    surface.width(),
                    surface.height(),
                    self.metadata.glyph_count(),
                )
                .map_err(|error| FontError::CellMap {
                    representation: index,
                    error,
                })?
            }
            GlyphPacking::Atlas2D => {
                let count = record.atlas_map_count() as usize;
                if count == 0 {
                    return Err(FontError::MissingAtlasMapRange {
                        representation: index,
                    });
                }
                if count != self.metadata.glyph_count() {
                    return Err(FontError::AtlasMapCount {
                        representation: index,
                        expected: self.metadata.glyph_count(),
                        actual: count,
                    });
                }
                let offset = record.atlas_map_offset() as usize;
                if !offset.is_multiple_of(self.metadata.glyph_count()) {
                    return Err(FontError::AtlasMapOffset {
                        representation: index,
                        offset: record.atlas_map_offset(),
                    });
                }
                let end = offset.checked_add(count).ok_or(FontError::SizeOverflow)?;
                if end > self.map_record_count {
                    return Err(FontError::AtlasMapOutOfBounds {
                        representation: index,
                    });
                }
                let byte_offset = offset
                    .checked_mul(ATLAS_REGION_LEN)
                    .ok_or(FontError::SizeOverflow)?;
                let byte_end = end
                    .checked_mul(ATLAS_REGION_LEN)
                    .ok_or(FontError::SizeOverflow)?;
                let bytes =
                    self.maps
                        .get(byte_offset..byte_end)
                        .ok_or(FontError::AtlasMapOutOfBounds {
                            representation: index,
                        })?;
                GlyphMap::atlas(
                    AtlasMap::open(surface.width(), surface.height(), bytes).map_err(|error| {
                        FontError::AtlasMap {
                            representation: index,
                            error,
                        }
                    })?,
                )
            }
        };
        Ok(Some(FontRepresentationView {
            index,
            used_fallback: false,
            record,
            surface,
            map,
            metadata: self.metadata,
            media: self.media,
            file_offset: self.file_offset,
        }))
    }

    /// 按请求选择字体表示，并保留是否使用回退的信息。
    ///
    /// # 参数
    /// - `request`: 字体表示选择请求
    ///
    /// # 返回值
    /// 选中的表示视图；无匹配或记录无效时返回 `FontError`。
    pub fn select(
        self,
        request: FontRepresentationRequest,
    ) -> Result<FontRepresentationView<'a>, FontError> {
        let selected = self
            .metadata
            .representations()
            .select(request)
            .map_err(FontError::Selection)?;
        let mut representation = self
            .representation(selected.index())
            .expect("selected representation");
        representation.used_fallback = selected.used_fallback();
        Ok(representation)
    }

    /// 查找引用指定表面序号的第一条表示记录并返回其视图。
    pub(super) fn surface_representation(self, index: usize) -> Option<FontRepresentationView<'a>> {
        self.metadata
            .representations()
            .iter()
            .position(|record| usize::from(record.surface_index()) == index)
            .and_then(|index| self.representation(index))
    }

    /// 检查指定表面的数据在声明文件偏移下是否满足对齐要求。
    ///
    /// # 参数
    /// - `index`: 表面序号
    /// - `record`: 字形表面记录
    /// - `storage`: 已绑定的字形存储
    ///
    /// # 返回值
    /// 未声明文件偏移或对齐满足时返回 `Ok(())`，否则返回 `FontError::FileAddressUnaligned`。
    fn check_file(
        self,
        index: usize,
        record: GlyphSurfaceRecord,
        storage: FontGlyphs<'a>,
    ) -> Result<(), FontError> {
        let Some(file_offset) = self.file_offset else {
            return Ok(());
        };
        let data = self
            .media
            .get(usize::from(record.data_section()))
            .expect("validated DATA reference");
        let offset = file_offset
            .checked_add(data.descriptor().offset())
            .ok_or(FontError::SizeOverflow)?;
        let aligned = match storage {
            FontGlyphs::Raw(glyphs) => glyphs.file_address_is_aligned(offset),
            FontGlyphs::Encoded(glyphs) => {
                offset
                    % glyphs
                        .input_alignment()
                        .map_err(|error| FontError::Encoded { index, error })?
                        .get()
                    == 0
            }
        };
        if !aligned {
            return Err(FontError::FileAddressUnaligned {
                surface: index,
                data_offset: offset,
            });
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FontRepresentationView<'a> {
    index: usize,
    used_fallback: bool,
    record: RepresentationRecord,
    surface: GlyphSurfaceRecord,
    map: GlyphMap<'a>,
    metadata: FontMetadata<'a>,
    media: MediaPayload<'a>,
    file_offset: Option<u32>,
}

impl<'a> FontRepresentationView<'a> {
    /// 返回该表示在表示表中的序号。
    pub const fn index(self) -> usize {
        self.index
    }
    /// 返回选择该表示时是否启用了回退策略。
    pub const fn used_fallback(self) -> bool {
        self.used_fallback
    }
    /// 返回该表示的记录。
    pub const fn record(self) -> RepresentationRecord {
        self.record
    }
    /// 返回该表示引用的字形表面记录。
    pub const fn surface(self) -> GlyphSurfaceRecord {
        self.surface
    }
    /// 返回该表示已准入的字形映射。
    pub const fn map(self) -> GlyphMap<'a> {
        self.map
    }

    /// 使用该表示已准入的映射绑定样本存储，无需重新打开图集。
    pub fn glyphs(self) -> FontGlyphs<'a> {
        self.bind().expect("admitted immutable storage")
    }

    /// 根据表面是否声明 `CODINGS` 区段，绑定编码或原始字形存储。
    ///
    /// # 返回值
    /// 绑定成功的 `FontGlyphs`；绑定或完整性前置检查失败时返回对应 `FontError`。
    fn bind(self) -> Result<FontGlyphs<'a>, FontError> {
        let index = usize::from(self.record.surface_index());
        if self.surface.codings_section().is_some() {
            let mut glyphs = self
                .surface
                .encoded_glyphs(self.media, self.map)
                .map_err(|error| FontError::Encoded { index, error })?;
            if let Some(offset) = self.file_offset {
                glyphs = glyphs.with_file_offset(offset);
            }
            Ok(FontGlyphs::Encoded(glyphs))
        } else {
            self.surface
                .raw_glyphs(self.media, self.map)
                .map(FontGlyphs::Raw)
                .map_err(|error| FontError::Surface { index, error })
        }
    }
    /// 返回指定字形在该表示下的前进量；无记录时返回 `None`。
    pub fn advance(self, glyph_id: GlyphId) -> Option<crate::types::Fixed> {
        self.metadata.advance(glyph_id)
    }
    /// 返回指定字形在该表示下的光栅度量；无记录时返回 `None`。
    pub fn raster_metrics(self, glyph_id: GlyphId) -> Option<RasterMetrics> {
        self.metadata.raster_metrics(self.index, glyph_id)
    }
}

/// 借用的字形存储；RAW 字节与编码流保持各自独立的契约。
#[derive(Clone, Copy, Debug)]
pub enum FontGlyphs<'a> {
    Raw(RawGlyphs<'a, 'a>),
    Encoded(EncodedGlyphs<'a, 'a>),
}

impl<'a> FontGlyphs<'a> {
    /// 返回当前字形存储使用的字形映射。
    pub const fn map(self) -> GlyphMap<'a> {
        match self {
            Self::Raw(glyphs) => glyphs.map(),
            Self::Encoded(glyphs) => glyphs.map(),
        }
    }
}

/// 判断区段类型是否属于字形样本存储区段（`DATA`、`PLANES`、`CODINGS`、`UNIT_GROUPS`、`UNIT_INDEX`）。
fn is_storage(kind: MediaSectionKind) -> bool {
    matches!(
        kind,
        MediaSectionKind::DATA
            | MediaSectionKind::PLANES
            | MediaSectionKind::CODINGS
            | MediaSectionKind::UNIT_GROUPS
            | MediaSectionKind::UNIT_INDEX
    )
}

/// 字体面元数据、存储引用、声明放置位置或光栅预检无效。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FontError {
    UnsupportedSection(MediaSectionKind),
    Integrity(crate::media::IntegrityError),
    Selection(super::FontSelectionError),
    Record(super::RepresentationRecordError),
    Image(crate::image::ImageEncodeError),
    Cardinality,
    GlyphOutOfBounds {
        index: usize,
    },
    OwnedBytesLimitExceeded {
        needed: usize,
        limit: usize,
    },
    SurfaceMismatch,
    SurfaceOutOfBounds {
        representation: usize,
    },
    AtlasMapOutOfBounds {
        representation: usize,
    },
    AtlasMapMismatch {
        representation: usize,
    },
    UnreferencedStorage,
    AllocationFailed,
    BufferTooSmall {
        needed: usize,
        available: usize,
    },
    Media(MediaPayloadError),
    Metadata(FontMetadataError),
    Cmap(super::CmapIndexError),
    GlyphIds(super::GlyphIdsError),
    Shaping(super::ShapingDataError),
    Surface {
        index: usize,
        error: GlyphSurfaceRecordError,
    },
    Encoded {
        index: usize,
        error: EncodedGlyphError,
    },
    EncodedSurface {
        index: usize,
        error: EncodedImageError,
    },
    Raster(EncodedImageError),
    Work(CoverageError),
    UnknownMediaFlags,
    TooManyGlyphs {
        limit: u32,
        actual: usize,
    },
    TooManyCmapEntries {
        limit: u32,
        actual: usize,
    },
    TooManyRepresentations {
        limit: u32,
        actual: usize,
    },
    FileAddressUnaligned {
        surface: usize,
        data_offset: u32,
    },
    EmptyAtlasMapSection,
    PartialAtlasMapRecords {
        byte_len: usize,
    },
    AtlasMapRecordCount {
        glyph_count: usize,
        actual: usize,
    },
    UnreferencedAtlasMaps,
    CellAtlasMapRange {
        representation: usize,
        offset: u32,
        count: u32,
    },
    MissingAtlasMapRange {
        representation: usize,
    },
    AtlasMapCount {
        representation: usize,
        expected: usize,
        actual: usize,
    },
    AtlasMapOffset {
        representation: usize,
        offset: u32,
    },
    CellMap {
        representation: usize,
        error: super::GlyphMapError,
    },
    AtlasMap {
        representation: usize,
        error: AtlasMapError,
    },
    GlyphIdCount {
        expected: usize,
        actual: usize,
    },
    AdvanceCount {
        expected: usize,
        actual: usize,
    },
    RasterMetricCount {
        expected: usize,
        actual: usize,
    },
    MissingRasterGlyph(GlyphId),
    NonCanonicalGlyphIds,
    ShapingBytesLimitExceeded {
        limit: usize,
        actual: usize,
    },
    UnreferencedSurface,
    UnreferencedSection {
        index: usize,
    },
    SizeOverflow,
}

#[cfg(test)]
mod tests;
