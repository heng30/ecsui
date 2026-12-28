use super::payload::resolve_node_payload;
use super::{Document, DocumentChunkRef, DocumentState, EditError};
use crate::palette::{Palette, PaletteDecodeError, PaletteEncodeError, PaletteView};
use crate::payload::image::ImagePayloadError;
use crate::{ChunkFlags, ChunkId, ChunkType, palette::PaletteAccessError};

impl<'a> DocumentChunkRef<'a> {
    /// 将该 chunk 作为借用的 PALETTE 视图返回。
    ///
    /// # 返回值
    /// 校验通过时返回借用负载的 `PaletteView`。
    ///
    /// # 错误
    /// chunk 类型不是 `ChunkType::PALETTE`、负载非连续或负载内容无效时返回对应错误。
    pub fn palette(&self) -> Result<PaletteView<'a>, PaletteAccessError> {
        if self.chunk_type() != ChunkType::PALETTE {
            return Err(PaletteAccessError::UnexpectedChunkType {
                actual: self.chunk_type(),
            });
        }
        let payload = resolve_node_payload(self.document(), self.node())
            .map_err(palette_access_resolution_error)?;
        let bytes = payload
            .bytes()
            .ok_or(PaletteAccessError::NonContiguousPayload)?;
        PaletteView::open_payload(bytes, &self.document().payload_limits).map_err(Into::into)
    }
}

