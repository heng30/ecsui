use core::{iter::FusedIterator, slice::ChunksExact};

use crate::wire::{read_u16_le, read_u32_le};

/// `CMAP_INDEX` 区段中每条字符到字形映射记录的字节长度。
pub(in crate::font) const CMAP_INDEX_RECORD_LEN: usize = 6;
/// `GLYPH_IDS` 区段中每条字形 ID 记录的字节长度。
pub(in crate::font) const GLYPH_ID_RECORD_LEN: usize = 2;

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GlyphId(u16);

impl GlyphId {
    /// 缺省字形（`.notdef`）的字形 ID，取值恒为 0。
    pub const NOTDEF: Self = Self(0);

    /// 将原始 `u16` 包装为字形 ID。
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// 返回底层的 `u16` 字形 ID 值。
    pub const fn get(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CmapEntry {
    scalar: char,
    glyph_id: GlyphId,
}

impl CmapEntry {
    /// 用 Unicode 标量值与字形 ID 构造映射条目。
    pub const fn new(scalar: char, glyph_id: GlyphId) -> Self {
        Self { scalar, glyph_id }
    }

    /// 返回条目对应的 Unicode 标量值。
    pub const fn scalar(self) -> char {
        self.scalar
    }

    /// 返回条目映射到的字形 ID。
    pub const fn glyph_id(self) -> GlyphId {
        self.glyph_id
    }

    /// 编码为 `CMAP_INDEX_RECORD_LEN` 字节的小端记录。
    pub(in crate::font) fn encode_record(self) -> [u8; CMAP_INDEX_RECORD_LEN] {
        let mut record = [0; CMAP_INDEX_RECORD_LEN];
        record[..4].copy_from_slice(&(self.scalar as u32).to_le_bytes());
        record[4..].copy_from_slice(&self.glyph_id.get().to_le_bytes());
        record
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CmapIndex<'a> {
    bytes: &'a [u8],
}

impl<'a> CmapIndex<'a> {
    /// 直接从已校验的字节构造索引，不再检查长度与排序。
    ///
    /// 调用方必须保证 `bytes` 已经通过 `CmapIndex::open` 的校验。
    pub(in crate::font) const fn from_validated_bytes(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// 打开并校验 `CMAP_INDEX` 字节：长度需为记录长度的整数倍，标量值需合法且严格递增。
    ///
    /// # 参数
    /// - `bytes`: `CMAP_INDEX` 区段的原始字节
    ///
    /// # 错误
    /// 存在残缺记录返回 `PartialRecord`；标量值不是合法 Unicode 标量返回
    /// `InvalidScalar`；标量未严格递增返回 `NotSorted`。
    pub fn open(bytes: &'a [u8]) -> Result<Self, CmapIndexError> {
        if !bytes.len().is_multiple_of(CMAP_INDEX_RECORD_LEN) {
            return Err(CmapIndexError::PartialRecord {
                byte_len: bytes.len(),
            });
        }
        let mut previous = None;
        for (index, record) in bytes.chunks_exact(CMAP_INDEX_RECORD_LEN).enumerate() {
            let value = read_u32_le(record, 0).expect("complete cmap record");
            let scalar =
                char::from_u32(value).ok_or(CmapIndexError::InvalidScalar { index, value })?;
            if let Some(previous) = previous
                && scalar <= previous
            {
                return Err(CmapIndexError::NotSorted {
                    index,
                    previous,
                    current: scalar,
                });
            }
            previous = Some(scalar);
        }
        Ok(Self { bytes })
    }

    /// 返回底层原始字节切片。
    pub const fn as_bytes(self) -> &'a [u8] {
        self.bytes
    }

    /// 返回映射条目数量。
    pub const fn len(self) -> usize {
        self.bytes.len() / CMAP_INDEX_RECORD_LEN
    }

    /// 判断映射是否为空。
    pub const fn is_empty(self) -> bool {
        self.bytes.is_empty()
    }

    /// 按序号读取映射条目，越界或长度溢出时返回 `None`。
    pub fn get(self, index: usize) -> Option<CmapEntry> {
        let offset = index.checked_mul(CMAP_INDEX_RECORD_LEN)?;
        let record = self.bytes.get(offset..offset + CMAP_INDEX_RECORD_LEN)?;
        Some(CmapEntry {
            scalar: char::from_u32(read_u32_le(record, 0)?).expect("validated cmap scalar"),
            glyph_id: GlyphId::new(read_u16_le(record, 4)?),
        })
    }

    /// 用二分查找返回 `scalar` 对应的字形 ID，未找到时返回 `None`。
    pub fn lookup(self, scalar: char) -> Option<GlyphId> {
        let mut start = 0;
        let mut end = self.len();
        while start < end {
            let middle = start + (end - start) / 2;
            let entry = self.get(middle).expect("validated cmap index");
            match entry.scalar.cmp(&scalar) {
                core::cmp::Ordering::Less => start = middle + 1,
                core::cmp::Ordering::Greater => end = middle,
                core::cmp::Ordering::Equal => return Some(entry.glyph_id),
            }
        }
        None
    }

    /// 返回遍历所有映射条目的迭代器。
    pub fn iter(self) -> CmapIter<'a> {
        CmapIter {
            records: self.bytes.chunks_exact(CMAP_INDEX_RECORD_LEN),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CmapIndexError {
    PartialRecord {
        byte_len: usize,
    },
    InvalidScalar {
        index: usize,
        value: u32,
    },
    NotSorted {
        index: usize,
        previous: char,
        current: char,
    },
}

#[derive(Clone, Debug)]
pub struct CmapIter<'a> {
    records: ChunksExact<'a, u8>,
}

impl Iterator for CmapIter<'_> {
    type Item = CmapEntry;

    /// 解码并返回下一个映射条目。
    fn next(&mut self) -> Option<Self::Item> {
        self.records.next().map(cmap_entry)
    }

    /// 跳过 `n` 条记录后解码并返回下一条。
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        self.records.nth(n).map(cmap_entry)
    }

    /// 返回剩余条目数的下限与上限，二者相等。
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.records.size_hint()
    }

    /// 消耗迭代器并返回剩余条目数。
    fn count(self) -> usize {
        self.records.len()
    }
}

impl DoubleEndedIterator for CmapIter<'_> {
    /// 从尾部解码并返回上一个映射条目。
    fn next_back(&mut self) -> Option<Self::Item> {
        self.records.next_back().map(cmap_entry)
    }
}

