use super::EncodedImageError;
use crate::ByteAlignment;
use crate::image::units::GroupLayout;
use crate::image::{
    CoverageBudget, ReferenceMode, SurfaceDescriptor, UNIT_GROUP_RECORD_LEN, UnitGroup,
    UnitGroupRecord,
};
use crate::media::{CodingRecord, CodingTable, CodingTableError};
use core::{iter::FusedIterator, ops::Range};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug)]
pub(crate) enum CodingRecords<'a> {
    Wire(CodingTable<'a>),
    Native(&'a [CodingRecord<'a>]),
    Groups(&'a [UnitGroup<'a>]),
}

impl<'a> CodingRecords<'a> {
    /// 返回该编码源可提供的编码记录数量。
    ///
    /// `Wire` 与 `Native` 直接取表长；`Groups` 按出现顺序统计去重后的不同编码。
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Wire(table) => table.len(),
            Self::Native(records) => records.len(),
            Self::Groups(groups) => groups
                .iter()
                .enumerate()
                .filter(|(index, group)| {
                    !groups[..*index]
                        .iter()
                        .any(|candidate| candidate.coding() == group.coding())
                })
                .count(),
        }
    }
    /// 按下标返回一条编码记录，越界时为 `None`。
    pub(crate) fn get(self, index: usize) -> Option<CodingRecord<'a>> {
        self.iter().nth(index)
    }

    /// 构造可从两端遍历的编码记录迭代器；`Groups` 源会跳过重复编码。
    pub(crate) fn iter(self) -> CodingRecordsIter<'a> {
        CodingRecordsIter {
            source: self,
            front: 0,
            back: match self {
                Self::Wire(table) => table.len(),
                Self::Native(records) => records.len(),
                Self::Groups(groups) => groups.len(),
            },
            remaining: self.len(),
        }
    }

    /// 计算序列化为编码表所需的字节数。
    ///
    /// # 错误
    /// 编码表长度或记录不合法时返回 `CodingTableError`；`Wire` 源不会失败。
    pub(crate) fn encoded_len(self) -> Result<usize, CodingTableError> {
        match self {
            Self::Wire(table) => Ok(table.byte_len()),
            Self::Native(records) => CodingTable::encoded_len(records),
            Self::Groups(_) => CodingTable::encoded_iter_len(self.iter()),
        }
    }

    /// 查找与给定编码相等的下标并转为 `u32`，找不到或超出 `u32` 范围为 `None`。
    pub(crate) fn index_of(self, coding: CodingRecord<'_>) -> Option<u32> {
        self.iter()
            .position(|candidate| candidate == coding)
            .and_then(|index| u32::try_from(index).ok())
    }
}

#[derive(Clone)]
pub(crate) struct CodingRecordsIter<'a> {
    source: CodingRecords<'a>,
    front: usize,
    back: usize,
    remaining: usize,
}

impl<'a> CodingRecordsIter<'a> {
    /// 按下标取源中的原始编码记录（不做去重），越界时为 `None`。
    fn get(&self, index: usize) -> Option<CodingRecord<'a>> {
        match self.source {
            CodingRecords::Wire(table) => table.get(index),
            CodingRecords::Native(records) => records.get(index).copied(),
            CodingRecords::Groups(groups) => groups.get(index).map(|group| group.coding()),
        }
    }

    /// 判断 `Groups` 源中该下标处的编码是否首次出现；其他源恒为 `true`。
    fn is_unique(&self, index: usize, coding: CodingRecord<'_>) -> bool {
        match self.source {
            CodingRecords::Groups(groups) => !groups[..index]
                .iter()
                .any(|candidate| candidate.coding() == coding),
            _ => true,
        }
    }
}

impl<'a> Iterator for CodingRecordsIter<'a> {
    type Item = CodingRecord<'a>;

    /// 从前往后产出下一条未产出的唯一编码记录，耗尽后返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        while self.front < self.back {
            let index = self.front;
            self.front += 1;
            let coding = self.get(index)?;
            if self.is_unique(index, coding) {
                self.remaining -= 1;
                return Some(coding);
            }
        }
        None
    }

    /// 返回精确的剩余未产出项数区间，上下界均为 `remaining`。
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl DoubleEndedIterator for CodingRecordsIter<'_> {
    /// 从后往前产出下一条未产出的唯一编码记录，耗尽后返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        while self.front < self.back {
            self.back -= 1;
            let coding = self.get(self.back)?;
            if self.is_unique(self.back, coding) {
                self.remaining -= 1;
                return Some(coding);
            }
        }
        None
    }
}

impl ExactSizeIterator for CodingRecordsIter<'_> {}
impl FusedIterator for CodingRecordsIter<'_> {}