impl Document<'_> {
    /// 按稳定标识解析一个经过校验、零分配的 PALETTE 视图。
    ///
    /// 文档保留的资源配置会限制颜色扫描范围。被保留的尾随字节不会阻止读取。
    ///
    /// # 参数
    /// - `id`: 要解析的 PALETTE chunk 标识。
    ///
    /// # 返回值
    /// 对应 chunk 的 `PaletteView`。
    ///
    /// # 错误
    /// 文档不是 CHUNK 布局、标识不存在、chunk 类型不匹配、负载非连续或负载无效时返回错误。
    pub(super) fn palette_at(&self, id: ChunkId) -> Result<PaletteView<'_>, PaletteAccessError> {
        let DocumentState::Chunk(chunks) = &self.state else {
            return Err(PaletteAccessError::ChunkLayoutRequired);
        };
        let node = chunks
            .chunks
            .iter()
            .find(|node| node.id == id)
            .ok_or(PaletteAccessError::InvalidChunkId)?;
        if node.chunk_type != ChunkType::PALETTE {
            return Err(PaletteAccessError::UnexpectedChunkType {
                actual: node.chunk_type,
            });
        }

        let payload = resolve_node_payload(self, node).map_err(palette_access_resolution_error)?;
        let bytes = payload
            .bytes()
            .ok_or(PaletteAccessError::NonContiguousPayload)?;
        PaletteView::open_payload(bytes, &self.payload_limits).map_err(Into::into)
    }

    /// 追加一个不带 chunk 标志的已校验 PALETTE 负载。
    ///
    /// # 参数
    /// - `palette`: 要编码并追加入文档的调色板。
    ///
    /// # 返回值
    /// 新创建 chunk 的稳定标识。
    ///
    /// # 错误
    /// 调色板无效、超出负载上限或分配失败时返回 `EditError`。
    pub fn push_palette(&mut self, palette: &Palette) -> Result<ChunkId, EditError> {
        self.push_palette_with_flags(palette, ChunkFlags::NONE)
    }

    /// 追加一个带显式 chunk 标志的已校验 PALETTE 负载。
    ///
    /// 在提交一次规范负载分配之前，会先检查结构门槛与保留的资源上限。
    ///
    /// # 参数
    /// - `palette`: 要编码并追加入文档的调色板。
    /// - `flags`: 新 chunk 使用的标志位。
    ///
    /// # 返回值
    /// 新创建 chunk 的稳定标识。
    ///
    /// # 错误
    /// 调色板无效、标志不允许、超出负载上限或分配失败时返回 `EditError`。
    pub fn push_palette_with_flags(
        &mut self,
        palette: &Palette,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        let limits = self.payload_limits;
        self.push_typed_owned_with(ChunkType::PALETTE, flags, || {
            let plan = palette.payload_plan().map_err(EditError::InvalidPalette)?;
            plan.validate_limits(&limits)
                .map_err(invalid_palette_decode_error)?;
            plan.payload_to_vec().map_err(palette_encode_error_for_edit)
        })
    }

    /// 替换指定 PALETTE 负载，但不改变其标识与描述符。
    ///
    /// 与现有规范字节完全相同时视为空操作。成功替换会在单个拥有的规范负载中保留
    /// 颜色顺序与重复项。
    ///
    /// # 参数
    /// - `id`: 要替换的 PALETTE chunk 标识。
    /// - `palette`: 新的调色板内容。
    ///
    /// # 返回值
    /// 替换成功（或内容相同）时返回 `Ok(())`。
    ///
    /// # 错误
    /// 文档不可变、标识无效、chunk 类型不符、保留位受限、调色板无效、超出上限或分配失败时返回 `EditError`。
    pub(super) fn replace_palette(
        &mut self,
        id: ChunkId,
        palette: &Palette,
    ) -> Result<(), EditError> {
        let limits = self.payload_limits;
        self.replace_typed_owned_with(
            id,
            ChunkType::PALETTE,
            || {
                let plan = palette.payload_plan().map_err(EditError::InvalidPalette)?;
                plan.validate_limits(&limits)
                    .map_err(invalid_palette_decode_error)?;
                Ok(plan)
            },
            |plan, existing| {
                Ok(existing
                    .bytes()
                    .is_some_and(|payload| (*plan).equals_payload(payload)))
            },
            |plan| plan.payload_to_vec().map_err(palette_encode_error_for_edit),
            palette_edit_resolution_error,
        )
    }

    /// 解码指定 PALETTE chunk 的内容，供后续原地编辑使用。
    ///
    /// # 参数
    /// - `id`: 要编辑的 PALETTE chunk 标识。
    ///
    /// # 返回值
    /// 解码得到的拥有式 `Palette` 副本。
    ///
    /// # 错误
    /// 文档不可变、标识无效、类型不符、负载无效或超出解码上限时返回 `EditError`。
    pub(super) fn begin_palette_edit(&mut self, id: ChunkId) -> Result<Palette, EditError> {
        self.ensure_mutable()?;
        let limits = self.payload_limits;
        let view = self.palette_at(id).map_err(palette_access_error_for_edit)?;
        Palette::decode_view_with_limits(view, &limits).map_err(invalid_palette_decode_error)
    }
}

/// 将调色板解码错误映射为编辑错误。
///
/// # 参数
/// - `error`: 调色板解码阶段返回的错误。
///
/// # 返回值
/// 分配失败映射为 `EditError::AllocationFailed`，其余映射为 `EditError::InvalidPalette`。
fn invalid_palette_decode_error(error: PaletteDecodeError) -> EditError {
    match error {
        PaletteDecodeError::AllocationFailed => EditError::AllocationFailed,
        error => EditError::InvalidPalette(PaletteEncodeError::InvalidPayload(error)),
    }
}

/// 将调色板编码错误映射为编辑错误。
///
/// # 参数
/// - `error`: 调色板编码阶段返回的错误。
///
/// # 返回值
/// 分配失败（含解码阶段分配失败）映射为 `EditError::AllocationFailed`，其余映射为 `EditError::InvalidPalette`。
fn palette_encode_error_for_edit(error: PaletteEncodeError) -> EditError {
    match error {
        PaletteEncodeError::AllocationFailed
        | PaletteEncodeError::InvalidPayload(PaletteDecodeError::AllocationFailed) => {
            EditError::AllocationFailed
        }
        error => EditError::InvalidPalette(error),
    }
}

