use super::payload::resolve_node_payload;
use super::raw::{PayloadInput, RawChunkInput, RawChunkPolicy};
use super::{Document, DocumentChunkRef, DocumentState, EditError};
use crate::font::{Font, FontAccessError, FontError, FontView};
use crate::payload::image::ImagePayloadError;
use crate::{ChunkFlags, ChunkId, ChunkType};

impl<'a> DocumentChunkRef<'a> {
    /// 将此分块作为借用的 FONT 视图返回。
    pub fn font(&self) -> Result<FontView<'a>, FontAccessError> {
        if self.chunk_type() != ChunkType::FONT {
            return Err(FontAccessError::UnexpectedChunkType {
                actual: self.chunk_type(),
            });
        }
        resolve_node_payload(self.document(), self.node())
            .map_err(font_access_resolution_error)?
            .font_view(&self.document().payload_limits)
            .map_err(Into::into)
    }

    /// 将此分块解码为拥有型 FONT 值。
    pub fn decode_font(&self) -> Result<Font, FontAccessError> {
        if self.chunk_type() != ChunkType::FONT {
            return Err(FontAccessError::UnexpectedChunkType {
                actual: self.chunk_type(),
            });
        }
        self.font()?;
        let payload = resolve_node_payload(self.document(), self.node())
            .map_err(font_access_resolution_error)?;
        let bytes = payload
            .bytes()
            .ok_or(FontAccessError::NonContiguousPayload)?;
        Font::decode_with_limits(bytes, &self.document().payload_limits).map_err(Into::into)
    }
}

impl<'a> Document<'a> {
    /// 追加一个带类型的借用 [`FontView`]，不解码也不重新编码其负载。
    pub fn push_font_view(&mut self, font: FontView<'a>) -> Result<ChunkId, EditError> {
        self.push_font_view_with_flags(font, ChunkFlags::NONE)
    }

    /// 追加一个带显式分块标志的借用 [`FontView`]，不解码也不重新编码其负载。
    pub fn push_font_view_with_flags(
        &mut self,
        font: FontView<'a>,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        self.push_raw(RawChunkInput {
            chunk_type: ChunkType::FONT,
            flags,
            payload: PayloadInput::Borrowed(font.payload_bytes()),
            policy: RawChunkPolicy::infer(),
        })
    }
}

impl Document<'_> {
    /// 按稳定身份解析并在上限约束下解码一个 FONT 节点。
    ///
    /// 文档保留的 [`PayloadLimits`] 配置同时约束拥有型 FONT 元数据与存储字节。
    /// 保留的尾部字节不会阻碍类型化读取。
    pub(super) fn decode_font_at(&self, id: ChunkId) -> Result<Font, FontAccessError> {
        let DocumentState::Chunk(chunks) = &self.state else {
            return Err(FontAccessError::ChunkLayoutRequired);
        };
        let node = chunks
            .chunks
            .iter()
            .find(|node| node.id == id)
            .ok_or(FontAccessError::InvalidChunkId)?;
        if node.chunk_type != ChunkType::FONT {
            return Err(FontAccessError::UnexpectedChunkType {
                actual: node.chunk_type,
            });
        }

        let payload = resolve_node_payload(self, node).map_err(font_access_resolution_error)?;
        let bytes = payload
            .bytes()
            .ok_or(FontAccessError::NonContiguousPayload)?;
        payload
            .font_view(&self.payload_limits)
            .map_err(FontAccessError::from)?;
        Font::decode_with_limits(bytes, &self.payload_limits).map_err(Into::into)
    }

    /// 追加一个经校验的 FONT 负载，不设置分块标志。
    pub fn push_font(&mut self, font: &Font) -> Result<ChunkId, EditError> {
        self.push_font_with_flags(font, ChunkFlags::NONE)
    }

    /// 追加一个带显式分块标志的经校验 FONT 负载。
    ///
    /// 在提交一次规范负载分配之前，先检查结构门禁与文档保留的资源配置。
    pub fn push_font_with_flags(
        &mut self,
        font: &Font,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        let limits = self.payload_limits;
        self.push_typed_owned_with(ChunkType::FONT, flags, || {
            font.preflight(&limits)
                .map_err(font_encode_error_for_edit)?;
            font.encode().map_err(font_encode_error_for_edit)
        })
    }

    /// 替换一个 FONT 负载，不改变其身份或描述符。
    ///
    /// 完全相同的规范字节是空操作。语义等价但带偏移空隙的负载会被重写为规范连续形式。
    pub(super) fn replace_font(&mut self, id: ChunkId, font: &Font) -> Result<(), EditError> {
        let limits = self.payload_limits;
        self.replace_typed_owned_with(
            id,
            ChunkType::FONT,
            || {
                font.preflight(&limits)
                    .map_err(font_encode_error_for_edit)?;
                Ok(font)
            },
            |plan, existing| {
                let Some(bytes) = existing.bytes() else {
                    return Ok(false);
                };
                if !plan
                    .matches_payload(bytes)
                    .map_err(font_encode_error_for_edit)?
                {
                    return Ok(false);
                }
                Ok(existing.font_view(&limits).is_ok())
            },
            |plan| plan.encode().map_err(font_encode_error_for_edit),
            font_edit_resolution_error,
        )
    }

    /// 开始一次 FONT 编辑：确认文档可变并解码当前值作为工作副本。
    ///
    /// # 参数
    /// - `id`: 目标 FONT 分块的稳定 ID。
    ///
    /// # 返回值
    /// 成功返回当前解码得到的 `Font` 工作值；文档不可变、布局不匹配、ID 无效、类型不符或负载无效时返回对应的 `EditError`。
    pub(super) fn begin_font_edit(&mut self, id: ChunkId) -> Result<Font, EditError> {
        self.ensure_mutable()?;
        self.decode_font_at(id).map_err(font_access_error_for_edit)
    }
}

/// 将字体编码错误映射为文档编辑错误，保留分配失败语义。
fn font_encode_error_for_edit(error: FontError) -> EditError {
    match error {
        FontError::AllocationFailed => EditError::AllocationFailed,
        error => EditError::InvalidFont(error),
    }
}

/// 将负载解析失败转换为字体大小溢出错误。
fn font_access_resolution_error(_: ImagePayloadError) -> FontAccessError {
    FontAccessError::InvalidPayload(FontError::SizeOverflow)
}

/// 将负载解析失败转换为编辑路径的大小溢出错误。
fn font_edit_resolution_error(_: ImagePayloadError) -> EditError {
    font_encode_error_for_edit(FontError::SizeOverflow)
}

/// 将字体访问错误映射为对应的文档编辑错误。
fn font_access_error_for_edit(error: FontAccessError) -> EditError {
    match error {
        FontAccessError::ChunkLayoutRequired => EditError::ChunkLayoutRequired,
        FontAccessError::InvalidChunkId => EditError::InvalidChunkId,
        FontAccessError::UnexpectedChunkType { .. } => EditError::InvalidChunkType,
        FontAccessError::NonContiguousPayload => EditError::NonContiguousPayload {
            chunk_type: ChunkType::FONT,
        },
        FontAccessError::InvalidPayload(error) => font_encode_error_for_edit(error),
        FontAccessError::AllocationFailed => EditError::AllocationFailed,
    }
}

#[cfg(test)]
mod tests;
