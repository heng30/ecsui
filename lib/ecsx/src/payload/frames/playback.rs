use super::{BlendMode, DisposalMode, FrameGroupSlot, FrameGroups, FramesError, FramesView};
use crate::{
    ByteAlignment, PayloadLimits,
    image::{
        AccessCapabilities, BufferRequirementError, BufferRequirements, CacheSync, CoverageBudget,
        DecodeRequest, DecodeRequestError, EncodedImageError, Preflight, ReferenceMode,
        ScalarProfile, SurfaceMemoryPlan, SurfacePlanError, SurfaceRequirements, SurfaceView,
        UnitGroup,
    },
};

/// 将单个展示帧重构到调用方所有画布中的已校验计划。
///
/// 独立帧会初始化画布，引用前一帧的帧则保留画布内容。所有被选中的单元复用
/// 同一块调用方所有的单元工作区。清除操作在展示之后显式执行，因此其生命周期
/// 不会被隐藏在解码过程内部。
#[derive(Debug)]
pub struct FrameDecodePlan<'a, 'g> {
    groups: FrameGroups<'a, 'g>,
    memory: SurfaceMemoryPlan,
    request: DecodeRequest,
    workspace: BufferRequirements,
    backup: BufferRequirements,
    composition: super::FrameComposition,
    initialize_canvas: bool,
    units: u64,
    work: u64,
    input_bytes: u64,
    input_alignment: ByteAlignment,
    input_addresses_aligned: bool,
    checksum_bytes: u64,
}

/// 单帧展示后的已校验清理操作。
#[derive(Debug)]
pub struct FrameDisposalPlan<'a, 'g> {
    groups: FrameGroups<'a, 'g>,
    memory: SurfaceMemoryPlan,
    backup: BufferRequirements,
    composition: super::FrameComposition,
    work: u64,
}

impl<'a, 'g> FrameGroups<'a, 'g> {
    /// 在不扫描或解码帧负载的前提下规划清理操作。
    pub fn disposal_plan(
        self,
        requirements: SurfaceRequirements,
    ) -> Result<FrameDisposalPlan<'a, 'g>, FrameDecodeError> {
        self.disposal_plan_with(requirements, ByteAlignment::ONE)
    }

    /// 按给定的备份缓冲区对齐要求规划清理操作。
    ///
    /// # 参数
    /// - `requirements`: 画布表面的内存要求。
    /// - `backup_alignment`: 备份缓冲区要求的最小对齐。
    ///
    /// # 返回值
    /// 返回清理计划；内存规划失败或备份大小溢出时返回 `Err`。
    fn disposal_plan_with(
        self,
        requirements: SurfaceRequirements,
        backup_alignment: ByteAlignment,
    ) -> Result<FrameDisposalPlan<'a, 'g>, FrameDecodeError> {
        let memory = self
            .frames()
            .surface()
            .memory_plan(requirements)
            .map_err(FrameDecodeError::Memory)?;
        let composition = self.presentation().composition();
        let (backup, work) =
            FrameDisposalPlan::requirements(memory, composition, backup_alignment)?;
        Ok(FrameDisposalPlan {
            groups: self,
            memory,
            backup,
            composition,
            work,
        })
    }
}

impl<'a, 'g> FrameGroups<'a, 'g> {
    /// 预检标量语法、选中 DATA 的完整性以及调用方内存需求。
    pub fn decode_plan(
        self,
        requirements: SurfaceRequirements,
        limits: &PayloadLimits,
    ) -> Result<FrameDecodePlan<'a, 'g>, FrameDecodeError> {
        self.decode_plan_for(DecodeRequest::new(requirements), limits)
    }

    /// 按显式执行与内存策略预检单帧。
    pub fn decode_plan_for(
        self,
        request: DecodeRequest,
        limits: &PayloadLimits,
    ) -> Result<FrameDecodePlan<'a, 'g>, FrameDecodeError> {
        request
            .validate_reconstruction()
            .map_err(FrameDecodeError::Request)?;
        let presentation = self.presentation();
        let composition = presentation.composition();
        let memory = self
            .frames()
            .surface()
            .memory_plan(request.requirements())
            .map_err(FrameDecodeError::Memory)?;
        if composition.blend() == BlendMode::SourceOver
            && !self
                .frames()
                .surface()
                .sample_layout()
                .supports_source_over()
        {
            return Err(FrameDecodeError::UnsupportedSourceOver(
                self.frames().surface().sample_layout(),
            ));
        }
        let initialize_canvas = self.reference() == ReferenceMode::Independent;
        let mut preflight = Preflight::new(limits, self.len()).map_err(FrameDecodeError::Image)?;
        if initialize_canvas {
            preflight
                .spend(u64::from(memory.byte_len()))
                .map_err(FrameDecodeError::Image)?;
        }
        let (backup, disposal_work) =
            FrameDisposalPlan::requirements(memory, composition, request.workspace_alignment())?;
        preflight
            .spend(disposal_work)
            .map_err(FrameDecodeError::Image)?;
        let mut workspace = 0u32;
        let mut input_bytes = 0u64;
        let mut input_alignment = ByteAlignment::ONE;
        let mut input_addresses_aligned = true;
        let mut checksum_bytes = 0u64;
        for (group_index, group) in self.iter().enumerate() {
            preflight
                .group(group_index, group)
                .map_err(FrameDecodeError::Image)?;
            for (ordinal, unit) in group.iter().enumerate() {
                input_alignment = input_alignment.max(unit.input_alignment());
                input_addresses_aligned &= unit.data_address_is_aligned();
                let unit_memory = unit
                    .memory_plan(SurfaceRequirements::new())
                    .expect("preflighted frame unit geometry");
                let profile =
                    ScalarProfile::new(unit.coding(), self.frames().surface().sample_layout())
                        .expect("preflighted scalar profile");
                let profile_work = profile
                    .extra_work(unit_memory)
                    .expect("preflighted scalar work");
                if composition.blend() == BlendMode::SourceOver {
                    preflight
                        .spend(
                            (unit_memory.sample_byte_len() as u64)
                                .checked_mul(4)
                                .ok_or(FrameDecodeError::SizeOverflow)?,
                        )
                        .map_err(FrameDecodeError::Image)?;
                }
                workspace = workspace.max(unit_memory.byte_len());
                input_bytes = input_bytes
                    .checked_add(unit.data().len() as u64)
                    .ok_or(FrameDecodeError::SizeOverflow)?;
                let check = self
                    .unit_check_plan(group_index, ordinal)
                    .map_err(FrameDecodeError::Frames)?;
                checksum_bytes = checksum_bytes
                    .checked_add(u64::from(check.byte_len()))
                    .ok_or(FrameDecodeError::SizeOverflow)?;
                preflight
                    .spend(u64::from(check.byte_len()))
                    .map_err(FrameDecodeError::Image)?;
                check
                    .verify()
                    .map_err(FramesError::Media)
                    .map_err(FrameDecodeError::Frames)?;
                preflight
                    .spend_replay(
                        unit.data().len(),
                        unit_memory.sample_byte_len(),
                        profile_work,
                    )
                    .map_err(FrameDecodeError::Image)?;
            }
        }
        Ok(FrameDecodePlan {
            groups: self,
            memory,
            request,
            workspace: BufferRequirements::new(workspace, request.workspace_alignment())
                .map_err(FrameDecodeError::Memory)?,
            backup,
            composition,
            initialize_canvas,
            units: preflight.total_units(),
            work: preflight.work(),
            input_bytes,
            input_alignment,
            input_addresses_aligned,
            checksum_bytes,
        })
    }
}

