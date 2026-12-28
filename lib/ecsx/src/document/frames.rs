#[cfg(test)]
use super::DocumentState;
use super::payload::resolve_node_payload;
use super::raw::{PayloadInput, RawChunkInput, RawChunkPolicy};
use super::{Document, DocumentChunkRef, EditError};
use crate::frames::{EncodedFrames, FramesView};
use crate::payload::image::ImagePayloadError;
use crate::{ChunkFlags, ChunkId, ChunkType, frames::FramesAccessError};

impl<'a> DocumentChunkRef<'a> {
    /// 将此分块作为借用的 FRAMES 视图返回。
    pub fn frames(&self) -> Result<FramesView<'a>, FramesAccessError> {
        if self.chunk_type() != ChunkType::FRAMES {
            return Err(FramesAccessError::UnexpectedChunkType {
                actual: self.chunk_type(),
            });
        }
        resolve_node_payload(self.document(), self.node())
            .map_err(frames_access_resolution_error)?
            .frames_view(&self.document().payload_limits)
            .map_err(Into::into)
    }
}

impl<'a> Document<'a> {
    /// 追加借用的 FRAMES 负载，不解码也不重新编码。
    pub fn push_frames_view(&mut self, frames: FramesView<'a>) -> Result<ChunkId, EditError> {
        self.push_frames_view_with_flags(frames, ChunkFlags::NONE)
    }

    /// 追加带显式分块标志的借用 FRAMES 负载。
    pub fn push_frames_view_with_flags(
        &mut self,
        frames: FramesView<'a>,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        self.push_raw(RawChunkInput {
            chunk_type: ChunkType::FRAMES,
            flags,
            payload: PayloadInput::Borrowed(frames.payload_bytes()),
            policy: RawChunkPolicy::infer(),
        })
    }
}

impl Document<'_> {
    /// 按稳定身份解析一个经校验、零分配的 FRAMES 视图。
    ///
    /// 该视图保留源文件位置，以便根据实际分块位置校验声明的输入对齐。
    #[cfg(test)]
    pub(super) fn frames(&self, id: ChunkId) -> Result<FramesView<'_>, FramesAccessError> {
        let DocumentState::Chunk(chunks) = &self.state else {
            return Err(FramesAccessError::ChunkLayoutRequired);
        };
        let node = chunks
            .chunks
            .iter()
            .find(|node| node.id == id)
            .ok_or(FramesAccessError::InvalidChunkId)?;
        if node.chunk_type != ChunkType::FRAMES {
            return Err(FramesAccessError::UnexpectedChunkType {
                actual: node.chunk_type,
            });
        }

        let payload = resolve_node_payload(self, node).map_err(frames_access_resolution_error)?;
        payload
            .frames_view(&self.payload_limits)
            .map_err(Into::into)
    }

    /// 追加一个已完成的 FRAMES 序列，不设置分块标志。
    pub fn push_frames(&mut self, frames: EncodedFrames) -> Result<ChunkId, EditError> {
        self.push_frames_with_flags(frames, ChunkFlags::NONE)
    }

    /// 追加一个带显式分块标志的已完成 FRAMES 序列。
    pub fn push_frames_with_flags(
        &mut self,
        frames: EncodedFrames,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        let limits = self.payload_limits;
        self.push_typed_owned_with(ChunkType::FRAMES, flags, || {
            let payload = frames.into_payload();
            validate_frames(&payload, &limits)?;
            Ok(payload)
        })
    }

    /// 替换一个 FRAMES 序列，不改变分块身份或标志。
    pub(super) fn replace_frames(
        &mut self,
        id: ChunkId,
        frames: EncodedFrames,
    ) -> Result<(), EditError> {
        let limits = self.payload_limits;
        self.replace_typed_owned_with(
            id,
            ChunkType::FRAMES,
            || {
                let payload = frames.into_payload();
                validate_frames(&payload, &limits)?;
                Ok(payload)
            },
            |payload, existing| Ok(existing.bytes().is_some_and(|bytes| bytes == payload)),
            Ok,
            frames_edit_resolution_error,
        )
    }
}

/// 校验编码后的 FRAMES 负载，打开视图并验证其数据区。
///
/// # 参数
/// - `payload`: 待校验的 FRAMES 负载字节。
/// - `limits`: 负载解析与验证的上限配置。
///
/// # 返回值
/// 校验通过返回 `Ok(())`，失败返回 `EditError::InvalidFrames`。
fn validate_frames(payload: &[u8], limits: &crate::PayloadLimits) -> Result<(), EditError> {
    FramesView::open(payload, limits)
        .and_then(FramesView::validate_data)
        .map_err(EditError::InvalidFrames)
}

