use core::ops::{Deref, DerefMut};

use super::{Document, EditError};
use crate::ChunkId;

type Commit<'source, T> = fn(&mut Document<'source>, ChunkId, &T) -> Result<(), EditError>;

/// 一次事务性分块编辑所用的拥有型工作值。
#[must_use = "call commit to apply the edit"]
pub struct ChunkEdit<'document, 'source, T> {
    document: &'document mut Document<'source>,
    id: ChunkId,
    value: T,
    commit: Commit<'source, T>,
}

impl<'document, 'source, T> ChunkEdit<'document, 'source, T> {
    /// 创建一次分块编辑的工作值，将文档借用、目标分块 ID、工作值与提交回调绑定在一起。
    ///
    /// # 参数
    /// - `document`: 待编辑文档的可变借用。
    /// - `id`: 目标分块的稳定 ID。
    /// - `value`: 编辑期间可修改的工作值。
    /// - `commit`: 提交时负责校验并写回文档的回调。
    ///
    /// # 返回值
    /// 返回持有上述状态的 `ChunkEdit`，直至调用 `commit` 前不会修改文档。
    pub(crate) fn new(
        document: &'document mut Document<'source>,
        id: ChunkId,
        value: T,
        commit: Commit<'source, T>,
    ) -> Self {
        Self {
            document,
            id,
            value,
            commit,
        }
    }

    /// 校验并原子地应用工作值。
    ///
    /// # 返回值
    /// 提交成功返回 `Ok(())`，校验或写入失败返回对应的 `EditError`。
    pub fn commit(self) -> Result<(), EditError> {
        (self.commit)(self.document, self.id, &self.value)
    }
}

impl<T> Deref for ChunkEdit<'_, '_, T> {
    type Target = T;

    /// 借用当前工作值进行只读访问。
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl<T> DerefMut for ChunkEdit<'_, '_, T> {
    /// 借用当前工作值进行可变访问。
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}
