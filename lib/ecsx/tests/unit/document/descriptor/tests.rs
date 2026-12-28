use alloc::vec::Vec;

use super::*;
use crate::document::source::SourceRange;
use crate::document::{PayloadInput, RawChunkInput};
use crate::{
    CHUNK_FILE_HEADER_LEN, ChunkFlags, ColorFormat, FlatImageInput, ImageChunkInput,
    encode_chunk_image, encode_chunks, encode_flat,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct StorageSnapshot {
    kind: u8,
    source_range: Option<SourceRange>,
    pointer: usize,
    len: usize,
    owned_capacity: Option<usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct NodeSnapshot {
    id: ChunkId,
    chunk_type: ChunkType,
    flags: ChunkFlags,
    capability: RewriteCapability,
    storage: StorageSnapshot,
}

#[derive(Debug, Eq, PartialEq)]
struct DocumentSnapshot {
    nodes: Vec<NodeSnapshot>,
    vector_pointer: usize,
    vector_capacity: usize,
    primary: Option<ChunkId>,
    next_id: u32,
    dirty: bool,
}

/// 组合可重定位假定与指定的关键语义、保留位策略生成原始块策略。
///
/// # 参数
/// - `critical_semantics`: 决定关键标志语义如何推断的策略。
/// - `reserved_flag_bits`: 处理保留标志位的策略。
///
/// # 返回值
/// 重定位假定为 `AssumeRelocatable` 的 `RawChunkPolicy`。
const fn policy(
    critical_semantics: CriticalAssumption,
    reserved_flag_bits: ReservedBitsPolicy,
) -> RawChunkPolicy {
    RawChunkPolicy {
        relocation: RelocationAssumption::AssumeRelocatable,
        critical_semantics,
        reserved_flag_bits,
    }
}

/// 构造假定调用方已理解关键语义的显式策略。
///
/// # 参数
/// - `reserved_flag_bits`: 处理保留标志位的策略。
///
/// # 返回值
/// 关键语义为 `AssumeCriticalUnderstood` 的 `RawChunkPolicy`。
const fn explicit_policy(reserved_flag_bits: ReservedBitsPolicy) -> RawChunkPolicy {
    policy(
        CriticalAssumption::AssumeCriticalUnderstood,
        reserved_flag_bits,
    )
}

/// 构造带有指定描述符、负载与策略的原始块输入。
///
/// # 参数
/// - `chunk_type`: 块类型。
/// - `flags`: 块标志位。
/// - `payload`: 借用或拥有的负载输入。
/// - `policy`: 重定位、关键语义与保留位处理策略。
///
/// # 返回值
/// 组合后的 `RawChunkInput`。
fn raw<'a>(
    chunk_type: ChunkType,
    flags: ChunkFlags,
    payload: PayloadInput<'a>,
    policy: RawChunkPolicy,
) -> RawChunkInput<'a> {
    RawChunkInput {
        chunk_type,
        flags,
        payload,
        policy,
    }
}

/// 生成一个 2×2 `A8` 图像的合法编码负载。
///
/// # 返回值
/// 从编码后的 CHUNK 文件中提取出的 IMAGE 块负载字节。
fn valid_image_payload() -> Vec<u8> {
    let file = encode_chunk_image(&ImageChunkInput {
        width: 2,
        height: 2,
        format: ColorFormat::A8,
        stride: 2,
        main: &[1, 2, 3, 4],
        extra: None,
    });
    let entry = CHUNK_FILE_HEADER_LEN;
    let start = u32::from_le_bytes(file[entry + 4..entry + 8].try_into().unwrap()) as usize;
    let len = u32::from_le_bytes(file[entry + 8..entry + 12].try_into().unwrap()) as usize;
    file[start..start + len].to_vec()
}

/// 改写文件头中的主块类型字段并重新计算头部校验和。
///
/// # 参数
/// - `source`: 可变的 MIRX 文件字节，需至少包含完整文件头。
/// - `chunk_type`: 要写入主块类型字段的块类型。
fn set_primary(source: &mut [u8], chunk_type: ChunkType) {
    source[20..22].copy_from_slice(&chunk_type.raw().to_le_bytes());
    let checksum = crate::crc32(&source[..40]);
    source[40..44].copy_from_slice(&checksum.to_le_bytes());
}

