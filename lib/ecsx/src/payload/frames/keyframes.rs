use super::FrameSequence;
use crate::wire::{read_u16_le, read_u32_le};
#[cfg(test)]
use crate::wire::{write_u16_le, write_u32_le};

/// 用于有界随机访问的借用有序恢复点列表。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyframeIndex<'a> {
    bytes: &'a [u8],
    sequence: FrameSequence,
    width: IndexWidth,
}

/// 规范化线格式输出前已校验的原生恢复点。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct KeyframeIndexAsset<'a> {
    frames: &'a [u32],
    sequence: FrameSequence,
    width: IndexWidth,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum IndexWidth {
    U16,
    U32,
}

impl IndexWidth {
    /// 根据序列帧数选择端点宽度：帧数不超过 `u16::MAX + 1` 时用 `U16`，否则用 `U32`。
    const fn for_sequence(sequence: FrameSequence) -> Self {
        if sequence.frame_count() <= u16::MAX as u32 + 1 {
            Self::U16
        } else {
            Self::U32
        }
    }

    /// 返回单个索引项占用的字节数（`U16` 为 2，`U32` 为 4）。
    const fn bytes(self) -> usize {
        match self {
            Self::U16 => 2,
            Self::U32 => 4,
        }
    }
}

impl<'a> KeyframeIndex<'a> {
    /// 打开并校验关键帧索引，校验其长度、根帧、顺序与增量边界。
    ///
    /// # 错误
    /// 字节长度非法或校验失败时返回对应错误。
    pub fn open(bytes: &'a [u8], sequence: FrameSequence) -> Result<Self, KeyframeIndexError> {
        let width = IndexWidth::for_sequence(sequence);
        if bytes.is_empty() || !bytes.len().is_multiple_of(width.bytes()) {
            return Err(KeyframeIndexError::InvalidLength(bytes.len()));
        }
        let index = Self {
            bytes,
            sequence,
            width,
        };
        validate(index.iter(), sequence)?;
        Ok(index)
    }

    /// 返回索引项数量。
    pub const fn len(self) -> usize {
        self.bytes.len() / self.width.bytes()
    }

    /// 始终返回 `false`，因为合法索引至少包含根帧。
    pub const fn is_empty(self) -> bool {
        false
    }

    /// 读取指定下标的恢复帧号；下标越界时返回 `None`。
    pub fn get(self, index: usize) -> Option<u32> {
        read_frame(self.bytes, index, self.width)
    }

    /// 按升序创建恢复帧号迭代器。
    pub fn iter(self) -> KeyframeIter<'a> {
        KeyframeIter {
            bytes: self.bytes,
            width: self.width,
            front: 0,
            back: self.len(),
        }
    }

    /// 查找不大于 `frame` 的最大已索引恢复点。
    ///
    /// # 返回值
    /// 找到时返回该帧号；`frame` 超出序列帧数范围或之前无恢复点时返回 `None`。
    pub fn previous(self, frame: u32) -> Option<u32> {
        if frame >= self.sequence.frame_count() {
            return None;
        }
        let mut left = 0usize;
        let mut right = self.len();
        while left < right {
            let middle = left + (right - left) / 2;
            if self.get(middle)? <= frame {
                left = middle + 1;
            } else {
                right = middle;
            }
        }
        self.get(left.checked_sub(1)?)
    }
}

impl<'a> IntoIterator for KeyframeIndex<'a> {
    type Item = u32;
    type IntoIter = KeyframeIter<'a>;

    /// 将索引转为按升序遍历恢复帧号的迭代器。
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> KeyframeIndexAsset<'a> {
    /// 由帧号切片与序列构造测试用索引资产，并校验索引合法性与长度溢出。
    pub(super) fn new(
        frames: &'a [u32],
        sequence: FrameSequence,
    ) -> Result<Self, KeyframeIndexError> {
        let width = IndexWidth::for_sequence(sequence);
        validate(frames.iter().copied(), sequence)?;
        frames
            .len()
            .checked_mul(width.bytes())
            .ok_or(KeyframeIndexError::SizeOverflow)?;
        Ok(Self {
            frames,
            sequence,
            width,
        })
    }

    /// 返回编码后的字节长度（帧数乘以索引项宽度）。
    pub(super) const fn encoded_len(self) -> usize {
        self.frames.len() * self.width.bytes()
    }

