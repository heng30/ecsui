use core::{iter::FusedIterator, ops::Range};

use super::{MediaPayload, MediaSectionKind};
use crate::wire::{read_u32_le, write_u32_le};

mod check;
pub use check::DataCheckPlan;
mod scan;
pub use scan::{IntegrityScan, RangeCheck};
mod coverage_scan;
pub use coverage_scan::MediaIntegrityScan;

/// 校验完整性范围与当前游标连续且不越界，返回新的游标。
pub(super) fn advance_coverage(
    cursor: u32,
    end: u32,
    range: IntegrityRange,
) -> Result<u32, IntegrityError> {
    if range.offset != cursor || range.range().end > end {
        return Err(IntegrityError::InvalidCoverage {
            offset: range.offset,
        });
    }
    Ok(range.range().end)
}

/// 根据索引式标志与去重状态校验 INTEGRITY 表的存在性与 `REQUIRED` 标志。
pub(super) fn check_table(
    indexed: bool,
    table: Option<super::MediaSectionDescriptor>,
    duplicate: bool,
) -> Result<Option<super::MediaSectionDescriptor>, super::MediaPayloadError> {
    use super::MediaPayloadError;
    if duplicate {
        return Err(MediaPayloadError::DuplicateIntegrityTable);
    }
    match (indexed, table) {
        (false, None) => Ok(None),
        (false, Some(_)) => Err(MediaPayloadError::UnexpectedIntegrityTable),
        (true, None) => Err(MediaPayloadError::MissingIntegrityTable),
        (true, Some(table)) if !table.flags().is_required() => {
            Err(MediaPayloadError::IntegrityTableMustBeRequired)
        }
        (true, Some(table)) => Ok(Some(table)),
    }
}

/// 单条完整性记录的字节长度。
pub const INTEGRITY_RECORD_LEN: usize = 12;

/// 规范写入时的 DATA 校验和放置方式。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DataIntegrity<'a> {
    /// 用一个 CRC32 尾字段覆盖全部 DATA 字节。
    #[default]
    Whole,
    /// 累积的 DATA 相对分区结束位置，隐含从零开始。
    /// 结束位置严格递增并恰好覆盖 DATA（包含对齐间隙）。
    /// 空 DATA 要求空列表。校验和由写入方计算。
    Indexed(&'a [u32]),
}

impl<'a> DataIntegrity<'a> {
    /// 返回索引式分区的累积结束位置；整段形式返回 `None`。
    pub const fn partitions(self) -> Option<&'a [u32]> {
        match self {
            Self::Whole => None,
            Self::Indexed(ends) => Some(ends),
        }
    }

    /// 返回校验和尾字段的字节长度。
    pub(crate) const fn trailer_len(self) -> usize {
        match self {
            Self::Whole => super::MEDIA_CRC_LEN,
            Self::Indexed(_) => 0,
        }
    }

    /// 校验分区覆盖并返回 INTEGRITY 区段所需字节数。
    pub(crate) fn section_len(self, data_len: usize) -> Result<usize, IntegrityError> {
        let data_len = u32::try_from(data_len).map_err(|_| IntegrityError::SizeOverflow)?;
        let Self::Indexed(ends) = self else {
            return Ok(0);
        };
        let size = ends
            .len()
            .checked_mul(INTEGRITY_RECORD_LEN)
            .ok_or(IntegrityError::SizeOverflow)?;
        u32::try_from(size).map_err(|_| IntegrityError::SizeOverflow)?;
        let mut start = 0;
        for (index, &end) in ends.iter().enumerate() {
            if end <= start {
                return Err(IntegrityError::RangesOverlapOrReversed {
                    index: index as u32,
                });
            }
            if end > data_len {
                return Err(IntegrityError::InvalidCoverage { offset: end });
            }
            start = end;
        }
        if start != data_len {
            return Err(IntegrityError::IncompleteCoverage { offset: start });
        }
        Ok(size)
    }
}

/// 单个正长度、负载相对的 DATA 范围及其 CRC32/IEEE 校验和。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntegrityRange {
    offset: u32,
    size: u32,
    checksum: u32,
}

impl IntegrityRange {
    /// 由非空范围与校验和构造记录；空或反向范围返回错误。
    pub fn new(range: Range<u32>, checksum: u32) -> Result<Self, IntegrityError> {
        if range.start >= range.end {
            return Err(IntegrityError::EmptyOrReversedRange);
        }
        Ok(Self {
            offset: range.start,
            size: range.end - range.start,
            checksum,
        })
    }

    /// 返回范围起始偏移。
    pub const fn offset(self) -> u32 {
        self.offset
    }
    /// 返回期望的 CRC32 校验和。
    pub const fn checksum(self) -> u32 {
        self.checksum
    }
    /// 返回范围对应的负载相对区间。
    pub fn range(self) -> Range<u32> {
        self.offset..self.offset + self.size
    }

