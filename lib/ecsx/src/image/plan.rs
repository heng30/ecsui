use core::iter::FusedIterator;

use super::{
    PlaneGeometry, PlaneMemoryError, PlaneMemoryLayout, Region, SurfaceDescriptor, samples,
};
use crate::ByteAlignment;

/// 已解码表面每个平面的后端分配约束。
///
/// 倍数分别独立作用于每个派生平面。字节对齐必须是 2 的幂；尺寸与跨度倍数可以是任意非零值。宽度以平面元素计，高度以行计，跨度以字节计。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfaceRequirements {
    base_alignment: ByteAlignment,
    plane_alignment: ByteAlignment,
    width_multiple: u32,
    height_multiple: u32,
    stride_multiple: u32,
}

impl SurfaceRequirements {
    /// 构造不施加额外约束的默认要求（对齐为 1、各倍数均为 1）。
    pub const fn new() -> Self {
        Self {
            base_alignment: ByteAlignment::ONE,
            plane_alignment: ByteAlignment::ONE,
            width_multiple: 1,
            height_multiple: 1,
            stride_multiple: 1,
        }
    }

    /// 设置整个分配缓冲区的基地址对齐。
    pub const fn with_base_alignment(mut self, alignment: ByteAlignment) -> Self {
        self.base_alignment = alignment;
        self
    }

    /// 设置每个平面起始地址的对齐。
    pub const fn with_plane_alignment(mut self, alignment: ByteAlignment) -> Self {
        self.plane_alignment = alignment;
        self
    }

    /// 设置每个平面分配宽度必须满足的倍数（平面元素数）。
    pub const fn with_width_multiple(mut self, multiple: u32) -> Self {
        self.width_multiple = multiple;
        self
    }

    /// 设置每个平面分配高度必须满足的倍数（行数）。
    pub const fn with_height_multiple(mut self, multiple: u32) -> Self {
        self.height_multiple = multiple;
        self
    }

    /// 设置每个平面字节跨度必须满足的倍数。
    pub const fn with_stride_multiple(mut self, multiple: u32) -> Self {
        self.stride_multiple = multiple;
        self
    }

    /// 返回基地址对齐要求。
    pub const fn base_alignment(self) -> ByteAlignment {
        self.base_alignment
    }

    /// 返回每个平面的起始对齐要求。
    pub const fn plane_alignment(self) -> ByteAlignment {
        self.plane_alignment
    }

    /// 返回分配宽度必须满足的倍数。
    pub const fn width_multiple(self) -> u32 {
        self.width_multiple
    }

    /// 返回分配高度必须满足的倍数。
    pub const fn height_multiple(self) -> u32 {
        self.height_multiple
    }

    /// 返回字节跨度必须满足的倍数。
    pub const fn stride_multiple(self) -> u32 {
        self.stride_multiple
    }

    /// 校验各倍数非零，为零时返回对应的计划错误。
    pub(super) fn validate(self) -> Result<(), SurfacePlanError> {
        if self.width_multiple == 0 {
            return Err(SurfacePlanError::InvalidWidthMultiple);
        }
        if self.height_multiple == 0 {
            return Err(SurfacePlanError::InvalidHeightMultiple);
        }
        if self.stride_multiple == 0 {
            return Err(SurfacePlanError::InvalidStrideMultiple);
        }
        Ok(())
    }
}

impl Default for SurfaceRequirements {
    /// 返回默认分配要求。
    fn default() -> Self {
        Self::new()
    }
}

/// 单个已计划解码分配对调用方缓冲区的总要求。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BufferRequirements {
    byte_len: usize,
    base_alignment: ByteAlignment,
}

impl BufferRequirements {
    /// 根据字节长度与基地址对齐构造缓冲区要求，长度无法转换为 `usize` 时返回溢出错误。
    pub(crate) fn new(
        byte_len: u32,
        base_alignment: ByteAlignment,
    ) -> Result<Self, SurfacePlanError> {
        Ok(Self {
            byte_len: usize::try_from(byte_len).map_err(|_| SurfacePlanError::SizeOverflow)?,
            base_alignment,
        })
    }

    /// 返回所需的最小缓冲区字节长度。
    pub const fn byte_len(self) -> usize {
        self.byte_len
    }

    /// 返回缓冲区起始地址的对齐要求。
    pub const fn base_alignment(self) -> ByteAlignment {
        self.base_alignment
    }