/// 获取处于 CHUNK 布局的文档内部块节点切片。
///
/// # 参数
/// - `document`: 目标文档，必须为 CHUNK 布局。
///
/// # 返回值
/// 借用自文档的块节点切片。
///
/// # Panic
/// 若文档不是 CHUNK 布局，将直接 panic。
fn nodes<'document, 'source>(
    document: &'document Document<'source>,
) -> &'document [ChunkNode<'source>] {
    let DocumentState::Chunk(chunks) = &document.state else {
        panic!("expected CHUNK document");
    };
    chunks.chunks.as_slice()
}

/// 按块 ID 查找 CHUNK 布局文档中的块节点。
///
/// # 参数
/// - `document`: 目标文档，必须为 CHUNK 布局。
/// - `id`: 要查找的块 ID。
///
/// # 返回值
/// 匹配到的块节点引用。
///
/// # Panic
/// 若文档不是 CHUNK 布局或找不到对应 ID，将直接 panic。
fn node<'document, 'source>(
    document: &'document Document<'source>,
    id: ChunkId,
) -> &'document ChunkNode<'source> {
    nodes(document).iter().find(|node| node.id == id).unwrap()
}

/// 记录节点负载存储的种类、源范围、指针、长度与拥有容量。
///
/// # 参数
/// - `document`: 提供源范围解析能力的文档。
/// - `node`: 要快照的块节点。
///
/// # 返回值
/// 当前负载存储状态的 `StorageSnapshot`。
fn storage_snapshot(document: &Document<'_>, node: &ChunkNode<'_>) -> StorageSnapshot {
    let (kind, source_range, bytes, owned_capacity) = match &node.payload {
        PayloadStorage::SourceRange(range) => (
            0,
            Some(*range),
            document.origin.resolve(*range).unwrap(),
            None,
        ),
        PayloadStorage::Borrowed(bytes) => (1, None, *bytes, None),
        PayloadStorage::Owned(bytes) => (2, None, bytes.as_slice(), Some(bytes.capacity())),
        PayloadStorage::PromotedFlat => (3, None, &[] as &[u8], None),
    };
    StorageSnapshot {
        kind,
        source_range,
        pointer: bytes.as_ptr() as usize,
        len: bytes.len(),
        owned_capacity,
    }
}

/// 记录块节点的描述符、能力与负载存储快照。
///
/// # 参数
/// - `document`: 提供源范围解析能力的文档。
/// - `node`: 要快照的块节点。
///
/// # 返回值
/// 节点当前的 `NodeSnapshot`。
fn node_snapshot(document: &Document<'_>, node: &ChunkNode<'_>) -> NodeSnapshot {
    NodeSnapshot {
        id: node.id,
        chunk_type: node.chunk_type,
        flags: node.flags,
        capability: node.capability,
        storage: storage_snapshot(document, node),
    }
}

/// 记录文档的节点列表、向量指针与容量、主块及内部状态。
///
/// # 参数
/// - `document`: 要快照的文档。
///
/// # 返回值
/// 当前文档状态的 `DocumentSnapshot`。
///
/// # Panic
/// 若文档不是 CHUNK 布局，将触发 `unreachable!` panic。
fn snapshot(document: &Document<'_>) -> DocumentSnapshot {
    let nodes = nodes(document);
    let vector_capacity = match &document.state {
        DocumentState::Chunk(chunks) => chunks.chunks.capacity(),
        _ => unreachable!(),
    };
    DocumentSnapshot {
        nodes: nodes
            .iter()
            .map(|node| node_snapshot(document, node))
            .collect(),
        vector_pointer: nodes.as_ptr() as usize,
        vector_capacity,
        primary: document.primary(),
        next_id: document.next_id,
        dirty: document.dirty,
    }
}

