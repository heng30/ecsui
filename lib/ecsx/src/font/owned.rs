use alloc::vec::Vec;
use core::mem::size_of;

use super::asset::{Plan, Storage as AssetStorage, source::Source};
use super::{
    CmapEntry, FontAdvanceSource, FontAsset, FontError, FontFace, GlyphId, GlyphMap, GlyphPacking,
    GlyphSurfaceAsset, RasterMetrics, RawGlyphs, RepresentationAsset,
};
use crate::{
    ByteAlignment, PayloadLimits,
    image::{
        AtlasMap, ColorDescription, EncodedImageAsset, PlaneMemoryLayout, Region, SampleLayout,
        SurfaceDescriptor, UnitGroupRecord,
    },
    media::{CodingTable, DataIntegrity, output::PayloadOutput},
    types::Fixed,
};

/// 拥有所有权的字面元数据与存储样本。编码后的表面保持编码状态。
/// 结构字段为私有，使借用发射过程无法观察到无效引用。
#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    face: FontFace,
    cmap: Vec<CmapEntry>,
    glyph_ids: Option<Vec<GlyphId>>,
    advance_source: AdvanceSource,
    representations: Vec<Representation>,
    raster_metrics: Vec<RasterMetrics>,
    surfaces: Vec<Surface>,
    maps: Vec<Map>,
}