    /// 返回原始恢复帧号切片。
    pub(crate) const fn frames(self) -> &'a [u32] {
        self.frames
    }

    /// 返回单个索引项占用的字节数。
    pub(crate) const fn entry_bytes(self) -> usize {
        self.width.bytes()
    }

    /// 将恢复帧号按小端序写入 `output`，返回写入的字节数。
    ///
    /// # Panic
    /// `output` 长度不足时断言 panic。
    #[cfg(test)]
    pub(super) fn encode_into(self, output: &mut [u8]) -> usize {
        let needed = self.encoded_len();
        assert!(output.len() >= needed);
        for (index, &frame) in self.frames.iter().enumerate() {
            let offset = index * self.width.bytes();
            match self.width {
                IndexWidth::U16 => write_u16_le(&mut output[..needed], offset, frame as u16),
                IndexWidth::U32 => write_u32_le(&mut output[..needed], offset, frame),
            }
        }
        needed
    }
}

#[derive(Clone, Debug)]
pub struct KeyframeIter<'a> {
    bytes: &'a [u8],
    width: IndexWidth,
    front: usize,
    back: usize,
}

impl Iterator for KeyframeIter<'_> {
    type Item = u32;

    /// 返回下一个恢复帧号，耗尽或读取越界时返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        let frame = read_frame(self.bytes, self.front, self.width)?;
        self.front += 1;
        Some(frame)
    }

    /// 跳过 `n` 项后返回其后的恢复帧号，越界时返回 `None`。
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        self.front = self.front.saturating_add(n).min(self.back);
        self.next()
    }

    /// 返回剩余未遍历索引项数的精确上下界。
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.back - self.front;
        (len, Some(len))
    }
}

impl DoubleEndedIterator for KeyframeIter<'_> {
    /// 从末尾返回最后一个恢复帧号，耗尽或读取越界时返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        self.back -= 1;
        read_frame(self.bytes, self.back, self.width)
    }

    /// 从末尾跳过 `n` 项后返回其前的恢复帧号，越界时返回 `None`。
    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        self.back = self.back.saturating_sub(n).max(self.front);
        self.next_back()
    }
}

impl ExactSizeIterator for KeyframeIter<'_> {}
impl core::iter::FusedIterator for KeyframeIter<'_> {}

/// 读取指定下标的恢复帧号；偏移溢出或字节不足时返回 `None`。
fn read_frame(bytes: &[u8], index: usize, width: IndexWidth) -> Option<u32> {
    let offset = index.checked_mul(width.bytes())?;
    match width {
        IndexWidth::U16 => read_u16_le(bytes, offset).map(u32::from),
        IndexWidth::U32 => read_u32_le(bytes, offset),
    }
}

/// 校验恢复点序列：非空、首帧为 0、严格递增、不越界，且帧间隔与尾部均不超出序列的增量上限。
fn validate(
    frames: impl IntoIterator<Item = u32>,
    sequence: FrameSequence,
) -> Result<(), KeyframeIndexError> {
    let mut frames = frames.into_iter();
    let Some(first) = frames.next() else {
        return Err(KeyframeIndexError::Empty);
    };
    if first != 0 {
        return Err(KeyframeIndexError::FirstFrameNotIndexed(first));
    }
    let mut previous = first;
    for frame in frames {
        if frame >= sequence.frame_count() {
            return Err(KeyframeIndexError::FrameOutOfBounds {
                frame,
                frame_count: sequence.frame_count(),
            });
        }
        if frame <= previous {
            return Err(KeyframeIndexError::FramesOutOfOrder {
                previous,
                next: frame,
            });
        }
        let delta_frames = frame - previous - 1;
        if delta_frames > u32::from(sequence.max_delta_frames()) {
            return Err(KeyframeIndexError::DeltaBoundExceeded {
                previous,
                next: frame,
                delta_frames,
                limit: sequence.max_delta_frames(),
            });
        }
        previous = frame;
    }
    let tail_frames = sequence.frame_count() - previous - 1;
    if tail_frames > u32::from(sequence.max_delta_frames()) {
        return Err(KeyframeIndexError::TailBoundExceeded {
            previous,
            tail_frames,
            limit: sequence.max_delta_frames(),
        });
    }
    Ok(())
}