    /// 为本负载相对分区准备增量校验和验证；不保证该分区属于已校验的 DATA 覆盖表。
    pub fn check(self) -> RangeCheck {
        RangeCheck::new(self)
    }

    /// 从 12 字节记录解析范围，长度不足或数值溢出返回错误。
    fn read(bytes: &[u8]) -> Result<Self, IntegrityError> {
        let offset = read_u32_le(bytes, 0).ok_or(IntegrityError::Truncated)?;
        let size = read_u32_le(bytes, 4).ok_or(IntegrityError::Truncated)?;
        let end = offset
            .checked_add(size)
            .ok_or(IntegrityError::SizeOverflow)?;
        Self::new(
            offset..end,
            read_u32_le(bytes, 8).ok_or(IntegrityError::Truncated)?,
        )
    }

    /// 编码为 12 字节线格式记录。
    pub(crate) fn encode_record(self) -> [u8; INTEGRITY_RECORD_LEN] {
        let mut bytes = [0; INTEGRITY_RECORD_LEN];
        write_u32_le(&mut bytes, 0, self.offset);
        write_u32_le(&mut bytes, 4, self.size);
        write_u32_le(&mut bytes, 8, self.checksum);
        bytes
    }
}

/// 借用的有序校验和范围，无重叠且无隐藏分配。
///
/// `open` 仅校验记录。媒体负载还要求这些范围恰好划分其 DATA 体，
/// 之后才暴露该表。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntegrityTable<'a> {
    bytes: &'a [u8],
}

impl<'a> IntegrityTable<'a> {
    /// 解析并校验全部记录，失败时返回对应错误。
    pub fn open(bytes: &'a [u8]) -> Result<Self, IntegrityError> {
        let mut scan = IntegrityScan::new(bytes.len())?;
        for record in bytes.chunks_exact(INTEGRITY_RECORD_LEN) {
            scan.accept(record)?;
        }
        Ok(Self { bytes })
    }

    /// 返回记录数量。
    pub const fn len(self) -> usize {
        self.bytes.len() / INTEGRITY_RECORD_LEN
    }

