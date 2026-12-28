use super::*;
use crate::{
    ChunkType, ReadOptions, Reader,
    font::{CmapEntry, FontError, FontGlyphs, FontLoadError, FontView, GlyphId, RasterMetrics},
    image::{ATLAS_REGION_LEN, RasterPreflight, UNIT_GROUP_RECORD_LEN},
    media::{IntegrityRanges, MediaPayload, MediaSectionKind},
};

impl Font {
    /// 打开完整的 MIRX 容器，并使用宿主资源配置解码其主（或首个）`FONT` 分块。
    pub fn from_ecsx(bytes: &[u8]) -> Result<Self, FontLoadError> {
        Self::from_ecsx_with_limits(bytes, &PayloadLimits::HOST)
    }

    /// 打开完整的 MIRX 容器，并在显式资源上限下解码其主（或首个）`FONT` 分块。
    pub fn from_ecsx_with_limits(
        bytes: &[u8],
        limits: &PayloadLimits,
    ) -> Result<Self, FontLoadError> {
        let reader = Reader::open_with(bytes, &ReadOptions::new().with_payload_limits(*limits))?;
        let chunk = reader
            .primary()?
            .filter(|chunk| chunk.chunk_type() == ChunkType::FONT)
            .or_else(|| {
                reader
                    .chunks()
                    .find(|chunk| chunk.chunk_type() == ChunkType::FONT)
            })
            .ok_or(FontLoadError::MissingFont)?;
        Self::decode_at_with_limits(chunk.payload(), Some(chunk.payload_offset()), limits)
            .map_err(FontLoadError::InvalidFont)
    }

    /// 使用宿主资源配置解码存储的组件。
    pub fn decode(bytes: &[u8]) -> Result<Self, FontError> {
        Self::decode_with_limits(bytes, &PayloadLimits::HOST)
    }
    /// 在完成有界准入后复制存储字节与原生元数据。
    /// 编解码样本会被验证，但在拥有值中保持编码状态。
    pub fn decode_with_limits(bytes: &[u8], limits: &PayloadLimits) -> Result<Self, FontError> {
        Self::decode_at_with_limits(bytes, None, limits)
    }