impl<'a> FrameDecodePlan<'a, '_> {
    /// 返回规划时使用的解码请求。
    pub const fn request(&self) -> DecodeRequest {
        self.request
    }

    /// 返回输入侧缓存同步策略。
    pub const fn input_sync(&self) -> CacheSync {
        self.request.input_sync()
    }

    /// 返回输出侧缓存同步策略。
    pub const fn output_sync(&self) -> CacheSync {
        self.request.output_sync()
    }

    /// 返回画布表面的内存计划。
    pub const fn memory_plan(&self) -> SurfaceMemoryPlan {
        self.memory
    }

    /// 返回单元工作区的缓冲区要求。
    pub const fn workspace_requirements(&self) -> BufferRequirements {
        self.workspace
    }

    /// 清理前需保留的存储要求；除非使用恢复前一帧，否则为零。
    pub const fn backup_requirements(&self) -> BufferRequirements {
        self.backup
    }

    /// 返回该帧的合成方式与清理模式。
    pub const fn composition(&self) -> super::FrameComposition {
        self.composition
    }

    /// 返回该帧是否会初始化画布。
    pub const fn initializes_canvas(&self) -> bool {
        self.initialize_canvas
    }

    /// 返回该帧包含的单元总数。
    pub const fn unit_count(&self) -> u64 {
        self.units
    }

    /// 返回预检计入的工作量。
    pub const fn work(&self) -> u64 {
        self.work
    }

    /// 返回该帧编码数据的输入字节总数。
    pub const fn input_byte_len(&self) -> u64 {
        self.input_bytes
    }

    /// 返回输入数据要求的对齐。
    pub const fn input_alignment(&self) -> ByteAlignment {
        self.input_alignment
    }

    /// 返回所有输入数据地址是否已满足对齐要求。
    pub const fn input_addresses_are_aligned(&self) -> bool {
        self.input_addresses_aligned
    }

    /// 返回该帧校验和覆盖的字节总数。
    pub const fn checksum_byte_len(&self) -> u64 {
        self.checksum_bytes
    }

    /// 在验证两个调用方缓冲区后应用本帧。
    ///
    /// 引用前一帧的帧要求 `canvas` 保存上一个展示帧的内容。绑定失败时
    /// 两个缓冲区都保持不变。
    pub fn decode_into<'output>(
        &self,
        canvas: &'output mut [u8],
        workspace: &mut [u8],
        backup: &mut [u8],
    ) -> Result<SurfaceView<'output>, FrameDecodeError>
    where
        'a: 'output,
    {
        self.memory
            .buffer_requirements()
            .validate(canvas)
            .map_err(FrameDecodeError::Canvas)?;
        self.workspace
            .validate(workspace)
            .map_err(FrameDecodeError::Workspace)?;
        self.backup
            .validate(backup)
            .map_err(FrameDecodeError::Backup)?;
        let canvas = &mut canvas[..self.memory.byte_len() as usize];
        if self.composition.disposal() == DisposalMode::RestorePrevious {
            let backup = &mut backup[..self.memory.byte_len() as usize];
            if self.initialize_canvas {
                backup.fill(0);
            } else {
                backup.copy_from_slice(canvas);
            }
        }
        if self.initialize_canvas {
            canvas.fill(0);
        }
        for group in self.groups.iter() {
            for unit in group.iter() {
                let plan = unit
                    .decode_plan(SurfaceRequirements::new())
                    .expect("immutable preflighted frame unit");
                let decoded = if unit.coding().id() == crate::coding::CodingId::FRAME_DELTA {
                    let reference = SurfaceView::from_plan(
                        self.memory,
                        &*canvas,
                        self.groups.frames().color_table(),
                    );
                    plan.decode_from(reference, workspace)
                        .expect("validated frame reference and unit workspace")
                } else {
                    plan.decode_into(workspace)
                        .expect("validated frame unit workspace")
                };
                match self.composition.blend() {
                    BlendMode::Replace => decoded
                        .copy_into(canvas, self.memory)
                        .expect("validated frame unit placement"),
                    BlendMode::SourceOver => decoded
                        .source_over_into(canvas, self.memory)
                        .expect("validated frame source-over placement"),
                }
            }
        }
        Ok(SurfaceView::from_plan(
            self.memory,
            canvas,
            self.groups.frames().color_table(),
        ))
    }

    /// 将本帧展示后的清理操作应用到保留的画布上。
    pub fn dispose_into(&self, canvas: &mut [u8], backup: &[u8]) -> Result<(), FrameDecodeError> {
        FrameDisposalPlan {
            groups: self.groups.clone(),
            memory: self.memory,
            backup: self.backup,
            composition: self.composition,
            work: 0,
        }
        .dispose_into(canvas, backup)
    }
}

impl FrameDisposalPlan<'_, '_> {
    /// 根据清理模式计算备份缓冲区要求与清理工作量。
    ///
    /// # 参数
    /// - `memory`: 画布表面的内存计划。
    /// - `composition`: 帧合成方式与清理模式。
    /// - `backup_alignment`: 备份缓冲区要求的最小对齐。
    ///
    /// # 返回值
    /// 返回备份缓冲区要求与清理工作量的二元组；内存规划失败或大小溢出时返回 `Err`。
    fn requirements(
        memory: SurfaceMemoryPlan,
        composition: super::FrameComposition,
        backup_alignment: ByteAlignment,
    ) -> Result<(BufferRequirements, u64), FrameDecodeError> {
        let empty =
            BufferRequirements::new(0, ByteAlignment::ONE).map_err(FrameDecodeError::Memory)?;
        match composition.disposal() {
            DisposalMode::Keep => Ok((empty, 0)),
            DisposalMode::Clear => Ok((empty, u64::from(memory.byte_len()))),
            DisposalMode::RestorePrevious => Ok((
                BufferRequirements::new(
                    memory.byte_len(),
                    memory
                        .buffer_requirements()
                        .base_alignment()
                        .max(backup_alignment),
                )
                .map_err(FrameDecodeError::Memory)?,
                u64::from(memory.byte_len())
                    .checked_mul(2)
                    .ok_or(FrameDecodeError::SizeOverflow)?,
            )),
        }
    }

    /// 返回清理所需的备份缓冲区要求。
    pub const fn backup_requirements(&self) -> BufferRequirements {
        self.backup
    }

    /// 返回预检计入的清理工作量。
    pub const fn work(&self) -> u64 {
        self.work
    }

    /// 在不读取编码单元字节的情况下执行本帧的清理。
    pub fn dispose_into(&self, canvas: &mut [u8], backup: &[u8]) -> Result<(), FrameDecodeError> {
        self.memory
            .buffer_requirements()
            .validate(canvas)
            .map_err(FrameDecodeError::Canvas)?;
        self.backup
            .validate(backup)
            .map_err(FrameDecodeError::Backup)?;
        let canvas = &mut canvas[..self.memory.byte_len() as usize];
        match self.composition.disposal() {
            DisposalMode::Keep => {}
            DisposalMode::Clear => {
                if let Some(region) = self.composition.region() {
                    self.memory.clear_region(canvas, region);
                } else {
                    for group in self.groups.iter() {
                        for unit in group.iter() {
                            for plane in 0..self.memory.surface().plane_count() {
                                if let Some(region) = unit.plane_region(plane) {
                                    self.memory.clear_plane_region(canvas, plane, region);
                                }
                            }
                        }
                    }
                }
            }
            DisposalMode::RestorePrevious => {
                canvas.copy_from_slice(&backup[..self.memory.byte_len() as usize]);
            }
        }
        Ok(())
    }
}

/// 在分段帧序列上进行的有状态、零分配回放。
///
/// 所有可变存储都在会话生命周期内借用。这样在连续调用之间保持画布与
/// 恢复前一帧快照的配对，同时允许随机定位时从最近的恢复帧重新开始。
#[derive(Debug)]
pub struct FrameSession<'a, 'storage> {
    frames: FramesView<'a>,
    request: DecodeRequest,
    limits: PayloadLimits,
    memory: SurfaceMemoryPlan,
    group_workspace_len: usize,
    backup_requirements: BufferRequirements,
    group_workspace: GroupWorkspace<'a, 'storage>,
    canvas: &'storage mut [u8],
    unit_workspace: &'storage mut [u8],
    backup: &'storage mut [u8],
    current: Option<u32>,
}