#[derive(Clone, Copy, Debug)]
pub(crate) enum GroupRecords<'a> {
    Implicit,
    Wire(&'a [u8]),
    Native(&'a [UnitGroupRecord]),
}

/// 借用的静态图像存储视图，不依赖记录是否已序列化。
#[derive(Clone, Copy, Debug)]
pub(crate) struct GroupSource<'a> {
    pub(crate) surface: SurfaceDescriptor,
    pub(crate) codings: CodingRecords<'a>,
    pub(crate) records: GroupRecords<'a>,
    pub(crate) data: &'a [u8],
    pub(crate) indexes: &'a [u8],
    pub(crate) file_offset: Option<u32>,
    pub(crate) data_offset: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GroupMetadata<'a> {
    pub(crate) surface: SurfaceDescriptor,
    pub(crate) codings: CodingRecords<'a>,
    pub(crate) records: GroupRecords<'a>,
    pub(crate) data_len: u32,
    pub(crate) indexes: &'a [u8],
    pub(crate) file_offset: Option<u32>,
    pub(crate) data_offset: u32,
}

impl<'a> GroupSource<'a> {
    /// 转为不含数据切片的元数据视图。
    ///
    /// # 错误
    /// 数据长度超出 `u32` 范围时返回 `EncodedImageError::SizeOverflow`。
    pub(crate) fn metadata(self) -> Result<GroupMetadata<'a>, EncodedImageError> {
        Ok(GroupMetadata {
            surface: self.surface,
            codings: self.codings,
            records: self.records,
            data_len: u32::try_from(self.data.len())
                .map_err(|_| EncodedImageError::SizeOverflow)?,
            indexes: self.indexes,
            file_offset: self.file_offset,
            data_offset: self.data_offset,
        })
    }

    /// 将指定下标的组记录解析为 `UnitGroup` 与其索引字节范围。
    ///
    /// # 错误
    /// 解析失败时包装为 `EncodedImageError::Group` 并附带组下标。
    pub(crate) fn resolve_record(
        self,
        index: usize,
        record: UnitGroupRecord,
    ) -> Result<(UnitGroup<'a>, Range<u32>), EncodedImageError> {
        record
            .resolve_with(self.surface, self.data, self.indexes, |ordinal| {
                self.codings.get(ordinal as usize)
            })
            .map_err(|error| EncodedImageError::Group { index, error })
    }

    /// 逐个解析并访问所有组，禁止引用型组；可选地从预算中扣减解析开销。
    ///
    /// # 错误
    /// 表结构、组记录、数据/索引范围或引用模式不合法时返回对应的 `EncodedImageError`。
    pub(crate) fn visit_groups(
        self,
        budget: Option<&mut CoverageBudget>,
        visit: impl FnMut(usize, UnitGroup<'a>),
    ) -> Result<(), EncodedImageError> {
        self.visit_groups_inner(false, budget, visit)
    }

    /// 与 `visit_groups` 相同，但允许引用型组。
    ///
    /// # 错误
    /// 表结构、组记录或数据/索引范围不合法时返回对应的 `EncodedImageError`。
    pub(crate) fn visit_groups_with_references(
        self,
        budget: Option<&mut CoverageBudget>,
        visit: impl FnMut(usize, UnitGroup<'a>),
    ) -> Result<(), EncodedImageError> {
        self.visit_groups_inner(true, budget, visit)
    }

    /// `visit_groups` 与 `visit_groups_with_references` 的公共实现。
    ///
    /// `references` 控制是否允许引用型组，回调接收组下标与绑定好输入切片后的 `UnitGroup`。
    ///
    /// # 错误
    /// 元数据转换失败或内部校验失败时返回对应的 `EncodedImageError`。
    fn visit_groups_inner(
        self,
        references: bool,
        budget: Option<&mut CoverageBudget>,
        mut visit: impl FnMut(usize, UnitGroup<'a>),
    ) -> Result<(), EncodedImageError> {
        let metadata = self.metadata()?;
        metadata.visit_groups_inner(references, budget, |index, layout, range| {
            visit(
                index,
                layout
                    .bind(&self.data[range.start as usize..range.end as usize])
                    .expect("validated DATA range"),
            );
        })
    }
}

impl<'a> GroupMetadata<'a> {
    /// 返回组记录数量；`Implicit` 恒为 1，`Wire` 按固定记录长度相除。
    pub(crate) fn group_count(self) -> usize {
        match self.records {
            GroupRecords::Implicit => 1,
            GroupRecords::Wire(bytes) => bytes.len() / UNIT_GROUP_RECORD_LEN,
            GroupRecords::Native(records) => records.len(),
        }
    }

    /// 校验编码表与组记录表的结构：拒绝空编码表、歧义隐式组、非法记录表长度与空原生表。
    ///
    /// # 错误
    /// 索引数量超出 `u32` 返回 `SizeOverflow`；编码表为空返回 `Codings(EmptyTable)`；隐式组存在歧义返回 `AmbiguousImplicitGroup`；记录表长度非法返回 `InvalidGroupTableLength`。
    pub(crate) fn validate_tables(self) -> Result<(), EncodedImageError> {
        u32::try_from(self.indexes.len()).map_err(|_| EncodedImageError::SizeOverflow)?;
        if self.codings.len() == 0 {
            return Err(EncodedImageError::Codings(CodingTableError::EmptyTable));
        }
        match self.records {
            GroupRecords::Implicit if self.codings.len() != 1 || !self.indexes.is_empty() => {
                Err(EncodedImageError::AmbiguousImplicitGroup)
            }
            GroupRecords::Wire(bytes)
                if bytes.is_empty() || bytes.len() % UNIT_GROUP_RECORD_LEN != 0 =>
            {
                Err(EncodedImageError::InvalidGroupTableLength(bytes.len()))
            }
            GroupRecords::Native([]) => Err(EncodedImageError::InvalidGroupTableLength(0)),
            _ => Ok(()),
        }
    }

    /// 取出指定下标的组记录并验证其字段合法性。
    ///
    /// # 错误
    /// 下标越界返回 `GroupOutOfBounds`；记录校验失败或线上记录打不开时返回 `Group`。
    pub(crate) fn record(self, index: usize) -> Result<UnitGroupRecord, EncodedImageError> {
        if index >= self.group_count() {
            return Err(EncodedImageError::GroupOutOfBounds(index));
        }
        let record = match self.records {
            GroupRecords::Implicit => UnitGroupRecord::new(0, 0..self.data_len),
            GroupRecords::Wire(bytes) => {
                UnitGroupRecord::open(&bytes[index * UNIT_GROUP_RECORD_LEN..])
            }
            GroupRecords::Native(records) => {
                let record = records[index];
                record.validate().map(|()| record)
            }
        };
        record.map_err(|error| EncodedImageError::Group { index, error })
    }

    /// 校验表结构后返回所有组输入对齐要求中的最大值。
    ///
    /// # 错误
    /// 表结构校验失败或任一记录非法时返回对应错误。
    pub(crate) fn input_alignment(self) -> Result<ByteAlignment, EncodedImageError> {
        self.validate_tables()?;
        let mut alignment = ByteAlignment::ONE;
        for index in 0..self.group_count() {
            alignment = alignment.max(self.record(index)?.input_alignment());
        }
        Ok(alignment)
    }

    /// 在预算内校验全部组记录并检查它们精确覆盖整个 surface。
    ///
    /// # 错误
    /// 表结构、组记录、数据/索引范围或引用模式不合法，或覆盖不完整、预算不足时返回对应错误。
    pub(crate) fn validate_groups(
        self,
        budget: &mut CoverageBudget,
    ) -> Result<(), EncodedImageError> {
        self.visit_groups(Some(budget), |_, _| {})?;
        self.surface
            .validate_coverage_by(
                self.group_count(),
                |index, budget| {
                    let record = self.record(index).expect("validated group record");
                    budget.spend_many(self.resolution_cost(record))?;
                    Ok(self
                        .resolve_record(index, record)
                        .expect("validated immutable group")
                        .0)
                },
                budget,
            )
            .map_err(EncodedImageError::Coverage)
    }

    /// 检查给定范围（须已校验）内各组是否精确覆盖整个 surface。
    ///
    /// # 错误
    /// 组记录非法或覆盖不精确时返回对应错误。
    pub(crate) fn validate_group_range(
        self,
        range: Range<usize>,
        budget: &mut CoverageBudget,
    ) -> Result<(), EncodedImageError> {
        debug_assert!(range.end <= self.group_count());
        self.surface
            .validate_coverage_by(
                range.len(),
                |relative, budget| {
                    let index = range.start + relative;
                    let record = self.record(index).expect("validated group record");
                    budget.spend_many(self.resolution_cost(record))?;
                    Ok(self
                        .resolve_record(index, record)
                        .expect("validated immutable group")
                        .0)
                },
                budget,
            )
            .map_err(EncodedImageError::Coverage)
    }

    /// 检查给定范围（须已校验）内各组是否互不重叠地部分覆盖 surface。
    ///
    /// # 错误
    /// 组记录非法或组间存在重叠时返回对应错误。
    pub(crate) fn validate_disjoint_group_range(
        self,
        range: Range<usize>,
        budget: &mut CoverageBudget,
    ) -> Result<(), EncodedImageError> {
        debug_assert!(range.end <= self.group_count());
        self.surface
            .validate_disjoint_coverage_by(
                range.len(),
                |relative, budget| {
                    let index = range.start + relative;
                    let record = self.record(index).expect("validated group record");
                    budget.spend_many(self.resolution_cost(record))?;
                    Ok(self
                        .resolve_record(index, record)
                        .expect("validated immutable group")
                        .0)
                },
                budget,
            )
            .map_err(EncodedImageError::Coverage)
    }

    /// 按索引字节数与记录估算解析该组所需的栅格工作量。
    pub(crate) fn resolution_cost(self, record: UnitGroupRecord) -> u64 {
        record.resolution_work(self.indexes.len())
    }

    /// 将组记录解析为 `GroupLayout` 与其索引字节范围。
    ///
    /// # 错误
    /// 解析失败时包装为 `EncodedImageError::Group` 并附带组下标。
    pub(crate) fn resolve_record(
        self,
        index: usize,
        record: UnitGroupRecord,
    ) -> Result<(GroupLayout<'a>, core::ops::Range<u32>), EncodedImageError> {
        record
            .layout_with(self.surface, self.data_len, self.indexes, |ordinal| {
                self.codings.get(ordinal as usize)
            })
            .map_err(|error| EncodedImageError::Group { index, error })
    }

    /// 逐个解析并访问所有组的布局，禁止引用型组并使用规范顺序校验。
    ///
    /// # 错误
    /// 表结构、组记录、数据范围、索引范围、文件对齐、引用模式或末尾残留不合法时返回对应的 `EncodedImageError`。
    pub(crate) fn visit_groups(
        self,
        budget: Option<&mut CoverageBudget>,
        mut visit: impl FnMut(usize, GroupLayout<'a>),
    ) -> Result<(), EncodedImageError> {
        self.visit_groups_inner(false, budget, |index, layout, _| visit(index, layout))
    }

    /// `visit_groups` 的实现：按记录顺序校验数据范围、索引范围、文件对齐，并确认 DATA 与索引被完全引用。
    ///
    /// # 错误
    /// 表结构、组记录、数据范围、索引范围、引用模式、文件对齐或末尾残留不合法时返回对应错误。
    fn visit_groups_inner(
        self,
        allow_references: bool,
        mut budget: Option<&mut CoverageBudget>,
        mut visit: impl FnMut(usize, GroupLayout<'a>, Range<u32>),
    ) -> Result<(), EncodedImageError> {
        self.validate_tables()?;
        let index_bytes = self.indexes;
        let mut data_end = 0u32;
        let mut index_end = 0u32;
        for index in 0..self.group_count() {
            let record = self.record(index)?;
            if let Some(budget) = budget.as_deref_mut() {
                budget
                    .spend_many(self.resolution_cost(record))
                    .map_err(EncodedImageError::Coverage)?;
            }
            if !allow_references && record.reference() != ReferenceMode::Independent {
                return Err(EncodedImageError::ReferenceInStaticImage(index));
            }
            let alignment = record.input_alignment();
            let alignment_bytes = alignment.get();
            let expected_start = data_end
                .checked_add(alignment_bytes - 1)
                .map(|end| end & !(alignment_bytes - 1))
                .ok_or(EncodedImageError::SizeOverflow)?;
            if record.data_range().start != expected_start {
                return Err(EncodedImageError::NonCanonicalDataRange {
                    index,
                    expected_start,
                    actual_start: record.data_range().start,
                });
            }
            if let Some(file_offset) = self.file_offset {
                let absolute_offset = file_offset
                    .checked_add(self.data_offset)
                    .and_then(|offset| offset.checked_add(record.data_range().start))
                    .ok_or(EncodedImageError::SizeOverflow)?;
                if absolute_offset % alignment_bytes != 0 {
                    return Err(EncodedImageError::FileAddressUnaligned {
                        index,
                        absolute_offset,
                        alignment,
                    });
                }
            }
            let (group, range) = self.resolve_record(index, record)?;
            if group.selection.is_empty() && !matches!(self.records, GroupRecords::Implicit) {
                return Err(EncodedImageError::EmptyGroup(index));
            }
            if !range.is_empty() {
                if range.start != index_end {
                    return Err(EncodedImageError::NonCanonicalIndexRange {
                        index,
                        expected_start: index_end,
                        actual_start: range.start,
                    });
                }
                index_end = range.end;
            }
            data_end = record.data_range().end;
            visit(index, group, record.data_range());
        }
        if data_end != self.data_len {
            return Err(EncodedImageError::UnreferencedData);
        }
        if index_end as usize != index_bytes.len() {
            return Err(EncodedImageError::UnreferencedIndexes);
        }
        Ok(())
    }
}