    /// 返回底层原始字节切片。
    pub(crate) const fn as_bytes(self) -> &'a [u8] {
        self.bytes
    }

    /// 用已校验字节直接构造表。
    pub(crate) const fn from_validated_bytes(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }
    /// 按序号解析一条记录；越界或解析失败返回 `None`。
    pub fn get(self, index: usize) -> Option<IntegrityRange> {
        if index >= self.len() {
            return None;
        }
        IntegrityRange::read(&self.bytes[index * INTEGRITY_RECORD_LEN..][..INTEGRITY_RECORD_LEN])
            .ok()
    }

    /// 返回按序校验和范围迭代器。
    pub fn iter(self) -> IntegrityRanges<'a> {
        IntegrityRanges {
            table: self,
            front: 0,
            back: self.len(),
        }
    }

    /// 通过二分查找返回与请求范围相交的记录子区间。
    pub(crate) fn intersecting(self, requested: Range<u32>) -> IntegrityRanges<'a> {
        let mut low = 0;
        let mut high = self.len();
        while low < high {
            let middle = low + (high - low) / 2;
            if self.get(middle).unwrap().range().end <= requested.start {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let front = low;
        high = self.len();
        while low < high {
            let middle = low + (high - low) / 2;
            if self.get(middle).unwrap().offset() < requested.end {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        IntegrityRanges {
            table: self,
            front,
            back: low,
        }
    }

    /// 校验记录顺序并计算编码所需字节数。
    #[cfg(test)]
    pub fn encoded_len(ranges: &[IntegrityRange]) -> Result<usize, IntegrityError> {
        let size = ranges
            .len()
            .checked_mul(INTEGRITY_RECORD_LEN)
            .ok_or(IntegrityError::SizeOverflow)?;
        u32::try_from(size).map_err(|_| IntegrityError::SizeOverflow)?;
        let mut previous_end = 0;
        for (index, range) in ranges.iter().enumerate() {
            if range.offset < previous_end {
                return Err(IntegrityError::RangesOverlapOrReversed {
                    index: index as u32,
                });
            }
            previous_end = range.range().end;
        }
        Ok(size)
    }

    /// 将记录切片编码到输出缓冲区，返回写入字节数。
    #[cfg(test)]
    pub fn encode_into(ranges: &[IntegrityRange], out: &mut [u8]) -> Result<usize, IntegrityError> {
        let needed = Self::encoded_len(ranges)?;
        let out = out
            .get_mut(..needed)
            .expect("precomputed integrity table capacity");
        for (index, range) in ranges.iter().enumerate() {
            let offset = index * INTEGRITY_RECORD_LEN;
            out[offset..offset + INTEGRITY_RECORD_LEN].copy_from_slice(&range.encode_record());
        }
        Ok(needed)
    }

    /// 校验完整性记录恰好覆盖全部 DATA 区段且无间隙或多余记录。
    pub(super) fn validate_coverage(self, media: MediaPayload<'_>) -> Result<(), IntegrityError> {
        let mut ranges = self.iter();
        for section in media.sections_of_kind(MediaSectionKind::DATA) {
            let mut cursor = section.descriptor().offset();
            let end = cursor + section.descriptor().size();
            while cursor < end {
                let range = ranges
                    .next()
                    .ok_or(IntegrityError::IncompleteCoverage { offset: cursor })?;
                cursor = advance_coverage(cursor, end, range)?;
            }
        }
        if let Some(range) = ranges.next() {
            return Err(IntegrityError::InvalidCoverage {
                offset: range.offset,
            });
        }
        Ok(())
    }
}

/// 精确长度校验和迭代，按序号跳过为常数时间。
#[derive(Clone, Debug)]
pub struct IntegrityRanges<'a> {
    table: IntegrityTable<'a>,
    front: usize,
    back: usize,
}

impl Iterator for IntegrityRanges<'_> {
    type Item = IntegrityRange;
    /// 返回下一个记录并按序推进。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        self.table.get(index)
    }
    /// 跳过 `n` 个记录后返回下一个；越界时耗尽迭代器。
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.front += n;
        self.next()
    }
    /// 返回精确的剩余数量。
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len(), Some(self.len()))
    }
    /// 返回剩余记录数量。
    fn count(self) -> usize {
        self.len()
    }
    /// 返回最后一个记录并耗尽迭代器。
    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }
}
impl DoubleEndedIterator for IntegrityRanges<'_> {
    /// 返回前一个记录并逆向推进。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        self.table.get(self.back)
    }
    /// 从尾部跳过 `n` 个记录后返回下一个；越界时耗尽迭代器。
    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.back -= n;
        self.next_back()
    }
}
impl ExactSizeIterator for IntegrityRanges<'_> {
    /// 返回剩余记录数量。
    fn len(&self) -> usize {
        self.back - self.front
    }
}
impl FusedIterator for IntegrityRanges<'_> {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum IntegrityError {
    Truncated,
    EmptyOrReversedRange,
    RangesOverlapOrReversed { index: u32 },
    InvalidCoverage { offset: u32 },
    IncompleteCoverage { offset: u32 },
    SizeOverflow,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 完整性表测试字节序列。
    const BYTES: [u8; 24] = [
        40, 0, 0, 0, 4, 0, 0, 0, 1, 2, 3, 4, 48, 0, 0, 0, 2, 0, 0, 0, 5, 6, 7, 8,
    ];

    /// 验证独立记录可往返编码并保留精确范围。
    #[test]
    fn independent_records_round_trip_and_retain_exact_ranges() {
        let table = IntegrityTable::open(&BYTES).unwrap();
        assert_eq!(table.len(), 2);
        assert_eq!(table.get(0).unwrap().range(), 40..44);
        assert_eq!(table.get(1).unwrap().checksum(), 0x0807_0605);
        assert_eq!(table.get(usize::MAX), None);
        let records = [table.get(0).unwrap(), table.get(1).unwrap()];
        let mut out = [0xa5; 27];
        assert_eq!(IntegrityTable::encode_into(&records, &mut out[1..]), Ok(24));
        assert_eq!(&out[1..25], BYTES);
        assert_eq!(out[0], 0xa5);
        assert_eq!(&out[25..], &[0xa5; 2]);
        assert!(table.iter().eq(records));
        assert!(table.iter().rev().eq(records.into_iter().rev()));
        assert_eq!(table.iter().nth(1), table.get(1));
        assert_eq!(table.iter().nth_back(1), table.get(0));
        assert_eq!(table.iter().nth(usize::MAX), None);
    }

    /// 验证非法范围被有界检查且失败时不写入。
    #[test]
    fn invalid_ranges_are_bounded_and_atomic() {
        for end in 1..BYTES.len() {
            if end % 12 != 0 {
                assert!(IntegrityTable::open(&BYTES[..end]).is_err());
            }
        }
        assert!(IntegrityRange::new(4..4, 0).is_err());
        assert!(IntegrityRange::new(Range { start: 5, end: 4 }, 0).is_err());
        let mut corrupt = BYTES;
        write_u32_le(&mut corrupt, 12, 43);
        assert!(matches!(
            IntegrityTable::open(&corrupt),
            Err(IntegrityError::RangesOverlapOrReversed { .. })
        ));
        write_u32_le(&mut corrupt, 12, u32::MAX);
        assert_eq!(
            IntegrityTable::open(&corrupt),
            Err(IntegrityError::SizeOverflow)
        );
        let records = [
            IntegrityRange::new(10..20, 0).unwrap(),
            IntegrityRange::new(15..25, 0).unwrap(),
        ];
        let mut out = [0xa5; 24];
        assert!(IntegrityTable::encode_into(&records, &mut out).is_err());
        assert_eq!(out, [0xa5; 24]);
    }
}