#[derive(Clone, Debug, PartialEq)]
struct Representation {
    metadata: super::FontRepresentation,
    surface: u16,
    atlas_map: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
enum AdvanceSource {
    Advances(Vec<Fixed>),
    Shaping(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
struct Map {
    width: u32,
    height: u32,
    regions: Vec<Region>,
}

#[derive(Clone, Debug, PartialEq)]
struct Surface {
    width: u32,
    height: u32,
    layout: SampleLayout,
    packing: GlyphPacking,
    storage: Storage,
}

#[derive(Clone, Debug, PartialEq)]
enum Storage {
    Raw {
        memory: PlaneMemoryLayout,
        data: Vec<u8>,
        partitions: Option<Vec<u32>>,
    },
    Encoded {
        codings: Vec<u8>,
        groups: Option<Vec<UnitGroupRecord>>,
        index: Vec<u8>,
        partitions: Option<Vec<u32>>,
        alignment: ByteAlignment,
        data: Vec<u8>,
    },
}

impl Font {
    /// 在限制所有持久分配上限后，拥有已验证的元数据与存储 DATA。
    pub fn from_asset(asset: FontAsset<'_>, limits: &PayloadLimits) -> Result<Self, FontError> {
        asset.preflight(limits)?;
        let mut size = OwnedSize::new(limits.max_decoded_bytes());
        size.items::<CmapEntry>(asset.cmap().len())?;
        size.items::<GlyphId>(asset.glyph_ids().map_or(0, <[GlyphId]>::len))?;
        match asset.advance_source() {
            FontAdvanceSource::Advances(values) => size.items::<Fixed>(values.len())?,
            FontAdvanceSource::Shaping(bytes) => size.items::<u8>(bytes.len())?,
        }
        size.items::<Representation>(asset.representations().len())?;
        size.items::<RasterMetrics>(asset.raster_metrics().len())?;
        size.items::<Surface>(asset.surfaces().len())?;
        size.items::<Map>(asset.atlas_maps().len())?;
        for map in asset.atlas_maps() {
            size.items::<Region>(map.len())?;
        }
        for surface in asset.surfaces() {
            let storage = surface.plan()?;
            size.items::<u8>(storage.data_len())?;
            size.items::<u32>(surface.integrity().partitions().map_or(0, <[u32]>::len))?;
            if let AssetStorage::Encoded(storage) = storage {
                size.items::<u8>(storage.coding_len())?;
                size.items::<UnitGroupRecord>(storage.group_record_count())?;
                size.items::<u8>(storage.index_len())?;
            }
        }
        let cmap = Self::copy(asset.cmap())?;
        let glyph_ids = asset.glyph_ids().map(Self::copy).transpose()?;
        let advance_source = match asset.advance_source() {
            FontAdvanceSource::Advances(values) => AdvanceSource::Advances(Self::copy(values)?),
            FontAdvanceSource::Shaping(bytes) => AdvanceSource::Shaping(Self::copy(bytes)?),
        };
        let mut representations = Self::reserve(asset.representations().len())?;
        for r in asset.representations() {
            representations.push(Representation {
                metadata: r.metadata(),
                surface: r.surface_index(),
                atlas_map: r.atlas_map_index(),
            });
        }
        let raster_metrics = Self::copy(asset.raster_metrics())?;
        let mut maps = Self::reserve(asset.atlas_maps().len())?;
        for map in asset.atlas_maps() {
            let mut regions = Self::reserve(map.len())?;
            regions.extend(map.iter());
            maps.push(Map {
                width: map.width(),
                height: map.height(),
                regions,
            });
        }
        let mut surfaces = Self::reserve(asset.surfaces().len())?;
        for &surface in asset.surfaces() {
            let map = surface.map();
            let (width, height) = map.cell_extent().unwrap_or((map.width(), map.height()));
            let layout;
            let storage = match surface {
                GlyphSurfaceAsset::Raw {
                    glyphs: raw,
                    integrity,
                } => {
                    layout = raw.sample_layout();
                    Storage::Raw {
                        memory: raw.memory_layout(),
                        data: Self::copy(raw.as_bytes())?,
                        partitions: integrity.partitions().map(Self::copy).transpose()?,
                    }
                }
                GlyphSurfaceAsset::Encoded { image, .. } => {
                    layout = image.surface().sample_layout();
                    let storage = match surface.plan()? {
                        AssetStorage::Encoded(storage) => storage,
                        AssetStorage::Raw { .. } => unreachable!(),
                    };
                    let mut codings = Self::reserve(storage.coding_len())?;
                    codings.resize(storage.coding_len(), 0);
                    CodingTable::encode_iter_into(image.codings(), &mut codings)
                        .expect("validated coding body");
                    let groups = if storage.group_record_count() == 0 {
                        None
                    } else {
                        let mut groups = Self::reserve(storage.group_record_count())?;
                        storage
                            .visit_group_records(|record| groups.push(record))
                            .map_err(FontError::Image)?;
                        Some(groups)
                    };
                    let mut index = Self::reserve(storage.index_len())?;
                    index.resize(storage.index_len(), 0);
                    storage.write_index_into(&mut index);
                    let mut data = Self::reserve(storage.data_len())?;
                    data.resize(storage.data_len(), 0);
                    storage.write_data_into(&mut data);
                    Storage::Encoded {
                        codings,
                        alignment: if groups.is_some() {
                            ByteAlignment::ONE
                        } else {
                            storage.alignment()
                        },
                        groups,
                        index,
                        partitions: image.integrity().partitions().map(Self::copy).transpose()?,
                        data,
                    }
                }
            };
            surfaces.push(Surface {
                width,
                height,
                layout,
                packing: map.packing(),
                storage,
            });
        }
        Ok(Self {
            face: asset.face(),
            cmap,
            glyph_ids,
            advance_source,
            representations,
            raster_metrics,
            surfaces,
            maps,
        })
    }

    /// 预分配长度为 `len`（元素个数）的空向量，不初始化元素。
    ///
    /// # 错误
    /// 分配失败时返回 `FontError::AllocationFailed`。
    fn reserve<T>(len: usize) -> Result<Vec<T>, FontError> {
        let mut values = Vec::new();
        values
            .try_reserve_exact(len)
            .map_err(|_| FontError::AllocationFailed)?;
        Ok(values)
    }
    /// 预分配后复制切片内容到新向量。
    ///
    /// # 错误
    /// 分配失败时返回 `FontError::AllocationFailed`。
    fn copy<T: Copy>(values: &[T]) -> Result<Vec<T>, FontError> {
        let mut owned = Self::reserve(values.len())?;
        owned.extend_from_slice(values);
        Ok(owned)
    }

    /// 返回字面记录。
    pub const fn face(&self) -> FontFace {
        self.face
    }
    /// 返回已拥有的字符到字形映射条目切片。
    pub fn cmap(&self) -> &[CmapEntry] {
        &self.cmap
    }
    /// 返回已拥有的稀疏字形 ID 切片；未提供时为 `None`。
    pub fn glyph_ids(&self) -> Option<&[GlyphId]> {
        self.glyph_ids.as_deref()
    }
    /// 返回前进量源的借用视图。
    pub fn advance_source(&self) -> FontAdvanceSource<'_> {
        match &self.advance_source {
            AdvanceSource::Advances(values) => FontAdvanceSource::Advances(values),
            AdvanceSource::Shaping(bytes) => FontAdvanceSource::Shaping(bytes),
        }
    }
    /// 返回已拥有的栅格度量切片（按表示与字形排列）。
    pub fn raster_metrics(&self) -> &[RasterMetrics] {
        &self.raster_metrics
    }
    /// 返回表示（representation）数量。
    pub fn representation_count(&self) -> usize {
        self.representations.len()
    }
    /// 返回表面数量。
    pub fn surface_count(&self) -> usize {
        self.surfaces.len()
    }
    /// 返回指定序号的表示资产，越界时返回 `None`。
    pub fn representation(&self, index: usize) -> Option<RepresentationAsset> {
        self.representations.get(index).map(|r| {
            let value = RepresentationAsset::new(r.metadata, r.surface);
            r.atlas_map.map_or(value, |map| value.with_atlas_map(map))
        })
    }
    /// 返回指定序号的字形表面资产，越界时返回 `None`。
    ///
    /// # Panic
    /// 已校验的内部表项（单元边界、引用表面、图集映射、存储数据）若不满足不变式，
    /// 内部 `expect` 会 panic。
    pub fn surface(&self, index: usize) -> Option<GlyphSurfaceAsset<'_>> {
        let surface = self.surfaces.get(index)?;
        let map = match surface.packing {
            GlyphPacking::GlyphMajor => GlyphMap::cells(
                surface.width,
                surface.height,
                usize::from(self.face.raster_count()),
            )
            .expect("validated cells"),
            GlyphPacking::Atlas2D => {
                let representation = self
                    .representations
                    .iter()
                    .find(|r| usize::from(r.surface) == index)
                    .expect("referenced surface");
                let regions =
                    &self.maps[representation.atlas_map.expect("atlas map") as usize].regions;
                GlyphMap::atlas(
                    AtlasMap::new(surface.width, surface.height, regions)
                        .expect("validated atlas bounds"),
                )
            }
        };
        Some(match &surface.storage {
            Storage::Raw {
                memory,
                data,
                partitions,
            } => GlyphSurfaceAsset::raw(
                RawGlyphs::builder(map, surface.layout)
                    .with_memory_layout(*memory)
                    .build(data)
                    .expect("validated RAW storage"),
            )
            .with_integrity(
                partitions
                    .as_deref()
                    .map_or(DataIntegrity::Whole, DataIntegrity::Indexed),
            ),
            Storage::Encoded {
                codings,
                groups,
                index,
                partitions,
                alignment,
                data,
            } => {
                let descriptor = SurfaceDescriptor::new(
                    map.width(),
                    map.height(),
                    surface.layout,
                    ColorDescription::NONE,
                )
                .expect("scalar surface");
                let mut image = EncodedImageAsset::from_codings(
                    descriptor,
                    CodingTable::open(codings).expect("validated coding table"),
                    data,
                )
                .with_unit_index(index)
                .with_input_alignment(*alignment)
                .with_integrity(
                    partitions
                        .as_deref()
                        .map_or(DataIntegrity::Whole, DataIntegrity::Indexed),
                );
                if let Some(groups) = groups {
                    image = image.with_groups(groups);
                }
                GlyphSurfaceAsset::Encoded { map, image }
            }
        })
    }

