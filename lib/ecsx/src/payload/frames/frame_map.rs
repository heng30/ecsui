use core::ops::Range;

use crate::wire::{read_u16_le, read_u32_le};
#[cfg(test)]
use crate::wire::{write_u16_le, write_u32_le};

/// 以累积 `u16` 或 `u32` 端点存储的借用帧到组范围映射。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameMap<'a> {
    bytes: &'a [u8],
    frame_count: u32,
    group_count: u32,
    width: MapWidth,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FrameMapAsset<'a> {
    ends: &'a [u32],
    group_count: u32,
    width: MapWidth,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MapWidth {
    U16,
    U32,
}

impl MapWidth {
    /// 返回单个端点占用的字节数（`U16` 为 2，`U32` 为 4）。
    const fn bytes(self) -> usize {
        match self {
            Self::U16 => 2,
            Self::U32 => 4,
        }
    }
}

impl<'a> FrameMap<'a> {
    /// 使用 `SEQUENCE` 记录中的帧数打开紧凑映射。
    ///
    /// 相邻端点相等表示该帧为空操作帧。首帧必须至少选择一个组，这样回放
    /// 始终拥有可恢复的根。
    pub fn open(bytes: &'a [u8], frame_count: u32) -> Result<Self, FrameMapError> {
        if frame_count == 0 {
            return Err(FrameMapError::Empty);
        }
        let narrow_len = table_len(frame_count, MapWidth::U16)?;
        let wide_len = table_len(frame_count, MapWidth::U32)?;
        let width = if bytes.len() == narrow_len {
            MapWidth::U16
        } else if bytes.len() == wide_len {
            MapWidth::U32
        } else {
            return Err(FrameMapError::InvalidLength {
                frame_count,
                actual: bytes.len(),
            });
        };
        let mut previous = 0;
        for frame in 0..frame_count {
            let end = read_end(bytes, frame, width).ok_or(FrameMapError::SizeOverflow)?;
            if end < previous {
                return Err(FrameMapError::GroupsOutOfOrder {
                    frame,
                    previous,
                    next: end,
                });
            }
            previous = end;
        }
        if previous == 0 {
            return Err(FrameMapError::FirstFrameEmpty);
        }
        if width == MapWidth::U32 && previous <= u32::from(u16::MAX) {
            return Err(FrameMapError::NonCanonicalWide {
                group_count: previous,
            });
        }
        Ok(Self {
            bytes,
            frame_count,
            group_count: previous,
            width,
        })
    }

    /// 返回映射覆盖的帧数量。
    pub const fn frame_count(self) -> u32 {
        self.frame_count
    }

    /// 返回映射引用的组总数（即最后一帧的结束端点）。
    pub const fn group_count(self) -> u32 {
        self.group_count
    }

    /// 返回指定帧引用的组范围；帧越界时返回 `None`。
    pub fn get(self, frame: u32) -> Option<Range<u32>> {
        if frame >= self.frame_count {
            return None;
        }
        let end = read_end(self.bytes, frame, self.width)?;
        let start = if frame == 0 {
            0
        } else {
            read_end(self.bytes, frame - 1, self.width)?
        };
        Some(start..end)
    }

    /// 按帧序创建组范围迭代器。
    pub fn iter(self) -> FrameMapIter<'a> {
        FrameMapIter {
            map: self,
            front: 0,
            back: self.frame_count,
        }
    }
}

impl<'a> IntoIterator for FrameMap<'a> {
    type Item = Range<u32>;
    type IntoIter = FrameMapIter<'a>;

    /// 将映射转为按下标遍历帧范围的迭代器。
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
impl<'a> FrameMapAsset<'a> {
    /// 由累积结束端点数组构造测试用映射，并校验端点单调、首帧非空。
    pub(super) fn new(ends: &'a [u32]) -> Result<Self, FrameMapError> {
        if ends.is_empty() {
            return Err(FrameMapError::Empty);
        }
        u32::try_from(ends.len()).map_err(|_| FrameMapError::SizeOverflow)?;
        let mut previous = 0;
        for (frame, &end) in ends.iter().enumerate() {
            if end < previous {
                return Err(FrameMapError::GroupsOutOfOrder {
                    frame: frame as u32,
                    previous,
                    next: end,
                });
            }
            previous = end;
        }
        if previous == 0 {
            return Err(FrameMapError::FirstFrameEmpty);
        }
        let width = if previous <= u32::from(u16::MAX) {
            MapWidth::U16
        } else {
            MapWidth::U32
        };
        table_len(ends.len() as u32, width)?;
        Ok(Self {
            ends,
            group_count: previous,
            width,
        })
    }

    /// 返回编码后的字节长度（端点数乘以端点宽度）。
    pub(super) const fn encoded_len(self) -> usize {
        self.ends.len() * self.width.bytes()
    }