/// 验证设置类型接受开放类型边界，并保留主块标识与下一个 ID 不变。
#[test]
fn set_type_accepts_open_type_boundaries_and_keeps_primary_identity() {
    let mut source = encode_chunks(&[(ChunkType::META.raw(), 0, b"opaque")]);
    set_primary(&mut source, ChunkType::META);
    let mut document = Document::open(&source).unwrap();
    let id = document.primary().unwrap();
    let next_id = document.next_id;

    for chunk_type in [
        ChunkType::new(0xbeef).unwrap(),
        ChunkType::new(0xffff).unwrap(),
        ChunkType::IMAGE,
    ] {
        document.dirty = false;
        document
            .set_type(id, chunk_type, explicit_policy(ReservedBitsPolicy::Reject))
            .unwrap();
        assert_eq!(document.get(id).unwrap().chunk_type(), chunk_type);
        assert_eq!(document.primary(), Some(id));
        assert_eq!(document.next_id, next_id);
        assert!(document.is_dirty());
    }
    assert_eq!(ChunkType::IMAGE.raw(), 1);
    assert_eq!(nodes(&document).len(), 1);
}

/// 验证在修改类型与关键标志时能推断出合法 IMAGE 块的契约，且不移动已有负载存储。
#[test]
fn valid_image_contract_is_inferred_for_type_and_critical_flag_edits() {
    let payload = valid_image_payload();
    let payload_pointer = payload.as_ptr();
    let payload_capacity = payload.capacity();
    let mut document = Document::new();
    let id = document
        .push_raw(raw(
            ChunkType::META,
            ChunkFlags::NONE,
            PayloadInput::Owned(payload),
            explicit_policy(ReservedBitsPolicy::Reject),
        ))
        .unwrap();
    document.dirty = false;

    document
        .set_type(id, ChunkType::IMAGE, RawChunkPolicy::infer())
        .unwrap();
    let image = node(&document, id);
    assert_eq!(image.chunk_type, ChunkType::IMAGE);
    assert!(image.capability.is_relocatable());
    assert!(image.capability.critical_understood());
    assert!(!image.capability.preserves_reserved_bits());
    assert_eq!(
        storage_snapshot(&document, image).pointer,
        payload_pointer as usize
    );
    assert_eq!(
        storage_snapshot(&document, image).owned_capacity,
        Some(payload_capacity)
    );

    document.dirty = false;
    document
        .set_flags(id, ChunkFlags::CRITICAL, RawChunkPolicy::infer())
        .unwrap();
    let image = node(&document, id);
    assert_eq!(image.flags, ChunkFlags::CRITICAL);
    assert!(image.capability.is_relocatable());
    assert!(image.capability.critical_understood());
    assert!(document.is_dirty());
}

/// 验证畸形已知负载优先报告契约错误，且原始策略假定不足时拒绝修改并保持原子性。
#[test]
fn malformed_known_payloads_report_contract_errors_before_raw_assumptions() {
    let mut document = Document::new();
    let id = document
        .push_raw(raw(
            ChunkType::META,
            ChunkFlags::NONE,
            PayloadInput::Borrowed(b"not an image"),
            explicit_policy(ReservedBitsPolicy::Reject),
        ))
        .unwrap();
    document.dirty = false;
    let before = snapshot(&document);

    assert_eq!(
        document.set_type(id, ChunkType::FONT, RawChunkPolicy::infer()),
        Err(EditError::InvalidFont(crate::font::FontError::Media(
            crate::media::MediaPayloadError::UnsupportedVersion(b'n')
        )))
    );
    assert_eq!(snapshot(&document), before);

    let custom = ChunkType::new(0xbeef).unwrap();
    assert_eq!(
        document.set_type(id, custom, RawChunkPolicy::infer()),
        Err(EditError::RelocationAssumptionRequired { chunk_type: custom })
    );
    assert_eq!(snapshot(&document), before);

    assert!(matches!(
        document.set_type(id, ChunkType::IMAGE, RawChunkPolicy::infer()),
        Err(EditError::InvalidPayload(_))
    ));
    assert_eq!(snapshot(&document), before);

    document
        .set_type(
            id,
            ChunkType::IMAGE,
            policy(CriticalAssumption::Infer, ReservedBitsPolicy::Reject),
        )
        .unwrap();
    assert_eq!(node(&document, id).chunk_type, ChunkType::IMAGE);
    assert!(!node(&document, id).capability.critical_understood());

    document.dirty = false;
    let before_critical = snapshot(&document);
    assert_eq!(
        document.set_flags(
            id,
            ChunkFlags::CRITICAL,
            policy(CriticalAssumption::Infer, ReservedBitsPolicy::Reject),
        ),
        Err(EditError::CriticalAssumptionRequired {
            chunk_type: ChunkType::IMAGE,
        })
    );
    assert_eq!(snapshot(&document), before_critical);

    document
        .set_flags(
            id,
            ChunkFlags::CRITICAL,
            explicit_policy(ReservedBitsPolicy::Reject),
        )
        .unwrap();
    assert_eq!(node(&document, id).flags, ChunkFlags::CRITICAL);
    assert!(node(&document, id).capability.critical_understood());
    assert!(document.is_dirty());
}