    /// 就地替换指定序号的映射条目，并校验排序与目标字形存在性。
    ///
    /// # 参数
    /// - `index`: 要替换的条目下标
    /// - `entry`: 新映射条目
    ///
    /// # 错误
    /// 下标越界返回 `GlyphOutOfBounds`；新条目破坏严格递增排序返回 `Cmap(NotSorted)`；
    /// 目标字形无栅格条目返回 `MissingRasterGlyph`。
    pub fn set_cmap_entry(&mut self, index: usize, entry: CmapEntry) -> Result<(), FontError> {
        if index >= self.cmap.len() {
            return Err(FontError::GlyphOutOfBounds { index });
        }
        let previous = index.checked_sub(1).and_then(|i| self.cmap.get(i)).copied();
        let next = self.cmap.get(index + 1).copied();
        let violation = previous
            .filter(|value| value.scalar() >= entry.scalar())
            .map(|value| (index, value.scalar(), entry.scalar()))
            .or_else(|| {
                next.filter(|value| value.scalar() <= entry.scalar())
                    .map(|value| (index + 1, entry.scalar(), value.scalar()))
            });
        if let Some((index, previous, current)) = violation {
            return Err(FontError::Cmap(super::CmapIndexError::NotSorted {
                index,
                previous,
                current,
            }));
        }
        if Self::raster_ordinal(self.glyph_ids(), self.face.raster_count(), entry.glyph_id())
            .is_none()
        {
            return Err(FontError::MissingRasterGlyph(entry.glyph_id()));
        }
        self.cmap[index] = entry;
        Ok(())
    }

    /// 根据可选稀疏字形 ID 表将字形 ID 转换为栅格序号，无效时返回 `None`。
    fn raster_ordinal(ids: Option<&[GlyphId]>, count: u16, glyph_id: GlyphId) -> Option<usize> {
        match ids {
            Some(ids) => ids.binary_search(&glyph_id).ok(),
            None => {
                let ordinal = usize::from(glyph_id.get());
                (ordinal < usize::from(count)).then_some(ordinal)
            }
        }
    }

