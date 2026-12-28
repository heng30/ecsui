use super::payload::resolve_node_payload;
use super::{Document, DocumentChunkRef, DocumentState, EditError};
use crate::meta::{Meta, MetaDecodeError, MetaEncodeError, MetaView};
use crate::payload::image::ImagePayloadError;
use crate::{ChunkFlags, ChunkId, ChunkType, meta::MetaAccessError};

impl<'a> DocumentChunkRef<'a> {
    /// 将该分块作为借用的 META 视图返回。
    ///
    /// # 错误
    /// 分块类型不是 `META` 时返回 `MetaAccessError::UnexpectedChunkType`；
    /// 负载不连续或无法解析时返回对应的 `MetaAccessError`。
    pub fn meta(&self) -> Result<MetaView<'a>, MetaAccessError> {
        if self.chunk_type() != ChunkType::META {
            return Err(MetaAccessError::UnexpectedChunkType {
                actual: self.chunk_type(),
            });
        }
        let payload = resolve_node_payload(self.document(), self.node())
            .map_err(meta_access_resolution_error)?;
        let bytes = payload
            .bytes()
            .ok_or(MetaAccessError::NonContiguousPayload)?;
        MetaView::open_payload(bytes, &self.document().payload_limits).map_err(Into::into)
    }
}

impl Document<'_> {
    /// 按稳定标识解析一个已校验、零分配的 META 视图。
    ///
    /// 文档保留的资源配置限制条目扫描与键/值字节总量。保留的尾部字节不会阻断读取。
    ///
    /// # 参数
    /// - `id`: 目标分块的稳定标识
    ///
    /// # 错误
    /// 文档不是 CHUNK 布局、标识不存在、类型不匹配、负载不连续或解码失败时返回对应的
    /// `MetaAccessError`。
    pub(super) fn meta_at(&self, id: ChunkId) -> Result<MetaView<'_>, MetaAccessError> {
        let DocumentState::Chunk(chunks) = &self.state else {
            return Err(MetaAccessError::ChunkLayoutRequired);
        };
        let node = chunks
            .chunks
            .iter()
            .find(|node| node.id == id)
            .ok_or(MetaAccessError::InvalidChunkId)?;
        if node.chunk_type != ChunkType::META {
            return Err(MetaAccessError::UnexpectedChunkType {
                actual: node.chunk_type,
            });
        }

        let payload = resolve_node_payload(self, node).map_err(meta_access_resolution_error)?;
        let bytes = payload
            .bytes()
            .ok_or(MetaAccessError::NonContiguousPayload)?;
        MetaView::open_payload(bytes, &self.payload_limits).map_err(Into::into)
    }

    /// 追加一个已校验的 META 负载，不设置分块标志。
    pub fn push_meta(&mut self, meta: &Meta) -> Result<ChunkId, EditError> {
        self.push_meta_with_flags(meta, ChunkFlags::NONE)
    }

    /// 追加一个已校验的 META 负载，并指定分块标志。
    ///
    /// 在提交单个规范负载分配之前，先检查结构门槛与保留的资源限制。
    ///
    /// # 参数
    /// - `meta`: 待写入的元数据
    /// - `flags`: 分块标志
    ///
    /// # 错误
    /// 负载规划、限额校验或编码失败时返回 `EditError`。
    pub fn push_meta_with_flags(
        &mut self,
        meta: &Meta,
        flags: ChunkFlags,
    ) -> Result<ChunkId, EditError> {
        let limits = self.payload_limits;
        self.push_typed_owned_with(ChunkType::META, flags, || {
            let plan = meta.payload_plan().map_err(EditError::InvalidMeta)?;
            plan.validate_limits(&limits)
                .map_err(invalid_meta_decode_error)?;
            plan.payload_to_vec().map_err(meta_encode_error_for_edit)
        })
    }

    /// 替换一个 META 负载，不改变其标识与描述符。
    ///
    /// 规范字节完全一致时视为无操作。成功变更后以单个拥有所有权的规范负载保留条目
    /// 顺序与重复键。
    ///
    /// # 参数
    /// - `id`: 目标分块的稳定标识
    /// - `meta`: 新元数据
    ///
    /// # 错误
    /// 负载规划、限额校验、比较或编码失败时返回 `EditError`。
    pub(super) fn replace_meta(&mut self, id: ChunkId, meta: &Meta) -> Result<(), EditError> {
        let limits = self.payload_limits;
        self.replace_typed_owned_with(
            id,
            ChunkType::META,
            || {
                let plan = meta.payload_plan().map_err(EditError::InvalidMeta)?;
                plan.validate_limits(&limits)
                    .map_err(invalid_meta_decode_error)?;
                Ok(plan)
            },
            |plan, existing| {
                Ok(existing
                    .bytes()
                    .is_some_and(|payload| (*plan).equals_payload(payload)))
            },
            |plan| plan.payload_to_vec().map_err(meta_encode_error_for_edit),
            meta_edit_resolution_error,
        )
    }

    /// 为指定 META 分块开启一次编辑，返回解码后的可编辑元数据。
    ///
    /// 文档处于只读状态（保留了尾部字节）时拒绝编辑；解码受文档保留的资源上限约束。
    ///
    /// # 参数
    /// - `id`: 目标分块的稳定标识
    ///
    /// # 错误
    /// 文档只读、布局/标识/类型无效或解码失败时返回对应的 `EditError`。
    pub(super) fn begin_meta_edit(&mut self, id: ChunkId) -> Result<Meta, EditError> {
        self.ensure_mutable()?;
        let limits = self.payload_limits;
        let view = self.meta_at(id).map_err(meta_access_error_for_edit)?;
        Meta::decode_view_with_limits(view, &limits).map_err(invalid_meta_decode_error)
    }
}

