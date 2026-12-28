use crate::wire::{read_u16_le, read_u32_le, write_u16_le, write_u32_le};

/// FRAMES 序列记录在 `MediaSectionKind::SEQUENCE` 区段中的规范字节长度。
pub(crate) const FRAME_SEQUENCE_RECORD_LEN: usize = 20;
/// 序列允许的最大时间刻度频率（Hz）。
const MAX_TIMESCALE_HZ: u32 = 1_000_000;

/// 解码后的样本如何与当前呈现画布组合。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum BlendMode {
    /// 替换每一个被选中的样本。
    #[default]
    Replace = 0,
    /// 将选中的样本合成到当前画布之上。
    SourceOver = 1,
}

impl BlendMode {
    /// 将线格式字节值解析为混合模式，未知值返回 `UnknownBlendMode`。
    pub(super) fn open(value: u8) -> Result<Self, FrameSequenceError> {
        match value {
            0 => Ok(Self::Replace),
            1 => Ok(Self::SourceOver),
            _ => Err(FrameSequenceError::UnknownBlendMode(value)),
        }
    }
}

/// 更新后的呈现区域在持续时长结束后如何处理。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum DisposalMode {
    /// 保留当前呈现画布作为下一帧的起始状态。
    #[default]
    Keep = 0,
    /// 在解码下一帧前清除呈现区域。
    Clear = 1,
    /// 恢复应用本帧之前捕获的画布状态。
    RestorePrevious = 2,
}

impl DisposalMode {
    /// 将线格式字节值解析为处置模式，未知值返回 `UnknownDisposalMode`。
    pub(super) fn open(value: u8) -> Result<Self, FrameSequenceError> {
        match value {
            0 => Ok(Self::Keep),
            1 => Ok(Self::Clear),
            2 => Ok(Self::RestorePrevious),
            _ => Err(FrameSequenceError::UnknownDisposalMode(value)),
        }
    }
}

/// 一条 FRAMES 时间线共享的时间、组合与寻址约束。
///
/// 逐帧区段只存储与这些默认值不同的值。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameSequence {
    frame_count: u32,
    timescale_hz: u32,
    default_duration_ticks: u32,
    play_count: u32,
    max_delta_frames: u16,
    default_blend: BlendMode,
    default_disposal: DisposalMode,
}

impl FrameSequence {
    /// 创建并校验共享序列状态。
    ///
    /// 默认播放次数为 0（无限循环）、最大增量帧数为 0，默认混合与处置模式分别为
    /// `BlendMode::Replace` 与 `DisposalMode::Keep`。
    ///
    /// # 错误
    /// 帧数为零、时间刻度越界、默认时长为零或增量上限不合法时返回
    /// `FrameSequenceError`。
    pub fn new(
        frame_count: u32,
        timescale_hz: u32,
        default_duration_ticks: u32,
    ) -> Result<Self, FrameSequenceError> {
        let sequence = Self {
            frame_count,
            timescale_hz,
            default_duration_ticks,
            play_count: 0,
            max_delta_frames: 0,
            default_blend: BlendMode::Replace,
            default_disposal: DisposalMode::Keep,
        };
        sequence.validate()?;
        Ok(sequence)
    }

    /// 返回序列中的帧数。
    pub const fn frame_count(self) -> u32 {
        self.frame_count
    }

    /// 返回时间刻度的频率（Hz）。
    pub const fn timescale_hz(self) -> u32 {
        self.timescale_hz
    }

    /// 返回每帧默认持续时长（以 tick 计）。
    pub const fn default_duration_ticks(self) -> u32 {
        self.default_duration_ticks
    }

    /// 零表示无限重复；非零值为总播放次数。
    pub const fn play_count(self) -> u32 {
        self.play_count
    }

    /// 两个可独立恢复帧之间允许的最大依赖帧数。
    pub const fn max_delta_frames(self) -> u16 {
        self.max_delta_frames
    }

    /// 返回默认混合模式。
    pub const fn default_blend(self) -> BlendMode {
        self.default_blend
    }

    /// 返回默认处置模式。
    pub const fn default_disposal(self) -> DisposalMode {
        self.default_disposal
    }

    /// 设置总播放次数（0 表示无限循环）并返回自身。
    pub const fn with_play_count(mut self, play_count: u32) -> Self {
        self.play_count = play_count;
        self
    }

    /// 设置最大连续增量帧数并返回自身。
    ///
    /// # 错误
    /// 设置后重新校验，若上限不小于帧数则返回 `InvalidDeltaBound`。
    pub fn with_max_delta_frames(
        mut self,
        max_delta_frames: u16,
    ) -> Result<Self, FrameSequenceError> {
        self.max_delta_frames = max_delta_frames;
        self.validate()?;
        Ok(self)
    }

    /// 同时设置默认混合模式与默认处置模式并返回自身。
    pub const fn with_default_composition(
        mut self,
        blend: BlendMode,
        disposal: DisposalMode,
    ) -> Self {
        self.default_blend = blend;
        self.default_disposal = disposal;
        self
    }