    /// 校验缓冲区大小以及实际运行时地址是否满足要求。
    pub fn validate(self, buffer: &[u8]) -> Result<(), BufferRequirementError> {
        if buffer.len() < self.byte_len {
            return Err(BufferRequirementError::TooSmall {
                needed: self.byte_len,
                available: buffer.len(),
            });
        }
        if self.byte_len == 0 {
            return Ok(());
        }
        let alignment = usize::try_from(self.base_alignment.get()).expect("u32 fits usize");
        if !(buffer.as_ptr() as usize).is_multiple_of(alignment) {
            return Err(BufferRequirementError::AddressUnaligned {
                address: buffer.as_ptr() as usize,
                alignment,
            });
        }
        Ok(())
    }
}

/// 已解码表面的确定性物理布局。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfaceMemoryPlan {
    surface: SurfaceDescriptor,
    requirements: SurfaceRequirements,
    buffer: BufferRequirements,
}

impl SurfaceDescriptor {
    /// 为该已解码表面规划一个经过校验的、由调用方拥有的分配。
    pub fn memory_plan(
        self,
        requirements: SurfaceRequirements,
    ) -> Result<SurfaceMemoryPlan, SurfacePlanError> {
        requirements.validate()?;
        let base_alignment = requirements
            .base_alignment
            .max(requirements.plane_alignment);
        let mut byte_len = 0;
        for index in 0..self.plane_count() {
            let plane = requirements.plan_plane(
                self.plane(index).expect("surface plane"),
                index,
                byte_len,
            )?;
            byte_len = plane.data_end();
        }
        Ok(SurfaceMemoryPlan {
            surface: self,
            requirements,
            buffer: BufferRequirements::new(byte_len, base_alignment)?,
        })
    }
}

impl SurfaceMemoryPlan {
    /// 返回该内存计划对应的表面描述符。
    pub const fn surface(self) -> SurfaceDescriptor {
        self.surface
    }

    /// 返回构建该计划时使用的分配要求。
    pub const fn requirements(self) -> SurfaceRequirements {
        self.requirements
    }

    /// 返回整个分配所需的字节长度。
    pub const fn byte_len(self) -> u32 {
        self.buffer.byte_len as u32
    }

    /// 返回分配基地址的对齐要求。
    pub const fn base_alignment(self) -> ByteAlignment {
        self.buffer.base_alignment
    }

    /// 返回对调用方输出缓冲区的完整要求。
    pub const fn buffer_requirements(self) -> BufferRequirements {
        self.buffer
    }

    /// 返回指定索引平面的物理内存布局，索引越界时返回 `None`。
    pub fn plane(self, index: u8) -> Option<PlaneMemoryLayout> {
        if index >= self.surface.plane_count() {
            return None;
        }
        let mut offset = 0;
        for current in 0..=index {
            let plane = self
                .requirements
                .plan_plane(
                    self.surface.plane(current).expect("surface plane"),
                    current,
                    offset,
                )
                .expect("validated surface memory plan");
            if current == index {
                return Some(plane);
            }
            offset = plane.data_end();
        }
        None
    }

    /// 返回按顺序遍历该计划中所有物理平面布局的迭代器。
    pub fn planes(self) -> SurfaceMemoryPlanes {
        SurfaceMemoryPlanes {
            plan: self,
            front: 0,
            back: self.surface.plane_count(),
        }
    }

    /// 将指定表面区域在所有平面中对应的样本清零，保留区域外样本不变。
    pub(crate) fn clear_region(self, output: &mut [u8], region: Region) {
        for plane in 0..self.surface.plane_count() {
            self.clear_plane_region(
                output,
                plane,
                region
                    .for_plane(self.surface, plane)
                    .expect("validated composition region"),
            );
        }
    }

    /// 将单个平面内指定区域的样本位清零，保留邻近样本。
    pub(crate) fn clear_plane_region(self, output: &mut [u8], plane: u8, region: Region) {
        let geometry = self.surface.plane(plane).expect("validated plane index");
        let memory = self.plane(plane).expect("validated plane storage");
        debug_assert!(region.right() <= geometry.width());
        debug_assert!(region.bottom() <= geometry.height());
        let element_bits = u64::from(geometry.bits_per_element());
        let start_bit = u64::from(region.x()) * element_bits;
        let byte = (start_bit / 8) as usize;
        let bit = (start_bit % 8) as u8;
        let bits = u64::from(region.width()) * element_bits;
        let bytes = (u64::from(bit) + bits).div_ceil(8) as usize;
        for row in region.y()..region.bottom() {
            let offset =
                memory.data_offset() as usize + row as usize * memory.stride() as usize + byte;
            samples::clear(&mut output[offset..offset + bytes], bit, bits);
        }
    }
}

/// 遍历一个内存计划中物理平面的精确大小迭代器。
#[derive(Clone, Debug)]
pub struct SurfaceMemoryPlanes {
    plan: SurfaceMemoryPlan,
    front: u8,
    back: u8,
}

impl Iterator for SurfaceMemoryPlanes {
    type Item = PlaneMemoryLayout;