/// 读取或写出有界关键帧索引时的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum KeyframeIndexError {
    Empty,
    InvalidLength(usize),
    FirstFrameNotIndexed(u32),
    FrameOutOfBounds {
        frame: u32,
        frame_count: u32,
    },
    FramesOutOfOrder {
        previous: u32,
        next: u32,
    },
    DeltaBoundExceeded {
        previous: u32,
        next: u32,
        delta_frames: u32,
        limit: u16,
    },
    TailBoundExceeded {
        previous: u32,
        tail_frames: u32,
        limit: u16,
    },
    SizeOverflow,
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;

    /// 构造测试用序列，指定总帧数与最大增量帧数。
    fn sequence(frames: u32, bound: u16) -> FrameSequence {
        FrameSequence::new(frames, 60, 1)
            .unwrap()
            .with_max_delta_frames(bound)
            .unwrap()
    }

    /// 验证紧凑索引可往返编码，并能二分查找不大于目标帧的恢复点。
    #[test]
    fn compact_index_roundtrips_and_seeks_backwards() {
        let frames = [0, 4, 8];
        let sequence = sequence(10, 3);
        let asset = KeyframeIndexAsset::new(&frames, sequence).unwrap();
        assert_eq!(asset.encoded_len(), 6);
        let mut bytes = [0xff; 8];
        let len = asset.encode_into(&mut bytes);
        assert_eq!(&bytes[len..], &[0xff; 2]);
        let index = KeyframeIndex::open(&bytes[..len], sequence).unwrap();
        assert_eq!(index.iter().collect::<Vec<_>>(), frames);
        assert_eq!(index.previous(0), Some(0));
        assert_eq!(index.previous(7), Some(4));
        assert_eq!(index.previous(9), Some(8));
        assert_eq!(index.previous(10), None);
    }

    /// 验证恢复点间隔与尾部长度均受序列增量上限约束。
    #[test]
    fn gaps_and_tail_obey_the_single_sequence_bound() {
        let sequence = sequence(10, 2);
        assert_eq!(
            KeyframeIndexAsset::new(&[0, 4, 7], sequence),
            Err(KeyframeIndexError::DeltaBoundExceeded {
                previous: 0,
                next: 4,
                delta_frames: 3,
                limit: 2,
            })
        );
        assert_eq!(
            KeyframeIndexAsset::new(&[0, 3, 6], sequence),
            Err(KeyframeIndexError::TailBoundExceeded {
                previous: 6,
                tail_frames: 3,
                limit: 2,
            })
        );
        assert!(KeyframeIndexAsset::new(&[0, 3, 6, 9], sequence).is_ok());
    }

    /// 验证根帧、严格递增顺序与帧边界检查都严格生效。
    #[test]
    fn roots_order_and_bounds_are_strict() {
        let sequence = sequence(5, 4);
        assert_eq!(
            KeyframeIndexAsset::new(&[], sequence),
            Err(KeyframeIndexError::Empty)
        );
        assert_eq!(
            KeyframeIndexAsset::new(&[1], sequence),
            Err(KeyframeIndexError::FirstFrameNotIndexed(1))
        );
        assert_eq!(
            KeyframeIndexAsset::new(&[0, 2, 2], sequence),
            Err(KeyframeIndexError::FramesOutOfOrder {
                previous: 2,
                next: 2
            })
        );
        assert_eq!(
            KeyframeIndexAsset::new(&[0, 5], sequence),
            Err(KeyframeIndexError::FrameOutOfBounds {
                frame: 5,
                frame_count: 5
            })
        );
    }

    /// 验证大序列自动选用 `u32` 索引，且无需额外宽度字段。
    #[test]
    fn large_sequences_use_u32_indices_without_a_width_field() {
        let sequence = FrameSequence::new(70_000, 1, 1)
            .unwrap()
            .with_max_delta_frames(u16::MAX)
            .unwrap();
        let frames = [0, 65_536];
        let asset = KeyframeIndexAsset::new(&frames, sequence).unwrap();
        assert_eq!(asset.encoded_len(), 8);
        let mut bytes = [0; 8];
        asset.encode_into(&mut bytes);
        let index = KeyframeIndex::open(&bytes, sequence).unwrap();
        assert_eq!(index.get(1), Some(65_536));
    }
}
