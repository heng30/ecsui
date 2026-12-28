use core::iter::FusedIterator;

use super::{DecodeUnitRef, GroupPlanes, Region, SurfaceDescriptor};
use crate::image::{
    BufferRequirements, PlaneGeometry, PlaneMemoryLayout, SurfacePlanError, SurfaceRequirements,
};

/// 单个单元对应的本地解码存储与源平面区域。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitPlane {
    index: u8,
    source_region: Region,
    geometry: PlaneGeometry,
    memory: PlaneMemoryLayout,
}

impl UnitPlane {
    /// 返回该平面在原始表面中的平面索引。
    ///
    /// # 返回值
    /// 返回原始表面平面索引，而不是重编号后的输出槽位。
    pub const fn index(self) -> u8 {
        self.index
    }
    /// 返回该单元在源表面平面上覆盖的矩形区域。
    ///
    /// # 返回值
    /// 返回以表面或平面元素坐标表示的源区域。
    pub const fn source_region(self) -> Region {
        self.source_region
    }
    /// 返回按源区域尺寸裁剪后的平面几何描述。
    ///
    /// # 返回值
    /// 返回该单元本地输出平面的几何信息。
    pub const fn geometry(self) -> PlaneGeometry {
        self.geometry
    }
    /// 返回该单元在输出缓冲区中的内存布局。
    ///
    /// # 返回值
    /// 返回包含偏移、步长与对齐的平面内存布局。
    pub const fn memory(self) -> PlaneMemoryLayout {
        self.memory
    }
}

/// 调用方拥有的解码单元分配方案，独立于编码输入存储。
///
/// 仅分配被选中的平面。源原点会保留以供后续放置；这并非针对整个表面缓冲区的原地写回方案。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitMemoryPlan {
    surface: SurfaceDescriptor,
    region: Region,
    planes: GroupPlanes,
    requirements: SurfaceRequirements,
    buffer: BufferRequirements,
}

impl DecodeUnitRef<'_> {
    /// 计算将该单元解码到调用方缓冲区所需的内存分配方案。
    ///
    /// # 参数
    /// - `requirements`: 目标表面的基础对齐、平面步长与宽高倍数等要求。
    ///
    /// # 返回值
    /// 返回按顺序排列各选中平面布局的 `UnitMemoryPlan`。
    ///
    /// # 错误
    /// 要求校验失败、步长倍数非法或大小溢出时返回 `SurfacePlanError`。
    pub fn memory_plan(
        self,
        requirements: SurfaceRequirements,
    ) -> Result<UnitMemoryPlan, SurfacePlanError> {
        requirements.validate()?;
        let alignment = requirements
            .base_alignment()
            .max(requirements.plane_alignment());
        let mut plan = UnitMemoryPlan {
            surface: self.surface,
            region: self.region,
            planes: self.planes,
            requirements,
            buffer: BufferRequirements::new(0, alignment)?,
        };
        let mut end = 0;
        for index in 0..self.surface.plane_count() {
            if let Some(plane) = plan.planned_plane(index, end)? {
                end = plane.memory.data_end();
            }
        }
        plan.buffer = BufferRequirements::new(end, alignment)?;
        Ok(plan)
    }
}

impl UnitMemoryPlan {
    /// 原始逻辑表面；输出平面各自拥有本地范围。
    pub const fn source_surface(self) -> SurfaceDescriptor {
        self.surface
    }

    /// 计算所有选中平面逻辑采样行占用的总字节数。
    ///
    /// # 返回值
    /// 返回各选中平面最小步长乘高度的字节总和。
    ///
    /// # Panic
    /// 平面几何缺少最小步长或字节数运算溢出时 panic。
    pub(crate) fn sample_byte_len(self) -> usize {
        self.planes().fold(0usize, |total, plane| {
            let geometry = plane.geometry();
            (geometry.minimum_stride().expect("planned sample row") as usize)
                .checked_mul(geometry.height() as usize)
                .and_then(|bytes| total.checked_add(bytes))
                .expect("logical rows fit the checked unit allocation")
        })
    }

