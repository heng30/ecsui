use super::{EncodedImageError, ImageGroups, preflight::Preflight};
use crate::image::units::ScalarProfile;
use crate::{
    ByteAlignment, PayloadLimits,
    image::{
        BufferRequirementError, BufferRequirements, CacheSync, DecodeRequest, DecodeRequestError,
        RegionMemoryPlan, SurfaceMemoryPlan, SurfacePlanError, SurfaceRequirements, SurfaceView,
    },
};

mod region;
use region::DecodeScope;

/// 使用一个可复用的调用方拥有单元缓冲区做标量图像重建。
///
/// 被请求的单元与 DATA 完整性都会预先检查。已准备的组槽位和输入保持借用；
/// 不分配逐单元计划数组或解码存储。
#[derive(Clone, Copy, Debug)]
pub struct ImageDecodePlan<'a, 'g> {
    groups: ImageGroups<'a, 'g>,
    memory: RegionMemoryPlan,
    scope: DecodeScope,
    request: DecodeRequest,
    workspace: BufferRequirements,
    units: u64,
    work: u64,
    input_bytes: u64,
    input_alignment: ByteAlignment,
    input_addresses_aligned: bool,
    checksum_bytes: u64,
}

impl<'a, 'g> ImageGroups<'a, 'g> {
    /// 预检每个标量单元，并规划完整图像重建。
    ///
    /// 组准备阶段已经校验过精确覆盖率。该工作预算覆盖输出初始化、完整 DATA 校验和、
    /// 单元预检、执行期重新预检/重放以及放置。已解码字节上限针对单个紧凑单元；
    /// 最终分配受校验过的几何尺寸与工作预算约束。不分配已解码字节或计划数组。
    ///
    /// ```
    /// use ecsx::{reader::PayloadLimits, coding::Rle, image::{ColorDescription,
    ///     CoverageBudget, EncodedImageAsset, EncodedImageView, SampleLayout,
    ///     SurfaceDescriptor, SurfaceRequirements}};
    /// let surface = SurfaceDescriptor::new(4, 2, SampleLayout::A8, ColorDescription::NONE).unwrap();
    /// let bytes = EncodedImageAsset::new(surface, Rle::new().record(), &[0x87, 42]).encode().unwrap();
    /// let image = EncodedImageView::open(&bytes).unwrap();
    /// let mut slots = [None];
    /// let groups = image.groups_into(&mut slots, &mut CoverageBudget::new(100)).unwrap();
    /// let plan = groups.decode_plan(SurfaceRequirements::new().with_stride_multiple(8),
    ///     &PayloadLimits::EMBEDDED).unwrap();
    /// assert_eq!(plan.memory_plan().byte_len(), 16);
    /// assert_eq!(plan.workspace_requirements().byte_len(), 8);
    /// let mut output = [0; 16];
    /// let mut workspace = [0; 8];
    /// let decoded = plan.decode_into(&mut output, &mut workspace).unwrap();
    /// assert_eq!(decoded.plane(0).unwrap().row(1).unwrap(), Some(&[42; 4][..]));
    /// ```
    pub fn decode_plan(
        self,
        requirements: SurfaceRequirements,
        limits: &PayloadLimits,
    ) -> Result<ImageDecodePlan<'a, 'g>, DecodeError> {
        self.decode_plan_for(DecodeRequest::new(requirements), limits)
    }

    /// 针对显式执行与内存策略预检完整重建。
    ///
    /// 内置解码器只接受重建到 CPU 可访问的输出。内存映射 Flash 可作为输入，
    /// 相干或显式同步的共享内存可作为输入、输出与工作区。
    /// 计算与直传请求会在图像预检之前被拒绝。
    pub fn decode_plan_for(
        self,
        request: DecodeRequest,
        limits: &PayloadLimits,
    ) -> Result<ImageDecodePlan<'a, 'g>, DecodeError> {
        request
            .validate_reconstruction()
            .map_err(DecodeError::Request)?;
        let mut preflight = Preflight::new(limits, self.len()).map_err(DecodeError::Image)?;
        let memory = self
            .image()
            .surface()
            .memory_plan(request.requirements())
            .map_err(DecodeError::Memory)?;
        preflight
            .spend(u64::from(memory.byte_len()) + u64::from(self.image.checksum_bytes))
            .map_err(DecodeError::Image)?;
        let mut workspace = 0;
        let mut input_bytes = 0;
        let mut input_alignment = ByteAlignment::ONE;
        let mut input_addresses_aligned = true;
        for (index, group) in self.iter().enumerate() {
            preflight.group(index, group).map_err(DecodeError::Image)?;
            for unit in group.iter() {
                input_alignment = input_alignment.max(unit.input_alignment());
                input_addresses_aligned &= unit.data_address_is_aligned();
                let unit_memory = unit
                    .memory_plan(SurfaceRequirements::new())
                    .expect("preflighted unit geometry");
                let profile =
                    ScalarProfile::new(unit.coding(), self.image().surface().sample_layout())
                        .expect("preflighted scalar profile");
                let profile_work = profile
                    .extra_work(unit_memory)
                    .expect("preflighted profile work");
                workspace = workspace.max(unit_memory.byte_len());
                input_bytes += unit.data().len() as u64;
                preflight
                    .spend_replay(
                        unit.data().len(),
                        unit_memory.sample_byte_len(),
                        profile_work,
                    )
                    .map_err(DecodeError::Image)?;
            }
        }
        self.image().validate_data().map_err(DecodeError::Image)?;
        Ok(ImageDecodePlan {
            groups: self,
            memory: RegionMemoryPlan::whole(memory),
            scope: DecodeScope::Whole,
            request,
            workspace: BufferRequirements::new(workspace, request.workspace_alignment())
                .map_err(DecodeError::Memory)?,
            units: preflight.total_units(),
            work: preflight.work(),
            input_bytes,
            input_alignment,
            input_addresses_aligned,
            checksum_bytes: u64::from(self.image.checksum_bytes),
        })
    }
}