#[derive(Debug)]
enum GroupWorkspace<'a, 'storage> {
    Borrowed(&'storage mut [Option<UnitGroup<'a>>]),
    Records(&'storage mut [FrameGroupSlot]),
}

impl<'a> GroupWorkspace<'a, '_> {
    /// 返回组工作区的槽位数量。
    fn len(&self) -> usize {
        match self {
            Self::Borrowed(slots) => slots.len(),
            Self::Records(slots) => slots.len(),
        }
    }

    /// 将指定帧的组解析到工作区并返回组视图。
    ///
    /// # 参数
    /// - `frames`: 源帧序列视图。
    /// - `frame`: 目标帧序号。
    /// - `budget`: 覆盖率预算。
    ///
    /// # 返回值
    /// 返回解析得到的组视图；解析失败或超出预算时返回 `Err`。
    fn resolve<'g>(
        &'g mut self,
        frames: FramesView<'a>,
        frame: u32,
        budget: &mut CoverageBudget,
    ) -> Result<FrameGroups<'a, 'g>, FramesError> {
        match self {
            Self::Borrowed(slots) => frames.groups_into(frame, slots, budget),
            Self::Records(slots) => frames.groups_into_records(frame, slots, budget),
        }
    }
}

/// 零分配帧回放的预检存储契约。
///
/// 规划阶段一次性校验每个帧的表示，并只保留最大的调用方缓冲区需求。绑定阶段
/// 不读取编码后的 DATA，也不进行分配；返回的会话对每一帧复用提供的存储。
#[derive(Clone, Copy, Debug)]
pub struct FramesPlaybackPlan<'a> {
    frames: FramesView<'a>,
    layout: PlaybackLayout,
}

#[derive(Clone, Copy, Debug)]
struct PlaybackLayout {
    request: DecodeRequest,
    limits: PayloadLimits,
    memory: SurfaceMemoryPlan,
    group_workspace_len: usize,
    workspace: BufferRequirements,
    backup: BufferRequirements,
    input_alignment: ByteAlignment,
    input_addresses_aligned: bool,
}

/// 帧回放会话保留的调用方所有存储。
pub struct PlaybackStorage<'a, 'storage> {
    pub groups: &'storage mut [Option<UnitGroup<'a>>],
    pub canvas: &'storage mut [u8],
    pub workspace: &'storage mut [u8],
    pub backup: &'storage mut [u8],
}

/// FRAMES 序列的自有字节与预检存储需求。
#[derive(Debug)]
pub struct OwnedFramesPlaybackPlan {
    payload: alloc::boxed::Box<[u8]>,
    layout: PlaybackLayout,
}

impl OwnedFramesPlaybackPlan {
    /// 根据预检时保存的上限重新打开序列视图。
    ///
    /// # 返回值
    /// 重新打开成功时返回 `Ok`；负载无效时返回 `Err`。
    fn frames(&self) -> Result<FramesView<'_>, FramesError> {
        FramesView::reopen_preflighted(&self.payload, &self.layout.limits)
    }

    /// 为回放操作借用可复用存储。
    pub fn bind<'a, 'storage>(
        &'a self,
        groups: &'storage mut [FrameGroupSlot],
        canvas: &'storage mut [u8],
        workspace: &'storage mut [u8],
        backup: &'storage mut [u8],
        current: &FrameCursor,
    ) -> Result<FrameSession<'a, 'storage>, FrameDecodeError> {
        FramesPlaybackPlan {
            frames: self.frames().map_err(FrameDecodeError::Frames)?,
            layout: self.layout,
        }
        .bind_workspace(
            GroupWorkspace::Records(groups),
            canvas,
            workspace,
            backup,
            current.0,
        )
    }
}

/// 回放画布及其清理备份中保留的展示位置。
#[derive(Default)]
pub struct FrameCursor(Option<u32>);

impl FrameCursor {
    /// 返回当前展示的帧序号；尚未展示任何帧时为 `None`。
    pub const fn current_frame(&self) -> Option<u32> {
        self.0
    }
}

impl<'a> FramesView<'a> {
    /// 返回检查单个帧所需的最大组表长度。
    pub fn group_workspace_len(self) -> usize {
        self.frame_map()
            .into_iter()
            .map(|range| usize::try_from(range.end - range.start).expect("u32 fits usize"))
            .max()
            .unwrap_or(0)
    }

    /// 预检每个帧并返回精确的可复用存储需求。
    ///
    /// `group_workspace` 是临时规划存储。它所需长度是单个帧引用的最大组数，
    /// 而非序列中的组总数。
    pub fn playback_plan(
        self,
        requirements: SurfaceRequirements,
        limits: PayloadLimits,
        group_workspace: &mut [Option<UnitGroup<'a>>],
    ) -> Result<FramesPlaybackPlan<'a>, FrameDecodeError> {
        self.playback_plan_for(DecodeRequest::new(requirements), limits, group_workspace)
    }

    /// 按显式执行与内存策略预检每个帧。
    pub fn playback_plan_for(
        self,
        request: DecodeRequest,
        limits: PayloadLimits,
        group_workspace: &mut [Option<UnitGroup<'a>>],
    ) -> Result<FramesPlaybackPlan<'a>, FrameDecodeError> {
        request
            .validate_reconstruction()
            .map_err(FrameDecodeError::Request)?;
        let memory = self
            .surface()
            .memory_plan(request.requirements())
            .map_err(FrameDecodeError::Memory)?;
        let group_workspace_len = self.group_workspace_len();
        if group_workspace.len() < group_workspace_len {
            return Err(FrameDecodeError::GroupWorkspaceTooSmall {
                needed: group_workspace_len,
                available: group_workspace.len(),
            });
        }

        let mut required = ReplayRequirements::new();
        for frame in 0..self.sequence().frame_count() {
            let mut budget = CoverageBudget::new(limits.max_raster_work());
            let groups = self
                .groups_into(frame, group_workspace, &mut budget)
                .map_err(FrameDecodeError::Frames)?;
            let plan = groups
                .decode_plan_for(request, &limits.with_max_raster_work(budget.remaining()))?;
            required.include(&plan);
        }

        Ok(FramesPlaybackPlan {
            frames: self,
            layout: PlaybackLayout {
                request,
                limits,
                memory,
                group_workspace_len,
                workspace: required.workspace(),
                backup: required.backup(),
                input_alignment: required.input_alignment,
                input_addresses_aligned: required.input_addresses_aligned,
            },
        })
    }

    /// 测试用：直接规划并绑定一个回放会话。
    ///
    /// # 参数
    /// - `requirements`: 画布表面要求。
    /// - `limits`: 负载与光栅化工作量上限。
    /// - `group_workspace`: 组工作区槽位。
    /// - `canvas`: 画布缓冲区。
    /// - `unit_workspace`: 单元工作区。
    /// - `backup`: 恢复前一帧备份缓冲区。
    ///
    /// # 返回值
    /// 返回绑定成功的会话；规划或绑定失败时返回 `Err`。
    #[cfg(test)]
    pub(crate) fn test_session<'storage>(
        self,
        requirements: SurfaceRequirements,
        limits: PayloadLimits,
        group_workspace: &'storage mut [Option<UnitGroup<'a>>],
        canvas: &'storage mut [u8],
        unit_workspace: &'storage mut [u8],
        backup: &'storage mut [u8],
    ) -> Result<FrameSession<'a, 'storage>, FrameDecodeError> {
        let plan = self.playback_plan(requirements, limits, group_workspace)?;
        plan.bind(PlaybackStorage {
            groups: group_workspace,
            canvas,
            workspace: unit_workspace,
            backup,
        })
    }
}