/// 验证保留标志位策略会归一化描述符并替换节点能力记录。
#[test]
fn reserved_flag_policies_normalize_descriptors_and_replace_capability() {
    let reserved_critical = ChunkFlags::from_bits_retain(0xa501);
    let reserved_only = ChunkFlags::from_bits_retain(0xa500);
    let mut document = Document::new();
    let id = document
        .push_raw(raw(
            ChunkType::new(0xbeef).unwrap(),
            reserved_critical,
            PayloadInput::Borrowed(b"opaque"),
            explicit_policy(ReservedBitsPolicy::Preserve),
        ))
        .unwrap();
    let initial = node(&document, id).capability;
    assert!(initial.is_relocatable());
    assert!(initial.critical_understood());
    assert!(initial.preserves_reserved_bits());

    document.dirty = false;
    document
        .set_type(
            id,
            ChunkType::new(0xffff).unwrap(),
            explicit_policy(ReservedBitsPolicy::Normalize),
        )
        .unwrap();
    let normalized_type = node(&document, id);
    assert_eq!(normalized_type.chunk_type, ChunkType::new(0xffff).unwrap());
    assert_eq!(normalized_type.flags, ChunkFlags::CRITICAL);
    assert!(!normalized_type.capability.preserves_reserved_bits());
    assert!(document.is_dirty());

    document.dirty = false;
    document
        .set_flags(
            id,
            ChunkFlags::NONE,
            policy(CriticalAssumption::Infer, ReservedBitsPolicy::Reject),
        )
        .unwrap();
    let cleared = node(&document, id);
    assert!(cleared.capability.is_relocatable());
    assert!(!cleared.capability.critical_understood());
    assert!(!cleared.capability.preserves_reserved_bits());

    document.dirty = false;
    let before_reject = snapshot(&document);
    assert_eq!(
        document.set_flags(
            id,
            reserved_only,
            explicit_policy(ReservedBitsPolicy::Reject),
        ),
        Err(EditError::ReservedFlagBits { bits: 0xa500 })
    );
    assert_eq!(snapshot(&document), before_reject);

    document
        .set_flags(
            id,
            reserved_only,
            policy(CriticalAssumption::Infer, ReservedBitsPolicy::Preserve),
        )
        .unwrap();
    assert_eq!(node(&document, id).flags, reserved_only);
    assert!(node(&document, id).capability.preserves_reserved_bits());

    document.dirty = false;
    document
        .set_flags(
            id,
            reserved_critical,
            explicit_policy(ReservedBitsPolicy::Normalize),
        )
        .unwrap();
    assert_eq!(node(&document, id).flags, ChunkFlags::CRITICAL);
    assert!(!node(&document, id).capability.preserves_reserved_bits());
    assert!(document.is_dirty());
}