    /// 读取一个完整规范记录，不要求存储对齐。
    pub(super) fn open(bytes: &[u8]) -> Result<Self, FrameSequenceError> {
        let bytes =
            bytes
                .get(..FRAME_SEQUENCE_RECORD_LEN)
                .ok_or(FrameSequenceError::Truncated {
                    needed: FRAME_SEQUENCE_RECORD_LEN,
                    available: bytes.len(),
                })?;
        let sequence = Self {
            frame_count: read_u32_le(bytes, 0).expect("validated sequence record"),
            timescale_hz: read_u32_le(bytes, 4).expect("validated sequence record"),
            default_duration_ticks: read_u32_le(bytes, 8).expect("validated sequence record"),
            play_count: read_u32_le(bytes, 12).expect("validated sequence record"),
            max_delta_frames: read_u16_le(bytes, 16).expect("validated sequence record"),
            default_blend: BlendMode::open(bytes[18])?,
            default_disposal: DisposalMode::open(bytes[19])?,
        };
        sequence.validate()?;
        Ok(sequence)
    }

    /// 将序列状态编码为固定长度的规范记录字节数组。
    pub(super) fn encode_record(self) -> [u8; FRAME_SEQUENCE_RECORD_LEN] {
        let mut bytes = [0; FRAME_SEQUENCE_RECORD_LEN];
        write_u32_le(&mut bytes, 0, self.frame_count);
        write_u32_le(&mut bytes, 4, self.timescale_hz);
        write_u32_le(&mut bytes, 8, self.default_duration_ticks);
        write_u32_le(&mut bytes, 12, self.play_count);
        write_u16_le(&mut bytes, 16, self.max_delta_frames);
        bytes[18] = self.default_blend as u8;
        bytes[19] = self.default_disposal as u8;
        bytes
    }

    /// 校验帧数、时间刻度、默认时长与增量上限；任意一项不合法时返回错误。
    fn validate(self) -> Result<(), FrameSequenceError> {
        if self.frame_count == 0 {
            return Err(FrameSequenceError::Empty);
        }
        if !(1..=MAX_TIMESCALE_HZ).contains(&self.timescale_hz) {
            return Err(FrameSequenceError::InvalidTimescale(self.timescale_hz));
        }
        if self.default_duration_ticks == 0 {
            return Err(FrameSequenceError::ZeroDefaultDuration);
        }
        if u32::from(self.max_delta_frames) >= self.frame_count {
            return Err(FrameSequenceError::InvalidDeltaBound {
                frame_count: self.frame_count,
                max_delta_frames: self.max_delta_frames,
            });
        }
        Ok(())
    }
}

/// 构造或读取共享 FRAMES 序列状态时发生的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FrameSequenceError {
    Truncated {
        needed: usize,
        available: usize,
    },
    Empty,
    InvalidTimescale(u32),
    ZeroDefaultDuration,
    InvalidDeltaBound {
        frame_count: u32,
        max_delta_frames: u16,
    },
    UnknownBlendMode(u8),
    UnknownDisposalMode(u8),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证规范记录往返后保留全部共享状态字段。
    #[test]
    fn canonical_record_roundtrips_all_shared_state() {
        let sequence = FrameSequence::new(300, 1_000, 40)
            .unwrap()
            .with_play_count(3)
            .with_max_delta_frames(15)
            .unwrap()
            .with_default_composition(BlendMode::SourceOver, DisposalMode::Clear);
        let bytes = sequence.encode_record();
        assert_eq!(bytes.len(), FRAME_SEQUENCE_RECORD_LEN);
        assert_eq!(FrameSequence::open(&bytes), Ok(sequence));
        assert_eq!(sequence.frame_count(), 300);
        assert_eq!(sequence.timescale_hz(), 1_000);
        assert_eq!(sequence.default_duration_ticks(), 40);
        assert_eq!(sequence.play_count(), 3);
        assert_eq!(sequence.max_delta_frames(), 15);
        assert_eq!(sequence.default_blend(), BlendMode::SourceOver);
        assert_eq!(sequence.default_disposal(), DisposalMode::Clear);
    }

    /// 验证非法帧数、时间刻度、默认时长与增量上限在写出前被拒绍。
    #[test]
    fn invalid_values_are_rejected_before_emission() {
        assert_eq!(FrameSequence::new(0, 1, 1), Err(FrameSequenceError::Empty));
        assert_eq!(
            FrameSequence::new(1, 0, 1),
            Err(FrameSequenceError::InvalidTimescale(0))
        );
        assert_eq!(
            FrameSequence::new(1, 1, 0),
            Err(FrameSequenceError::ZeroDefaultDuration)
        );
        assert_eq!(
            FrameSequence::new(2, 1, 1)
                .unwrap()
                .with_max_delta_frames(2),
            Err(FrameSequenceError::InvalidDeltaBound {
                frame_count: 2,
                max_delta_frames: 2,
            })
        );
    }

    /// 验证未知混合/处置模式与截断记录都会被拒绍。
    #[test]
    fn unknown_composition_and_truncation_are_rejected() {
        let bytes = FrameSequence::new(2, 60, 1).unwrap().encode_record();
        for end in 0..FRAME_SEQUENCE_RECORD_LEN {
            assert_eq!(
                FrameSequence::open(&bytes[..end]),
                Err(FrameSequenceError::Truncated {
                    needed: FRAME_SEQUENCE_RECORD_LEN,
                    available: end,
                })
            );
        }
        let mut unknown = bytes;
        unknown[18] = 9;
        assert_eq!(
            FrameSequence::open(&unknown),
            Err(FrameSequenceError::UnknownBlendMode(9))
        );
        unknown = bytes;
        unknown[19] = 9;
        assert_eq!(
            FrameSequence::open(&unknown),
            Err(FrameSequenceError::UnknownDisposalMode(9))
        );
    }
}