/// 将图像负载解析失败映射为 FRAMES 非连续负载错误。
fn frames_access_resolution_error(_: ImagePayloadError) -> FramesAccessError {
    FramesAccessError::NonContiguousPayload
}

/// 将图像负载解析失败映射为 FRAMES 非连续负载编辑错误。
fn frames_edit_resolution_error(_: ImagePayloadError) -> EditError {
    EditError::NonContiguousPayload {
        chunk_type: ChunkType::FRAMES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::EncodeOptions;
    use crate::frames::{FrameEncodingSet, FrameSequence, FramesEncoder};
    use crate::image::{ColorDescription, SampleLayout, SurfaceDescriptor};
    use crate::meta::Meta;
    use crate::{PayloadLimits, Reader};

    /// 构造一个含两帧、指定载荷字节与输入对齐的测试用 FRAMES 序列。
    ///
    /// # 参数
    /// - `value`: 第一帧首字节种子，后续字节逐位递增。
    /// - `input_alignment`: 输入对齐字节数，必须为有效对齐值。
    ///
    /// # 返回值
    /// 返回编码完成的 `EncodedFrames`。
    ///
    /// # Panic
    /// 若序列、表面描述符、编码配置或对齐参数无效则 panic。
    fn encoded(value: u8, input_alignment: u32) -> EncodedFrames {
        let sequence = FrameSequence::new(2, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(1)
            .unwrap();
        let surface =
            SurfaceDescriptor::new(2, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let profiles = FrameEncodingSet::lossless()
            .with_rle(false)
            .with_pixel(false)
            .with_lz4(false)
            .with_reversible_frequency(false)
            .with_delta(false);
        let mut encoder = FramesEncoder::new(sequence, surface)
            .unwrap()
            .with_profiles(profiles)
            .unwrap()
            .with_input_alignment(crate::ByteAlignment::new(input_alignment).unwrap())
            .unwrap();
        encoder.push(&[value, value + 1]).unwrap();
        encoder.push(&[value + 2, value + 3]).unwrap();
        encoder.finish().unwrap()
    }

    /// 验证类型化插入、访问与替换共用同一分区分块契约。
    #[test]
    fn typed_insert_access_and_replacement_share_the_sectioned_contract() {
        let mut document = Document::new();
        let id = document.push_frames(encoded(1, 1)).unwrap();
        let view = document.get(id).unwrap().frames().unwrap();
        assert_eq!(view.sequence().frame_count(), 2);
        assert_eq!(view.surface().sample_layout(), SampleLayout::A8);

        document
            .get_mut(id)
            .unwrap()
            .replace_frames(encoded(10, 1))
            .unwrap();
        assert_eq!(
            document
                .get(id)
                .unwrap()
                .frames()
                .unwrap()
                .sequence()
                .frame_count(),
            2
        );
        assert_eq!(document.get(id).unwrap().id(), id);
    }

    /// 验证写出器将按对齐要求的帧数据放在绝对地址上。
    #[test]
    fn writer_places_aligned_frame_data_at_an_absolute_address() {
        let mut document = Document::new();
        document.push_frames(encoded(1, 64)).unwrap();
        let bytes = document.encode(&EncodeOptions::new()).unwrap();
        let reader = Reader::open(&bytes).unwrap();
        reader
            .validate_known_payloads(&PayloadLimits::HOST)
            .unwrap();
        let chunk = reader.chunks().next().unwrap();
        let frames = chunk.frames(&PayloadLimits::HOST).unwrap().unwrap();
        assert_eq!(
            frames.input_alignment().map(crate::ByteAlignment::get),
            Ok(64)
        );
        assert_eq!(
            frames.media().validate_file_alignment(
                chunk.payload_offset(),
                crate::ByteAlignment::new(64).unwrap(),
            ),
            Ok(())
        );
    }

    /// 验证类型化访问会拒绝其它分块类型与未知 ID。
    #[test]
    fn typed_access_rejects_other_chunk_types_and_unknown_ids() {
        let mut document = Document::new();
        let meta = Meta::new();
        let meta_id = document.push_meta(&meta).unwrap();
        assert!(matches!(
            document.frames(meta_id),
            Err(FramesAccessError::UnexpectedChunkType {
                actual: ChunkType::META
            })
        ));
        assert_eq!(
            document.frames(ChunkId::new(99)),
            Err(FramesAccessError::InvalidChunkId)
        );
    }
}