    /// 把结束端点按小端序写入 `output`，返回写入的字节数。
    ///
    /// # Panic
    /// `output` 长度不足时断言 panic。
    pub(super) fn encode_into(self, output: &mut [u8]) -> usize {
        let needed = self.encoded_len();
        assert!(output.len() >= needed);
        for (index, &end) in self.ends.iter().enumerate() {
            let offset = index * self.width.bytes();
            match self.width {
                MapWidth::U16 => write_u16_le(&mut output[..needed], offset, end as u16),
                MapWidth::U32 => write_u32_le(&mut output[..needed], offset, end),
            }
        }
        needed
    }
}

/// 已校验的逐帧组数量，可累积成映射流。
///
/// 该形式避免要求调用方再构造一份端点数组。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameCounts<'a> {
    counts: &'a [u32],
    group_count: u32,
    width: MapWidth,
}

impl<'a> FrameCounts<'a> {
    /// 校验逐帧组数量并构造计数视图。
    ///
    /// # 错误
    /// 数量为空、首帧计数为 0、总组数或表长溢出时返回相应错误。
    pub fn new(counts: &'a [u32]) -> Result<Self, FrameMapError> {
        if counts.is_empty() {
            return Err(FrameMapError::Empty);
        }
        u32::try_from(counts.len()).map_err(|_| FrameMapError::SizeOverflow)?;
        if counts[0] == 0 {
            return Err(FrameMapError::FirstFrameEmpty);
        }
        let mut group_count = 0u32;
        for &count in counts {
            group_count = group_count
                .checked_add(count)
                .ok_or(FrameMapError::SizeOverflow)?;
        }
        let width = if group_count <= u32::from(u16::MAX) {
            MapWidth::U16
        } else {
            MapWidth::U32
        };
        table_len(counts.len() as u32, width)?;
        Ok(Self {
            counts,
            group_count,
            width,
        })
    }

    /// 返回帧数量。
    pub const fn frame_count(self) -> usize {
        self.counts.len()
    }

    /// 返回所有帧的组数量总和。
    pub const fn group_count(self) -> u32 {
        self.group_count
    }

    /// 返回编码后的字节长度（帧数乘以端点宽度）。
    pub(super) const fn encoded_len(self) -> usize {
        self.counts.len() * self.width.bytes()
    }

    /// 返回原始逐帧组计数切片。
    pub(crate) const fn counts(self) -> &'a [u32] {
        self.counts
    }

    /// 累积计数并以小端序写入 `output`，返回写入的字节数。
    ///
    /// # Panic
    /// `output` 长度不足时断言 panic。
    #[cfg(test)]
    pub(super) fn encode_into(self, output: &mut [u8]) -> usize {
        let needed = self.encoded_len();
        assert!(output.len() >= needed);
        let mut end = 0u32;
        for (index, &count) in self.counts.iter().enumerate() {
            end = end.checked_add(count).expect("validated frame counts");
            let offset = index * self.width.bytes();
            match self.width {
                MapWidth::U16 => write_u16_le(&mut output[..needed], offset, end as u16),
                MapWidth::U32 => write_u32_le(&mut output[..needed], offset, end),
            }
        }
        needed
    }
}

#[derive(Clone, Debug)]
pub struct FrameMapIter<'a> {
    map: FrameMap<'a>,
    front: u32,
    back: u32,
}

impl Iterator for FrameMapIter<'_> {
    type Item = Range<u32>;

    /// 返回下一帧对应的组范围，耗尽时返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        let frame = self.front;
        let range = self.map.get(frame)?;
        self.front += 1;
        Some(range)
    }

    /// 跳过 `n` 帧后返回其后的组范围，越界时返回 `None`。
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        let skip = u32::try_from(n).ok()?;
        self.front = self.front.saturating_add(skip).min(self.back);
        self.next()
    }

    /// 返回剩余未遍历帧数的精确上下界。
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = (self.back - self.front) as usize;
        (len, Some(len))
    }
}

impl DoubleEndedIterator for FrameMapIter<'_> {
    /// 从末尾返回最后一帧的组范围，耗尽时返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        self.back -= 1;
        self.map.get(self.back)
    }

    /// 从末尾跳过 `n` 帧后返回其前的组范围，越界时返回 `None`。
    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        let skip = u32::try_from(n).ok()?;
        self.back = self.back.saturating_sub(skip).max(self.front);
        self.next_back()
    }
}

impl ExactSizeIterator for FrameMapIter<'_> {}
impl core::iter::FusedIterator for FrameMapIter<'_> {}

/// 计算指定帧数与端点宽度下的表字节长度，溢出时返回错误。
fn table_len(frame_count: u32, width: MapWidth) -> Result<usize, FrameMapError> {
    usize::try_from(frame_count)
        .ok()
        .and_then(|count| count.checked_mul(width.bytes()))
        .ok_or(FrameMapError::SizeOverflow)
}

