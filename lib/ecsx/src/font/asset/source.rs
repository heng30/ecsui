use super::{
    CmapEntry, FontAdvanceSource, FontAsset, FontError, FontFace, GlyphId, GlyphSurfaceAsset, Plan,
    RasterMetrics, RepresentationAsset, Storage,
};
use crate::{
    PayloadLimits,
    image::{AtlasMap, RasterPreflight},
    media::INTEGRITY_RECORD_LEN,
};

/// 为规范编码输出提供内联访问；实现自身持有元数据存储。
pub(in crate::font) trait Source: Copy {
    /// 返回字体面描述。
    fn face(&self) -> FontFace;
    /// 返回字符到字形的映射表条目。
    fn cmap(&self) -> &[CmapEntry];
    /// 返回自定义字形 ID 列表。
    fn glyph_ids(&self) -> Option<&[GlyphId]>;
    /// 返回字形前进量来源。
    fn advance_source(&self) -> FontAdvanceSource<'_>;
    /// 返回光栅度量列表。
    fn raster_metrics(&self) -> &[RasterMetrics];
    /// 返回表示数量。
    fn representation_count(&self) -> usize;
    /// 返回表面数量。
    fn surface_count(&self) -> usize;
    /// 返回 Atlas2D 映射数量。
    fn atlas_map_count(&self) -> usize;
    /// 返回指定序号的表示资源。
    fn representation(&self, index: usize) -> Option<RepresentationAsset>;
    /// 返回指定序号的表面资源。
    fn surface(&self, index: usize) -> Option<GlyphSurfaceAsset<'_>>;
    /// 返回指定序号的 Atlas2D 映射。
    fn atlas_map(&self, index: usize) -> Option<AtlasMap<'_>>;

    /// 按序号迭代所有表示资源。
    fn representations(&self) -> impl ExactSizeIterator<Item = RepresentationAsset> {
        (0..self.representation_count())
            .map(|index| self.representation(index).expect("representation ordinal"))
    }
    /// 按序号迭代所有表面资源。
    fn surfaces(&self) -> impl ExactSizeIterator<Item = GlyphSurfaceAsset<'_>> {
        (0..self.surface_count()).map(|index| self.surface(index).expect("surface ordinal"))
    }
    /// 按序号迭代所有 Atlas2D 映射。
    fn atlas_maps(&self) -> impl ExactSizeIterator<Item = AtlasMap<'_>> {
        (0..self.atlas_map_count()).map(|index| self.atlas_map(index).expect("atlas map ordinal"))
    }

    /// 按负载上限预检该字体的规模、度量与图像资源开销。
    fn preflight(self, limits: &PayloadLimits) -> Result<(), FontError> {
        let glyphs = usize::from(self.face().raster_count());
        if glyphs > limits.max_font_glyphs() as usize {
            return Err(FontError::TooManyGlyphs {
                limit: limits.max_font_glyphs(),
                actual: glyphs,
            });
        }
        if self.cmap().len() > limits.max_font_cmap_entries() as usize {
            return Err(FontError::TooManyCmapEntries {
                limit: limits.max_font_cmap_entries(),
                actual: self.cmap().len(),
            });
        }
        if self.representation_count() > limits.max_font_representations() as usize {
            return Err(FontError::TooManyRepresentations {
                limit: limits.max_font_representations(),
                actual: self.representation_count(),
            });
        }
        if let FontAdvanceSource::Shaping(bytes) = self.advance_source()
            && bytes.len() > limits.max_font_shaping_bytes()
        {
            return Err(FontError::ShapingBytesLimitExceeded {
                limit: limits.max_font_shaping_bytes(),
                actual: bytes.len(),
            });
        }
        Plan::table_size(self)?;
        let mut preflight = RasterPreflight::new(limits, 0).map_err(FontError::Raster)?;
        let charge = |p: &mut RasterPreflight<'_>, n| p.spend(n).map_err(FontError::Raster);
        let count = self.representation_count() as u64;
        let metadata_work = count
            .checked_mul(
                count + glyphs as u64 + self.surface_count() as u64 + self.atlas_map_count() as u64,
            )
            .and_then(|n| n.checked_add(self.cmap().len() as u64))
            .ok_or(FontError::SizeOverflow)?;
        charge(&mut preflight, metadata_work)?;
        for surface in self.surfaces() {
            charge(
                &mut preflight,
                surface
                    .integrity()
                    .partitions()
                    .map_or(0, |p| p.len() as u64 * INTEGRITY_RECORD_LEN as u64),
            )?;
            if matches!(surface, GlyphSurfaceAsset::Encoded { .. }) {
                let storage = surface.plan()?;
                let bytes = storage
                    .sections()
                    .into_iter()
                    .flatten()
                    .try_fold(0u64, |total, (_, len)| total.checked_add(len as u64))
                    .ok_or(FontError::SizeOverflow)?;
                charge(&mut preflight, bytes)?;
            }
        }
        let plan = Plan::metadata(self)?;
        charge(&mut preflight, plan.len as u64)?;
        for surface in self.surfaces() {
            if let Storage::Encoded(storage) = surface.plan()? {
                storage
                    .preflight_in(&mut preflight)
                    .map_err(FontError::Image)?;
            }
        }
        Ok(())
    }
}

impl Source for FontAsset<'_> {
    /// 返回字体面描述。
    fn face(&self) -> FontFace {
        self.face
    }
    /// 返回字符到字形的映射表条目。
    fn cmap(&self) -> &[CmapEntry] {
        self.cmap
    }
    /// 返回自定义字形 ID 列表。
    fn glyph_ids(&self) -> Option<&[GlyphId]> {
        self.glyph_ids
    }
    /// 返回字形前进量来源。
    fn advance_source(&self) -> FontAdvanceSource<'_> {
        self.advance_source
    }
    /// 返回光栅度量列表。
    fn raster_metrics(&self) -> &[RasterMetrics] {
        self.raster_metrics
    }
    /// 返回表示数量。
    fn representation_count(&self) -> usize {
        self.representations.len()
    }
    /// 返回表面数量。
    fn surface_count(&self) -> usize {
        self.surfaces.len()
    }
    /// 返回 Atlas2D 映射数量。
    fn atlas_map_count(&self) -> usize {
        self.atlas_maps.len()
    }
    /// 返回指定序号的表示资源。
    fn representation(&self, index: usize) -> Option<RepresentationAsset> {
        self.representations.get(index).copied()
    }
    /// 返回指定序号的表面资源。
    fn surface(&self, index: usize) -> Option<GlyphSurfaceAsset<'_>> {
        self.surfaces.get(index).copied()
    }
    /// 返回指定序号的 Atlas2D 映射。
    fn atlas_map(&self, index: usize) -> Option<AtlasMap<'_>> {
        self.atlas_maps.get(index).copied()
    }
}