/// 验证完全相同的描述符赋值会跳过策略检查，而归一化策略会解析有效标志位。
#[test]
fn exact_descriptor_noops_skip_policy_and_normalize_resolves_effective_flags() {
    let flags = ChunkFlags::from_bits_retain(0xa501);
    let chunk_type = ChunkType::new(0xbeef).unwrap();
    let mut document = Document::new();
    let id = document
        .push_raw(raw(
            chunk_type,
            flags,
            PayloadInput::Borrowed(b"opaque"),
            explicit_policy(ReservedBitsPolicy::Preserve),
        ))
        .unwrap();
    document.dirty = false;
    let original = snapshot(&document);

    assert_eq!(
        document.set_type(id, chunk_type, RawChunkPolicy::infer()),
        Ok(())
    );
    assert_eq!(
        document.set_flags(id, flags, RawChunkPolicy::infer()),
        Ok(())
    );
    assert_eq!(snapshot(&document), original);

    assert_eq!(
        document.replace_raw(
            id,
            PayloadInput::Borrowed(b"replacement"),
            RawChunkPolicy {
                relocation: RelocationAssumption::Infer,
                critical_semantics: CriticalAssumption::AssumeCriticalUnderstood,
                reserved_flag_bits: ReservedBitsPolicy::Normalize,
            },
        ),
        Err(EditError::ReservedFlagBits { bits: 0xa500 })
    );
    assert_eq!(snapshot(&document), original);

    assert_eq!(
        document.set_flags(
            id,
            flags,
            RawChunkPolicy {
                relocation: RelocationAssumption::Infer,
                critical_semantics: CriticalAssumption::AssumeCriticalUnderstood,
                reserved_flag_bits: ReservedBitsPolicy::Normalize,
            },
        ),
        Err(EditError::RelocationAssumptionRequired { chunk_type })
    );
    assert_eq!(snapshot(&document), original);

    let mut normalized_noop = Document::new();
    let normalized_id = normalized_noop
        .push_raw(raw(
            chunk_type,
            ChunkFlags::NONE,
            PayloadInput::Borrowed(b"opaque"),
            explicit_policy(ReservedBitsPolicy::Reject),
        ))
        .unwrap();
    normalized_noop.dirty = false;
    let before_normalized_noop = snapshot(&normalized_noop);
    normalized_noop
        .set_flags(
            normalized_id,
            ChunkFlags::NONE,
            RawChunkPolicy {
                relocation: RelocationAssumption::Infer,
                critical_semantics: CriticalAssumption::Infer,
                reserved_flag_bits: ReservedBitsPolicy::Normalize,
            },
        )
        .unwrap();
    assert_eq!(snapshot(&normalized_noop), before_normalized_noop);
    normalized_noop
        .set_flags(
            normalized_id,
            ChunkFlags::from_bits_retain(0xa500),
            RawChunkPolicy {
                relocation: RelocationAssumption::Infer,
                critical_semantics: CriticalAssumption::Infer,
                reserved_flag_bits: ReservedBitsPolicy::Normalize,
            },
        )
        .unwrap();
    assert_eq!(snapshot(&normalized_noop), before_normalized_noop);
}

/// 验证无效 ID、布局不匹配与策略失败时描述符编辑保持原子性，不改变文档状态。
#[test]
fn descriptor_failures_are_atomic_for_ids_layout_and_normalized_flags() {
    let chunk_type = ChunkType::new(0xbeef).unwrap();
    let mut document = Document::new();
    let id = document
        .push_raw(raw(
            chunk_type,
            ChunkFlags::CRITICAL,
            PayloadInput::Borrowed(b"opaque"),
            explicit_policy(ReservedBitsPolicy::Reject),
        ))
        .unwrap();
    document.dirty = false;
    let invalid = ChunkId::new(99);
    let original = snapshot(&document);

    assert_eq!(
        document.set_type(invalid, ChunkType::META, RawChunkPolicy::infer()),
        Err(EditError::InvalidChunkId)
    );
    assert_eq!(
        document.set_flags(invalid, ChunkFlags::NONE, RawChunkPolicy::infer()),
        Err(EditError::InvalidChunkId)
    );
    assert_eq!(snapshot(&document), original);

    assert_eq!(
        document.set_flags(
            id,
            ChunkFlags::from_bits_retain(0xa500),
            RawChunkPolicy {
                relocation: RelocationAssumption::Infer,
                critical_semantics: CriticalAssumption::AssumeCriticalUnderstood,
                reserved_flag_bits: ReservedBitsPolicy::Normalize,
            },
        ),
        Err(EditError::RelocationAssumptionRequired { chunk_type })
    );
    assert_eq!(snapshot(&document), original);

    let flat_source = encode_flat(&FlatImageInput {
        width: 1,
        height: 1,
        stride: 1,
        format: ColorFormat::A8,
        main: &[7],
        extra: None,
    });
    let mut flat = Document::open(&flat_source).unwrap();
    assert_eq!(
        flat.set_type(invalid, ChunkType::META, RawChunkPolicy::infer()),
        Err(EditError::ChunkLayoutRequired)
    );
    assert_eq!(
        flat.set_flags(invalid, ChunkFlags::NONE, RawChunkPolicy::infer()),
        Err(EditError::ChunkLayoutRequired)
    );
    assert!(!flat.is_dirty());
    assert_eq!(flat.flat_image().unwrap().main(), [7]);
}