impl<'a> ImageDecodePlan<'a, '_> {
    /// 返回本次解码计划使用的解码请求。
    pub const fn request(self) -> DecodeRequest {
        self.request
    }

    /// 调用方在规划或重放输入之前必须完成的缓存操作。
    pub const fn input_sync(self) -> CacheSync {
        self.request.input_sync()
    }

    /// 调用方在设备消费输出之前必须完成的缓存操作。
    pub const fn output_sync(self) -> CacheSync {
        self.request.output_sync()
    }

    /// 返回底层表面内存计划。
    pub const fn memory_plan(self) -> SurfaceMemoryPlan {
        self.memory.memory_plan()
    }

    /// 精确的原始区域及其独立对齐的输出分配。
    pub const fn region_plan(self) -> RegionMemoryPlan {
        self.memory
    }

    /// 选中的已编码字节数，不含对齐间隙与元数据。
    pub const fn input_byte_len(self) -> u64 {
        self.input_bytes
    }

    /// 为选中的已编码单元起点承诺的最大对齐。
    pub const fn input_alignment(self) -> ByteAlignment {
        self.input_alignment
    }

    /// 在此切片中，选中的已编码单元起点是否满足承诺的对齐。
    ///
    /// 标量重建不要求此属性。直连设备路径不得用这个运行时检查代替相对文件的对齐。
    pub const fn input_addresses_are_aligned(self) -> bool {
        self.input_addresses_aligned
    }

    /// 实际 DATA 校验和字节数，包含必需的分区扩展。
    pub const fn checksum_byte_len(self) -> u64 {
        self.checksum_bytes
    }

    /// 执行期间复用的最大紧凑选中单元；标量对齐为 1。
    /// 整图编码流配合此路径需要整图暂存。
    pub const fn workspace_requirements(self) -> BufferRequirements {
        self.workspace
    }

    /// 返回预检通过的单元数量。
    pub const fn unit_count(self) -> u64 {
        self.units
    }

    /// 计入的准备与执行工作量，不含此前的组准备。
    pub const fn work(self) -> u64 {
        self.work
    }

    /// 校验两个调用方缓冲区后重建被请求的采样。
    ///
    /// 绑定期错误不会改动输出与工作区。成功的输出没有物理填充；两个缓冲区的尾部都会保留。
    /// 不可变的已预检输入会在计划的工作量上界内重新检查/重放。
    /// 采样借用输出；索引调色板仍借用自源数据。
    pub fn decode_into<'output>(
        self,
        output: &'output mut [u8],
        workspace: &mut [u8],
    ) -> Result<SurfaceView<'output>, DecodeError>
    where
        'a: 'output,
    {
        let memory = self.memory_plan();
        memory
            .buffer_requirements()
            .validate(output)
            .map_err(DecodeError::Output)?;
        self.workspace
            .validate(workspace)
            .map_err(DecodeError::Workspace)?;
        let output = &mut output[..memory.byte_len() as usize];
        output.fill(0);
        for group in self.groups.iter() {
            for unit in self.scope.units(group, self.memory) {
                let plan = unit
                    .decode_plan(SurfaceRequirements::new())
                    .expect("immutable preflighted unit");
                let decoded = plan
                    .decode_into(workspace)
                    .expect("validated unit workspace");
                decoded
                    .copy_region_into(output, self.memory)
                    .expect("validated unit placement");
            }
        }
        Ok(SurfaceView::from_plan(
            memory,
            output,
            self.groups.image().color_table(),
        ))
    }
}

/// 不支持的图像执行方式、耗尽的限值或无效的调用方存储。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DecodeError {
    Request(DecodeRequestError),
    Image(EncodedImageError),
    Memory(SurfacePlanError),
    Output(BufferRequirementError),
    Workspace(BufferRequirementError),
}

#[cfg(test)]
mod tests;
