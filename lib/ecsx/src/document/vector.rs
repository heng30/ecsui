use super::payload::resolve_node_payload;
use super::raw::{PayloadInput, RawChunkInput, RawChunkPolicy};
use super::{Document, DocumentChunkRef, DocumentState, EditError};
use crate::payload::image::ImagePayloadError;
use crate::scene::{Scene, VectorAccessError, VectorEncodeError, VectorReadError, VectorView};
use crate::{ChunkFlags, ChunkId, ChunkType};

#[cfg(test)]
use crate::scene::{CodecError, SceneOp, VectorChunkHeader};

impl<'a> DocumentChunkRef<'a> {
    /// 将该分块解码为拥有所有权的 VECTOR 场景。
    pub fn decode_vector(&self) -> Result<Scene, VectorAccessError> {
        if self.chunk_type() != ChunkType::VECTOR {
            return Err(VectorAccessError::UnexpectedChunkType {
                actual: self.chunk_type(),
            });
        }
        let payload = resolve_node_payload(self.document(), self.node())
            .map_err(vector_access_resolution_error)?;
        let bytes = payload
            .bytes()
            .ok_or(VectorAccessError::NonContiguousPayload)?;
        Scene::decode_with_limits(bytes, &self.document().payload_limits).map_err(Into::into)
    }
}

impl<'a> Document<'a> {
    /// 追加一个借用的类型化 [`VectorView`]，不解码也不重编码其负载。
    pub fn push_vector_view(&mut self, vector: VectorView<'a>) -> Result<ChunkId, EditError> {
        self.push_vector_view_with_flags(vector, ChunkFlags::NONE)
    }

    /// 带显式分块标志位追加一个借用的类型化 [`VectorView`]，不解码也不重编码其负载。
    pub fn push_vector_view_with_flags(
        &mut self,
        vector: VectorView<'a>,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        self.push_raw(RawChunkInput {
            chunk_type: ChunkType::VECTOR,
            flags,
            payload: PayloadInput::Borrowed(vector.payload()),
            policy: RawChunkPolicy::infer(),
        })
    }
}

impl Document<'_> {
    /// 按稳定身份解析并有界解码一个 VECTOR 节点。
    ///
    /// 文档保留的 [`crate::PayloadLimits`] 配置限制所有拥有场景组件的大小。
    /// 保留的尾部字节不会阻断类型化读取。
    pub(super) fn decode_vector_at(&self, id: ChunkId) -> Result<Scene, VectorAccessError> {
        let DocumentState::Chunk(chunks) = &self.state else {
            return Err(VectorAccessError::ChunkLayoutRequired);
        };
        let node = chunks
            .chunks
            .iter()
            .find(|node| node.id == id)
            .ok_or(VectorAccessError::InvalidChunkId)?;
        if node.chunk_type != ChunkType::VECTOR {
            return Err(VectorAccessError::UnexpectedChunkType {
                actual: node.chunk_type,
            });
        }

        let payload = resolve_node_payload(self, node).map_err(vector_access_resolution_error)?;
        let bytes = payload
            .bytes()
            .ok_or(VectorAccessError::NonContiguousPayload)?;
        Scene::decode_with_limits(bytes, &self.payload_limits).map_err(Into::into)
    }

    /// 追加一个无分块标志位、已校验的 VECTOR 负载。
    pub fn push_vector(&mut self, scene: &Scene) -> Result<ChunkId, EditError> {
        self.push_vector_with_flags(scene, ChunkFlags::NONE)
    }

    /// 带显式分块标志位追加一个已校验的 VECTOR 负载。
    ///
    /// 在提交一份规范负载分配前，会先检查结构门槛与文档保留的资源限制配置。
    pub fn push_vector_with_flags(
        &mut self,
        scene: &Scene,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        let limits = self.payload_limits;
        self.push_typed_owned_with(ChunkType::VECTOR, flags, || {
            let plan = scene.payload_plan().map_err(EditError::InvalidVector)?;
            scene
                .validate_limits(&limits)
                .map_err(invalid_vector_read_error)?;
            plan.payload_to_vec().map_err(vector_encode_error_for_edit)
        })
    }

    /// 替换一个 VECTOR 负载，不改变其身份或描述符。
    ///
    /// 类型化替换是显式的规范化重写。现有负载不会被解码，因此可修复畸形或分段存储的
    /// VECTOR 节点。
    pub(super) fn replace_vector(&mut self, id: ChunkId, scene: &Scene) -> Result<(), EditError> {
        let limits = self.payload_limits;
        self.replace_typed_owned_with(
            id,
            ChunkType::VECTOR,
            || {
                let plan = scene.payload_plan().map_err(EditError::InvalidVector)?;
                scene
                    .validate_limits(&limits)
                    .map_err(invalid_vector_read_error)?;
                Ok(plan)
            },
            |_, _| Ok(false),
            |plan| plan.payload_to_vec().map_err(vector_encode_error_for_edit),
            vector_edit_resolution_error,
        )
    }

    /// 确认文档可修改后解码指定 VECTOR 节点，供后续编辑开始。
    pub(super) fn begin_vector_edit(&mut self, id: ChunkId) -> Result<Scene, EditError> {
        self.ensure_mutable()?;
        self.decode_vector_at(id)
            .map_err(vector_access_error_for_edit)
    }
}

/// 将向量读取错误转换为对应的编辑错误，保留分配失败语义。
fn invalid_vector_read_error(error: VectorReadError) -> EditError {
    match error {
        VectorReadError::AllocationFailed => EditError::AllocationFailed,
        error => EditError::InvalidVector(VectorEncodeError::InvalidPayload(error)),
    }
}

/// 将向量编码错误转换为编辑错误，并将嵌套的分配失败归类为分配错误。
fn vector_encode_error_for_edit(error: VectorEncodeError) -> EditError {
    match error {
        VectorEncodeError::AllocationFailed
        | VectorEncodeError::InvalidPayload(VectorReadError::AllocationFailed) => {
            EditError::AllocationFailed
        }
        error => EditError::InvalidVector(error),
    }
}

/// 将图像负载解析错误统一映射为向量负载大小溢出。
fn vector_access_resolution_error(_: ImagePayloadError) -> VectorAccessError {
    VectorAccessError::InvalidPayload(VectorReadError::SizeOverflow)
}

/// 将图像负载解析错误映射为向量编辑所用的编辑错误。
fn vector_edit_resolution_error(_: ImagePayloadError) -> EditError {
    invalid_vector_read_error(VectorReadError::SizeOverflow)
}

/// 将向量访问错误转换为对应的编辑错误。
fn vector_access_error_for_edit(error: VectorAccessError) -> EditError {
    match error {
        VectorAccessError::ChunkLayoutRequired => EditError::ChunkLayoutRequired,
        VectorAccessError::InvalidChunkId => EditError::InvalidChunkId,
        VectorAccessError::UnexpectedChunkType { .. } => EditError::InvalidChunkType,
        VectorAccessError::NonContiguousPayload => EditError::NonContiguousPayload {
            chunk_type: ChunkType::VECTOR,
        },
        VectorAccessError::InvalidPayload(error) => invalid_vector_read_error(error),
        VectorAccessError::AllocationFailed => EditError::AllocationFailed,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/document/vector/tests.rs"]
mod tests;