impl ExactSizeIterator for CmapIter<'_> {
    /// 返回尚未迭代的条目数量。
    fn len(&self) -> usize {
        self.records.len()
    }
}

impl FusedIterator for CmapIter<'_> {}

/// 从定长记录解码一个映射条目。
///
/// # Panic
/// 记录长度不足 `CMAP_INDEX_RECORD_LEN` 时内部 `expect` 会 panic。
fn cmap_entry(record: &[u8]) -> CmapEntry {
    CmapEntry {
        scalar: char::from_u32(read_u32_le(record, 0).expect("complete cmap record"))
            .expect("validated cmap scalar"),
        glyph_id: GlyphId::new(read_u16_le(record, 4).expect("complete cmap record")),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GlyphIds<'a> {
    bytes: &'a [u8],
}

impl<'a> GlyphIds<'a> {
    /// 直接从已校验的字节构造字形 ID 表，不再检查长度与排序。
    ///
    /// 调用方必须保证 `bytes` 已经通过 `GlyphIds::open` 的校验。
    pub(in crate::font) const fn from_validated_bytes(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// 打开并校验 `GLYPH_IDS` 字节：长度需为记录长度的整数倍，字形 ID 需严格递增。
    ///
    /// # 参数
    /// - `bytes`: `GLYPH_IDS` 区段的原始字节
    ///
    /// # 错误
    /// 存在残缺记录返回 `PartialRecord`；字形 ID 未严格递增返回 `NotSorted`。
    pub fn open(bytes: &'a [u8]) -> Result<Self, GlyphIdsError> {
        if !bytes.len().is_multiple_of(GLYPH_ID_RECORD_LEN) {
            return Err(GlyphIdsError::PartialRecord {
                byte_len: bytes.len(),
            });
        }
        let mut previous = None;
        for (index, record) in bytes.chunks_exact(GLYPH_ID_RECORD_LEN).enumerate() {
            let current = read_u16_le(record, 0).expect("complete glyph ID record");
            if let Some(previous) = previous
                && current <= previous
            {
                return Err(GlyphIdsError::NotSorted {
                    index,
                    previous: GlyphId::new(previous),
                    current: GlyphId::new(current),
                });
            }
            previous = Some(current);
        }
        Ok(Self { bytes })
    }

    /// 返回底层原始字节切片。
    pub const fn as_bytes(self) -> &'a [u8] {
        self.bytes
    }

    /// 返回字形 ID 条目数量。
    pub const fn len(self) -> usize {
        self.bytes.len() / GLYPH_ID_RECORD_LEN
    }

    /// 判断表是否为空。
    pub const fn is_empty(self) -> bool {
        self.bytes.is_empty()
    }

    /// 按字形序号读取字形 ID，越界或长度溢出时返回 `None`。
    pub fn get(self, ordinal: usize) -> Option<GlyphId> {
        let offset = ordinal.checked_mul(GLYPH_ID_RECORD_LEN)?;
        read_u16_le(self.bytes, offset).map(GlyphId::new)
    }

    /// 用二分查找返回 `glyph_id` 的字形序号。
    ///
    /// # 返回值
    /// 找到时返回 `Ok(ordinal)`；未找到时返回 `Err(start)`，`start` 为该 ID
    /// 应插入的位置。
    pub fn ordinal(self, glyph_id: GlyphId) -> Result<usize, usize> {
        let mut start = 0;
        let mut end = self.len();
        while start < end {
            let middle = start + (end - start) / 2;
            match self
                .get(middle)
                .expect("validated glyph ID index")
                .cmp(&glyph_id)
            {
                core::cmp::Ordering::Less => start = middle + 1,
                core::cmp::Ordering::Greater => end = middle,
                core::cmp::Ordering::Equal => return Ok(middle),
            }
        }
        Err(start)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GlyphIdsError {
    PartialRecord {
        byte_len: usize,
    },
    NotSorted {
        index: usize,
        previous: GlyphId,
        current: GlyphId,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 断言排序后的标量可映射到重复字形，且编码与遍历结果正确。
    #[test]
    fn cmap_maps_sorted_scalars_to_repeating_glyphs() {
        let mut bytes = [0; 3 * CMAP_INDEX_RECORD_LEN];
        for (record, (scalar, glyph)) in bytes.chunks_exact_mut(CMAP_INDEX_RECORD_LEN).zip([
            ('A', 7_u16),
            ('B', 7),
            ('\u{10ffff}', 23),
        ]) {
            record[..4].copy_from_slice(&(scalar as u32).to_le_bytes());
            record[4..].copy_from_slice(&glyph.to_le_bytes());
        }
        let cmap = CmapIndex::open(&bytes).unwrap();
        assert_eq!(cmap.lookup('A'), Some(GlyphId::new(7)));
        assert_eq!(cmap.lookup('C'), None);
        assert_eq!(cmap.get(2).unwrap().scalar(), '\u{10ffff}');
        assert_eq!(cmap.iter().count(), 3);

        let output = CmapEntry::new('中', GlyphId::new(42)).encode_record();
        assert_eq!(&output[..4], &('中' as u32).to_le_bytes());
        assert_eq!(&output[4..6], &42_u16.to_le_bytes());
    }

    /// 断言映射索引拒绝残缺记录、非法标量与未排序条目。
    #[test]
    fn cmap_rejects_partial_invalid_and_unsorted_records() {
        assert_eq!(
            CmapIndex::open(&[0; 5]),
            Err(CmapIndexError::PartialRecord { byte_len: 5 })
        );
        let mut invalid = [0; CMAP_INDEX_RECORD_LEN];
        invalid[..4].copy_from_slice(&0xd800_u32.to_le_bytes());
        assert_eq!(
            CmapIndex::open(&invalid),
            Err(CmapIndexError::InvalidScalar {
                index: 0,
                value: 0xd800
            })
        );
        let mut duplicate = [0; 2 * CMAP_INDEX_RECORD_LEN];
        for record in duplicate.chunks_exact_mut(CMAP_INDEX_RECORD_LEN) {
            record[..4].copy_from_slice(&('A' as u32).to_le_bytes());
        }
        assert_eq!(
            CmapIndex::open(&duplicate),
            Err(CmapIndexError::NotSorted {
                index: 1,
                previous: 'A',
                current: 'A'
            })
        );
    }

    /// 断言稀疏字形 ID 表可在序号与整形 ID 间双向查找。
    #[test]
    fn sparse_glyph_ids_map_between_ordinals_and_shaping_ids() {
        let mut bytes = [0; 6];
        for (record, glyph) in bytes.chunks_exact_mut(2).zip([0_u16, 9, u16::MAX]) {
            record.copy_from_slice(&glyph.to_le_bytes());
        }
        let ids = GlyphIds::open(&bytes).unwrap();
        assert_eq!(ids.get(1), Some(GlyphId::new(9)));
        assert_eq!(ids.ordinal(GlyphId::new(9)), Ok(1));
        assert_eq!(ids.ordinal(GlyphId::new(8)), Err(1));
        assert_eq!(ids.get(usize::MAX), None);
    }

    /// 断言字形 ID 表拒绝残缺、重复与递减记录。
    #[test]
    fn sparse_glyph_ids_reject_partial_duplicate_and_descending_records() {
        assert_eq!(
            GlyphIds::open(&[0]),
            Err(GlyphIdsError::PartialRecord { byte_len: 1 })
        );
        for values in [[2_u16, 2_u16], [2, 1]] {
            let mut bytes = [0; 4];
            bytes[..2].copy_from_slice(&values[0].to_le_bytes());
            bytes[2..].copy_from_slice(&values[1].to_le_bytes());
            assert!(matches!(
                GlyphIds::open(&bytes),
                Err(GlyphIdsError::NotSorted { index: 1, .. })
            ));
        }
    }
}
