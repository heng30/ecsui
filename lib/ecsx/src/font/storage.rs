#![doc = include_str!("../../docs/glyph-storage.md")]

use super::{GlyphMap, GlyphPacking};
use crate::image::{
    ColorDescription, PlaneMemoryError, PlaneMemoryLayout, RawImageAsset, Region, RegionMemoryPlan,
    SampleLayout, SurfaceCopyError, SurfaceDescriptor, SurfacePlanError, SurfaceRequirements,
    SurfaceView,
};

/// 按共享物理存储规则借用的标量字形采样。
///
/// `GlyphMajor` 保存各自带填充的单元格；`Atlas2D` 保存一个共享平面。
/// 查找只保留源字节，不解码也不拷贝映射表。
#[derive(Clone, Copy, Debug)]
pub struct RawGlyphs<'map, 'data> {
    map: GlyphMap<'map>,
    surface: SurfaceDescriptor,
    memory: PlaneMemoryLayout,
    cell_step: u64,
    data: &'data [u8],
}

impl<'map, 'data> RawGlyphs<'map, 'data> {
    /// 为给定字形映射与采样布局创建 RAW 字形构建器，物理布局默认紧凑排布。
    pub const fn builder(map: GlyphMap<'map>, layout: SampleLayout) -> RawGlyphBuilder<'map> {
        RawGlyphBuilder {
            map,
            layout,
            memory: None,
        }
    }

    /// 返回该字形存储引用的字形映射。
    pub const fn map(self) -> GlyphMap<'map> {
        self.map
    }

    /// `GlyphMajor` 下为共享的单元格分配，`Atlas2D` 下为整张图集的分配。
    pub const fn memory_layout(self) -> PlaneMemoryLayout {
        self.memory
    }

    /// 返回标量采样的采样布局。
    pub const fn sample_layout(self) -> SampleLayout {
        self.surface.sample_layout()
    }

    /// 精确的数据区长度，包含首部间隙与单元格之间的间隙，但不含末尾单元格后的间隙。
    pub const fn byte_len(self) -> u32 {
        self.data.len() as u32
    }

    /// 完整的存储范围，包含声明的单元格与行填充。
    pub const fn as_bytes(self) -> &'data [u8] {
        self.data
    }

    /// 返回字形映射中的字形数量。
    pub fn len(self) -> usize {
        self.map.len()
    }

    /// 判断字形映射是否为空。
    pub fn is_empty(self) -> bool {
        self.map.is_empty()
    }

    /// 以常数时间解析一个字形，且不保留映射表的生命周期。
    pub fn get(self, index: usize) -> Option<GlyphRaster<'data>> {
        let mapped = self.map.get(index)?;
        let (offset, region) = match self.map.packing() {
            GlyphPacking::GlyphMajor => (
                (u64::from(self.memory.data_offset()) + index as u64 * self.cell_step) as u32,
                self.surface
                    .region(0, 0, self.surface.width(), self.surface.height())
                    .expect("validated cell extent"),
            ),
            GlyphPacking::Atlas2D => (self.memory.data_offset(), mapped),
        };
        let memory = PlaneMemoryLayout::builder(self.surface.plane(0).expect("scalar glyph plane"))
            .with_allocation_extent(
                self.memory.allocation_width(),
                self.memory.allocation_height(),
            )
            .with_stride(self.memory.stride())
            .with_data_offset(offset)
            .with_alignment(self.memory.required_alignment())
            .with_flags(self.memory.flags())
            .build()
            .expect("validated repeated allocation");
        let planes = [memory.bytes(self.data).expect("validated glyph DATA range")];
        let storage = RawImageAsset::new(self.surface, &planes)
            .with_memory_layouts(&[memory])
            .view()
            .expect("validated scalar glyph storage");
        Some(GlyphRaster { storage, region })
    }

    /// 独立于声明的文件位置检查真实源地址对齐。
    /// 未对齐的输入仍可用于 CPU 读取与显式传输。
    pub fn data_addresses_are_aligned(self) -> bool {
        self.data.is_empty() || self.memory.runtime_address_is_aligned(self.data)
    }

    /// 检查整组地址范围及首个存储平面的文件对齐。
    /// 推导出的单元格步长会保持后续每个字形的同样对齐。
    pub const fn file_address_is_aligned(self, data_offset: u32) -> bool {
        data_offset.checked_add(self.byte_len()).is_some()
            && (self.data.is_empty() || self.memory.file_address_is_aligned(data_offset))
    }
}

