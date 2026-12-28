use alloc::vec::Vec;

#[cfg(test)]
use super::DocumentState;
use super::payload::resolve_node_payload;
use super::raw::{PayloadInput, RawChunkInput, RawChunkPolicy};
use super::{Document, DocumentChunkRef, EditError};
use crate::payload::image::ImageAssetEncodeError;
use crate::{ChunkFlags, ChunkId, ChunkType, image::ImageAccessError};

#[cfg(test)]
use crate::ImageAsset;
use crate::image::{EncodedImageAsset, ImageRef, ImageSource};

impl<'a> DocumentChunkRef<'a> {
    /// 将该分块作为借用的 IMAGE 视图返回。
    ///
    /// # 错误
    /// 分块类型不是 `IMAGE` 时返回 `ImageAccessError::UnexpectedChunkType`；
    /// 负载无法解析为图像视图时返回对应的图像访问错误。
    pub fn image(&self) -> Result<ImageRef<'a>, ImageAccessError> {
        if self.chunk_type() != ChunkType::IMAGE {
            return Err(ImageAccessError::UnexpectedChunkType {
                actual: self.chunk_type(),
            });
        }
        resolve_node_payload(self.document(), self.node())?
            .image_view()
            .map_err(Into::into)
    }
}

impl<'a> Document<'a> {
    /// 追加一个类型化借用的 [`ImageRef`]，不对已编码图像存储做解码或重新编码。
    pub fn push_image_ref(&mut self, image: ImageRef<'a>) -> Result<ChunkId, EditError> {
        self.push_image_ref_with_flags(image, ChunkFlags::NONE)
    }

    /// 追加一个带显式分块标志的类型化借用 [`ImageRef`]，不对已编码图像存储做解码或重新编码。
    pub fn push_image_ref_with_flags(
        &mut self,
        image: ImageRef<'a>,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        match image {
            ImageRef::Raw(surface) => self.push_image_with_flags(&surface, flags),
            ImageRef::Encoded(encoded) => self.push_raw(RawChunkInput {
                chunk_type: ChunkType::IMAGE,
                flags,
                payload: PayloadInput::Borrowed(encoded.payload_bytes()),
                policy: RawChunkPolicy::infer(),
            }),
        }
    }
}