    /// 前进并返回下一个平面的物理布局，耗尽后返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        self.plan.plane(index)
    }

    /// 返回剩余平面数量的精确上下界。
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl DoubleEndedIterator for SurfaceMemoryPlanes {
    /// 从尾部移除并返回最后一个平面的物理布局，耗尽后返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        self.plan.plane(self.back)
    }
}

impl ExactSizeIterator for SurfaceMemoryPlanes {
    /// 返回尚未遍历的平面数量。
    fn len(&self) -> usize {
        usize::from(self.back - self.front)
    }
}

impl FusedIterator for SurfaceMemoryPlanes {}

/// 规划已解码平面的物理存储时发生的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SurfacePlanError {
    Region(super::RegionError),
    InvalidWidthMultiple,
    InvalidHeightMultiple,
    InvalidStrideMultiple,
    InvalidPlane { index: u8, error: PlaneMemoryError },
    SizeOverflow,
}

/// 校验调用方拥有的输出缓冲区时发生的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum BufferRequirementError {
    TooSmall { needed: usize, available: usize },
    AddressUnaligned { address: usize, alignment: usize },
}

impl SurfaceRequirements {
    /// 根据分配要求规划单个平面的物理布局，并让起始偏移对齐到前一平面之后。
    pub(super) fn plan_plane(
        self,
        geometry: PlaneGeometry,
        index: u8,
        previous_end: u32,
    ) -> Result<PlaneMemoryLayout, SurfacePlanError> {
        let allocation_width = round_up(geometry.width(), self.width_multiple)
            .ok_or(SurfacePlanError::SizeOverflow)?;
        let allocation_height = round_up(geometry.height(), self.height_multiple)
            .ok_or(SurfacePlanError::SizeOverflow)?;
        let minimum_stride =
            crate::format::minimum_stride_for_bits(allocation_width, geometry.bits_per_element())
                .ok_or(SurfacePlanError::SizeOverflow)?;
        let stride =
            round_up(minimum_stride, self.stride_multiple).ok_or(SurfacePlanError::SizeOverflow)?;
        let data_offset = round_up(previous_end, self.plane_alignment.get())
            .ok_or(SurfacePlanError::SizeOverflow)?;
        PlaneMemoryLayout::builder(geometry)
            .with_allocation_extent(allocation_width, allocation_height)
            .with_stride(stride)
            .with_data_offset(data_offset)
            .with_alignment(self.plane_alignment)
            .build()
            .map_err(|error| SurfacePlanError::InvalidPlane { index, error })
    }
}

