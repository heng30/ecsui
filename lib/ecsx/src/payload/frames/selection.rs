use crate::coding::CodingId;

/// 一个已编码帧候选的存储关系。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameStorage {
    /// 无分组或 DATA；保留的画布原样显示。
    Omitted,
    /// 完整且可独立解码的表面覆盖率。
    Keyframe,
    /// 应用到保留画布上的变化区域。
    Sparse,
    /// 应用到保留画布上的前一帧残差。
    Delta,
}

impl FrameStorage {
    /// 判断该存储形式是否可独立解码（仅 `Keyframe` 为真）。
    pub const fn is_independent(self) -> bool {
        matches!(self, Self::Keyframe)
    }

    /// 返回存储形式的稳定优先级，数值越小越优先。
    const fn preference(self) -> u8 {
        match self {
            Self::Keyframe => 0,
            Self::Omitted => 1,
            Self::Sparse => 2,
            Self::Delta => 3,
        }
    }
}

/// 提供给 [`FrameSelector`] 的一个已完成尺寸计算的帧表示。
///
/// `stored_bytes` 是候选的完整增量贡献，包括分组记录、索引、对齐填充、DATA
/// 以及序列中尚未激活的初始化元数据。仅比较编解码器主体是不够的。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameCandidate {
    storage: FrameStorage,
    coding: Option<CodingId>,
    stored_bytes: u64,
    decode_work: u64,
    workspace_bytes: u64,
    lossless: bool,
}

impl FrameCandidate {
    /// 构造一个无存储贡献的省略帧候选（零字节、无损）。
    pub const fn omitted() -> Self {
        Self {
            storage: FrameStorage::Omitted,
            coding: None,
            stored_bytes: 0,
            decode_work: 0,
            workspace_bytes: 0,
            lossless: true,
        }
    }

    /// 构造一个独立关键帧候选，指定编码与完整存储字节数。
    pub const fn keyframe(coding: CodingId, stored_bytes: u64) -> Self {
        Self::new(FrameStorage::Keyframe, coding, stored_bytes)
    }

    /// 构造一个稀疏变化帧候选，指定编码与完整存储字节数。
    pub const fn sparse(coding: CodingId, stored_bytes: u64) -> Self {
        Self::new(FrameStorage::Sparse, coding, stored_bytes)
    }

    /// 构造一个依赖前一帧的增量帧候选，使用 `CodingId::FRAME_DELTA` 编码。
    pub const fn delta(stored_bytes: u64) -> Self {
        Self::new(FrameStorage::Delta, CodingId::FRAME_DELTA, stored_bytes)
    }

    /// 以给定存储形式、编码与存储字节数构造候选，默认解码工作量与工作区为零且无损。
    const fn new(storage: FrameStorage, coding: CodingId, stored_bytes: u64) -> Self {
        Self {
            storage,
            coding: Some(coding),
            stored_bytes,
            decode_work: 0,
            workspace_bytes: 0,
            lossless: true,
        }
    }

    /// 设置解码工作量与所需工作区字节数并返回自身。
    pub const fn with_decode_cost(mut self, work: u64, workspace_bytes: u64) -> Self {
        self.decode_work = work;
        self.workspace_bytes = workspace_bytes;
        self
    }

    /// 将候选标记为有损并返回自身。
    pub const fn lossy(mut self) -> Self {
        self.lossless = false;
        self
    }

    /// 返回候选的存储形式。
    pub const fn storage(self) -> FrameStorage {
        self.storage
    }

    /// 返回候选使用的编码 ID；省略帧为 `None`。
    pub const fn coding(self) -> Option<CodingId> {
        self.coding
    }

    /// 返回候选的完整增量存储字节数。
    pub const fn stored_bytes(self) -> u64 {
        self.stored_bytes
    }

    /// 返回解码工作量。
    pub const fn decode_work(self) -> u64 {
        self.decode_work
    }

    /// 返回解码所需的工作区字节数。
    pub const fn workspace_bytes(self) -> u64 {
        self.workspace_bytes
    }

    /// 判断候选是否为无损表示。
    pub const fn is_lossless(self) -> bool {
        self.lossless
    }

    /// 生成用于比较候选的排序键：存储字节、非独立标记、解码工作量、工作区、存储优先级、编码 ID。
    fn selection_key(self) -> (u64, bool, u64, u64, u8, u16) {
        (
            self.stored_bytes,
            !self.storage.is_independent(),
            self.decode_work,
            self.workspace_bytes,
            self.storage.preference(),
            self.coding.map_or(u16::MAX, CodingId::raw),
        )
    }

    /// 判断自身是否比给定候选更优（排序键更小）。
    fn is_better_than(self, current: Self) -> bool {
        self.selection_key() < current.selection_key()
    }
}

/// 比较候选前施加的资源与恢复约束。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FramePolicy {
    max_delta_frames: u16,
    max_stored_bytes: u64,
    max_decode_work: u64,
    max_workspace_bytes: u64,
    allow_lossy: bool,
}