impl<'a> FramesPlaybackPlan<'a> {
    /// 报告完整序列预检已证明的访问能力。
    pub const fn access_capabilities(self) -> AccessCapabilities {
        AccessCapabilities::frames()
    }

    /// 返回被规划的帧序列视图。
    pub const fn frames(self) -> FramesView<'a> {
        self.frames
    }

    /// 返回画布表面的内存计划。
    pub const fn memory_plan(self) -> SurfaceMemoryPlan {
        self.layout.memory
    }

    /// 返回规划时使用的解码请求。
    pub const fn request(self) -> DecodeRequest {
        self.layout.request
    }

    /// 返回输入侧缓存同步策略。
    pub const fn input_sync(self) -> CacheSync {
        self.layout.request.input_sync()
    }

    /// 返回输出侧缓存同步策略。
    pub const fn output_sync(self) -> CacheSync {
        self.layout.request.output_sync()
    }

    /// 返回组工作区所需的槽位数量。
    pub const fn group_workspace_len(self) -> usize {
        self.layout.group_workspace_len
    }

    /// 返回画布缓冲区的存储要求。
    pub const fn canvas_requirements(self) -> BufferRequirements {
        self.layout.memory.buffer_requirements()
    }

    /// 返回单元工作区的缓冲区要求。
    pub const fn workspace_requirements(self) -> BufferRequirements {
        self.layout.workspace
    }

    /// 返回恢复前一帧备份的缓冲区要求。
    pub const fn backup_requirements(self) -> BufferRequirements {
        self.layout.backup
    }

    /// 返回输入数据要求的最小对齐。
    pub const fn input_alignment(self) -> ByteAlignment {
        self.layout.input_alignment
    }

    /// 返回所有输入数据地址是否已满足对齐要求。
    pub const fn input_addresses_are_aligned(self) -> bool {
        self.layout.input_addresses_aligned
    }

    /// 将预检契约绑定到会话期间保留的存储。
    pub fn bind<'storage>(
        self,
        storage: PlaybackStorage<'a, 'storage>,
    ) -> Result<FrameSession<'a, 'storage>, FrameDecodeError> {
        let PlaybackStorage {
            groups: group_workspace,
            canvas,
            workspace: unit_workspace,
            backup,
        } = storage;
        self.bind_workspace(
            GroupWorkspace::Borrowed(group_workspace),
            canvas,
            unit_workspace,
            backup,
            None,
        )
    }

    /// 保留编码后的负载及其预检存储需求。
    pub fn to_owned(self) -> OwnedFramesPlaybackPlan {
        OwnedFramesPlaybackPlan {
            payload: alloc::boxed::Box::from(self.frames.payload_bytes()),
            layout: self.layout,
        }
    }

    /// 校验各组工作区与缓冲区并创建回放会话。
    ///
    /// # 参数
    /// - `group_workspace`: 组工作区（借用槽位或记录）。
    /// - `canvas`: 调用方画布缓冲区。
    /// - `unit_workspace`: 单元工作区缓冲区。
    /// - `backup`: 恢复前一帧备份缓冲区。
    /// - `current`: 初始展示位置，无则为 `None`。
    ///
    /// # 返回值
    /// 返回绑定成功的会话；组工作区过小或任一缓冲区不满足要求时返回 `Err`。
    fn bind_workspace<'storage>(
        self,
        group_workspace: GroupWorkspace<'a, 'storage>,
        canvas: &'storage mut [u8],
        unit_workspace: &'storage mut [u8],
        backup: &'storage mut [u8],
        current: Option<u32>,
    ) -> Result<FrameSession<'a, 'storage>, FrameDecodeError> {
        if group_workspace.len() < self.layout.group_workspace_len {
            return Err(FrameDecodeError::GroupWorkspaceTooSmall {
                needed: self.layout.group_workspace_len,
                available: group_workspace.len(),
            });
        }
        self.canvas_requirements()
            .validate(canvas)
            .map_err(FrameDecodeError::Canvas)?;
        self.layout
            .workspace
            .validate(unit_workspace)
            .map_err(FrameDecodeError::Workspace)?;
        self.layout
            .backup
            .validate(backup)
            .map_err(FrameDecodeError::Backup)?;
        Ok(FrameSession {
            frames: self.frames,
            request: self.layout.request,
            limits: self.layout.limits,
            memory: self.layout.memory,
            group_workspace_len: self.layout.group_workspace_len,
            backup_requirements: self.layout.backup,
            group_workspace,
            canvas,
            unit_workspace,
            backup,
            current,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ReplayRequirements {
    workspace_bytes: usize,
    workspace_alignment: ByteAlignment,
    backup_bytes: usize,
    backup_alignment: ByteAlignment,
    input_alignment: ByteAlignment,
    input_addresses_aligned: bool,
}

impl ReplayRequirements {
    /// 创建初始为空的需求汇总。
    const fn new() -> Self {
        Self {
            workspace_bytes: 0,
            workspace_alignment: ByteAlignment::ONE,
            backup_bytes: 0,
            backup_alignment: ByteAlignment::ONE,
            input_alignment: ByteAlignment::ONE,
            input_addresses_aligned: true,
        }
    }

    /// 将单个帧的解码计划合并进需求汇总。
    ///
    /// # 参数
    /// - `plan`: 待合并的帧解码计划。
    fn include(&mut self, plan: &FrameDecodePlan<'_, '_>) {
        let workspace = plan.workspace_requirements();
        self.workspace_bytes = self.workspace_bytes.max(workspace.byte_len());
        self.workspace_alignment = self.workspace_alignment.max(workspace.base_alignment());
        let backup = plan.backup_requirements();
        self.backup_bytes = self.backup_bytes.max(backup.byte_len());
        self.backup_alignment = self.backup_alignment.max(backup.base_alignment());
        self.input_alignment = self.input_alignment.max(plan.input_alignment());
        self.input_addresses_aligned &= plan.input_addresses_are_aligned();
    }

    /// 将单个帧的清理计划合并进需求汇总。
    ///
    /// # 参数
    /// - `plan`: 待合并的帧清理计划。
    fn include_disposal(&mut self, plan: &FrameDisposalPlan<'_, '_>) {
        let backup = plan.backup_requirements();
        self.backup_bytes = self.backup_bytes.max(backup.byte_len());
        self.backup_alignment = self.backup_alignment.max(backup.base_alignment());
    }

    /// 返回汇总后的单元工作区缓冲区要求。
    fn workspace(self) -> BufferRequirements {
        Self::buffer(self.workspace_bytes, self.workspace_alignment)
    }

    /// 返回汇总后的备份缓冲区要求。
    fn backup(self) -> BufferRequirements {
        Self::buffer(self.backup_bytes, self.backup_alignment)
    }

    /// 用已汇总的长度与对齐构造缓冲区要求。
    ///
    /// # 参数
    /// - `byte_len`: 缓冲区字节长度。
    /// - `alignment`: 缓冲区最小对齐。
    fn buffer(byte_len: usize, alignment: ByteAlignment) -> BufferRequirements {
        BufferRequirements::new(
            u32::try_from(byte_len).expect("planned buffer length originates as u32"),
            alignment,
        )
        .expect("merged buffer requirements remain valid")
    }
}

impl<'a> FrameSession<'a, '_> {
    /// 返回该会话使用的帧序列视图。
    pub const fn frames(&self) -> FramesView<'a> {
        self.frames
    }

    /// 返回当前保留在画布上的帧。
    pub const fn current_frame(&self) -> Option<u32> {
        self.current
    }

    /// 返回会话使用的解码请求。
    pub const fn request(&self) -> DecodeRequest {
        self.request
    }

    /// 返回输入侧缓存同步策略。
    pub const fn input_sync(&self) -> CacheSync {
        self.request.input_sync()
    }

    /// 返回输出侧缓存同步策略。
    pub const fn output_sync(&self) -> CacheSync {
        self.request.output_sync()
    }

    /// 返回画布缓冲区的存储要求。
    pub const fn canvas_requirements(&self) -> BufferRequirements {
        self.memory.buffer_requirements()
    }

    /// 返回组工作区的槽位数量。
    pub const fn group_workspace_len(&self) -> usize {
        self.group_workspace_len
    }

    /// 返回恢复前一帧备份的缓冲区要求。
    pub const fn backup_requirements(&self) -> BufferRequirements {
        self.backup_requirements
    }

    /// 保存展示位置，以便重新绑定相同的回放缓冲区。
    pub const fn cursor(&self) -> FrameCursor {
        FrameCursor(self.current)
    }

    /// 遗忘回放位置，不修改调用方存储。
    pub fn reset(&mut self) {
        self.current = None;
    }

    /// 展示 `frame`，仅重放所需的有限依赖路径。
    ///
    /// 在首次写入画布之前，会校验完整路径和所有缓冲区。小幅向前移动会复用
    /// 保留的画布；其他定位则会从最近的独立恢复帧重新开始。
    pub fn present(&mut self, frame: u32) -> Result<SurfaceView<'_>, FrameDecodeError> {
        if frame >= self.frames.sequence().frame_count() {
            return Err(FrameDecodeError::FrameOutOfBounds(frame));
        }
        if self.current == Some(frame) {
            return Ok(SurfaceView::from_plan(
                self.memory,
                &self.canvas[..self.memory.byte_len() as usize],
                self.frames.color_table(),
            ));
        }
        let (dispose_current, start) = self.replay_start(frame)?;
        let required = self.preflight_run(dispose_current, start, frame)?;
        required
            .workspace()
            .validate(self.unit_workspace)
            .map_err(FrameDecodeError::Workspace)?;
        required
            .backup()
            .validate(self.backup)
            .map_err(FrameDecodeError::Backup)?;

        if dispose_current {
            self.dispose_current();
        }
        for replayed in start..frame {
            self.decode_frame(replayed, true);
        }
        self.decode_frame(frame, false);
        self.current = Some(frame);
        Ok(SurfaceView::from_plan(
            self.memory,
            &self.canvas[..self.memory.byte_len() as usize],
            self.frames.color_table(),
        ))
    }

    /// 确定展示目标帧时的重放起点及是否先清理当前帧。
    ///
    /// # 参数
    /// - `target`: 目标帧序号。
    ///
    /// # 返回值
    /// 返回 `(是否先清理当前帧, 重放起始帧)`；目标帧无可用路径时返回 `Err`。
    fn replay_start(&self, target: u32) -> Result<(bool, u32), FrameDecodeError> {
        if let Some(current) = self.current {
            let forward = target.checked_sub(current);
            if forward.is_some_and(|distance| {
                distance <= u32::from(self.frames.sequence().max_delta_frames()) + 1
            }) {
                return Ok((true, current + 1));
            }
        }
        self.frames
            .recovery_frame(target)
            .map(|frame| (false, frame))
            .ok_or(FrameDecodeError::FrameOutOfBounds(target))
    }

    /// 预检从 `start` 到 `target` 的整段重放路径。
    ///
    /// # 参数
    /// - `dispose_current`: 是否先清理当前帧。
    /// - `start`: 重放起始帧。
    /// - `target`: 目标帧。
    ///
    /// # 返回值
    /// 返回本次重放合并后的存储需求；任一帧预检失败或超出预算时返回 `Err`。
    fn preflight_run(
        &mut self,
        dispose_current: bool,
        start: u32,
        target: u32,
    ) -> Result<ReplayRequirements, FrameDecodeError> {
        // 回放在应用帧时会再次执行相同的不可变校验。保留一半工作量上限
        // 用于覆盖两轮校验。
        let mut budget = CoverageBudget::new(self.limits.max_raster_work() / 2);
        let mut required = ReplayRequirements::new();
        if dispose_current {
            self.preflight_disposal(
                self.current.expect("continuation has current frame"),
                &mut budget,
                &mut required,
            )?;
        }
        for frame in start..=target {
            self.preflight_frame(frame, &mut budget, &mut required)?;
        }
        Ok(required)
    }

    /// 预检指定帧的清理操作并将其计入汇总需求。
    ///
    /// # 参数
    /// - `frame`: 待清理帧序号。
    /// - `budget`: 覆盖率预算。
    /// - `required`: 需求汇总，成功时被更新。
    ///
    /// # 返回值
    /// 预检成功返回 `Ok(())`；解析失败或超出预算时返回 `Err`。
    fn preflight_disposal(
        &mut self,
        frame: u32,
        budget: &mut CoverageBudget,
        required: &mut ReplayRequirements,
    ) -> Result<(), FrameDecodeError> {
        let groups = self
            .group_workspace
            .resolve(self.frames, frame, budget)
            .map_err(FrameDecodeError::Frames)?;
        let plan = groups.disposal_plan_with(
            self.request.requirements(),
            self.request.workspace_alignment(),
        )?;
        budget
            .spend_many(plan.work())
            .map_err(EncodedImageError::Coverage)
            .map_err(FrameDecodeError::Image)?;
        required.include_disposal(&plan);
        Ok(())
    }

    /// 预检单个帧的解码并计入汇总需求。
    ///
    /// # 参数
    /// - `frame`: 待预检帧序号。
    /// - `budget`: 覆盖率预算。
    /// - `required`: 需求汇总，成功时被更新。
    ///
    /// # 返回值
    /// 预检成功返回 `Ok(())`；解析失败或超出预算时返回 `Err`。
    fn preflight_frame(
        &mut self,
        frame: u32,
        budget: &mut CoverageBudget,
        required: &mut ReplayRequirements,
    ) -> Result<(), FrameDecodeError> {
        let groups = self
            .group_workspace
            .resolve(self.frames, frame, budget)
            .map_err(FrameDecodeError::Frames)?;
        let limits = self.limits.with_max_raster_work(budget.remaining());
        let plan = groups.decode_plan_for(self.request, &limits)?;
        budget
            .spend_many(plan.work())
            .map_err(EncodedImageError::Coverage)
            .map_err(FrameDecodeError::Image)?;
        required.include(&plan);
        Ok(())
    }

    /// 为已预检的帧构造实际执行用的解码计划。
    ///
    /// # 参数
    /// - `frames`: 源帧序列视图。
    /// - `request`: 解码请求。
    /// - `limits`: 负载上限。
    /// - `group_workspace`: 组工作区。
    /// - `frame`: 目标帧序号。
    ///
    /// # Panic
    /// 若帧未经过不可变预检，则解析或解码计划构造会 `expect` 失败而 panic。
    fn execution_plan<'groups>(
        frames: FramesView<'a>,
        request: DecodeRequest,
        limits: PayloadLimits,
        group_workspace: &'groups mut GroupWorkspace<'a, '_>,
        frame: u32,
    ) -> FrameDecodePlan<'a, 'groups> {
        let groups = group_workspace
            .resolve(frames, frame, &mut CoverageBudget::new(u64::MAX))
            .expect("preflighted immutable frame groups");
        groups
            .decode_plan_for(request, &limits.with_max_raster_work(u64::MAX))
            .expect("preflighted immutable frame decode")
    }

    /// 解码并应用单帧，可选择在其后立即执行清理。
    ///
    /// # 参数
    /// - `frame`: 待解码帧序号。
    /// - `dispose`: 解码后是否立即清理该帧。
    ///
    /// # Panic
    /// 若缓冲区未满足预检要求，则解码或清理 `expect` 失败而 panic。
    fn decode_frame(&mut self, frame: u32, dispose: bool) {
        let plan = Self::execution_plan(
            self.frames,
            self.request,
            self.limits,
            &mut self.group_workspace,
            frame,
        );
        plan.decode_into(self.canvas, self.unit_workspace, self.backup)
            .expect("preflighted playback buffers");
        if dispose {
            plan.dispose_into(self.canvas, self.backup)
                .expect("preflighted playback disposal");
        }
    }

    /// 对当前展示帧执行清理。
    ///
    /// # Panic
    /// 若当前无帧（连续播放状态异常）则 `expect` 失败而 panic。
    fn dispose_current(&mut self) {
        self.dispose_frame(self.current.expect("continuation has current frame"));
    }

    /// 对指定帧执行清理。
    ///
    /// # 参数
    /// - `frame`: 待清理帧序号。
    ///
    /// # Panic
    /// 若该帧未经不可变预检或缓冲区不足，则 `expect` 失败而 panic。
    fn dispose_frame(&mut self, frame: u32) {
        let groups = self
            .group_workspace
            .resolve(self.frames, frame, &mut CoverageBudget::new(u64::MAX))
            .expect("preflighted immutable frame groups");
        let plan = groups
            .disposal_plan_with(
                self.request.requirements(),
                self.request.workspace_alignment(),
            )
            .expect("preflighted immutable frame disposal");
        plan.dispose_into(self.canvas, self.backup)
            .expect("preflighted playback buffers");
    }
}