/// 将元数据解码错误映射为编辑错误。
///
/// 分配失败映射为 `EditError::AllocationFailed`，其余映射为
/// `EditError::InvalidMeta` 包裹的非法负载错误。
fn invalid_meta_decode_error(error: MetaDecodeError) -> EditError {
    match error {
        MetaDecodeError::AllocationFailed => EditError::AllocationFailed,
        error => EditError::InvalidMeta(MetaEncodeError::InvalidPayload(error)),
    }
}

/// 将元数据编码错误映射为编辑错误。
///
/// 分配失败或由分配失败引起的非法负载映射为 `EditError::AllocationFailed`，
/// 其余保留为 `EditError::InvalidMeta`。
fn meta_encode_error_for_edit(error: MetaEncodeError) -> EditError {
    match error {
        MetaEncodeError::AllocationFailed
        | MetaEncodeError::InvalidPayload(MetaDecodeError::AllocationFailed) => {
            EditError::AllocationFailed
        }
        error => EditError::InvalidMeta(error),
    }
}

/// 将负载解析错误映射为 META 访问错误，固定返回尺寸溢出错误。
fn meta_access_resolution_error(_: ImagePayloadError) -> MetaAccessError {
    MetaAccessError::InvalidPayload(MetaDecodeError::SizeOverflow)
}

/// 将负载解析错误映射为 META 编辑错误，固定按尺寸溢出处理。
fn meta_edit_resolution_error(_: ImagePayloadError) -> EditError {
    invalid_meta_decode_error(MetaDecodeError::SizeOverflow)
}