/// 将负载解析错误映射为调色板访问错误。
///
/// # 参数
/// - `_`: 被忽略的图像负载解析错误；解析阶段只可能因尺寸溢出失败。
///
/// # 返回值
/// 始终返回表示尺寸溢出的 `PaletteAccessError::InvalidPayload`。
fn palette_access_resolution_error(_: ImagePayloadError) -> PaletteAccessError {
    PaletteAccessError::InvalidPayload(PaletteDecodeError::SizeOverflow)
}

/// 将负载解析错误映射为调色板编辑错误。
///
/// # 参数
/// - `_`: 被忽略的图像负载解析错误；解析阶段只可能因尺寸溢出失败。
///
/// # 返回值
/// 始终返回由尺寸溢出转换得到的 `EditError::InvalidPalette`。
fn palette_edit_resolution_error(_: ImagePayloadError) -> EditError {
    invalid_palette_decode_error(PaletteDecodeError::SizeOverflow)
}

/// 将调色板访问错误映射为编辑错误。
///
/// # 参数
/// - `error`: 调色板访问阶段返回的错误。
///
/// # 返回值
/// 与输入一一对应的 `EditError` 变体；负载无效时复用解码错误映射。
fn palette_access_error_for_edit(error: PaletteAccessError) -> EditError {
    match error {
        PaletteAccessError::ChunkLayoutRequired => EditError::ChunkLayoutRequired,
        PaletteAccessError::InvalidChunkId => EditError::InvalidChunkId,
        PaletteAccessError::UnexpectedChunkType { .. } => EditError::InvalidChunkType,
        PaletteAccessError::NonContiguousPayload => EditError::NonContiguousPayload {
            chunk_type: ChunkType::PALETTE,
        },
        PaletteAccessError::InvalidPayload(error) => invalid_palette_decode_error(error),
    }
}

#[cfg(test)]
mod tests {
    use alloc::{borrow::Cow, vec, vec::Vec};
    use core::mem::size_of;

    use super::*;
    use crate::document::{
        CriticalAssumption, EncodeOptions, OpenOptions, PayloadInput, PayloadOrigin, RawChunkInput,
        RawChunkPolicy, RelocationAssumption, ReservedBitsPolicy,
    };
    use crate::extension::SourcePolicy;
    use crate::{ColorFormat, ImageAsset, PayloadLimits, crc32, encode_chunks, types::Color};

    /// 用给定序号构造 chunk 标识。
    ///
    /// # 参数
    /// - `counter`: 标识序号。
    ///
    /// # 返回值
    /// 序号对应的 `ChunkId`。
    fn id(counter: u32) -> ChunkId {
        ChunkId::new(counter)
    }

    /// 构造包含重复颜色的示例调色板，用于测试顺序、重复项与透明度保持。
    ///
    /// # 返回值
    /// 含 3 个颜色项的 `Palette`。
    fn sample_palette() -> Palette {
        Palette::from_colors(vec![
            Color::rgba(0x10, 0x20, 0x30, 0x40),
            Color::rgba(0xaa, 0xbb, 0xcc, 0xdd),
            Color::rgba(0x10, 0x20, 0x30, 0x40),
        ])
    }

    /// 将单个 PALETTE chunk 编码为完整 MIRX 文件字节。
    ///
    /// # 参数
    /// - `payload`: PALETTE 负载字节。
    /// - `flags`: chunk 标志位。
    ///
    /// # 返回值
    /// 编码后的文件字节向量。
    fn palette_file(payload: &[u8], flags: ChunkFlags) -> Vec<u8> {
        encode_chunks(&[(ChunkType::PALETTE.raw(), flags.bits(), payload)])
    }

    /// 构造显式接受负载但不授予保留位能力的原始 chunk 策略。
    ///
    /// # 返回值
    /// 可重定位、语义已知且拒绝保留位的 `RawChunkPolicy`。
    fn explicit_policy() -> RawChunkPolicy {
        RawChunkPolicy {
            relocation: RelocationAssumption::AssumeRelocatable,
            critical_semantics: CriticalAssumption::AssumeCriticalUnderstood,
            reserved_flag_bits: ReservedBitsPolicy::Reject,
        }
    }