impl Document<'_> {
    /// 按稳定的文档会话标识解析一个 IMAGE 节点。
    ///
    /// RAW 与已提升的采样数据保持借用。已编码元数据保留源位置，供显式的分组、
    /// 完整性及解码检查使用，不分配已解码采样。
    ///
    /// # 错误
    /// 文档不是 CHUNK 布局返回 `ChunkLayoutRequired`；标识不存在返回
    /// `InvalidChunkId`；节点类型不是 `IMAGE` 返回 `UnexpectedChunkType`。
    #[cfg(test)]
    pub(super) fn image(&self, id: ChunkId) -> Result<ImageRef<'_>, ImageAccessError> {
        let DocumentState::Chunk(chunks) = &self.state else {
            return Err(ImageAccessError::ChunkLayoutRequired);
        };
        let node = chunks
            .chunks
            .iter()
            .find(|node| node.id == id)
            .ok_or(ImageAccessError::InvalidChunkId)?;
        if node.chunk_type != ChunkType::IMAGE {
            return Err(ImageAccessError::UnexpectedChunkType {
                actual: node.chunk_type,
            });
        }
        resolve_node_payload(self, node)?
            .image_view()
            .map_err(Into::into)
    }

    /// 追加一个已校验的 IMAGE 负载，不设置分块标志。
    pub fn push_image(
        &mut self,
        image: &(impl ImageSource + ?Sized),
    ) -> Result<ChunkId, EditError> {
        self.push_image_with_flags(image, ChunkFlags::NONE)
    }

    /// 追加一个已校验的 IMAGE 负载，并指定分块标志。
    ///
    /// 结构编辑门槛通过后，资源被编码为一个拥有所有权的负载。
    /// FLAT 文档会在插入前被原子地提升为 CHUNK 布局。
    pub fn push_image_with_flags(
        &mut self,
        image: &(impl ImageSource + ?Sized),
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        self.push_typed_owned_with(ChunkType::IMAGE, flags, || encode_image_for_edit(image))
    }

    /// 在有界语法校验后追加已编码的 IMAGE 采样。
    pub fn push_encoded_image(
        &mut self,
        image: &EncodedImageAsset<'_>,
    ) -> Result<ChunkId, EditError> {
        self.push_encoded_image_with_flags(image, ChunkFlags::NONE)
    }

    /// 追加带显式标志的已编码 IMAGE 存储，且只分配一次负载。
    /// 结构门槛、元数据、编解码器语法与限额会先于分配被检查。
    pub fn push_encoded_image_with_flags(
        &mut self,
        image: &EncodedImageAsset<'_>,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        let limits = self.payload_limits;
        self.push_typed_owned_with(ChunkType::IMAGE, flags, || {
            image
                .preflight(&limits)
                .map_err(|error| image_encode_error_for_edit(error.into()))?;
            image
                .encode()
                .map_err(|error| image_encode_error_for_edit(error.into()))
        })
    }

    /// 用已编码图像替换指定标识的 IMAGE 负载，保持其标识与描述符不变。
    ///
    /// 先预检编码并受保留的资源上限约束；新旧内容相等时视为无操作。
    /// 成功变更时写入一个拥有所有权的编码负载。
    ///
    /// # 参数
    /// - `id`: 目标分块的稳定标识
    /// - `image`: 待替换的已编码图像资源
    ///
    /// # 错误
    /// 结构门槛、预检或限额检查失败时返回对应的 `EditError`。
    pub(super) fn replace_encoded_image(
        &mut self,
        id: ChunkId,
        image: &EncodedImageAsset<'_>,
    ) -> Result<(), EditError> {
        let limits = self.payload_limits;
        self.replace_typed_owned_with(
            id,
            ChunkType::IMAGE,
            || {
                image
                    .preflight(&limits)
                    .map_err(|error| image_encode_error_for_edit(error.into()))?;
                Ok(*image)
            },
            |image, existing| {
                existing
                    .equals_encoded(*image)
                    .map_err(|error| image_encode_error_for_edit(error.into()))
            },
            |image| {
                image
                    .encode()
                    .map_err(|error| image_encode_error_for_edit(error.into()))
            },
            EditError::InvalidPayload,
        )
    }

    /// 替换一个 IMAGE 负载，不改变其标识与描述符。
    ///
    /// 规范字节完全一致时视为无操作。成功变更后存储一个拥有所有权的负载，
    /// 并在该节点为主节点时刷新派生的主节点提示。
    ///
    /// # 参数
    /// - `id`: 目标分块的稳定标识
    /// - `image`: 待替换的图像源
    ///
    /// # 错误
    /// 图像无法形成有效视图、长度计算失败或替换门槛未通过时返回 `EditError`。
    pub(super) fn replace_image(
        &mut self,
        id: ChunkId,
        image: &(impl ImageSource + ?Sized),
    ) -> Result<(), EditError> {
        self.replace_typed_owned_with(
            id,
            ChunkType::IMAGE,
            || {
                let view = image.view().map_err(EditError::InvalidPayload)?;
                view.encoded_len()
                    .map_err(|error| image_encode_error_for_edit(error.into()))?;
                Ok(view)
            },
            |plan, existing| Ok(existing.equals_surface(*plan)),
            |plan| {
                plan.encode()
                    .map_err(|error| image_encode_error_for_edit(error.into()))
            },
            EditError::InvalidPayload,
        )
    }
}

/// 将一个图像源视图编码为拥有所有权的负载字节，供编辑路径使用。
///
/// # 错误
/// 视图无效返回 `EditError::InvalidPayload`；编码失败按 `image_encode_error_for_edit`
/// 的映射返回分配失败或非法负载错误。
fn encode_image_for_edit(image: &(impl ImageSource + ?Sized)) -> Result<Vec<u8>, EditError> {
    image
        .view()
        .map_err(EditError::InvalidPayload)?
        .encode()
        .map_err(|error| image_encode_error_for_edit(error.into()))
}

/// 将图像资源编码错误映射为编辑错误。
///
/// `BufferTooSmall` 只可能出现在携带调用方缓冲区的编码路径，而此处分配的编码器
/// 不接收外部缓冲区，因此该分支会触发 `unreachable!`。
fn image_encode_error_for_edit(error: ImageAssetEncodeError) -> EditError {
    match error {
        ImageAssetEncodeError::InvalidPayload(error) => EditError::InvalidPayload(error),
        ImageAssetEncodeError::AllocationFailed => EditError::AllocationFailed,
        ImageAssetEncodeError::BufferTooSmall { .. } => {
            unreachable!("allocating IMAGE encoder has no caller-provided buffer")
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/document/image/tests.rs"]
mod tests;
