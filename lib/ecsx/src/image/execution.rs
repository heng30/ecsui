#![doc = include_str!("../../docs/decode-memory.md")]

use super::SurfaceRequirements;
use crate::ByteAlignment;

/// 编码样本通往其消费者的预期方式。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DecodeExecution {
    /// 将普通样本平面重建到调用方拥有的内存。
    #[default]
    Reconstruct,
    /// 通过计算后端重建到后端可见的表面。
    Compute,
    /// 保留后端原生的压缩布局以便直接上传。
    DirectUpload,
}

/// 缓冲区存放位置以及可访问它的主体。
///
/// 共享内存可能是缓存一致的，也可能需要显式缓存维护。各变体仅编码访问语义，不指定特定分配器、总线、GPU 或固件实现。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum MemoryPlacement {
    /// CPU 可读可写、但不保证设备可见的内存。
    #[default]
    Cpu,
    /// CPU 可读的不可变内存映射存储。
    Flash,
    /// CPU 可读可写、设备可见且缓存一致的内存。
    SharedCoherent,
    /// CPU 可读可写、设备可见且需要缓存维护的内存。
    SharedNoncoherent,
    /// 设备可见但 CPU 无法访问的内存。
    Device,
}

impl MemoryPlacement {
    /// 判断该放置位置是否允许 CPU 读取。
    pub const fn is_cpu_readable(self) -> bool {
        matches!(
            self,
            Self::Cpu | Self::Flash | Self::SharedCoherent | Self::SharedNoncoherent
        )
    }

    /// 判断该放置位置是否允许 CPU 写入。
    pub const fn is_cpu_writable(self) -> bool {
        matches!(
            self,
            Self::Cpu | Self::SharedCoherent | Self::SharedNoncoherent
        )
    }

    /// 判断该放置位置是否对设备可见。
    pub const fn is_device_visible(self) -> bool {
        matches!(
            self,
            Self::SharedCoherent | Self::SharedNoncoherent | Self::Device
        )
    }

    /// 判断该放置位置是否需要显式缓存维护。
    pub const fn requires_explicit_sync(self) -> bool {
        matches!(self, Self::SharedNoncoherent)
    }
}

/// 解码边界处调用方需要履行的缓存操作。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CacheSync {
    #[default]
    None,
    /// 在规划或执行 CPU 读取前使缓存输入失效。
    InvalidateBeforeRead,
    /// 在设备读取前清理解码输出缓存。
    CleanAfterWrite,
}

/// 单次图像解码的执行与内存契约。
///
/// `new` 选择在 CPU 内存中执行 CPU 重建。可选的目标策略通过链式方法配置，而物理输出几何仍由 [`SurfaceRequirements`] 拥有。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecodeRequest {
    requirements: SurfaceRequirements,
    execution: DecodeExecution,
    input: MemoryPlacement,
    output: MemoryPlacement,
    workspace: MemoryPlacement,
    workspace_alignment: ByteAlignment,
}

impl DecodeRequest {
    /// 以给定表面需求创建默认请求：执行 `Reconstruct`、全部缓冲区位于 `Cpu`、工作区对齐为 1。
    pub const fn new(requirements: SurfaceRequirements) -> Self {
        Self {
            requirements,
            execution: DecodeExecution::Reconstruct,
            input: MemoryPlacement::Cpu,
            output: MemoryPlacement::Cpu,
            workspace: MemoryPlacement::Cpu,
            workspace_alignment: ByteAlignment::ONE,
        }
    }

    /// 设置解码执行方式并返回更新后的请求。
    pub const fn with_execution(mut self, execution: DecodeExecution) -> Self {
        self.execution = execution;
        self
    }

    /// 设置表面输出需求并返回更新后的请求。
    pub const fn with_requirements(mut self, requirements: SurfaceRequirements) -> Self {
        self.requirements = requirements;
        self
    }

    /// 设置输入缓冲区放置位置并返回更新后的请求。
    pub const fn with_input(mut self, placement: MemoryPlacement) -> Self {
        self.input = placement;
        self
    }

    /// 设置输出缓冲区放置位置并返回更新后的请求。
    pub const fn with_output(mut self, placement: MemoryPlacement) -> Self {
        self.output = placement;
        self
    }

    /// 设置工作区缓冲区放置位置并返回更新后的请求。
    pub const fn with_workspace(mut self, placement: MemoryPlacement) -> Self {
        self.workspace = placement;
        self
    }

    /// 设置工作区对齐要求并返回更新后的请求。
    pub const fn with_workspace_alignment(mut self, alignment: ByteAlignment) -> Self {
        self.workspace_alignment = alignment;
        self
    }

    /// 返回当前表面输出需求。
    pub const fn requirements(self) -> SurfaceRequirements {
        self.requirements
    }