    /// 验证类型化追加、查询与重开文档后仍保持颜色顺序、重复项与 alpha 值。
    #[test]
    fn typed_push_query_and_reopen_preserve_order_duplicates_and_alpha() {
        let expected = sample_palette();
        let mut document = Document::new();
        let palette_id = document
            .push_palette_with_flags(&expected, ChunkFlags::CRITICAL)
            .unwrap();

        assert_eq!(palette_id, id(0));
        assert_eq!(
            document.get(palette_id).unwrap().payload_origin(),
            PayloadOrigin::OWNED
        );
        assert_eq!(
            document
                .get(palette_id)
                .unwrap()
                .palette()
                .unwrap()
                .colors()
                .iter()
                .collect::<Vec<_>>(),
            expected.colors
        );

        let encoded = document.encode(&EncodeOptions::new()).unwrap();
        let reopened = Document::open(&encoded).unwrap();
        let reopened_id = reopened.chunks().next().unwrap().id();
        let view = reopened.palette_at(reopened_id).unwrap();
        assert_eq!(view.len(), 3);
        assert_eq!(view.colors().get(0), view.colors().get(2));
        assert_eq!(view.colors().get(1).unwrap().a, 0xdd);
    }

    /// 验证相同内容替换不改变存储，内容变更替换时保留 chunk 标识。
    #[test]
    fn exact_replacement_is_a_storage_noop_and_changed_replacement_keeps_identity() {
        let expected = sample_palette();
        let payload = expected.encode_payload().unwrap();
        let source = palette_file(&payload, ChunkFlags::NONE);
        let mut document = Document::open(&source).unwrap();
        let palette_id = document.chunks().next().unwrap().id();
        let pointer = document
            .get(palette_id)
            .unwrap()
            .payload_bytes()
            .unwrap()
            .as_ptr();

        document.replace_palette(palette_id, &expected).unwrap();
        assert!(!document.is_dirty());
        assert_eq!(
            document
                .get(palette_id)
                .unwrap()
                .payload_bytes()
                .unwrap()
                .as_ptr(),
            pointer
        );

        let mut changed = expected.clone();
        changed.colors[1] = Color::rgba(1, 2, 3, 4);
        document.replace_palette(palette_id, &changed).unwrap();
        assert!(document.is_dirty());
        assert_eq!(document.chunks().next().unwrap().id(), palette_id);
        assert_eq!(
            document.get(palette_id).unwrap().payload_origin(),
            PayloadOrigin::OWNED
        );
        assert_eq!(
            document.palette_at(palette_id).unwrap().colors().get(1),
            Some(Color::rgba(1, 2, 3, 4))
        );
    }

    /// 验证调色板编辑只有在显式调用 `commit` 后才会提交，未提交的丢弃不改变文档。
    #[test]
    fn edits_commit_only_after_explicit_commit() {
        let payload = sample_palette().encode_payload().unwrap();
        let source = palette_file(&payload, ChunkFlags::NONE);
        let mut document = Document::open(&source).unwrap();
        let palette_id = document.chunks().next().unwrap().id();

        let mut edit = document
            .get_mut(palette_id)
            .unwrap()
            .edit_palette()
            .unwrap();
        edit.insert(1, Color::rgba(0x01, 0x02, 0x03, 0x04)).unwrap();
        edit.move_color(3, 0).unwrap();
        edit.commit().unwrap();
        assert_eq!(
            document
                .palette_at(palette_id)
                .unwrap()
                .colors()
                .iter()
                .collect::<Vec<_>>(),
            [
                Color::rgba(0x10, 0x20, 0x30, 0x40),
                Color::rgba(0x10, 0x20, 0x30, 0x40),
                Color::rgba(0x01, 0x02, 0x03, 0x04),
                Color::rgba(0xaa, 0xbb, 0xcc, 0xdd),
            ]
        );

        let before = document.encode(&EncodeOptions::new()).unwrap();
        drop(
            document
                .get_mut(palette_id)
                .unwrap()
                .edit_palette()
                .unwrap(),
        );
        assert_eq!(document.encode(&EncodeOptions::new()).unwrap(), before);

        assert!(document.get_mut(id(99)).is_none());
    }

