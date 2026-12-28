use alloc::vec::Vec;

use super::payload::resolve_node_payload;
use super::{Document, DocumentChunkRef, EditError};
use crate::module::{ModuleReadError, ModuleRef};
use crate::{ChunkFlags, ChunkId, ChunkType};

impl<'a> DocumentChunkRef<'a> {
    /// 将该分块作为零拷贝的 `MODULE` 视图返回。
    ///
    /// # 返回值
    /// 非 `MODULE` 分块返回 `Ok(None)`；`MODULE` 分块在负载可解析为合法
    /// 模块时返回 `Ok(Some)`，负载缺失或模块头部损坏时返回 `Err`。
    pub fn module(&self) -> Result<Option<ModuleRef<'a>>, ModuleReadError> {
        if self.chunk_type() != ChunkType::MODULE {
            return Ok(None);
        }
        let Ok(payload) = resolve_node_payload(self.document(), self.node()) else {
            return Err(ModuleReadError::Truncated {
                needed: crate::module::MODULE_HEADER_MIN_LEN,
                available: 0,
            });
        };
        let Some(bytes) = payload.bytes() else {
            return Err(ModuleReadError::Truncated {
                needed: crate::module::MODULE_HEADER_MIN_LEN,
                available: 0,
            });
        };
        ModuleRef::open(bytes).map(Some)
    }
}

impl Document<'_> {
    /// 追加一个已校验的 `MODULE`（`MRVM`）负载，不设置分块标志。
    pub fn push_module(&mut self, bytes: Vec<u8>) -> Result<ChunkId, EditError> {
        self.push_module_with_flags(bytes, ChunkFlags::NONE)
    }

    /// 追加一个已校验的 `MODULE`（`MRVM`）负载，并指定分块标志。
    ///
    /// # 参数
    /// - `bytes`: 完整的模块负载字节，需通过 `ModuleRef::open` 校验
    /// - `flags`: 分块标志
    ///
    /// # 错误
    /// 结构校验失败时返回 `EditError::InvalidModule`。
    pub fn push_module_with_flags(
        &mut self,
        bytes: Vec<u8>,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        self.push_typed_owned_with(ChunkType::MODULE, flags, || {
            ModuleRef::open(&bytes).map_err(EditError::InvalidModule)?;
            Ok(bytes)
        })
    }
}