    /// 返回可变的直接前进量表；使用整形数据作为源时返回 `None`。
    pub fn advances_mut(&mut self) -> Option<&mut [Fixed]> {
        match &mut self.advance_source {
            AdvanceSource::Advances(values) => Some(values),
            AdvanceSource::Shaping(_) => None,
        }
    }

    /// 返回可变的栅格度量切片。
    pub fn raster_metrics_mut(&mut self) -> &mut [RasterMetrics] {
        &mut self.raster_metrics
    }

    /// 在给定资源上限下预检当前字体能否合法编码。
    pub fn preflight(&self, limits: &PayloadLimits) -> Result<(), FontError> {
        Source::preflight(self, limits)
    }
    /// 返回当前字体编码后的总字节数。
    pub fn encoded_len(&self) -> Result<usize, FontError> {
        Ok(Plan::new(self)?.len)
    }
    /// 将编码结果写入调用方缓冲区并返回写入字节数。
    ///
    /// # 错误
    /// 缓冲区小于编码长度时返回 `BufferTooSmall`；验证或发射失败时返回对应错误。
    pub fn encode_into(&self, output: &mut [u8]) -> Result<usize, FontError> {
        let plan = Plan::new(self)?;
        if output.len() < plan.len {
            return Err(FontError::BufferTooSmall {
                needed: plan.len,
                available: output.len(),
            });
        }
        plan.emit(PayloadOutput::buffer(&mut output[..plan.len]));
        Ok(plan.len)
    }
    /// 编码并返回新分配的完整字节向量。
    pub fn encode(&self) -> Result<Vec<u8>, FontError> {
        let plan = Plan::new(self)?;
        let mut bytes = Self::reserve(plan.len)?;
        bytes.resize(plan.len, 0);
        plan.emit(PayloadOutput::buffer(&mut bytes));
        Ok(bytes)
    }
    /// 判断给定字节是否与当前字体的规范编码逐字节相等。
    pub fn matches_payload(&self, bytes: &[u8]) -> Result<bool, FontError> {
        let plan = Plan::new(self)?;
        Ok(bytes.len() == plan.len && plan.emit(PayloadOutput::comparison(bytes)))
    }
}

impl Source for &Font {
    /// 返回字面记录。
    fn face(&self) -> FontFace {
        self.face
    }
    /// 返回字符到字形映射条目切片。
    fn cmap(&self) -> &[CmapEntry] {
        &self.cmap
    }
    /// 返回稀疏字形 ID 切片。
    fn glyph_ids(&self) -> Option<&[GlyphId]> {
        self.glyph_ids.as_deref()
    }
    /// 返回前进量源的借用视图。
    fn advance_source(&self) -> FontAdvanceSource<'_> {
        Font::advance_source(self)
    }
    /// 返回栅格度量切片。
    fn raster_metrics(&self) -> &[RasterMetrics] {
        &self.raster_metrics
    }
    /// 返回表示数量。
    fn representation_count(&self) -> usize {
        self.representations.len()
    }
    /// 返回表面数量。
    fn surface_count(&self) -> usize {
        self.surfaces.len()
    }
    /// 返回图集映射数量。
    fn atlas_map_count(&self) -> usize {
        self.maps.len()
    }
    /// 返回指定序号的表示资产。
    fn representation(&self, index: usize) -> Option<RepresentationAsset> {
        Font::representation(self, index)
    }
    /// 返回指定序号的图集映射，越界时返回 `None`。
    ///
    /// # Panic
    /// 已校验的图集边界若不满足不变式，内部 `expect` 会 panic。
    fn atlas_map(&self, index: usize) -> Option<AtlasMap<'_>> {
        self.maps.get(index).map(|map| {
            AtlasMap::new(map.width, map.height, &map.regions).expect("validated owned map")
        })
    }
    /// 返回指定序号的字形表面资产。
    fn surface(&self, index: usize) -> Option<GlyphSurfaceAsset<'_>> {
        Font::surface(self, index)
    }
}

struct OwnedSize {
    used: usize,
    limit: usize,
}
impl OwnedSize {
    /// 以字节上限初始化累计器。
    fn new(limit: usize) -> Self {
        Self { used: 0, limit }
    }
    /// 累加 `len` 个 `T` 类型元素的字节数，并校验是否超出上限。
    ///
    /// # 错误
    /// 乘法或累加溢出返回 `SizeOverflow`；累计值超过 `limit` 返回
    /// `OwnedBytesLimitExceeded`。
    fn items<T>(&mut self, len: usize) -> Result<(), FontError> {
        self.used = len
            .checked_mul(size_of::<T>())
            .and_then(|n| self.used.checked_add(n))
            .ok_or(FontError::SizeOverflow)?;
        if self.used > self.limit {
            return Err(FontError::OwnedBytesLimitExceeded {
                needed: self.used,
                limit: self.limit,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

mod decode;