    /// 验证保留的资源上限能区分借用读取与拥有式编辑/写入，且超限时不产生 chunk。
    #[test]
    fn retained_limits_separate_borrowed_reads_from_owned_edits_and_writes() {
        let expected = sample_palette();
        let payload = expected.encode_payload().unwrap();
        let source = palette_file(&payload, ChunkFlags::NONE);
        let decoded = expected.colors.len() * size_of::<Color>();
        let exact = PayloadLimits::HOST
            .with_max_palette_colors(3)
            .with_max_decoded_bytes(decoded);
        let borrowed_only = exact.with_max_decoded_bytes(0);
        let options = OpenOptions::new().with_payload_limits(borrowed_only);
        let mut document = Document::open_with(&source, &options).unwrap();
        let palette_id = document.chunks().next().unwrap().id();

        assert_eq!(document.palette_at(palette_id).unwrap().len(), 3);
        assert!(matches!(
            document.get_mut(palette_id).unwrap().edit_palette(),
            Err(EditError::InvalidPalette(
                PaletteEncodeError::InvalidPayload(PaletteDecodeError::DecodedBytesLimitExceeded {
                    needed,
                    limit: 0,
                })
            )) if needed == decoded
        ));

        let mut authored = Document::new_with_limits(exact.with_max_palette_colors(2));
        assert_eq!(
            authored.push_palette(&expected),
            Err(EditError::InvalidPalette(
                PaletteEncodeError::InvalidPayload(PaletteDecodeError::TooManyColors {
                    count: 3,
                    limit: 2,
                })
            ))
        );
        assert_eq!(authored.chunks().len(), 0);

        let mut authored = Document::new_with_limits(exact.with_max_decoded_bytes(decoded - 1));
        assert!(matches!(
            authored.push_palette(&expected),
            Err(EditError::InvalidPalette(
                PaletteEncodeError::InvalidPayload(
                    PaletteDecodeError::DecodedBytesLimitExceeded { .. }
                )
            ))
        ));
        assert_eq!(authored.chunks().len(), 0);
    }

    /// 验证原始 chunk 推断能识别合法调色板，并向显式策略保留无效负载的解析失败。
    #[test]
    fn raw_inference_recognizes_valid_palette_and_keeps_invalid_payloads_explicit() {
        let payload = sample_palette().encode_payload().unwrap();
        let mut document = Document::new();
        let valid_id = document
            .push_raw(RawChunkInput {
                chunk_type: ChunkType::PALETTE,
                flags: ChunkFlags::CRITICAL,
                payload: PayloadInput::Borrowed(&payload),
                policy: RawChunkPolicy::infer(),
            })
            .unwrap();
        assert_eq!(document.palette_at(valid_id).unwrap().len(), 3);

        let mut invalid = payload.clone();
        let last = invalid.len() - 1;
        invalid[last] ^= 0x80;
        assert!(matches!(
            document.push_raw(RawChunkInput {
                chunk_type: ChunkType::PALETTE,
                flags: ChunkFlags::CRITICAL,
                payload: PayloadInput::Borrowed(&invalid),
                policy: RawChunkPolicy::infer(),
            }),
            Err(EditError::InvalidPalette(
                PaletteEncodeError::InvalidPayload(PaletteDecodeError::CrcMismatch { .. })
            ))
        ));
        assert_eq!(document.chunks().len(), 1);

        let opaque_id = document
            .push_raw(RawChunkInput {
                chunk_type: ChunkType::PALETTE,
                flags: ChunkFlags::CRITICAL,
                payload: PayloadInput::Borrowed(&invalid),
                policy: explicit_policy(),
            })
            .unwrap();
        assert!(matches!(
            document.palette_at(opaque_id),
            Err(PaletteAccessError::InvalidPayload(
                PaletteDecodeError::CrcMismatch { .. }
            ))
        ));
    }