    /// 返回构建方案时使用的表面要求。
    ///
    /// # 返回值
    /// 返回调用方传入的 `SurfaceRequirements`。
    pub const fn requirements(self) -> SurfaceRequirements {
        self.requirements
    }
    /// 返回输出缓冲区所需的字节长度与基础对齐。
    ///
    /// # 返回值
    /// 返回可用于校验目标缓冲区的 `BufferRequirements`。
    pub const fn buffer_requirements(self) -> BufferRequirements {
        self.buffer
    }
    /// 返回输出缓冲区所需的字节总长度。
    ///
    /// # 返回值
    /// 返回以字节为单位的缓冲区长度。
    pub const fn byte_len(self) -> u32 {
        self.buffer.byte_len() as u32
    }
    /// 返回输出缓冲区所需的基础对齐。
    ///
    /// # 返回值
    /// 返回以字节为单位的对齐值。
    pub const fn base_alignment(self) -> crate::ByteAlignment {
        self.buffer.base_alignment()
    }
    /// 返回该方案中分配的平面数量。
    ///
    /// # 返回值
    /// 返回被选中且存在的平面个数。
    pub fn plane_count(self) -> u8 {
        match self.planes {
            GroupPlanes::Joint(mask) => mask.count_ones() as u8,
            GroupPlanes::Plane(_) => 1,
        }
    }
    /// 按原始表面平面索引查找平面，而不是重编号后的输出槽位。
    pub fn plane(self, index: u8) -> Option<UnitPlane> {
        if index >= self.surface.plane_count() || !self.planes.contains(index) {
            return None;
        }
        let mut end = 0;
        for current in 0..=index {
            if let Some(plane) = self
                .planned_plane(current, end)
                .expect("validated unit memory plan")
            {
                if current == index {
                    return Some(plane);
                }
                end = plane.memory.data_end();
            }
        }
        None
    }

    /// 返回遍历所有选中平面的迭代器。
    ///
    /// # 返回值
    /// 返回按原始表面索引顺序迭代的 `UnitPlanes`。
    pub fn planes(self) -> UnitPlanes {
        UnitPlanes {
            plan: self,
            front: 0,
            back: self.surface.plane_count(),
            remaining: self.plane_count(),
        }
    }

    /// 计算指定平面在给定前置结束偏移处的几何与内存布局。
    ///
    /// # 参数
    /// - `index`: 原始表面平面索引。
    /// - `previous_end`: 前一个已规划平面占用的结束字节偏移。
    ///
    /// # 返回值
    /// 平面未选中时返回 `Ok(None)`，否则返回对应 `UnitPlane`。
    ///
    /// # 错误
    /// 平面布局无法满足表面要求时返回 `SurfacePlanError`。
    ///
    /// # Panic
    /// 当 `index` 超出表面平面数量时 panic。
    fn planned_plane(
        self,
        index: u8,
        previous_end: u32,
    ) -> Result<Option<UnitPlane>, SurfacePlanError> {
        let Some(source_region) = self.planes.plane_region(self.surface, self.region, index) else {
            return Ok(None);
        };
        let geometry = self
            .surface
            .plane(index)
            .expect("selected surface plane")
            .with_extent(source_region.width(), source_region.height());
        let memory = self
            .requirements
            .plan_plane(geometry, index, previous_end)?;
        Ok(Some(UnitPlane {
            index,
            source_region,
            geometry,
            memory,
        }))
    }
}

