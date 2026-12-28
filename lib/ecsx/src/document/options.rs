#[cfg(test)]
use super::RawChunkPolicy;
use crate::extension::SourcePolicy;
use crate::{PayloadLimits, TrailingBytesPolicy};

/// 编码后文档布局的选择策略。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum LayoutPolicy {
    /// 保留当前布局，直到编辑操作需要 CHUNK 表示。
    #[default]
    PreserveOrPromote,
    /// 选择能够无损表示该文档的最小布局。
    SmallestRepresentable,
    /// 强制使用无损的 FLAT 表示。
    ForceFlat,
    /// 强制使用 CHUNK 表示。
    ForceChunk,
}

/// 控制带校验的文档编码行为的选项。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EncodeOptions {
    layout_policy: LayoutPolicy,
}

impl EncodeOptions {
    /// 创建采用默认布局策略的编码选项。
    ///
    /// # 返回值
    /// 布局策略为 `LayoutPolicy::PreserveOrPromote` 的编码选项。
    pub const fn new() -> Self {
        Self {
            layout_policy: LayoutPolicy::PreserveOrPromote,
        }
    }

    /// 设置布局策略并返回更新后的选项。
    ///
    /// # 参数
    /// - `policy`: 要采用的编码布局策略。
    ///
    /// # 返回值
    /// 采用新布局策略的选项。
    pub const fn with_layout_policy(mut self, policy: LayoutPolicy) -> Self {
        self.layout_policy = policy;
        self
    }

    /// 返回当前选定的布局策略。
    ///
    /// # 返回值
    /// 选项当前保存的布局策略。
    pub const fn layout_policy(&self) -> LayoutPolicy {
        self.layout_policy
    }
}

impl Default for EncodeOptions {
    /// 返回与 `EncodeOptions::new` 相同的默认选项。
    ///
    /// # 返回值
    /// 采用默认布局策略的编码选项。
    fn default() -> Self {
        Self::new()
    }
}

/// 打开文档时使用的资源上限与能力授权。
///
/// 源策略从末尾向前查找，因此后出现的重复项优先。策略切片在打开后不会被保留；
/// 求值得到的能力会复制到对应的文档节点中。负载上限会复制进文档，供后续类型化
/// 访问与编辑使用。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpenOptions<'p> {
    payload_limits: PayloadLimits,
    source_policies: &'p [SourcePolicy],
    max_chunks: u16,
    trailing_bytes: TrailingBytesPolicy,
}

impl<'p> OpenOptions<'p> {
    /// 嵌入式配置默认允许的最大 chunk 数量。
    pub const DEFAULT_MAX_CHUNKS: u16 = 256;
    /// 宿主侧工具配置允许的最大 chunk 数量。
    pub const HOST_MAX_CHUNKS: u16 = 4_096;

    /// 创建采用嵌入式默认上限与拒绝尾随字节策略的打开选项。
    ///
    /// # 返回值
    /// 最大 chunk 数为 `DEFAULT_MAX_CHUNKS`、负载上限为 `PayloadLimits::EMBEDDED`、
    /// 无源策略的打开选项。
    pub const fn new() -> Self {
        Self {
            max_chunks: Self::DEFAULT_MAX_CHUNKS,
            payload_limits: PayloadLimits::EMBEDDED,
            trailing_bytes: TrailingBytesPolicy::Reject,
            source_policies: &[],
        }
    }

    /// 为宿主侧工具创建显式放宽的资源上限配置。
    ///
    /// # 返回值
    /// 最大 chunk 数为 `HOST_MAX_CHUNKS`、负载上限为 `PayloadLimits::HOST`、
    /// 无源策略的打开选项。
    pub const fn host_tools() -> Self {
        Self {
            max_chunks: Self::HOST_MAX_CHUNKS,
            payload_limits: PayloadLimits::HOST,
            trailing_bytes: TrailingBytesPolicy::Reject,
            source_policies: &[],
        }
    }

    /// 设置最大 chunk 数量并返回更新后的选项。
    ///
    /// # 参数
    /// - `max_chunks`: 允许物化的 chunk 数量上限。
    ///
    /// # 返回值
    /// 采用新上限的打开选项。
    pub const fn with_max_chunks(mut self, max_chunks: u16) -> Self {
        self.max_chunks = max_chunks;
        self
    }

    /// 返回当前最大 chunk 数量上限。
    ///
    /// # 返回值
    /// 选项保存的 chunk 数量上限。
    pub const fn max_chunks(&self) -> u16 {
        self.max_chunks
    }

    /// 设置负载上限并返回更新后的选项。
    ///
    /// # 参数
    /// - `limits`: 打开与后续访问/编辑时采用的负载上限。
    ///
    /// # 返回值
    /// 采用新负载上限的打开选项。
    pub const fn with_payload_limits(mut self, limits: PayloadLimits) -> Self {
        self.payload_limits = limits;
        self
    }

    /// 返回当前负载上限。
    ///
    /// # 返回值
    /// 选项保存的负载上限。
    pub const fn payload_limits(&self) -> PayloadLimits {
        self.payload_limits
    }