    /// 验证各类访问错误都能正确上报，保留标志位在重写时遵循对应策略。
    #[test]
    fn access_errors_and_reserved_flag_rewrites_are_explicit() {
        let pixels = [0u8; 1];
        let flat = Document::new_flat(ImageAsset::new(
            1,
            1,
            ColorFormat::A8,
            ColorFormat::A8.minimum_stride(1).unwrap(),
            Cow::Borrowed(&pixels),
        ))
        .unwrap();
        assert_eq!(
            flat.palette_at(id(0)),
            Err(PaletteAccessError::ChunkLayoutRequired)
        );

        let expected = sample_palette();
        let payload = expected.encode_payload().unwrap();
        let source = palette_file(&payload, ChunkFlags::from_bits_retain(0x0002));
        let mut document = Document::open(&source).unwrap();
        let palette_id = document.chunks().next().unwrap().id();
        assert_eq!(
            document.palette_at(id(99)),
            Err(PaletteAccessError::InvalidChunkId)
        );

        document.replace_palette(palette_id, &expected).unwrap();
        assert!(!document.is_dirty());
        let mut changed = expected.clone();
        changed.colors.push(Color::rgb(1, 2, 3));
        assert_eq!(
            document.replace_palette(palette_id, &changed),
            Err(EditError::ReservedFlagBits { bits: 0x0002 })
        );
        assert!(!document.is_dirty());

        let policies = [SourcePolicy {
            chunk_type: ChunkType::PALETTE,
            policy: RawChunkPolicy {
                relocation: RelocationAssumption::Infer,
                critical_semantics: CriticalAssumption::Infer,
                reserved_flag_bits: ReservedBitsPolicy::Preserve,
            },
        }];
        let options = OpenOptions::new().with_source_policies(&policies);
        let mut preserving = Document::open_with(&source, &options).unwrap();
        let palette_id = preserving.chunks().next().unwrap().id();
        preserving.replace_palette(palette_id, &changed).unwrap();
        assert_eq!(preserving.get(palette_id).unwrap().flags().bits(), 0x0002);
        assert_eq!(preserving.palette_at(palette_id).unwrap().len(), 4);

        let malformed = {
            let mut bytes = payload.clone();
            bytes[2] = 1;
            let covered_len = bytes.len() - 4;
            let checksum = crc32(&bytes[..covered_len]);
            bytes[covered_len..].copy_from_slice(&checksum.to_le_bytes());
            bytes
        };
        let source = palette_file(&malformed, ChunkFlags::NONE);
        let opaque = Document::open(&source).unwrap();
        let palette_id = opaque.chunks().next().unwrap().id();
        assert_eq!(
            opaque.palette_at(palette_id),
            Err(PaletteAccessError::InvalidPayload(
                PaletteDecodeError::UnknownFlags(1)
            ))
        );

        let mut wrong_type = Document::new();
        let font_id = wrong_type
            .push_raw(RawChunkInput {
                chunk_type: ChunkType::FONT,
                flags: ChunkFlags::NONE,
                payload: PayloadInput::Borrowed(b"opaque"),
                policy: explicit_policy(),
            })
            .unwrap();
        assert_eq!(
            wrong_type.palette_at(font_id),
            Err(PaletteAccessError::UnexpectedChunkType {
                actual: ChunkType::FONT,
            })
        );

        let mut segmented = Document::new_flat(ImageAsset::new(
            1,
            1,
            ColorFormat::A8,
            1,
            Cow::Borrowed(&pixels),
        ))
        .unwrap();
        segmented.push_palette(&expected).unwrap();
        let image_id = segmented.chunks().next().unwrap().id();
        segmented.clear_primary().unwrap();
        segmented
            .set_type(image_id, ChunkType::PALETTE, explicit_policy())
            .unwrap();
        assert_eq!(
            segmented.palette_at(image_id),
            Err(PaletteAccessError::NonContiguousPayload)
        );
    }
}