/// 将读取路径的 `MetaAccessError` 映射为编辑路径的 `EditError`。
///
/// `ChunkLayoutRequired`、`InvalidChunkId` 原样对应；类型不匹配变为
/// `InvalidChunkType`；不连续变为 `NonContiguousPayload`；其余按解码错误映射。
fn meta_access_error_for_edit(error: MetaAccessError) -> EditError {
    match error {
        MetaAccessError::ChunkLayoutRequired => EditError::ChunkLayoutRequired,
        MetaAccessError::InvalidChunkId => EditError::InvalidChunkId,
        MetaAccessError::UnexpectedChunkType { .. } => EditError::InvalidChunkType,
        MetaAccessError::NonContiguousPayload => EditError::NonContiguousPayload {
            chunk_type: ChunkType::META,
        },
        MetaAccessError::InvalidPayload(error) => invalid_meta_decode_error(error),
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
    use crate::meta::{MetaEntry, MetaValue, MetaValueRef};
    use crate::{ColorFormat, ImageAsset, PayloadLimits, crc32, encode_chunks};

    /// 用给定计数器值构造分块标识，便于测试直接指定编号。
    fn id(counter: u32) -> ChunkId {
        ChunkId::new(counter)
    }

    /// 构造包含重复键文本/字节条目与扩展条目的示例元数据，供各用例共享。
    fn sample_meta() -> Meta {
        Meta::from_entries(vec![
            MetaEntry::text("tag", "first"),
            MetaEntry::bytes("tag", vec![0x00, 0xff]),
            MetaEntry::extension("vendor", 0x80, 0xa5, vec![1, 2, 3]),
        ])
    }

    /// 估算元数据解码后占用的字节数：条目结构开销加上所有键与值的字节长度。
    fn decoded_bytes(meta: &Meta) -> usize {
        meta.entries.len() * size_of::<MetaEntry>()
            + meta
                .entries
                .iter()
                .map(|entry| {
                    entry.key.len()
                        + match &entry.value {
                            MetaValue::Text(value) => value.len(),
                            MetaValue::Bytes(value) | MetaValue::Extension { bytes: value, .. } => {
                                value.len()
                            }
                        }
                })
                .sum::<usize>()
    }

    /// 将单个 META 负载包装为带指定标志的完整 CHUNK 文件字节。
    fn meta_file(payload: &[u8], flags: ChunkFlags) -> Vec<u8> {
        encode_chunks(&[(ChunkType::META.raw(), flags.bits(), payload)])
    }

    /// 返回显式声明可重定位、关键语义已知且拒绝未知保留位的原始分块策略。
    fn explicit_policy() -> RawChunkPolicy {
        RawChunkPolicy {
            relocation: RelocationAssumption::AssumeRelocatable,
            critical_semantics: CriticalAssumption::AssumeCriticalUnderstood,
            reserved_flag_bits: ReservedBitsPolicy::Reject,
        }
    }

    /// 验证类型化追加、查询与重新打开后条目顺序、重复键和扩展条目都能保真。
    #[test]
    fn typed_push_query_and_reopen_preserve_order_duplicates_and_extensions() {
        let expected = sample_meta();
        let mut document = Document::new();
        let meta_id = document
            .push_meta_with_flags(&expected, ChunkFlags::CRITICAL)
            .unwrap();

        assert_eq!(meta_id, id(0));
        assert_eq!(
            document.get(meta_id).unwrap().payload_origin(),
            PayloadOrigin::OWNED
        );
        assert_eq!(
            document
                .get(meta_id)
                .unwrap()
                .meta()
                .unwrap()
                .get_all("tag")
                .map(|entry| entry.value)
                .collect::<Vec<_>>(),
            [
                MetaValueRef::Text("first"),
                MetaValueRef::Bytes(&[0x00, 0xff]),
            ]
        );

        let encoded = document.encode(&EncodeOptions::new()).unwrap();
        let reopened = Document::open(&encoded).unwrap();
        let reopened_id = reopened.chunks().next().unwrap().id();
        let view = reopened.meta_at(reopened_id).unwrap();
        assert_eq!(view.len(), 3);
        assert_eq!(
            view.get_last("vendor").unwrap().value,
            MetaValueRef::Extension {
                kind: 0x80,
                flags: 0xa5,
                bytes: &[1, 2, 3],
            }
        );
    }

    /// 验证内容完全相同的替换不改变存储且不置脏，内容变化时保持分块标识不变。
    #[test]
    fn exact_replacement_is_a_storage_noop_and_changed_replacement_keeps_identity() {
        let expected = sample_meta();
        let payload = expected.encode_payload().unwrap();
        let source = meta_file(&payload, ChunkFlags::NONE);
        let mut document = Document::open(&source).unwrap();
        let meta_id = document.chunks().next().unwrap().id();
        let pointer = document
            .get(meta_id)
            .unwrap()
            .payload_bytes()
            .unwrap()
            .as_ptr();

        document.replace_meta(meta_id, &expected).unwrap();
        assert!(!document.is_dirty());
        assert_eq!(
            document
                .get(meta_id)
                .unwrap()
                .payload_bytes()
                .unwrap()
                .as_ptr(),
            pointer
        );

        let mut changed = expected.clone();
        changed.entries[0] = MetaEntry::text("tag", "changed");
        document.replace_meta(meta_id, &changed).unwrap();
        assert!(document.is_dirty());
        assert_eq!(document.chunks().next().unwrap().id(), meta_id);
        assert_eq!(
            document.get(meta_id).unwrap().payload_origin(),
            PayloadOrigin::OWNED
        );
        assert_eq!(
            document
                .meta_at(meta_id)
                .unwrap()
                .get_first("tag")
                .unwrap()
                .value,
            MetaValueRef::Text("changed")
        );
    }

    /// 验证编辑只有在显式 `commit` 且通过校验后才生效，未提交或非法编辑不影响文档。
    #[test]
    fn edits_commit_only_after_explicit_commit_and_validation() {
        let payload = sample_meta().encode_payload().unwrap();
        let source = meta_file(&payload, ChunkFlags::NONE);
        let mut document = Document::open(&source).unwrap();
        let meta_id = document.chunks().next().unwrap().id();

        let mut edit = document.get_mut(meta_id).unwrap().edit_meta().unwrap();
        edit.insert(1, MetaEntry::text("tag", "middle")).unwrap();
        edit.commit().unwrap();
        assert_eq!(
            document
                .meta_at(meta_id)
                .unwrap()
                .get_all("tag")
                .map(|entry| entry.value)
                .collect::<Vec<_>>(),
            [
                MetaValueRef::Text("first"),
                MetaValueRef::Text("middle"),
                MetaValueRef::Bytes(&[0x00, 0xff]),
            ]
        );

        let before = document.encode(&EncodeOptions::new()).unwrap();
        drop(document.get_mut(meta_id).unwrap().edit_meta().unwrap());
        assert_eq!(document.encode(&EncodeOptions::new()).unwrap(), before);

        let mut edit = document.get_mut(meta_id).unwrap().edit_meta().unwrap();
        edit.entries.push(MetaEntry::text("", "invalid"));
        assert!(matches!(
            edit.commit(),
            Err(EditError::InvalidMeta(MetaEncodeError::InvalidPayload(
                MetaDecodeError::EmptyKey { .. }
            )))
        ));
        assert_eq!(document.encode(&EncodeOptions::new()).unwrap(), before);

        assert!(document.get_mut(id(99)).is_none());
    }

    /// 验证保留的资源上限区分借用读取与拥有型编辑，超出限额时拒绝并保持文档不变。
    #[test]
    fn retained_limits_separate_borrowed_reads_from_owned_edits() {
        let expected = sample_meta();
        let payload = expected.encode_payload().unwrap();
        let source = meta_file(&payload, ChunkFlags::NONE);
        let meta_bytes = expected
            .entries
            .iter()
            .map(|entry| {
                entry.key.len()
                    + match &entry.value {
                        MetaValue::Text(value) => value.len(),
                        MetaValue::Bytes(value) | MetaValue::Extension { bytes: value, .. } => {
                            value.len()
                        }
                    }
            })
            .sum::<usize>();
        let decoded = decoded_bytes(&expected);
        let exact = PayloadLimits::HOST
            .with_max_meta_entries(3)
            .with_max_meta_bytes(meta_bytes)
            .with_max_decoded_bytes(decoded);
        let borrowed_only = exact.with_max_decoded_bytes(0);
        let options = OpenOptions::new().with_payload_limits(borrowed_only);
        let mut document = Document::open_with(&source, &options).unwrap();
        let meta_id = document.chunks().next().unwrap().id();

        assert_eq!(document.meta_at(meta_id).unwrap().len(), 3);
        assert!(matches!(
            document.get_mut(meta_id).unwrap().edit_meta(),
            Err(EditError::InvalidMeta(MetaEncodeError::InvalidPayload(
                MetaDecodeError::DecodedBytesLimitExceeded {
                    needed,
                    limit: 0,
                }
            ))) if needed == decoded
        ));

        let mut authored = Document::new_with_limits(exact.with_max_meta_entries(2));
        assert_eq!(
            authored.push_meta(&expected),
            Err(EditError::InvalidMeta(MetaEncodeError::InvalidPayload(
                MetaDecodeError::TooManyEntries { count: 3, limit: 2 }
            )))
        );
        assert_eq!(authored.chunks().len(), 0);

        let mut authored = Document::new_with_limits(exact.with_max_meta_bytes(meta_bytes - 1));
        assert!(matches!(
            authored.push_meta(&expected),
            Err(EditError::InvalidMeta(MetaEncodeError::InvalidPayload(
                MetaDecodeError::MetaBytesLimitExceeded { .. }
            )))
        ));
        assert_eq!(authored.chunks().len(), 0);
    }

    /// 验证原始分块推断能识别合法 META，非法负载默认拒绝且仅在显式策略下接受。
    #[test]
    fn raw_inference_recognizes_valid_meta_and_keeps_invalid_payloads_explicit() {
        let payload = sample_meta().encode_payload().unwrap();
        let mut document = Document::new();
        let valid_id = document
            .push_raw(RawChunkInput {
                chunk_type: ChunkType::META,
                flags: ChunkFlags::CRITICAL,
                payload: PayloadInput::Borrowed(&payload),
                policy: RawChunkPolicy::infer(),
            })
            .unwrap();
        assert_eq!(document.meta_at(valid_id).unwrap().len(), 3);

        let mut invalid = payload.clone();
        let last = invalid.len() - 1;
        invalid[last] ^= 0x80;
        assert!(matches!(
            document.push_raw(RawChunkInput {
                chunk_type: ChunkType::META,
                flags: ChunkFlags::CRITICAL,
                payload: PayloadInput::Borrowed(&invalid),
                policy: RawChunkPolicy::infer(),
            }),
            Err(EditError::InvalidMeta(MetaEncodeError::InvalidPayload(
                MetaDecodeError::CrcMismatch { .. }
            )))
        ));
        assert_eq!(document.chunks().len(), 1);

        let opaque_id = document
            .push_raw(RawChunkInput {
                chunk_type: ChunkType::META,
                flags: ChunkFlags::CRITICAL,
                payload: PayloadInput::Borrowed(&invalid),
                policy: explicit_policy(),
            })
            .unwrap();
        assert!(matches!(
            document.meta_at(opaque_id),
            Err(MetaAccessError::InvalidPayload(
                MetaDecodeError::CrcMismatch { .. }
            ))
        ));
    }

    /// 验证各种访问错误分类明确，且保留标志位在重写时受策略控制。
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
            flat.meta_at(id(0)),
            Err(MetaAccessError::ChunkLayoutRequired)
        );

        let expected = sample_meta();
        let payload = expected.encode_payload().unwrap();
        let source = meta_file(&payload, ChunkFlags::from_bits_retain(0x0002));
        let mut document = Document::open(&source).unwrap();
        let meta_id = document.chunks().next().unwrap().id();
        assert_eq!(
            document.meta_at(id(99)),
            Err(MetaAccessError::InvalidChunkId)
        );

        document.replace_meta(meta_id, &expected).unwrap();
        assert!(!document.is_dirty());
        let mut changed = expected.clone();
        changed.entries.push(MetaEntry::text("new", "value"));
        assert_eq!(
            document.replace_meta(meta_id, &changed),
            Err(EditError::ReservedFlagBits { bits: 0x0002 })
        );
        assert!(!document.is_dirty());

        let policies = [SourcePolicy {
            chunk_type: ChunkType::META,
            policy: RawChunkPolicy {
                relocation: RelocationAssumption::Infer,
                critical_semantics: CriticalAssumption::Infer,
                reserved_flag_bits: ReservedBitsPolicy::Preserve,
            },
        }];
        let options = OpenOptions::new().with_source_policies(&policies);
        let mut preserving = Document::open_with(&source, &options).unwrap();
        let meta_id = preserving.chunks().next().unwrap().id();
        preserving.replace_meta(meta_id, &changed).unwrap();
        assert_eq!(preserving.get(meta_id).unwrap().flags().bits(), 0x0002);
        assert_eq!(preserving.meta_at(meta_id).unwrap().len(), 4);

        let malformed = {
            let mut bytes = payload.clone();
            bytes[1] = 1;
            let covered_len = bytes.len() - 4;
            let checksum = crc32(&bytes[..covered_len]);
            bytes[covered_len..].copy_from_slice(&checksum.to_le_bytes());
            bytes
        };
        let source = meta_file(&malformed, ChunkFlags::NONE);
        let opaque = Document::open(&source).unwrap();
        let meta_id = opaque.chunks().next().unwrap().id();
        assert_eq!(
            opaque.meta_at(meta_id),
            Err(MetaAccessError::InvalidPayload(
                MetaDecodeError::UnknownFlags(1)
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
            wrong_type.meta_at(font_id),
            Err(MetaAccessError::UnexpectedChunkType {
                actual: ChunkType::FONT,
            })
        );
    }
}