    /// 在给定文件偏移与资源上限下，从字节解码并复制为拥有所有权的字体。
    ///
    /// # 参数
    /// - `bytes`: 字体负载字节
    /// - `file_offset`: 负载在宿主文件中的偏移（供容器定位），`None` 表示独立负载
    /// - `limits`: 资源上限配置
    ///
    /// # 错误
    /// 区段不受支持、预检失败、资源超限、分配失败等时返回对应 `FontError`。
    pub(crate) fn decode_at_with_limits(
        bytes: &[u8],
        file_offset: Option<u32>,
        limits: &PayloadLimits,
    ) -> Result<Self, FontError> {
        let view = match file_offset {
            Some(offset) => FontView::open_at(bytes, offset, limits)?,
            None => FontView::open(bytes, limits)?,
        };
        let media = view.media();
        for section in media.sections() {
            match section.descriptor().kind() {
                MediaSectionKind::FACE
                | MediaSectionKind::CMAP_INDEX
                | MediaSectionKind::REPRESENTATIONS
                | MediaSectionKind::ADVANCES
                | MediaSectionKind::ATLAS_MAPS
                | MediaSectionKind::SURFACE_GROUPS
                | MediaSectionKind::GLYPH_IDS
                | MediaSectionKind::RASTER_METRICS
                | MediaSectionKind::SHAPING
                | MediaSectionKind::DATA
                | MediaSectionKind::PLANES
                | MediaSectionKind::CODINGS
                | MediaSectionKind::UNIT_GROUPS
                | MediaSectionKind::UNIT_INDEX
                | MediaSectionKind::INTEGRITY => {}
                kind => return Err(FontError::UnsupportedSection(kind)),
            }
        }
        let mut preflight = RasterPreflight::new(limits, 0).map_err(FontError::Raster)?;
        view.preflight_in(&mut preflight)?;
        let glyphs = usize::from(view.face().raster_count());
        let representation_count = view.representations().len();
        let map_count = media
            .section(MediaSectionKind::ATLAS_MAPS)
            .map_or(0, |s| s.bytes().len() / ATLAS_REGION_LEN / glyphs);
        let mut size = OwnedSize::new(limits.max_decoded_bytes());
        size.items::<CmapEntry>(view.cmap().len())?;
        size.items::<GlyphId>(view.metadata().glyph_ids().map_or(0, |ids| ids.len()))?;
        if let Some(advances) = view.metadata().advances() {
            size.items::<Fixed>(advances.len())?;
        }
        if let Some(shaping) = view.shaping_data() {
            size.items::<u8>(shaping.as_bytes().len())?;
        }
        size.items::<Representation>(representation_count)?;
        size.items::<RasterMetrics>(glyphs * representation_count)?;
        size.items::<Map>(map_count)?;
        size.items::<Region>(map_count * glyphs)?;
        size.items::<Surface>(view.surface_count())?;
        for index in 0..view.surface_count() {
            let record = view.surface_record(index);
            for id in [
                Some(record.data_section()),
                record.codings_section(),
                record.index_section(),
            ]
            .into_iter()
            .flatten()
            {
                size.items::<u8>(
                    media
                        .get(usize::from(id))
                        .expect("validated section")
                        .bytes()
                        .len(),
                )?;
            }
            if let Some(id) = record.groups_section() {
                size.items::<UnitGroupRecord>(
                    media
                        .get(usize::from(id))
                        .expect("validated groups")
                        .bytes()
                        .len()
                        / UNIT_GROUP_RECORD_LEN,
                )?;
            }
            size.items::<u32>(
                Self::partitions(media, record.data_section()).map_or(0, |p| p.len()),
            )?;
        }
        // 持久字节复制与元数据访问共享现有的栅格预算。
        // 对 u32 负载，每个表面的两次二分查找最多需要 64 次比较。
        preflight
            .spend(
                size.used as u64
                    + view.surface_count() as u64 * (64 + representation_count as u64)
                    + map_count as u64 * representation_count as u64,
            )
            .map_err(FontError::Raster)?;

        let mut cmap = Self::reserve(view.cmap().len())?;
        cmap.extend(view.cmap().iter());
        let glyph_ids = view
            .metadata()
            .glyph_ids()
            .map(|ids| {
                let mut values = Self::reserve(ids.len())?;
                values.extend((0..ids.len()).map(|index| ids.get(index).expect("glyph ID")));
                Ok::<_, FontError>(values)
            })
            .transpose()?;
        let advance_source = if let Some(advances) = view.metadata().advances() {
            let mut values = Self::reserve(advances.len())?;
            values.extend((0..advances.len()).map(|index| advances.get(index).expect("advance")));
            AdvanceSource::Advances(values)
        } else {
            AdvanceSource::Shaping(Self::copy(
                view.shaping_data().expect("advance source").as_bytes(),
            )?)
        };
        let mut representations = Self::reserve(representation_count)?;
        for index in 0..representation_count {
            let source = view.representation(index).expect("representation ordinal");
            representations.push(Representation {
                metadata: source.record().representation(),
                surface: source.record().surface_index(),
                atlas_map: (source.map().packing() == GlyphPacking::Atlas2D)
                    .then_some(source.record().atlas_map_offset() / glyphs as u32),
            });
        }
        let mut raster_metrics = Self::reserve(glyphs * representation_count)?;
        for representation in 0..representation_count {
            for ordinal in 0..glyphs {
                let glyph_id = view.glyph_id(ordinal).expect("raster glyph ID");
                raster_metrics.push(
                    view.raster_metrics(representation, glyph_id)
                        .expect("raster metrics"),
                );
            }
        }
        let mut maps = Self::reserve(map_count)?;
        for index in 0..map_count {
            let representation = (0..representation_count)
                .map(|r| view.representation(r).expect("representation ordinal"))
                .find(|r| {
                    r.map().packing() == GlyphPacking::Atlas2D
                        && r.record().atlas_map_offset() as usize == index * glyphs
                        && r.record().atlas_map_count() as usize == glyphs
                })
                .expect("referenced map");
            let map = representation.map();
            let mut regions = Self::reserve(glyphs)?;
            regions.extend(map);
            maps.push(Map {
                width: map.width(),
                height: map.height(),
                regions,
            });
        }
        let mut surfaces = Self::reserve(view.surface_count())?;
        for index in 0..view.surface_count() {
            let record = view.surface_record(index);
            let data = media
                .get(usize::from(record.data_section()))
                .expect("validated DATA");
            let partitions = Self::partitions(media, record.data_section())
                .map(|ranges| {
                    let mut ends = Self::reserve(ranges.len())?;
                    ends.extend(ranges.map(|range| range.range().end - data.descriptor().offset()));
                    Ok::<_, FontError>(ends)
                })
                .transpose()?;
            let storage = if let Some(codings) = record.codings_section() {
                let groups = record
                    .groups_section()
                    .map(|id| {
                        let bytes = media
                            .get(usize::from(id))
                            .expect("validated groups")
                            .bytes();
                        let mut records = Self::reserve(bytes.len() / UNIT_GROUP_RECORD_LEN)?;
                        for bytes in bytes.chunks_exact(UNIT_GROUP_RECORD_LEN) {
                            records.push(UnitGroupRecord::open(bytes).expect("preflighted group"));
                        }
                        Ok::<_, FontError>(records)
                    })
                    .transpose()?;
                Storage::Encoded {
                    codings: Self::copy(
                        media
                            .get(usize::from(codings))
                            .expect("validated coding body")
                            .bytes(),
                    )?,
                    groups,
                    index: Self::copy(record.index_section().map_or(&[], |id| {
                        media.get(usize::from(id)).expect("validated index").bytes()
                    }))?,
                    partitions,
                    alignment: crate::ByteAlignment::ONE,
                    data: Self::copy(data.bytes())?,
                }
            } else {
                let representation = view
                    .surface_representation(index)
                    .expect("referenced surface");
                let FontGlyphs::Raw(raw) =
                    view.glyphs(representation.index()).expect("valid storage")
                else {
                    unreachable!()
                };
                Storage::Raw {
                    memory: raw.memory_layout(),
                    data: Self::copy(data.bytes())?,
                    partitions,
                }
            };
            surfaces.push(Surface {
                width: record.width(),
                height: record.height(),
                layout: record.sample_layout(),
                packing: record.packing(),
                storage,
            });
        }
        Ok(Self {
            face: view.face(),
            cmap,
            glyph_ids,
            advance_source,
            representations,
            raster_metrics,
            surfaces,
            maps,
        })
    }

    /// 返回与指定 `DATA` 区段相交的完整性分区范围。
    ///
    /// 媒体负载无完整性表或 `DATA` 区段不存在时返回 `None`。
    fn partitions(media: MediaPayload<'_>, data: u16) -> Option<IntegrityRanges<'_>> {
        let data = media
            .get(usize::from(data))
            .expect("validated DATA")
            .descriptor();
        media
            .integrity()
            .map(|table| table.intersecting(data.offset()..data.offset() + data.size()))
    }
}
