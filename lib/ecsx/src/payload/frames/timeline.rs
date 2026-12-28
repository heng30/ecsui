use super::FramesView;

/// 帧时间线内一个已解析的呈现位置。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FramePosition {
    frame: u32,
    play: u64,
    elapsed_ticks: u32,
}

impl FramePosition {
    /// 返回该位置所在的帧序号。
    pub const fn frame(self) -> u32 {
        self.frame
    }

    /// 此位置之前已完成的播放次数（从 0 起）。
    pub const fn play(self) -> u64 {
        self.play
    }

    /// 返回在当前帧内已流逝的 tick 数。
    pub const fn elapsed_ticks(self) -> u32 {
        self.elapsed_ticks
    }
}

/// 基于规范帧时长与播放次数的零分配时间查询器。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameTimeline<'a> {
    frames: FramesView<'a>,
}

impl<'a> FramesView<'a> {
    /// 构造对该视图帧时长与播放次数的零分配只读时间查询器。
    pub const fn timeline(self) -> FrameTimeline<'a> {
        FrameTimeline { frames: self }
    }
}

impl FrameTimeline<'_> {
    /// 返回时间刻度的频率（Hz）。
    pub const fn timescale_hz(self) -> u32 {
        self.frames.sequence().timescale_hz()
    }

    /// 返回帧数。
    pub const fn frame_count(self) -> u32 {
        self.frames.sequence().frame_count()
    }

    /// 返回总播放次数，0 表示无限循环。
    pub const fn play_count(self) -> u32 {
        self.frames.sequence().play_count()
    }

    /// 返回指定帧的持续时长（以 tick 计）；帧序号越界时返回 `None`。
    pub fn duration_ticks(self, frame: u32) -> Option<u32> {
        if frame >= self.frame_count() {
            return None;
        }
        self.frames.timing().map_or_else(
            || Some(self.frames.sequence().default_duration_ticks()),
            |timing| timing.duration(frame),
        )
    }

    /// 播放完整一遍所有帧的持续时长（以 tick 计）。
    pub fn cycle_duration_ticks(self) -> u64 {
        self.frames.timing().map_or_else(
            || {
                u64::from(self.frame_count())
                    * u64::from(self.frames.sequence().default_duration_ticks())
            },
            |timing| timing.cycle_duration_ticks(),
        )
    }

    /// 有限时间线的总时长；`None` 表示无限重复。
    pub fn total_duration_ticks(self) -> Option<u128> {
        let plays = self.play_count();
        (plays != 0).then(|| u128::from(self.cycle_duration_ticks()) * u128::from(plays))
    }

    /// 在一次绝对 tick 上定位帧位置，无需分配或物化时长表。
    ///
    /// 起点包含在内，有限时间线的终点不包含。无限时间线用 `u64` 保留完整的播放序号。
    pub fn locate(self, elapsed_ticks: u64) -> Option<FramePosition> {
        let cycle_ticks = self.cycle_duration_ticks();
        let play = elapsed_ticks / cycle_ticks;
        if self.play_count() != 0 && play >= u64::from(self.play_count()) {
            return None;
        }
        let within_cycle = elapsed_ticks % cycle_ticks;
        let (frame, elapsed_ticks) = self.frames.timing().map_or_else(
            || {
                let duration = u64::from(self.frames.sequence().default_duration_ticks());
                Some((
                    u32::try_from(within_cycle / duration)
                        .expect("cycle position fits frame ordinal"),
                    (within_cycle % duration) as u32,
                ))
            },
            |timing| timing.locate(within_cycle),
        )?;
        Some(FramePosition {
            frame,
            play,
            elapsed_ticks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::{FrameEncodingSet, FrameSequence, FramesEncoder};
    use crate::{
        PayloadLimits,
        image::{ColorDescription, SampleLayout, SurfaceDescriptor},
    };

    /// 构造一个三帧、非均匀时长且指定播放次数的 FRAMES 负载字节串。
    fn timeline(play_count: u32) -> alloc::vec::Vec<u8> {
        let sequence = FrameSequence::new(3, 1_000, 40)
            .unwrap()
            .with_play_count(play_count);
        let surface =
            SurfaceDescriptor::new(1, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let mut encoder = FramesEncoder::new(sequence, surface)
            .unwrap()
            .with_profiles(FrameEncodingSet::lossless().with_delta(false))
            .unwrap();
        encoder.push_with_duration(&[1], 40).unwrap();
        encoder.push_with_duration(&[2], 75).unwrap();
        encoder.push_with_duration(&[3], 20).unwrap();
        encoder.finish().unwrap().into_payload()
    }

    /// 验证有限且时长可变的时间线采用半开区间划分帧与播放边界。
    #[test]
    fn finite_variable_timeline_uses_half_open_frame_and_play_boundaries() {
        let bytes = timeline(2);
        let timeline = FramesView::open(&bytes, &PayloadLimits::HOST)
            .unwrap()
            .timeline();
        assert_eq!(timeline.timescale_hz(), 1_000);
        assert_eq!(timeline.cycle_duration_ticks(), 135);
        assert_eq!(timeline.total_duration_ticks(), Some(270));
        assert_eq!(
            timeline.locate(0),
            Some(FramePosition {
                frame: 0,
                play: 0,
                elapsed_ticks: 0,
            })
        );
        assert_eq!(timeline.locate(39).unwrap().frame(), 0);
        assert_eq!(
            timeline.locate(40),
            Some(FramePosition {
                frame: 1,
                play: 0,
                elapsed_ticks: 0,
            })
        );
        assert_eq!(timeline.locate(114).unwrap().elapsed_ticks(), 74);
        assert_eq!(timeline.locate(115).unwrap().frame(), 2);
        assert_eq!(timeline.locate(134).unwrap().elapsed_ticks(), 19);
        assert_eq!(
            timeline.locate(135),
            Some(FramePosition {
                frame: 0,
                play: 1,
                elapsed_ticks: 0,
            })
        );
        assert_eq!(timeline.locate(269).unwrap().frame(), 2);
        assert_eq!(timeline.locate(270), None);
    }

    /// 验证无限时间线在极大播放序号下仍能保留完整序号并正确定位。
    #[test]
    fn unbounded_timeline_keeps_large_play_ordinals() {
        let bytes = timeline(0);
        let timeline = FramesView::open(&bytes, &PayloadLimits::HOST)
            .unwrap()
            .timeline();
        assert_eq!(timeline.total_duration_ticks(), None);
        let position = timeline.locate(u64::MAX).unwrap();
        assert_eq!(position.play(), u64::MAX / 135);
        assert_eq!(position.elapsed_ticks(), 65);
        assert_eq!(position.frame(), 1);
    }
}
