use alloc::vec::Vec;

use crate::document::raw::{PayloadInput, RawChunkInput};
use crate::document::{Document, EditError};
use crate::{ChunkFlags, ChunkId, ChunkType};

pub use crate::document::raw::{
    CriticalAssumption as Critical, RawChunkPolicy as Policy, RelocationAssumption as Relocation,
    ReservedBitsPolicy as ReservedFlags,
};

/// 打开文档时授予匹配源分块的重写策略。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourcePolicy {
    pub chunk_type: ChunkType,
    pub policy: Policy,
}

impl SourcePolicy {
    /// 为指定的分块类型创建重写策略条目。
    pub const fn new(chunk_type: ChunkType, policy: Policy) -> Self {
        Self { chunk_type, policy }
    }
}

/// 作为一个完整描述符和负载接纳的不透明分块值。
#[derive(Debug, Eq, PartialEq)]
pub struct Extension<'a> {
    input: RawChunkInput<'a>,
}

impl<'a> Extension<'a> {
    /// 创建一个借用其负载字节的扩展。
    pub fn borrowed(chunk_type: ChunkType, payload: &'a [u8]) -> Self {
        Self {
            input: RawChunkInput::new(chunk_type, PayloadInput::Borrowed(payload)),
        }
    }

    /// 创建一个拥有其负载字节的扩展。
    pub fn owned(chunk_type: ChunkType, payload: Vec<u8>) -> Self {
        Self {
            input: RawChunkInput::new(chunk_type, PayloadInput::Owned(payload)),
        }
    }

    /// 设置完整的分块标志集合。
    pub const fn with_flags(mut self, flags: ChunkFlags) -> Self {
        self.input.flags = flags;
        self
    }

    /// 设置用于接纳并在之后重定位该负载的假设。
    pub const fn with_policy(mut self, policy: Policy) -> Self {
        self.input.policy = policy;
        self
    }

    /// 返回开放的分块类型标识符。
    pub const fn chunk_type(&self) -> ChunkType {
        self.input.chunk_type
    }

    /// 返回完整的分块标志集合。
    pub const fn flags(&self) -> ChunkFlags {
        self.input.flags
    }

    /// 借用已编码的负载字节。
    pub fn payload(&self) -> &[u8] {
        self.input.payload.as_bytes()
    }

    /// 转换为底层原始分块输入。
    pub(crate) fn into_raw(self) -> RawChunkInput<'a> {
        self.input
    }
}

impl<'a> Document<'a> {
    /// 在校验完整值后追加一个不透明扩展。
    pub fn push_extension(&mut self, extension: Extension<'a>) -> Result<ChunkId, EditError> {
        self.push_raw(extension.into_raw())
    }

    /// 在 `anchor` 之前紧邻插入一个不透明扩展。
    pub fn insert_extension_before(
        &mut self,
        anchor: ChunkId,
        extension: Extension<'a>,
    ) -> Result<ChunkId, EditError> {
        self.insert_raw_before(anchor, extension.into_raw())
    }

    /// 在 `anchor` 之后紧邻插入一个不透明扩展。
    pub fn insert_extension_after(
        &mut self,
        anchor: ChunkId,
        extension: Extension<'a>,
    ) -> Result<ChunkId, EditError> {
        self.insert_raw_after(anchor, extension.into_raw())
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    /// 返回一种已声明可重定位且理解关键语义的推断策略。
    const fn understood_policy() -> Policy {
        Policy::infer()
            .with_relocation(Relocation::AssumeRelocatable)
            .with_critical_semantics(Critical::AssumeCriticalUnderstood)
    }

    /// 验证插入与替换都会一次性提交完整扩展，并更新类型、标志位与负载。
    #[test]
    fn insertion_and_replacement_commit_one_complete_extension() {
        let first = ChunkType::new(0x8001).unwrap();
        let second = ChunkType::new(0x8002).unwrap();
        let mut document = Document::new();
        let id = document
            .push_extension(Extension::borrowed(first, b"old").with_policy(understood_policy()))
            .unwrap();

        document
            .get_mut(id)
            .unwrap()
            .replace_extension(
                Extension::owned(second, vec![1, 2, 3])
                    .with_flags(ChunkFlags::CRITICAL)
                    .with_policy(understood_policy()),
            )
            .unwrap();

        let chunk = document.get(id).unwrap();
        assert_eq!(chunk.chunk_type(), second);
        assert_eq!(chunk.flags(), ChunkFlags::CRITICAL);
        assert_eq!(chunk.payload_bytes(), Some([1, 2, 3].as_slice()));
    }

    /// 验证被拒绝的替换不会改变原有分块的内容。
    #[test]
    fn rejected_replacement_preserves_the_complete_chunk() {
        let chunk_type = ChunkType::new(0x8001).unwrap();
        let mut document = Document::new();
        let id = document
            .push_extension(
                Extension::borrowed(chunk_type, b"old").with_policy(understood_policy()),
            )
            .unwrap();

        assert!(
            document
                .get_mut(id)
                .unwrap()
                .replace_extension(Extension::borrowed(ChunkType::IMAGE, b"invalid"))
                .is_err()
        );
        let chunk = document.get(id).unwrap();
        assert_eq!(chunk.chunk_type(), chunk_type);
        assert_eq!(chunk.flags(), ChunkFlags::NONE);
        assert_eq!(chunk.payload_bytes(), Some(b"old".as_slice()));
    }
}