    /// 返回当前解码执行方式。
    pub const fn execution(self) -> DecodeExecution {
        self.execution
    }

    /// 返回当前输入缓冲区放置位置。
    pub const fn input(self) -> MemoryPlacement {
        self.input
    }

    /// 返回当前输出缓冲区放置位置。
    pub const fn output(self) -> MemoryPlacement {
        self.output
    }

    /// 返回当前工作区缓冲区放置位置。
    pub const fn workspace(self) -> MemoryPlacement {
        self.workspace
    }

    /// 返回当前工作区对齐要求。
    pub const fn workspace_alignment(self) -> ByteAlignment {
        self.workspace_alignment
    }

    /// 此 CPU 解码器读取编码输入前所需的缓存动作。
    pub const fn input_sync(self) -> CacheSync {
        if self.input.requires_explicit_sync() {
            CacheSync::InvalidateBeforeRead
        } else {
            CacheSync::None
        }
    }

    /// 设备消费重建输出前所需的缓存动作。
    pub const fn output_sync(self) -> CacheSync {
        if self.output.requires_explicit_sync() {
            CacheSync::CleanAfterWrite
        } else {
            CacheSync::None
        }
    }

    /// 针对内置 CPU 重建路径校验此请求。
    pub const fn validate_reconstruction(self) -> Result<(), DecodeRequestError> {
        if !matches!(self.execution, DecodeExecution::Reconstruct) {
            return Err(DecodeRequestError::UnsupportedExecution(self.execution));
        }
        if !self.input.is_cpu_readable() {
            return Err(DecodeRequestError::InputNotReadable(self.input));
        }
        if !self.output.is_cpu_writable() {
            return Err(DecodeRequestError::OutputNotWritable(self.output));
        }
        if !self.workspace.is_cpu_writable() {
            return Err(DecodeRequestError::WorkspaceNotWritable(self.workspace));
        }
        Ok(())
    }
}

impl Default for DecodeRequest {
    /// 以默认表面需求创建默认解码请求。
    fn default() -> Self {
        Self::new(SurfaceRequirements::new())
    }
}

/// CPU 解码器收到了不支持的执行方式或缓冲区访问请求。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DecodeRequestError {
    UnsupportedExecution(DecodeExecution),
    InputNotReadable(MemoryPlacement),
    OutputNotWritable(MemoryPlacement),
    WorkspaceNotWritable(MemoryPlacement),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证各放置位置的 CPU 可读、可写、设备可见与显式同步标志符合预期。
    #[test]
    fn placements_expose_access_without_invalid_combinations() {
        assert!(MemoryPlacement::Flash.is_cpu_readable());
        assert!(!MemoryPlacement::Flash.is_cpu_writable());
        assert!(!MemoryPlacement::Flash.is_device_visible());
        assert!(MemoryPlacement::SharedCoherent.is_device_visible());
        assert!(MemoryPlacement::SharedNoncoherent.requires_explicit_sync());
        assert!(!MemoryPlacement::Device.is_cpu_readable());
    }

    /// 验证请求按输入/输出方向报告缓存边界：输入需读前失效，输出需写后清理。
    #[test]
    fn request_reports_directional_cache_boundaries() {
        let request = DecodeRequest::default()
            .with_input(MemoryPlacement::SharedNoncoherent)
            .with_output(MemoryPlacement::SharedNoncoherent);
        assert_eq!(request.input_sync(), CacheSync::InvalidateBeforeRead);
        assert_eq!(request.output_sync(), CacheSync::CleanAfterWrite);
        assert_eq!(request.validate_reconstruction(), Ok(()));
    }

    /// 验证 CPU 重建路径拒绝非重建执行方式、不可读或不可写的缓冲区放置及非法对齐。
    #[test]
    fn reconstruction_rejects_unreachable_buffers_and_other_execution() {
        assert_eq!(
            DecodeRequest::default()
                .with_execution(DecodeExecution::Compute)
                .validate_reconstruction(),
            Err(DecodeRequestError::UnsupportedExecution(
                DecodeExecution::Compute
            ))
        );
        assert_eq!(
            DecodeRequest::default()
                .with_input(MemoryPlacement::Device)
                .validate_reconstruction(),
            Err(DecodeRequestError::InputNotReadable(
                MemoryPlacement::Device
            ))
        );
        assert_eq!(
            DecodeRequest::default()
                .with_output(MemoryPlacement::Flash)
                .validate_reconstruction(),
            Err(DecodeRequestError::OutputNotWritable(
                MemoryPlacement::Flash
            ))
        );
        assert_eq!(
            DecodeRequest::default()
                .with_workspace(MemoryPlacement::Device)
                .validate_reconstruction(),
            Err(DecodeRequestError::WorkspaceNotWritable(
                MemoryPlacement::Device
            ))
        );
        assert!(crate::ByteAlignment::new(3).is_err());
    }
}
