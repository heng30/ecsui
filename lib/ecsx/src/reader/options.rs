use super::PayloadLimits;

/// MIRX 逻辑文件边界之后字节的处理策略。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TrailingBytesPolicy {
    #[default]
    Reject,
    Preserve,
}

/// 打开 MIRX 源缓冲区时应用的限制与保留策略。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadOptions {
    max_chunks: u16,
    payload_limits: PayloadLimits,
    trailing_bytes: TrailingBytesPolicy,
}

impl ReadOptions {
    /// 未显式配置时允许的分块数量上限。
    pub const DEFAULT_MAX_CHUNKS: u16 = 4_096;

    /// 创建默认读取选项：默认分块上限、嵌入式负载上限并拒绝尾随字节。
    pub const fn new() -> Self {
        Self {
            max_chunks: Self::DEFAULT_MAX_CHUNKS,
            payload_limits: PayloadLimits::EMBEDDED,
            trailing_bytes: TrailingBytesPolicy::Reject,
        }
    }

    /// 设置分块数量上限并返回更新后的选项。
    pub const fn with_max_chunks(mut self, max_chunks: u16) -> Self {
        self.max_chunks = max_chunks;
        self
    }

    /// 返回允许的分块数量上限。
    pub const fn max_chunks(&self) -> u16 {
        self.max_chunks
    }

    /// 设置负载预检上限并返回更新后的选项。
    pub const fn with_payload_limits(mut self, limits: PayloadLimits) -> Self {
        self.payload_limits = limits;
        self
    }

    /// 返回当前使用的负载预检上限。
    pub const fn payload_limits(&self) -> PayloadLimits {
        self.payload_limits
    }

    /// 设置尾随字节处理策略并返回更新后的选项。
    pub const fn with_trailing_bytes(mut self, policy: TrailingBytesPolicy) -> Self {
        self.trailing_bytes = policy;
        self
    }

    /// 返回尾随字节处理策略。
    pub const fn trailing_bytes_policy(&self) -> TrailingBytesPolicy {
        self.trailing_bytes
    }
}

impl Default for ReadOptions {
    /// 返回默认读取选项。
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证默认选项使用嵌入式负载上限与默认分块上限。
    #[test]
    fn embedded_payload_limits_are_the_default() {
        let options = ReadOptions::default();
        assert_eq!(options.payload_limits(), PayloadLimits::EMBEDDED);
        assert_eq!(options.max_chunks(), ReadOptions::DEFAULT_MAX_CHUNKS);
        assert_eq!(options.trailing_bytes_policy(), TrailingBytesPolicy::Reject);
    }

    /// 验证负载上限可与结构和尾随字节选项组合设置。
    #[test]
    fn payload_limits_compose_with_structural_options() {
        let custom = PayloadLimits::HOST.with_max_decoded_bytes(512);
        let options = ReadOptions::new()
            .with_max_chunks(7)
            .with_payload_limits(custom)
            .with_trailing_bytes(TrailingBytesPolicy::Preserve);
        assert_eq!(options.max_chunks(), 7);
        assert_eq!(options.payload_limits(), custom);
        assert_eq!(
            options.trailing_bytes_policy(),
            TrailingBytesPolicy::Preserve
        );
    }
}