    /// 选择是否保留逻辑 MIRX 边界之后的字节。
    ///
    /// 被保留的尾随字节会使文档保持只读，直到调用
    /// [`Document::discard_trailing_bytes`](super::Document::discard_trailing_bytes)。
    pub const fn with_trailing_bytes(mut self, policy: TrailingBytesPolicy) -> Self {
        self.trailing_bytes = policy;
        self
    }

    /// 返回选定的尾随字节策略。
    pub const fn trailing_bytes_policy(&self) -> TrailingBytesPolicy {
        self.trailing_bytes
    }

    /// 设置用于判定已打开源 chunk 能力的有序策略列表。
    ///
    /// 按当前容器语义，
    /// [`ReservedFlags::Preserve`](crate::extension::ReservedFlags::Preserve)
    /// 授予保留位保持能力，
    /// [`ReservedFlags::Normalize`](crate::extension::ReservedFlags::Normalize)
    /// 清除这些位并把文档标记为脏。默认的拒绝策略保持已打开位不变，且不授予保留能力。
    pub const fn with_source_policies(mut self, policies: &'p [SourcePolicy]) -> Self {
        self.source_policies = policies;
        self
    }

    /// 返回当前配置的源策略切片。
    ///
    /// # 返回值
    /// 借用的源策略切片，未配置时为空切片。
    pub const fn source_policies(&self) -> &'p [SourcePolicy] {
        self.source_policies
    }
}

impl Default for OpenOptions<'_> {
    /// 返回与 `OpenOptions::new` 相同的默认选项。
    ///
    /// # 返回值
    /// 采用嵌入式默认配置的打开选项。
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use core::mem::size_of;

    use super::*;
    use crate::document::{CriticalAssumption, RelocationAssumption, ReservedBitsPolicy};

    /// 验证编码选项可在常量上下文中构造，且不会隐式改写布局策略。
    #[test]
    fn encode_options_are_const_and_keep_layout_policy_explicit() {
        const DEFAULT: EncodeOptions = EncodeOptions::new();
        const FORCED: EncodeOptions =
            EncodeOptions::new().with_layout_policy(LayoutPolicy::ForceChunk);

        assert_eq!(DEFAULT.layout_policy(), LayoutPolicy::PreserveOrPromote);
        assert_eq!(EncodeOptions::default(), DEFAULT);
        assert_eq!(FORCED.layout_policy(), LayoutPolicy::ForceChunk);
    }

    /// 测试用的 META chunk 源策略：假定可重定位、语义已知并保留保留位。
    const POLICY: SourcePolicy = SourcePolicy::new(
        crate::ChunkType::META,
        RawChunkPolicy {
            relocation: RelocationAssumption::AssumeRelocatable,
            critical_semantics: CriticalAssumption::AssumeCriticalUnderstood,
            reserved_flag_bits: ReservedBitsPolicy::Preserve,
        },
    );

    /// 验证默认与宿主配置的取值明确，且都能在常量上下文中构造。
    #[test]
    fn default_and_host_profiles_are_explicit_and_const_constructible() {
        const DEFAULT: OpenOptions<'static> = OpenOptions::new();
        const HOST: OpenOptions<'static> = OpenOptions::host_tools();

        assert_eq!(DEFAULT.max_chunks(), 256);
        assert_eq!(DEFAULT.payload_limits(), PayloadLimits::EMBEDDED);
        assert_eq!(DEFAULT.trailing_bytes_policy(), TrailingBytesPolicy::Reject);
        assert!(DEFAULT.source_policies().is_empty());
        assert_eq!(OpenOptions::default(), DEFAULT);

        assert_eq!(HOST.max_chunks(), 4_096);
        assert_eq!(HOST.payload_limits(), PayloadLimits::HOST);
        assert_eq!(HOST.trailing_bytes_policy(), TrailingBytesPolicy::Reject);
        assert!(HOST.source_policies().is_empty());
    }

    /// 验证各构造器在不分配内存的前提下保留借用的策略切片和结构体大小上限。
    #[test]
    fn builders_retain_the_borrowed_policy_slice_without_allocation() {
        const POLICIES: [SourcePolicy; 1] = [POLICY];
        const OPTIONS: OpenOptions<'static> = OpenOptions::new()
            .with_max_chunks(17)
            .with_payload_limits(PayloadLimits::HOST)
            .with_trailing_bytes(TrailingBytesPolicy::Preserve)
            .with_source_policies(&POLICIES);

        assert_eq!(OPTIONS.max_chunks(), 17);
        assert_eq!(OPTIONS.payload_limits(), PayloadLimits::HOST);
        assert_eq!(
            OPTIONS.trailing_bytes_policy(),
            TrailingBytesPolicy::Preserve
        );
        assert_eq!(OPTIONS.source_policies(), &POLICIES);
        assert_eq!(OPTIONS.source_policies().as_ptr(), POLICIES.as_ptr());
        assert!(size_of::<SourcePolicy>() <= 8);
        // 覆盖内联媒体限制、定位字形与 64 位光栅工作预算。
        #[cfg(target_pointer_width = "32")]
        assert!(size_of::<OpenOptions<'_>>() <= 88);
        #[cfg(target_pointer_width = "64")]
        assert!(size_of::<OpenOptions<'_>>() <= 120);
    }
}