impl FramePolicy {
    /// 使用最大连续增量帧数创建策略，其余上限默认为无限制且禁止有损。
    pub const fn new(max_delta_frames: u16) -> Self {
        Self {
            max_delta_frames,
            max_stored_bytes: u64::MAX,
            max_decode_work: u64::MAX,
            max_workspace_bytes: u64::MAX,
            allow_lossy: false,
        }
    }

    /// 允许选择有损候选并返回自身。
    pub const fn allow_lossy(mut self) -> Self {
        self.allow_lossy = true;
        self
    }

    /// 设置候选允许的最大存储字节数并返回自身。
    pub const fn with_max_stored_bytes(mut self, bytes: u64) -> Self {
        self.max_stored_bytes = bytes;
        self
    }

    /// 设置允许的最大解码工作量并返回自身。
    pub const fn with_max_decode_work(mut self, work: u64) -> Self {
        self.max_decode_work = work;
        self
    }

    /// 设置允许的最大工作区字节数并返回自身。
    pub const fn with_max_workspace_bytes(mut self, bytes: u64) -> Self {
        self.max_workspace_bytes = bytes;
        self
    }

    /// 返回允许的最大连续增量帧数。
    pub const fn max_delta_frames(self) -> u16 {
        self.max_delta_frames
    }

    /// 判断策略是否允许有损候选。
    pub const fn allows_lossy(self) -> bool {
        self.allow_lossy
    }
}

/// 有状态、零分配的帧候选选择器。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameSelector {
    policy: FramePolicy,
    frame: u32,
    delta_frames: u16,
}

impl FrameSelector {
    /// 以给定策略创建位于第 0 帧、连续增量计数为 0 的选择器。
    pub const fn new(policy: FramePolicy) -> Self {
        Self {
            policy,
            frame: 0,
            delta_frames: 0,
        }
    }

    /// 返回下一个待选择帧的序号。
    pub const fn frame(&self) -> u32 {
        self.frame
    }

    /// 返回当前连续增量帧计数。
    pub const fn delta_frames(&self) -> u16 {
        self.delta_frames
    }

    /// 返回选择器使用的策略。
    pub const fn policy(&self) -> FramePolicy {
        self.policy
    }

    /// 说明某个候选能否在当前帧被选中。
    ///
    /// # 错误
    /// 违反首帧关键帧、增量上限、有损许可、存储字节、解码工作量或工作区任一项限制时返回 `Err`。
    pub const fn admission(&self, candidate: FrameCandidate) -> Result<(), CandidateRejection> {
        if self.frame == 0 && !candidate.storage.is_independent() {
            return Err(CandidateRejection::FirstFrameNeedsKeyframe);
        }
        if !candidate.storage.is_independent() && self.delta_frames >= self.policy.max_delta_frames
        {
            return Err(CandidateRejection::DeltaBound {
                limit: self.policy.max_delta_frames,
            });
        }
        if !candidate.lossless && !self.policy.allow_lossy {
            return Err(CandidateRejection::LossyNotAllowed);
        }
        if candidate.stored_bytes > self.policy.max_stored_bytes {
            return Err(CandidateRejection::StoredBytes {
                needed: candidate.stored_bytes,
                limit: self.policy.max_stored_bytes,
            });
        }
        if candidate.decode_work > self.policy.max_decode_work {
            return Err(CandidateRejection::DecodeWork {
                needed: candidate.decode_work,
                limit: self.policy.max_decode_work,
            });
        }
        if candidate.workspace_bytes > self.policy.max_workspace_bytes {
            return Err(CandidateRejection::Workspace {
                needed: candidate.workspace_bytes,
                limit: self.policy.max_workspace_bytes,
            });
        }
        Ok(())
    }

    /// 选择一个可行候选并原子地推进序列状态。
    ///
    /// 完整存储字节数优先。并列时依次优先独立恢复、更低的解码工作量、
    /// 更低的工作区占用以及稳定的存储/配置顺序。失败时选择器保持不变。
    pub fn select(
        &mut self,
        candidates: &[FrameCandidate],
    ) -> Result<FrameChoice, FrameSelectionError> {
        let mut selected = None;
        for &candidate in candidates {
            if self.admission(candidate).is_err() {
                continue;
            }
            if selected.is_none_or(|current| candidate.is_better_than(current)) {
                selected = Some(candidate);
            }
        }
        let candidate = selected.ok_or(FrameSelectionError::NoCandidate { frame: self.frame })?;
        let delta_frames = if candidate.storage.is_independent() {
            0
        } else {
            self.delta_frames + 1
        };
        let choice = FrameChoice {
            frame: self.frame,
            candidate,
            delta_frames,
        };
        self.frame = self
            .frame
            .checked_add(1)
            .ok_or(FrameSelectionError::FrameOverflow)?;
        self.delta_frames = delta_frames;
        Ok(choice)
    }
}

/// 被选中的帧表示及由此得到的恢复距离。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameChoice {
    frame: u32,
    candidate: FrameCandidate,
    delta_frames: u16,
}