/// 验证描述符编辑保持块顺序、存储分配位置与容器内部状态不变。
#[test]
fn descriptor_edits_keep_order_storage_allocations_and_container_state() {
    let mut source = encode_chunks(&[
        (ChunkType::META.raw(), 0, b"source-primary"),
        (ChunkType::FONT.raw(), 0, b"source-font"),
    ]);
    set_primary(&mut source, ChunkType::META);
    let borrowed = [1, 3, 3, 7];
    let owned = Vec::from([2, 4, 6, 8, 10]);
    let owned_pointer = owned.as_ptr() as usize;
    let owned_capacity = owned.capacity();
    let mut document = Document::from_vec(source).unwrap();
    let source_ids: Vec<_> = document.chunks().map(|chunk| chunk.id()).collect();
    let borrowed_id = document
        .push_raw(raw(
            ChunkType::PALETTE,
            ChunkFlags::NONE,
            PayloadInput::Borrowed(&borrowed),
            explicit_policy(ReservedBitsPolicy::Reject),
        ))
        .unwrap();
    let owned_id = document
        .push_raw(raw(
            ChunkType::new(0xbeef).unwrap(),
            ChunkFlags::NONE,
            PayloadInput::Owned(owned),
            explicit_policy(ReservedBitsPolicy::Reject),
        ))
        .unwrap();
    let ids: Vec<_> = document.chunks().map(|chunk| chunk.id()).collect();
    let storages: Vec<_> = ids
        .iter()
        .map(|id| storage_snapshot(&document, node(&document, *id)))
        .collect();
    let vector_pointer = nodes(&document).as_ptr() as usize;
    let vector_capacity = match &document.state {
        DocumentState::Chunk(chunks) => chunks.chunks.capacity(),
        _ => unreachable!(),
    };
    let primary = document.primary();
    document.next_id = u32::MAX;
    document.dirty = false;

    document
        .set_type(
            source_ids[0],
            ChunkType::new(0xcafe).unwrap(),
            explicit_policy(ReservedBitsPolicy::Reject),
        )
        .unwrap();
    document
        .set_flags(
            borrowed_id,
            ChunkFlags::CRITICAL,
            explicit_policy(ReservedBitsPolicy::Reject),
        )
        .unwrap();
    document
        .set_type(
            owned_id,
            ChunkType::new(0xffff).unwrap(),
            explicit_policy(ReservedBitsPolicy::Reject),
        )
        .unwrap();

    assert_eq!(
        document
            .chunks()
            .map(|chunk| chunk.id())
            .collect::<Vec<_>>(),
        ids
    );
    assert_eq!(document.primary(), primary);
    assert_eq!(document.next_id, u32::MAX);
    assert_eq!(nodes(&document).as_ptr() as usize, vector_pointer);
    let capacity = match &document.state {
        DocumentState::Chunk(chunks) => chunks.chunks.capacity(),
        _ => unreachable!(),
    };
    assert_eq!(capacity, vector_capacity);
    for (id, expected) in ids.iter().zip(storages) {
        assert_eq!(storage_snapshot(&document, node(&document, *id)), expected);
    }
    assert_eq!(
        storage_snapshot(&document, node(&document, owned_id)).pointer,
        owned_pointer
    );
    assert_eq!(
        storage_snapshot(&document, node(&document, owned_id)).owned_capacity,
        Some(owned_capacity)
    );
    assert_eq!(
        document.get(source_ids[0]).unwrap().chunk_type(),
        ChunkType::new(0xcafe).unwrap()
    );
    assert_eq!(
        document.get(borrowed_id).unwrap().flags(),
        ChunkFlags::CRITICAL
    );
    assert_eq!(
        document.get(owned_id).unwrap().chunk_type(),
        ChunkType::new(0xffff).unwrap()
    );
    assert!(document.is_dirty());
}