/// 将 `value` 向上取整到 `multiple` 的最小倍数，`multiple` 为零或溢出时返回 `None`。
fn round_up(value: u32, multiple: u32) -> Option<u32> {
    if multiple == 0 {
        return None;
    }
    value.div_ceil(multiple).checked_mul(multiple)
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;
    use crate::image::{ColorDescription, SampleLayout};

    /// 验证默认计划紧凑且连续，各平面的跨度与偏移符合预期。
    #[test]
    fn default_plan_is_tight_and_contiguous() {
        let surface = SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        let plan = surface.memory_plan(SurfaceRequirements::new()).unwrap();
        let planes: alloc::vec::Vec<_> = plan.planes().collect();

        assert_eq!(planes.len(), 2);
        assert_eq!((planes[0].stride(), planes[0].data_offset()), (5, 0));
        assert_eq!((planes[1].stride(), planes[1].data_offset()), (6, 15));
        assert_eq!(plan.byte_len(), 27);
        assert_eq!(plan.base_alignment(), 1);
    }

    /// 验证 GPU 计划会独立取整尺寸、跨度和平面偏移。
    #[test]
    fn gpu_plan_rounds_dimensions_stride_and_plane_offsets_independently() {
        let surface = SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        let requirements = SurfaceRequirements::new()
            .with_base_alignment(crate::ByteAlignment::new(64).unwrap())
            .with_plane_alignment(crate::ByteAlignment::new(64).unwrap())
            .with_width_multiple(8)
            .with_height_multiple(2)
            .with_stride_multiple(64);
        let plan = surface.memory_plan(requirements).unwrap();
        let y = plan.plane(0).unwrap();
        let uv = plan.plane(1).unwrap();

        assert_eq!((y.allocation_width(), y.allocation_height()), (8, 4));
        assert_eq!((y.stride(), y.data_offset(), y.byte_len()), (64, 0, 256));
        assert_eq!((uv.allocation_width(), uv.allocation_height()), (8, 2));
        assert_eq!(
            (uv.stride(), uv.data_offset(), uv.byte_len()),
            (64, 256, 128)
        );
        assert_eq!(plan.byte_len(), 384);
        assert_eq!(plan.base_alignment(), 64);
    }

    /// 验证 BES 风格的 RGBA 计划保留逻辑宽度并对存储宽度取整。
    #[test]
    fn bes_style_rgba_plan_keeps_logical_width_and_rounds_storage_width() {
        let surface =
            SurfaceDescriptor::new(319, 181, SampleLayout::RGBA8888, ColorDescription::SRGB)
                .unwrap();
        let plan = surface
            .memory_plan(
                SurfaceRequirements::new()
                    .with_base_alignment(crate::ByteAlignment::new(64).unwrap())
                    .with_plane_alignment(crate::ByteAlignment::new(64).unwrap())
                    .with_width_multiple(64)
                    .with_stride_multiple(64),
            )
            .unwrap();
        let plane = plan.plane(0).unwrap();

        assert_eq!((surface.width(), surface.height()), (319, 181));
        assert_eq!(plane.allocation_width(), 320);
        assert_eq!(plane.allocation_height(), 181);
        assert_eq!(plane.stride(), 1_280);
        assert_eq!(plane.data_offset(), 0);
        assert_eq!(plan.byte_len(), 231_680);
        assert_eq!(plan.buffer_requirements().base_alignment(), 64);
    }

    /// 验证无效分配要求与尺寸溢出会在计划生成前导致失败。
    #[test]
    fn invalid_requirements_and_overflow_fail_before_a_plan_exists() {
        let surface =
            SurfaceDescriptor::new(1, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        assert!(crate::ByteAlignment::new(3).is_err());
        assert_eq!(
            surface.memory_plan(SurfaceRequirements::new().with_width_multiple(0)),
            Err(SurfacePlanError::InvalidWidthMultiple)
        );

        let huge =
            SurfaceDescriptor::new(u32::MAX, 1, SampleLayout::RGBA8888, ColorDescription::SRGB)
                .unwrap();
        assert_eq!(
            huge.memory_plan(SurfaceRequirements::new()),
            Err(SurfacePlanError::SizeOverflow)
        );

        let exact =
            SurfaceDescriptor::new(u32::MAX, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let plan = exact
            .memory_plan(
                SurfaceRequirements::new()
                    .with_width_multiple(3)
                    .with_stride_multiple(3),
            )
            .unwrap();
        assert_eq!(plan.byte_len(), u32::MAX);
        assert_eq!(
            exact.memory_plan(SurfaceRequirements::new().with_width_multiple(2)),
            Err(SurfacePlanError::SizeOverflow)
        );
    }

    /// 验证清除不足一字节宽的子区域时不会破坏相邻样本。
    #[test]
    fn clearing_a_sub_byte_region_preserves_neighbouring_samples() {
        let surface =
            SurfaceDescriptor::new(9, 1, SampleLayout::A1, ColorDescription::NONE).unwrap();
        let plan = surface.memory_plan(SurfaceRequirements::new()).unwrap();
        let mut output = [0xff; 2];
        plan.clear_region(&mut output, surface.region(3, 0, 3, 1).unwrap());
        assert_eq!(output, [0xe3, 0xff]);
    }

    /// 验证缓冲区校验同时检查长度与实际运行时地址。
    #[test]
    fn buffer_validation_checks_length_and_real_address() {
        let surface =
            SurfaceDescriptor::new(8, 2, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let plan = surface
            .memory_plan(
                SurfaceRequirements::new()
                    .with_base_alignment(crate::ByteAlignment::new(64).unwrap()),
            )
            .unwrap();
        let requirements = plan.buffer_requirements();
        let storage = vec![0; requirements.byte_len() + 64];
        let base = storage.as_ptr() as usize;
        let aligned_start = (64 - base % 64) % 64;
        let aligned = &storage[aligned_start..aligned_start + requirements.byte_len()];

        assert_eq!(requirements.validate(aligned), Ok(()));
        assert_eq!(
            requirements.validate(&aligned[..aligned.len() - 1]),
            Err(BufferRequirementError::TooSmall {
                needed: requirements.byte_len(),
                available: requirements.byte_len() - 1,
            })
        );
        let unaligned = &storage[aligned_start + 1..];
        assert_eq!(
            requirements.validate(unaligned),
            Err(BufferRequirementError::AddressUnaligned {
                address: unaligned.as_ptr() as usize,
                alignment: 64,
            })
        );

        let empty = SurfaceDescriptor::new(0, 0, SampleLayout::A8, ColorDescription::NONE)
            .unwrap()
            .memory_plan(
                SurfaceRequirements::new()
                    .with_base_alignment(crate::ByteAlignment::new(64).unwrap()),
            )
            .unwrap()
            .buffer_requirements();
        assert_eq!(empty.validate(&[]), Ok(()));
    }
}