impl FrameChoice {
    /// 返回被选择帧的序号。
    pub const fn frame(self) -> u32 {
        self.frame
    }

    /// 返回被选中的候选。
    pub const fn candidate(self) -> FrameCandidate {
        self.candidate
    }

    /// 返回选择该帧后的连续增量帧计数。
    pub const fn delta_frames(self) -> u16 {
        self.delta_frames
    }
}

/// 某个候选在当前帧不可被接受的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CandidateRejection {
    FirstFrameNeedsKeyframe,
    DeltaBound { limit: u16 },
    LossyNotAllowed,
    StoredBytes { needed: u64, limit: u64 },
    DecodeWork { needed: u64, limit: u64 },
    Workspace { needed: u64, limit: u64 },
}

/// 选择或推进一帧失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FrameSelectionError {
    NoCandidate { frame: u32 },
    FrameOverflow,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证首帧与增量上限都会强制选择关键帧。
    #[test]
    fn first_frame_and_recovery_bound_force_keyframes() {
        let mut selector = FrameSelector::new(FramePolicy::new(2));
        let delta = FrameCandidate::delta(1);
        assert_eq!(
            selector.admission(delta),
            Err(CandidateRejection::FirstFrameNeedsKeyframe)
        );
        assert_eq!(
            selector.select(&[delta]),
            Err(FrameSelectionError::NoCandidate { frame: 0 })
        );
        assert_eq!((selector.frame(), selector.delta_frames()), (0, 0));

        let keyframe = FrameCandidate::keyframe(CodingId::LZ4, 20);
        assert_eq!(
            selector.select(&[delta, keyframe]).unwrap().candidate(),
            keyframe
        );
        assert_eq!(
            selector.select(&[delta, keyframe]).unwrap().candidate(),
            delta
        );
        assert_eq!(
            selector.select(&[delta, keyframe]).unwrap().candidate(),
            delta
        );
        assert_eq!(
            selector.admission(delta),
            Err(CandidateRejection::DeltaBound { limit: 2 })
        );
        assert_eq!(
            selector.select(&[delta, keyframe]).unwrap().candidate(),
            keyframe
        );
    }

    /// 验证完整存储字节数优先，并列时依次按恢复能力与运行开销决胜。
    #[test]
    fn complete_bytes_win_and_ties_improve_recovery_then_runtime_cost() {
        let mut selector = FrameSelector::new(FramePolicy::new(8));
        selector
            .select(&[FrameCandidate::keyframe(CodingId::RAW, 1)])
            .unwrap();
        let cheap_delta = FrameCandidate::delta(9).with_decode_cost(20, 5);
        let expensive_keyframe = FrameCandidate::keyframe(CodingId::RLE, 10).with_decode_cost(1, 1);
        assert_eq!(
            selector
                .select(&[expensive_keyframe, cheap_delta])
                .unwrap()
                .candidate(),
            cheap_delta
        );

        let delta = FrameCandidate::delta(10).with_decode_cost(1, 1);
        assert_eq!(
            selector
                .select(&[delta, expensive_keyframe])
                .unwrap()
                .candidate(),
            expensive_keyframe
        );

        let sparse_high_work = FrameCandidate::sparse(CodingId::PIXEL, 10).with_decode_cost(4, 1);
        let sparse_low_work = FrameCandidate::sparse(CodingId::LZ4, 10).with_decode_cost(3, 2);
        assert_eq!(
            selector
                .select(&[sparse_high_work, sparse_low_work])
                .unwrap()
                .candidate(),
            sparse_low_work
        );
    }

    /// 验证策略的各项拒绝条件彼此独立且都会产生可见错误。
    #[test]
    fn policy_rejections_are_independent_and_visible() {
        let policy = FramePolicy::new(1)
            .with_max_stored_bytes(10)
            .with_max_decode_work(20)
            .with_max_workspace_bytes(30);
        let selector = FrameSelector {
            policy,
            frame: 1,
            delta_frames: 0,
        };
        assert_eq!(
            selector.admission(FrameCandidate::keyframe(CodingId::RAW, 1).lossy()),
            Err(CandidateRejection::LossyNotAllowed)
        );
        assert_eq!(
            selector.admission(FrameCandidate::delta(11)),
            Err(CandidateRejection::StoredBytes {
                needed: 11,
                limit: 10
            })
        );
        assert_eq!(
            selector.admission(FrameCandidate::delta(1).with_decode_cost(21, 1)),
            Err(CandidateRejection::DecodeWork {
                needed: 21,
                limit: 20
            })
        );
        assert_eq!(
            selector.admission(FrameCandidate::delta(1).with_decode_cost(1, 31)),
            Err(CandidateRejection::Workspace {
                needed: 31,
                limit: 30
            })
        );
        assert!(
            FrameSelector::new(policy.allow_lossy())
                .admission(FrameCandidate::keyframe(CodingId::RAW, 1).lossy())
                .is_ok()
        );
    }
}