/// 迭代选中的输出平面，并保留它们的原始表面索引。
#[derive(Clone, Debug)]
pub struct UnitPlanes {
    plan: UnitMemoryPlan,
    front: u8,
    back: u8,
    remaining: u8,
}
impl Iterator for UnitPlanes {
    type Item = UnitPlane;
    /// 返回下一个选中平面，跳过未选中的平面。
    ///
    /// # 返回值
    /// 还有选中平面时返回 `Some`，否则返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        while self.front < self.back {
            let index = self.front;
            self.front += 1;
            if let Some(plane) = self.plan.plane(index) {
                self.remaining -= 1;
                return Some(plane);
            }
        }
        None
    }
    /// 返回剩余平面数量的上下界提示。
    ///
    /// # 返回值
    /// 返回上下界相等的 `(len, Some(len))`。
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.remaining as usize;
        (len, Some(len))
    }
}
impl DoubleEndedIterator for UnitPlanes {
    /// 从末尾返回下一个选中平面，跳过未选中的平面。
    ///
    /// # 返回值
    /// 还有选中平面时返回 `Some`，否则返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        while self.front < self.back {
            self.back -= 1;
            if let Some(plane) = self.plan.plane(self.back) {
                self.remaining -= 1;
                return Some(plane);
            }
        }
        None
    }
}
impl ExactSizeIterator for UnitPlanes {
    /// 返回尚未迭代的选中平面数量。
    ///
    /// # 返回值
    /// 返回剩余平面个数。
    fn len(&self) -> usize {
        self.remaining as usize
    }
}
impl FusedIterator for UnitPlanes {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        coding::CodingId,
        image::{ColorDescription, SampleLayout, UnitGroup},
        media::CodingRecord,
    };

    /// 构造一个用于测试的固定编码记录。
    ///
    /// # 返回值
    /// 返回编码 ID 为 19、参数为空且引用编号为 1 的 `CodingRecord`。
    fn coding() -> CodingRecord<'static> {
        CodingRecord::new(CodingId::new(19), 1, &[])
    }

    /// 验证奇数尺寸的联合单元保留源区域，并按各自独立性对齐输出缓冲区。
    #[test]
    fn odd_joint_edges_keep_source_regions_and_independent_output_alignment() {
        let surface = SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        let group = UnitGroup::builder(surface, coding(), &[1; 6])
            .with_tiles(2, 2)
            .build()
            .unwrap();
        let plan = group
            .get(5)
            .unwrap()
            .memory_plan(
                SurfaceRequirements::new()
                    .with_base_alignment(crate::ByteAlignment::new(64).unwrap())
                    .with_plane_alignment(crate::ByteAlignment::new(64).unwrap())
                    .with_stride_multiple(64),
            )
            .unwrap();
        let y = plan.plane(0).unwrap();
        let uv = plan.plane(1).unwrap();
        assert_eq!(y.source_region(), Region::new(4, 2, 1, 1).unwrap());
        assert_eq!(uv.source_region(), Region::new(2, 1, 1, 1).unwrap());
        assert_eq!(y.memory().stride(), 64);
        assert_eq!(uv.memory().stride(), 64);
        assert_eq!(uv.geometry().bits_per_element(), 16);
        assert_eq!(
            (y.memory().data_offset(), uv.memory().data_offset()),
            (0, 64)
        );
        assert_eq!(plan.byte_len(), 128);
        assert_eq!(plan.base_alignment(), 64);
        #[repr(align(64))]
        struct Buffer([u8; 256]);
        let bytes = Buffer([0; 256]);
        assert_eq!(plan.buffer_requirements().validate(&bytes.0), Ok(()));
        assert!(plan.buffer_requirements().validate(&bytes.0[1..]).is_err());
        assert!(
            plan.buffer_requirements()
                .validate(&bytes.0[..127])
                .is_err()
        );
    }

    /// 验证平面单元保留原始平面索引，且不为缺失的平面分配空间。
    #[test]
    fn planar_units_keep_original_indices_without_allocating_absent_planes() {
        let surface = SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        for (planes, width, height) in
            [(GroupPlanes::Joint(2), 2, 2), (GroupPlanes::Plane(1), 1, 1)]
        {
            let group = UnitGroup::builder(surface, coding(), &[1; 6])
                .with_planes(planes)
                .with_tiles(width, height)
                .build()
                .unwrap();
            let plan = group
                .get(5)
                .unwrap()
                .memory_plan(SurfaceRequirements::new())
                .unwrap();
            assert_eq!(plan.plane_count(), 1);
            assert_eq!(plan.byte_len(), 2);
            assert_eq!(plan.plane(0), None);
            let plane = plan.plane(1).unwrap();
            assert_eq!(plane.source_region(), Region::new(2, 1, 1, 1).unwrap());
            assert_eq!(plane.memory().data_offset(), 0);
            let mut planes = plan.planes();
            assert_eq!(planes.len(), 1);
            assert_eq!(planes.next_back(), Some(plane));
            assert_eq!(planes.len(), 0);
            assert_eq!(planes.next(), None);
        }
    }

    /// 验证输入对齐与亚字节源原点不影响输出布局规则，并检查非法要求与溢出错误。
    #[test]
    fn input_alignment_and_sub_byte_origins_do_not_change_output_rules() {
        let rgba =
            SurfaceDescriptor::new(20, 12, SampleLayout::RGBA8888, ColorDescription::SRGB).unwrap();
        let unit = UnitGroup::builder(rgba, coding(), &[1])
            .with_input_alignment(crate::ByteAlignment::new(64).unwrap())
            .build()
            .unwrap()
            .get(0)
            .unwrap();
        let tight = unit.memory_plan(SurfaceRequirements::new()).unwrap();
        assert_eq!(tight.base_alignment(), 1);
        assert_eq!(tight.plane(0).unwrap().memory().stride(), 80);
        let padded = unit
            .memory_plan(
                SurfaceRequirements::new()
                    .with_base_alignment(crate::ByteAlignment::new(64).unwrap())
                    .with_stride_multiple(64),
            )
            .unwrap();
        assert_eq!(padded.plane(0).unwrap().memory().allocation_width(), 20);
        assert_eq!(padded.plane(0).unwrap().memory().stride(), 128);
        let bits = SurfaceDescriptor::new(9, 2, SampleLayout::A1, ColorDescription::NONE).unwrap();
        let bit_unit = UnitGroup::builder(bits, coding(), &[1; 6])
            .with_tiles(3, 1)
            .build()
            .unwrap()
            .get(1)
            .unwrap();
        let plane = bit_unit
            .memory_plan(SurfaceRequirements::new())
            .unwrap()
            .plane(0)
            .unwrap();
        assert_eq!(plane.source_region().x(), 3);
        assert_eq!(plane.geometry().width(), 3);
        assert_eq!(plane.memory().stride(), 1);
        assert_eq!(
            unit.memory_plan(SurfaceRequirements::new().with_stride_multiple(0)),
            Err(SurfacePlanError::InvalidStrideMultiple)
        );
        let huge =
            SurfaceDescriptor::new(u32::MAX, 1, SampleLayout::RGBA8888, ColorDescription::SRGB)
                .unwrap();
        assert_eq!(
            UnitGroup::builder(huge, coding(), &[1])
                .build()
                .unwrap()
                .get(0)
                .unwrap()
                .memory_plan(SurfaceRequirements::new()),
            Err(SurfacePlanError::SizeOverflow)
        );
    }

    /// 验证整单元与整表面的内存规划在所有采样布局下遵循相同的布局规则。
    #[test]
    fn whole_unit_and_surface_plans_share_all_layout_rules() {
        let layouts = (0..=255)
            .filter_map(crate::ColorFormat::from_u8)
            .map(SampleLayout::from_color_format)
            .chain([
                SampleLayout::I420,
                SampleLayout::YV12,
                SampleLayout::NV12,
                SampleLayout::NV21,
                SampleLayout::P010,
                SampleLayout::P016,
            ]);
        for layout in layouts {
            let color = if layout.is_alpha() {
                ColorDescription::NONE
            } else if layout.is_yuv() {
                ColorDescription::BT709_YUV_LIMITED
            } else {
                ColorDescription::SRGB
            };
            let surface = SurfaceDescriptor::new(5, 3, layout, color).unwrap();
            let unit = UnitGroup::builder(surface, coding(), &[1])
                .build()
                .unwrap()
                .get(0)
                .unwrap();
            for requirements in [
                SurfaceRequirements::new(),
                SurfaceRequirements::new()
                    .with_plane_alignment(crate::ByteAlignment::new(64).unwrap())
                    .with_stride_multiple(64)
                    .with_width_multiple(8)
                    .with_height_multiple(2),
            ] {
                let complete = surface.memory_plan(requirements).unwrap();
                let unit = unit.memory_plan(requirements).unwrap();
                assert_eq!(unit.buffer_requirements(), complete.buffer_requirements());
                for plane in 0..surface.plane_count() {
                    assert_eq!(
                        unit.plane(plane).unwrap().memory(),
                        complete.plane(plane).unwrap()
                    );
                    assert_eq!(
                        unit.plane(plane).unwrap().geometry(),
                        surface.plane(plane).unwrap()
                    );
                }
                assert_eq!(unit.planes().count(), surface.plane_count() as usize);
            }
        }
    }
}