/// 读取指定帧的累积结束端点；偏移越界或字节不足时返回 `None`。
fn read_end(bytes: &[u8], frame: u32, width: MapWidth) -> Option<u32> {
    let offset = usize::try_from(frame).ok()?.checked_mul(width.bytes())?;
    match width {
        MapWidth::U16 => read_u16_le(bytes, offset).map(u32::from),
        MapWidth::U32 => read_u32_le(bytes, offset),
    }
}

/// 读取或写出紧凑帧到组映射时的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FrameMapError {
    Empty,
    InvalidLength {
        frame_count: u32,
        actual: usize,
    },
    FirstFrameEmpty,
    GroupsOutOfOrder {
        frame: u32,
        previous: u32,
        next: u32,
    },
    NonCanonicalWide {
        group_count: u32,
    },
    SizeOverflow,
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    /// 验证窄映射可往返包含空操作帧的序列，且不产生额外记录。
    #[test]
    fn narrow_map_roundtrips_noop_frames_without_allocating_records() {
        let ends = [2, 3, 3, 5];
        let asset = FrameMapAsset::new(&ends).unwrap();
        assert_eq!(asset.encoded_len(), 8);
        let mut bytes = [0xff; 12];
        let len = asset.encode_into(&mut bytes);
        assert_eq!(len, 8);
        assert_eq!(&bytes[len..], &[0xff; 4]);
        let map = FrameMap::open(&bytes[..len], 4).unwrap();
        assert_eq!(map.group_count(), 5);
        assert_eq!(
            map.iter().collect::<vec::Vec<_>>(),
            [0..2, 2..3, 3..3, 3..5]
        );
        assert_eq!(map.get(4), None);
    }

    /// 验证计数形式无需端点存储即可写出相同的规范映射。
    #[test]
    fn counts_write_the_same_canonical_map_without_endpoint_storage() {
        let counts = [2, 1, 0, 2];
        let counted = FrameCounts::new(&counts).unwrap();
        let mut bytes = [0; 8];
        assert_eq!(counted.encode_into(&mut bytes), 8);
        let map = FrameMap::open(&bytes, 4).unwrap();
        assert_eq!(
            map.iter().collect::<vec::Vec<_>>(),
            [0..2, 2..3, 3..3, 3..5]
        );
    }

    /// 验证仅当组数超过 `u16` 上限时才使用宽映射，并拒绝非规范宽编码。
    #[test]
    fn wide_map_is_used_only_above_the_u16_group_limit() {
        let ends = [1, u16::MAX as u32 + 1];
        let asset = FrameMapAsset::new(&ends).unwrap();
        assert_eq!(asset.encoded_len(), 8);
        let mut bytes = [0; 8];
        asset.encode_into(&mut bytes);
        let map = FrameMap::open(&bytes, 2).unwrap();
        assert_eq!(map.get(1), Some(1..65_536));

        let mut redundant = [0; 8];
        write_u32_le(&mut redundant, 0, 1);
        write_u32_le(&mut redundant, 4, 2);
        assert_eq!(
            FrameMap::open(&redundant, 2),
            Err(FrameMapError::NonCanonicalWide { group_count: 2 })
        );
    }

    /// 验证空映射、首帧为空、端点乱序与长度非法的映射都会被拒绝。
    #[test]
    fn malformed_maps_are_rejected() {
        assert_eq!(FrameMapAsset::new(&[]), Err(FrameMapError::Empty));
        assert_eq!(
            FrameMapAsset::new(&[0]),
            Err(FrameMapError::FirstFrameEmpty)
        );
        assert_eq!(
            FrameMapAsset::new(&[2, 1]),
            Err(FrameMapError::GroupsOutOfOrder {
                frame: 1,
                previous: 2,
                next: 1,
            })
        );
        assert_eq!(
            FrameMap::open(&[0, 1, 2], 2),
            Err(FrameMapError::InvalidLength {
                frame_count: 2,
                actual: 3,
            })
        );
    }

    /// 验证迭代器可从两端以常数时间跳过元素并准确报告长度。
    #[test]
    fn iterator_skips_in_constant_time_from_both_ends() {
        let ends = [1, 3, 3, 7, 8];
        let asset = FrameMapAsset::new(&ends).unwrap();
        let mut bytes = [0; 10];
        asset.encode_into(&mut bytes);
        let map = FrameMap::open(&bytes, 5).unwrap();
        let mut iter = map.iter();
        assert_eq!(iter.nth(2), Some(3..3));
        assert_eq!(iter.nth_back(1), Some(3..7));
        assert_eq!(iter.len(), 0);
    }
}