/// 不支持的帧合成、耗尽的上限或无效的调用方存储。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FrameDecodeError {
    Request(DecodeRequestError),
    FrameOutOfBounds(u32),
    GroupWorkspaceTooSmall { needed: usize, available: usize },
    Frames(FramesError),
    Image(EncodedImageError),
    UnsupportedSourceOver(crate::image::SampleLayout),
    Memory(SurfacePlanError),
    Canvas(BufferRequirementError),
    Workspace(BufferRequirementError),
    Backup(BufferRequirementError),
    SizeOverflow,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        frames::{
            FrameComposition, FrameCompositionOverride, FrameSequence, FramesAsset, FramesView,
        },
        image::{
            ColorDescription, CoverageBudget, SampleLayout, SurfaceDescriptor, UnitGroupRecord,
        },
        media::{CodingRecord, UnitSelectionEncoding},
    };

    #[repr(align(64))]
    struct Aligned<const N: usize>([u8; N]);

    /// 验证独立帧之后的前一帧引用帧能复用对齐画布与单元工作区。
    #[test]
    fn independent_then_previous_frame_reuses_aligned_canvas_and_unit_workspace() {
        let sequence = FrameSequence::new(2, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(1)
            .unwrap();
        let surface =
            SurfaceDescriptor::new(2, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let codings = [CodingRecord::RAW];
        let groups = [
            UnitGroupRecord::new(0, 0..2).unwrap(),
            UnitGroupRecord::new(0, 2..3)
                .unwrap()
                .with_tiles(1, 1)
                .with_selection(crate::image::GroupSelection::List(1))
                .with_reference(ReferenceMode::Previous),
        ];
        let mut index = [0; 4];
        UnitSelectionEncoding::List
            .encode_into(2, &[1], &mut index)
            .unwrap();
        let bytes = FramesAsset::from_records(
            sequence,
            surface,
            &codings,
            &groups,
            &[1, 1],
            &index,
            &[1, 2, 9],
        )
        .unwrap()
        .encode()
        .unwrap();
        let frames = FramesView::open(&bytes, &PayloadLimits::HOST).unwrap();
        let requirements = SurfaceRequirements::new()
            .with_base_alignment(crate::ByteAlignment::new(64).unwrap())
            .with_stride_multiple(64);
        let mut canvas = Aligned([0xad; 64]);
        let mut workspace = [0; 2];

        let mut slots = [None];
        let first = frames
            .groups_into(0, &mut slots, &mut CoverageBudget::new(100))
            .unwrap()
            .decode_plan(requirements, &PayloadLimits::HOST)
            .unwrap();
        assert!(first.initializes_canvas());
        assert_eq!(first.memory_plan().byte_len(), 64);
        assert_eq!(first.workspace_requirements().byte_len(), 2);
        {
            let decoded = first
                .decode_into(&mut canvas.0, &mut workspace, &mut [])
                .unwrap();
            assert_eq!(decoded.plane(0).unwrap().row(0).unwrap(), Some(&[1, 2][..]));
        }
        assert!(canvas.0[2..].iter().all(|&byte| byte == 0));

        let second = frames
            .groups_into(1, &mut slots, &mut CoverageBudget::new(100))
            .unwrap()
            .decode_plan(requirements, &PayloadLimits::HOST)
            .unwrap();
        assert!(!second.initializes_canvas());
        assert_eq!(second.workspace_requirements().byte_len(), 1);
        {
            let decoded = second
                .decode_into(&mut canvas.0, &mut workspace, &mut [])
                .unwrap();
            assert_eq!(decoded.plane(0).unwrap().row(0).unwrap(), Some(&[1, 9][..]));
        }
        assert!(canvas.0[2..].iter().all(|&byte| byte == 0));
    }

    /// 构造带 SourceOver 合成与指定清理模式的两帧负载。
    ///
    /// # 参数
    /// - `disposal`: 第二帧使用的清理模式。
    ///
    /// # 返回值
    /// 返回编码后的负载字节。
    fn composed_payload(disposal: DisposalMode) -> alloc::vec::Vec<u8> {
        let sequence = FrameSequence::new(2, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(1)
            .unwrap();
        let surface =
            SurfaceDescriptor::new(1, 1, SampleLayout::RGBA8888, ColorDescription::SRGB).unwrap();
        let codings = [CodingRecord::RAW];
        let groups = [
            UnitGroupRecord::new(0, 0..4).unwrap(),
            UnitGroupRecord::new(0, 4..8)
                .unwrap()
                .with_reference(ReferenceMode::Previous),
        ];
        let composition = [FrameCompositionOverride::new(
            1,
            FrameComposition::new(BlendMode::SourceOver, disposal),
        )];
        FramesAsset::from_records(
            sequence,
            surface,
            &codings,
            &groups,
            &[1, 1],
            &[],
            &[10, 20, 30, 255, 200, 0, 0, 128],
        )
        .unwrap()
        .with_composition(&composition)
        .unwrap()
        .encode()
        .unwrap()
    }

    /// 验证 SourceOver 下恢复前一帧与清除模式的显式保留生命周期。
    #[test]
    fn source_over_restore_and_clear_have_explicit_retained_lifetimes() {
        for disposal in [DisposalMode::RestorePrevious, DisposalMode::Clear] {
            let bytes = composed_payload(disposal);
            let frames = FramesView::open(&bytes, &PayloadLimits::HOST).unwrap();
            let mut slots = [None];
            let mut canvas = [0xad; 4];
            let mut workspace = [0; 4];
            frames
                .groups_into(0, &mut slots, &mut CoverageBudget::new(100))
                .unwrap()
                .decode_plan(SurfaceRequirements::new(), &PayloadLimits::HOST)
                .unwrap()
                .decode_into(&mut canvas, &mut workspace, &mut [])
                .unwrap();
            assert_eq!(canvas, [10, 20, 30, 255]);

            let plan = frames
                .groups_into(1, &mut slots, &mut CoverageBudget::new(100))
                .unwrap()
                .decode_plan(SurfaceRequirements::new(), &PayloadLimits::HOST)
                .unwrap();
            let expected_backup = if disposal == DisposalMode::RestorePrevious {
                4
            } else {
                0
            };
            assert_eq!(plan.backup_requirements().byte_len(), expected_backup);
            let mut backup = [0; 4];
            if disposal == DisposalMode::RestorePrevious {
                let before = canvas;
                assert!(matches!(
                    plan.decode_into(&mut canvas, &mut workspace, &mut backup[..3]),
                    Err(FrameDecodeError::Backup(BufferRequirementError::TooSmall {
                        needed: 4,
                        available: 3,
                    }))
                ));
                assert_eq!(canvas, before);
            }
            plan.decode_into(&mut canvas, &mut workspace, &mut backup)
                .unwrap();
            assert_eq!(canvas, [105, 10, 15, 255]);
            plan.dispose_into(&mut canvas, &backup).unwrap();
            assert_eq!(
                canvas,
                if disposal == DisposalMode::RestorePrevious {
                    [10, 20, 30, 255]
                } else {
                    [0; 4]
                }
            );
        }
    }

    /// 构造四帧、含前一帧引用与会话清理配置的负载。
    ///
    /// # 参数
    /// - `index_keyframes`: 是否在编码时写入关键帧索引。
    ///
    /// # 返回值
    /// 返回编码后的负载字节。
    fn session_payload(index_keyframes: bool) -> alloc::vec::Vec<u8> {
        let sequence = FrameSequence::new(4, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(2)
            .unwrap();
        let surface =
            SurfaceDescriptor::new(2, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let codings = [CodingRecord::RAW];
        let groups = [
            UnitGroupRecord::new(0, 0..2).unwrap(),
            UnitGroupRecord::new(0, 2..3)
                .unwrap()
                .with_tiles(1, 1)
                .with_selection(crate::image::GroupSelection::List(1))
                .with_reference(ReferenceMode::Previous),
            UnitGroupRecord::new(0, 3..5).unwrap(),
        ];
        let mut index = [0; 4];
        UnitSelectionEncoding::List
            .encode_into(2, &[1], &mut index)
            .unwrap();
        let compositions = [FrameCompositionOverride::new(
            1,
            FrameComposition::new(BlendMode::Replace, DisposalMode::Clear),
        )];
        let asset = FramesAsset::from_records(
            sequence,
            surface,
            &codings,
            &groups,
            &[1, 1, 0, 1],
            &index,
            &[1, 2, 9, 3, 4],
        )
        .unwrap()
        .with_composition(&compositions)
        .unwrap();
        if index_keyframes {
            asset.with_keyframes(&[0, 3]).unwrap().encode().unwrap()
        } else {
            asset.encode().unwrap()
        }
    }

    /// 验证会话依次播放、清理以及有界的随机访问行为。
    #[test]
    fn session_sequences_disposal_and_bounded_random_access() {
        for index_keyframes in [false, true] {
            let bytes = session_payload(index_keyframes);
            let frames = FramesView::open(&bytes, &PayloadLimits::HOST).unwrap();
            assert_eq!(frames.recovery_frame(2), Some(0));
            assert_eq!(frames.recovery_frame(3), Some(3));
            assert_eq!(frames.recovery_frame(4), None);

            let mut slots = [None];
            let mut canvas = [0xad; 2];
            let mut workspace = [0; 2];
            let mut session = frames
                .test_session(
                    SurfaceRequirements::new(),
                    PayloadLimits::HOST,
                    &mut slots,
                    &mut canvas,
                    &mut workspace,
                    &mut [],
                )
                .unwrap();

            assert_eq!(session.current_frame(), None);
            assert_eq!(session.group_workspace_len(), 1);
            assert_eq!(session.backup_requirements().byte_len(), 0);
            assert_eq!(
                session.present(0).unwrap().plane(0).unwrap().bytes(),
                &[1, 2]
            );
            assert_eq!(session.current_frame(), Some(0));
            assert_eq!(
                session.present(1).unwrap().plane(0).unwrap().bytes(),
                &[1, 9]
            );
            assert_eq!(
                session.present(2).unwrap().plane(0).unwrap().bytes(),
                &[1, 0]
            );
            assert_eq!(
                session.present(3).unwrap().plane(0).unwrap().bytes(),
                &[3, 4]
            );

            assert_eq!(
                session.present(1).unwrap().plane(0).unwrap().bytes(),
                &[1, 9]
            );
            assert_eq!(
                session.present(1).unwrap().plane(0).unwrap().bytes(),
                &[1, 9]
            );
            session.reset();
            assert_eq!(session.current_frame(), None);
            assert_eq!(
                session.present(2).unwrap().plane(0).unwrap().bytes(),
                &[1, 0]
            );
        }
    }

    /// 验证回放计划报告精确的可复用存储需求并能成功绑定。
    #[test]
    fn playback_plan_reports_exact_reusable_storage_and_binds_it() {
        let bytes = session_payload(false);
        let frames = FramesView::open(&bytes, &PayloadLimits::HOST).unwrap();
        assert_eq!(frames.group_workspace_len(), 1);
        let mut planning_slots = [None];
        let plan = frames
            .playback_plan(
                SurfaceRequirements::new()
                    .with_base_alignment(crate::ByteAlignment::new(2).unwrap()),
                PayloadLimits::HOST,
                &mut planning_slots,
            )
            .unwrap();

        assert_eq!(plan.group_workspace_len(), 1);
        assert_eq!(plan.canvas_requirements().byte_len(), 2);
        assert_eq!(plan.canvas_requirements().base_alignment(), 2);
        assert_eq!(plan.workspace_requirements().byte_len(), 2);
        assert_eq!(plan.backup_requirements().byte_len(), 0);

        let mut slots = [None];
        let mut canvas = [0xad; 2];
        let mut workspace = [0; 2];
        let mut session = plan
            .bind(PlaybackStorage {
                groups: &mut slots,
                canvas: &mut canvas,
                workspace: &mut workspace,
                backup: &mut [],
            })
            .unwrap();
        assert_eq!(
            session.present(1).unwrap().plane(0).unwrap().bytes(),
            &[1, 9]
        );
    }

    /// 验证回放计划会把恢复前一帧所需的备份缓冲计入需求。
    #[test]
    fn playback_plan_includes_restore_previous_backup() {
        let bytes = composed_payload(DisposalMode::RestorePrevious);
        let frames = FramesView::open(&bytes, &PayloadLimits::HOST).unwrap();
        let mut planning_slots = [None];
        let plan = frames
            .playback_plan(
                SurfaceRequirements::new()
                    .with_base_alignment(crate::ByteAlignment::new(4).unwrap()),
                PayloadLimits::HOST,
                &mut planning_slots,
            )
            .unwrap();

        assert_eq!(plan.canvas_requirements().byte_len(), 4);
        assert_eq!(plan.backup_requirements(), plan.canvas_requirements());
        let mut slots = [None];
        let mut canvas = [0xad; 4];
        let mut workspace = [0; 4];
        let mut short_backup = [0; 3];
        assert!(matches!(
            plan.bind(PlaybackStorage {
                groups: &mut slots,
                canvas: &mut canvas,
                workspace: &mut workspace,
                backup: &mut short_backup,
            }),
            Err(FrameDecodeError::Backup(BufferRequirementError::TooSmall {
                needed: 4,
                available: 3,
            }))
        ));
        assert_eq!(canvas, [0xad; 4]);
    }

    /// 验证回放契约覆盖画布、工作区、备份以及编码输入的缓存与对齐要求。
    #[test]
    fn playback_contract_covers_canvas_workspace_backup_and_encoded_input() {
        let bytes = composed_payload(DisposalMode::RestorePrevious);
        let frames = FramesView::open(&bytes, &PayloadLimits::HOST).unwrap();
        let request = DecodeRequest::new(
            SurfaceRequirements::new()
                .with_base_alignment(crate::ByteAlignment::new(64).unwrap())
                .with_stride_multiple(64),
        )
        .with_input(crate::image::MemoryPlacement::Flash)
        .with_output(crate::image::MemoryPlacement::SharedNoncoherent)
        .with_workspace(crate::image::MemoryPlacement::SharedCoherent)
        .with_workspace_alignment(crate::ByteAlignment::new(64).unwrap());
        let mut planning_slots = [None];
        let plan = frames
            .playback_plan_for(request, PayloadLimits::HOST, &mut planning_slots)
            .unwrap();

        assert_eq!(plan.request(), request);
        assert_eq!(plan.input_sync(), CacheSync::None);
        assert_eq!(plan.output_sync(), CacheSync::CleanAfterWrite);
        assert_eq!(plan.canvas_requirements().base_alignment(), 64);
        assert_eq!(plan.workspace_requirements().base_alignment(), 64);
        assert_eq!(plan.backup_requirements().base_alignment(), 64);
        assert_eq!(plan.input_alignment(), 1);
        assert!(plan.input_addresses_are_aligned());

        let mut slots = [None];
        let mut canvas = Aligned([0xad; 64]);
        let mut workspace = Aligned([0; 64]);
        let mut backup = Aligned([0; 64]);
        let mut session = plan
            .bind(PlaybackStorage {
                groups: &mut slots,
                canvas: &mut canvas.0,
                workspace: &mut workspace.0,
                backup: &mut backup.0,
            })
            .unwrap();
        assert_eq!(session.request(), request);
        assert_eq!(session.output_sync(), CacheSync::CleanAfterWrite);
        assert_eq!(
            session.present(1).unwrap().plane(0).unwrap().row(0),
            Ok(Some(&[105, 10, 15, 255][..]))
        );

        assert_eq!(
            frames
                .playback_plan_for(
                    DecodeRequest::default()
                        .with_execution(crate::image::DecodeExecution::DirectUpload),
                    PayloadLimits::HOST,
                    &mut [],
                )
                .unwrap_err(),
            FrameDecodeError::Request(DecodeRequestError::UnsupportedExecution(
                crate::image::DecodeExecution::DirectUpload
            ))
        );
    }

    /// 验证规划与绑定阶段的各类失败都会在修改画布前被拒绝。
    #[test]
    fn planning_and_binding_reject_every_failure_before_mutating_canvas() {
        let bytes = session_payload(false);
        let frames = FramesView::open(&bytes, &PayloadLimits::HOST).unwrap();
        let mut no_slots = [];
        let mut canvas = [0xad; 2];
        let mut workspace = [0; 2];
        assert!(matches!(
            frames.test_session(
                SurfaceRequirements::new(),
                PayloadLimits::HOST,
                &mut no_slots,
                &mut canvas,
                &mut workspace,
                &mut [],
            ),
            Err(FrameDecodeError::GroupWorkspaceTooSmall {
                needed: 1,
                available: 0,
            })
        ));
        assert_eq!(canvas, [0xad; 2]);

        let mut slots = [None];
        let mut canvas = [0xad; 2];
        let mut short_workspace = [0; 1];
        assert!(matches!(
            frames.test_session(
                SurfaceRequirements::new(),
                PayloadLimits::HOST,
                &mut slots,
                &mut canvas,
                &mut short_workspace,
                &mut [],
            ),
            Err(FrameDecodeError::Workspace(
                BufferRequirementError::TooSmall {
                    needed: 2,
                    available: 1,
                }
            ))
        ));
        assert_eq!(canvas, [0xad; 2]);

        let mut slots = [None];
        let mut canvas = [0xad; 2];
        let mut workspace = [0; 2];
        assert!(
            frames
                .test_session(
                    SurfaceRequirements::new(),
                    PayloadLimits::HOST.with_max_raster_work(0),
                    &mut slots,
                    &mut canvas,
                    &mut workspace,
                    &mut [],
                )
                .is_err()
        );
        assert_eq!(canvas, [0xad; 2]);

        let bytes = composed_payload(DisposalMode::RestorePrevious);
        let frames = FramesView::open(&bytes, &PayloadLimits::HOST).unwrap();
        let mut slots = [None];
        let mut canvas = [0xad; 4];
        let mut workspace = [0; 4];
        let mut short_backup = [0; 3];
        assert!(matches!(
            frames.test_session(
                SurfaceRequirements::new(),
                PayloadLimits::HOST,
                &mut slots,
                &mut canvas,
                &mut workspace,
                &mut short_backup,
            ),
            Err(FrameDecodeError::Backup(BufferRequirementError::TooSmall {
                needed: 4,
                available: 3,
            }))
        ));
        assert_eq!(canvas, [0xad; 4]);
    }

    /// 验证会话能重建链式帧增量单元，并在数据损坏时报错且不污染画布。
    #[test]
    fn session_reconstructs_chained_frame_delta_units() {
        let codec = crate::coding::FrameDelta::new();
        let root = [250, 2];
        let next = [5, 2];
        let last = [5, 9];
        let mut first_delta = [0; 4];
        let first_len = codec.encode_into(&root, &next, &mut first_delta).unwrap();
        let mut second_delta = [0; 4];
        let second_len = codec.encode_into(&next, &last, &mut second_delta).unwrap();
        let mut data = alloc::vec::Vec::from(root);
        data.extend_from_slice(&first_delta[..first_len]);
        data.extend_from_slice(&second_delta[..second_len]);
        let first_end = root.len() as u32 + first_len as u32;
        let groups = [
            UnitGroupRecord::new(0, 0..root.len() as u32).unwrap(),
            UnitGroupRecord::new(1, root.len() as u32..first_end)
                .unwrap()
                .with_reference(ReferenceMode::Previous),
            UnitGroupRecord::new(1, first_end..data.len() as u32)
                .unwrap()
                .with_reference(ReferenceMode::Previous),
        ];
        let sequence = FrameSequence::new(3, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(2)
            .unwrap();
        let surface =
            SurfaceDescriptor::new(2, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let codings = [CodingRecord::RAW, codec.record()];
        let bytes =
            FramesAsset::from_records(sequence, surface, &codings, &groups, &[1, 1, 1], &[], &data)
                .unwrap()
                .encode()
                .unwrap();
        let frames = FramesView::open(&bytes, &PayloadLimits::HOST).unwrap();
        let data_offset = frames
            .media()
            .section(crate::media::MediaSectionKind::DATA)
            .unwrap()
            .descriptor()
            .offset() as usize;
        let mut slots = [None];
        let mut canvas = [0xad; 2];
        let mut workspace = [0; 2];
        {
            let mut session = frames
                .test_session(
                    SurfaceRequirements::new(),
                    PayloadLimits::HOST,
                    &mut slots,
                    &mut canvas,
                    &mut workspace,
                    &mut [],
                )
                .unwrap();
            assert_eq!(session.present(0).unwrap().plane(0).unwrap().bytes(), &root);
            assert_eq!(session.present(1).unwrap().plane(0).unwrap().bytes(), &next);
            assert_eq!(session.present(2).unwrap().plane(0).unwrap().bytes(), &last);
            session.reset();
            assert_eq!(session.present(2).unwrap().plane(0).unwrap().bytes(), &last);
        }

        let mut corrupted = bytes.clone();
        corrupted[data_offset + data.len() - 1] ^= 1;
        let frames = FramesView::open(&corrupted, &PayloadLimits::HOST).unwrap();
        canvas = [0xad; 2];
        assert!(matches!(
            frames.test_session(
                SurfaceRequirements::new(),
                PayloadLimits::HOST,
                &mut slots,
                &mut canvas,
                &mut workspace,
                &mut [],
            ),
            Err(FrameDecodeError::Frames(FramesError::Media(
                crate::media::MediaPayloadError::DataCrcMismatch { .. }
            )))
        ));
        assert_eq!(canvas, [0xad; 2]);
    }
}
