use super::{RepresentationRecord, RepresentationTable};
use core::iter::FusedIterator;

/// 精确长度的表示记录迭代器，支持直接双向跳过。
#[derive(Clone, Debug)]
pub struct RepresentationIter<'a> {
    table: RepresentationTable<'a>,
    front: usize,
    back: usize,
}

impl<'a> RepresentationIter<'a> {
    /// 为指定表示表创建覆盖全部记录的迭代器。
    pub(super) const fn new(table: RepresentationTable<'a>) -> Self {
        Self {
            table,
            front: 0,
            back: table.len(),
        }
    }
}

impl Iterator for RepresentationIter<'_> {
    type Item = RepresentationRecord;
    /// 取出从前端开始的下一项记录；耗尽时返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        self.table.get(index)
    }
    /// 跳过前 `n` 项并返回其后的记录；越过末尾时耗尽迭代器并返回 `None`。
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.front += n;
        self.next()
    }
    /// 返回剩余记录数的精确上下界。
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len(), Some(self.len()))
    }
    /// 返回剩余记录总数。
    fn count(self) -> usize {
        self.len()
    }
    /// 返回最后一条记录；为空时返回 `None`。
    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }
}

impl DoubleEndedIterator for RepresentationIter<'_> {
    /// 取出从后端开始的下一项记录；耗尽时返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        self.table.get(self.back)
    }
    /// 从后端跳过 `n` 项并返回其后的记录；越过开头时耗尽迭代器并返回 `None`。
    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.back -= n;
        self.next_back()
    }
}

impl ExactSizeIterator for RepresentationIter<'_> {
    /// 返回尚未迭代的记录数量。
    fn len(&self) -> usize {
        self.back - self.front
    }
}
impl FusedIterator for RepresentationIter<'_> {}