/// 借用型 RAW 字形存储的构建器，物理布局默认紧凑排布。
#[derive(Clone, Copy, Debug)]
pub struct RawGlyphBuilder<'map> {
    map: GlyphMap<'map>,
    layout: SampleLayout,
    memory: Option<PlaneMemoryLayout>,
}

impl<'map> RawGlyphBuilder<'map> {
    /// 指定自定义物理内存布局，替代紧凑默认值。
    pub const fn with_memory_layout(mut self, memory: PlaneMemoryLayout) -> Self {
        self.memory = Some(memory);
        self
    }

    /// 校验几何尺寸与 DATA 数据区的精确长度，不扫描采样字节。
    pub fn build<'data>(
        self,
        data: &'data [u8],
    ) -> Result<RawGlyphs<'map, 'data>, GlyphStorageError> {
        if !self.layout.is_alpha() {
            return Err(GlyphStorageError::UnsupportedLayout(self.layout));
        }
        let (width, height) = self
            .map
            .cell_extent()
            .unwrap_or((self.map.width(), self.map.height()));
        let surface = SurfaceDescriptor::new(width, height, self.layout, ColorDescription::NONE)
            .expect("known scalar sample layout");
        let plane = surface.plane(0).expect("scalar glyph plane");
        let memory = match self.memory {
            Some(memory) => {
                memory
                    .validate_for(plane)
                    .map_err(GlyphStorageError::Memory)?;
                memory
            }
            None => PlaneMemoryLayout::tight(plane).map_err(GlyphStorageError::Memory)?,
        };
        // 用更宽的整数做对齐运算，避免单个超大单元格需要给出一个没有字形会用到的、
        // 可表示的下一单元格地址。
        let alignment = u64::from(memory.required_alignment().get());
        let cell_step = u64::from(memory.byte_len()).div_ceil(alignment) * alignment;
        let span = match self.map.packing() {
            GlyphPacking::GlyphMajor if self.map.is_empty() => 0,
            GlyphPacking::GlyphMajor => {
                u64::from(memory.data_offset())
                    + (self.map.len() as u64 - 1) * cell_step
                    + u64::from(memory.byte_len())
            }
            GlyphPacking::Atlas2D => u64::from(memory.data_end()),
        };
        let expected = u32::try_from(span).map_err(|_| GlyphStorageError::SizeOverflow)?;
        if data.len() != expected as usize {
            return Err(GlyphStorageError::DataSizeMismatch {
                expected,
                actual: data.len(),
            });
        }
        Ok(RawGlyphs {
            map: self.map,
            surface,
            memory,
            cell_step,
            data,
        })
    }
}

/// 由共享的解码表面存储支撑的单个精确字形区域。
///
/// 存储可以是带填充的单元格，也可以是完整图集。坐标保持在存储的逻辑采样空间中，
/// 包括亚字节的图集起点。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GlyphRaster<'a> {
    storage: SurfaceView<'a>,
    region: Region,
}

impl<'a> GlyphRaster<'a> {
    /// 返回该字形解码后的共享表面视图。
    pub const fn storage(self) -> SurfaceView<'a> {
        self.storage
    }

    /// 返回该字形在表面中的区域。
    pub const fn region(self) -> Region {
        self.region
    }

    /// 使用共享的图像几何契约规划对齐的裁剪输出。
    pub fn memory_plan(
        self,
        requirements: SurfaceRequirements,
    ) -> Result<RegionMemoryPlan, SurfacePlanError> {
        self.storage
            .surface()
            .region_plan(self.region, requirements)
    }

    /// 只拷贝该字形：失败时保持输出原子不变，成功时填充区清零。
    /// 返回的采样借用输出缓冲区，与源存储无关。
    pub fn copy_into<'output>(
        self,
        output: &'output mut [u8],
        plan: RegionMemoryPlan,
    ) -> Result<SurfaceView<'output>, SurfaceCopyError> {
        if plan.region() != self.region {
            return Err(SurfaceCopyError::SurfaceMismatch);
        }
        self.storage.copy_region_samples_into(output, plan)?;
        Ok(SurfaceView::from_plan(plan.memory_plan(), output, None))
    }
}

/// 标量布局非法、物理分配非法或整组 DATA 数据区长度不符。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GlyphStorageError {
    UnsupportedLayout(SampleLayout),
    Memory(PlaneMemoryError),
    SizeOverflow,
    DataSizeMismatch { expected: u32, actual: usize },
}

#[cfg(test)]
mod tests;
