use alloc::vec::Vec;

use super::descriptor::EvaluatedFlags;
use super::payload::{PayloadPlacement, ResolvedNodePayload, resolve_node_payload};
use super::primary::{PrimaryProjection, changed_primary_hint_state, ensure_primary_projection};
use super::{
    ChunkNode, ChunkSet, Document, DocumentState, EditError, EncodeError, PayloadStorage,
    PrimaryHintState, RewriteCapability, promoted_chunk_set, promoted_flat_node,
};
use crate::payload::image::ImagePayloadError;
use crate::{ChunkFlags, ChunkId, ChunkType};

/// 提供给原始文档变更操作的编码后负载字节。
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
pub(crate) enum PayloadInput<'a> {
    Borrowed(&'a [u8]),
    Owned(Vec<u8>),
}

impl<'a> From<&'a [u8]> for PayloadInput<'a> {
    /// 将字节切片包装为借用负载。
    fn from(bytes: &'a [u8]) -> Self {
        Self::Borrowed(bytes)
    }
}

impl<'a, const N: usize> From<&'a [u8; N]> for PayloadInput<'a> {
    /// 将固定长度字节数组引用包装为借用负载。
    fn from(bytes: &'a [u8; N]) -> Self {
        Self::Borrowed(bytes)
    }
}

impl<'a> From<Vec<u8>> for PayloadInput<'a> {
    /// 将拥有所有权的字节向量转换为拥有负载。
    fn from(bytes: Vec<u8>) -> Self {
        Self::Owned(bytes)
    }
}

impl<'a> PayloadInput<'a> {
    /// 以切片形式查看底层负载字节。
    pub(crate) fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Borrowed(bytes) => bytes,
            Self::Owned(bytes) => bytes.as_slice(),
        }
    }

    /// 将输入转换为对应的负载存储形式。
    fn into_storage(self) -> PayloadStorage<'a> {
        match self {
            Self::Borrowed(bytes) => PayloadStorage::Borrowed(bytes),
            Self::Owned(bytes) => PayloadStorage::Owned(bytes),
        }
    }
}

/// 提供给插入操作的原始分块字段。
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct RawChunkInput<'a> {
    pub(crate) chunk_type: ChunkType,
    pub(crate) flags: ChunkFlags,
    pub(crate) payload: PayloadInput<'a>,
    pub(crate) policy: RawChunkPolicy,
}

impl<'a> RawChunkInput<'a> {
    /// 创建无标志位且使用保守推断的原始分块输入。
    pub(crate) fn new(chunk_type: ChunkType, payload: impl Into<PayloadInput<'a>>) -> Self {
        Self {
            chunk_type,
            flags: ChunkFlags::NONE,
            payload: payload.into(),
            policy: RawChunkPolicy::infer(),
        }
    }

    /// 设置分块标志位并返回自身，仅用于测试。
    #[cfg(test)]
    pub(crate) const fn with_flags(mut self, flags: ChunkFlags) -> Self {
        self.flags = flags;
        self
    }

    /// 设置原始分块策略并返回自身，仅用于测试。
    #[cfg(test)]
    pub(crate) const fn with_policy(mut self, policy: RawChunkPolicy) -> Self {
        self.policy = policy;
        self
    }
}

/// 文档编码时原始负载字节是否允许移动。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum RelocationAssumption {
    #[default]
    Infer,
    AssumeRelocatable,
}

/// 调用方是否理解不透明关键负载的契约。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum CriticalAssumption {
    #[default]
    Infer,
    AssumeCriticalUnderstood,
}

/// 对 MIRX 1.0 中含义保留的分块标志位的处理方式。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum ReservedBitsPolicy {
    #[default]
    Reject,
    Preserve,
    Normalize,
}

impl ReservedBitsPolicy {
    /// 按策略处理标志位中的保留位，返回评估后的标志与保留位状态。
    pub(super) fn apply(self, flags: ChunkFlags) -> Result<EvaluatedFlags, EditError> {
        let reserved_bits = flags.bits() & !ChunkFlags::CRITICAL.bits();
        let (flags, preserve_reserved_bits) = match (reserved_bits, self) {
            (0, _) => (flags, false),
            (_, Self::Preserve) => (flags, true),
            (_, Self::Normalize) => (
                ChunkFlags::from_bits_retain(flags.bits() & ChunkFlags::CRITICAL.bits()),
                false,
            ),
            (_, Self::Reject) => {
                return Err(EditError::ReservedFlagBits {
                    bits: reserved_bits,
                });
            }
        };
        Ok(EvaluatedFlags {
            flags,
            preserve_reserved_bits,
        })
    }
}

/// 接受编码后原始负载时的安全策略。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RawChunkPolicy {
    pub relocation: RelocationAssumption,
    pub critical_semantics: CriticalAssumption,
    pub reserved_flag_bits: ReservedBitsPolicy,
}

impl RawChunkPolicy {
    /// 构造全部采用保守推断、拒绝保留位的默认策略。
    pub const fn infer() -> Self {
        Self {
            relocation: RelocationAssumption::Infer,
            critical_semantics: CriticalAssumption::Infer,
            reserved_flag_bits: ReservedBitsPolicy::Reject,
        }
    }

    /// 设置重定位假设并返回自身。
    pub const fn with_relocation(mut self, relocation: RelocationAssumption) -> Self {
        self.relocation = relocation;
        self
    }

    /// 设置关键负载语义假设并返回自身。
    pub const fn with_critical_semantics(mut self, critical_semantics: CriticalAssumption) -> Self {
        self.critical_semantics = critical_semantics;
        self
    }

    /// 设置保留位处理策略并返回自身。
    pub const fn with_reserved_bits(mut self, reserved_flag_bits: ReservedBitsPolicy) -> Self {
        self.reserved_flag_bits = reserved_flag_bits;
        self
    }
}

impl Default for RawChunkPolicy {
    /// 返回默认的保守策略。
    fn default() -> Self {
        Self::infer()
    }
}

struct PreparedRaw<'a> {
    chunk_type: ChunkType,
    flags: ChunkFlags,
    payload: PayloadStorage<'a>,
    capability: RewriteCapability,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ChunkIdPlan {
    first_counter: u32,
    count: u32,
    next_counter: u32,
}

impl ChunkIdPlan {
    /// 从 `next_id` 开始规划 `count` 个连续分块 ID，溢出时返回错误。
    pub(super) const fn new(next_id: u32, count: u32) -> Result<Self, EditError> {
        let next_counter = match next_id.checked_add(count) {
            Some(counter) => counter,
            None => return Err(EditError::ChunkIdExhausted),
        };
        Ok(Self {
            first_counter: next_id,
            count,
            next_counter,
        })
    }

    /// 返回相对起始位置 `offset` 处的计划 ID，越界或溢出时返回 `None`。
    pub(super) const fn get(self, offset: u32) -> Option<ChunkId> {
        if offset >= self.count {
            return None;
        }
        match self.first_counter.checked_add(offset) {
            Some(counter) => Some(ChunkId::new(counter)),
            None => None,
        }
    }

    /// 返回完成本批规划后下一个可用的计数器值。
    pub(super) const fn next_counter(self) -> u32 {
        self.next_counter
    }
}

impl<'a> PreparedRaw<'a> {
    /// 将准备好的字段与指定身份组装为分块节点。
    fn into_node(self, id: ChunkId) -> ChunkNode<'a> {
        ChunkNode {
            id,
            chunk_type: self.chunk_type,
            flags: self.flags,
            payload: self.payload,
            capability: self.capability,
        }
    }
}

#[derive(Clone, Copy)]
enum InsertPosition {
    End,
    Before(ChunkId),
    After(ChunkId),
}

impl<'a> Document<'a> {
    /// 替换指定分块的原始负载与策略，仅用于测试。
    #[cfg(test)]
    pub(super) fn replace_raw(
        &mut self,
        id: ChunkId,
        payload: PayloadInput<'a>,
        policy: RawChunkPolicy,
    ) -> Result<(), EditError> {
        self.ensure_mutable()?;
        let index = chunk_index(&self.state, id)?;
        self.replace_raw_at(index, payload, policy)
    }

    /// 从 [`crate::ChunkRef`] 追加一个已验证分块，不解码也不重编码其负载，
    /// 保留原始负载字节与标志位。
    ///
    /// 若文档为 FLAT 布局，会在追加前原子地提升为 CHUNK 布局。
    pub fn push_chunk_ref(&mut self, chunk: crate::ChunkRef<'a>) -> Result<ChunkId, EditError> {
        self.push_raw(RawChunkInput {
            chunk_type: chunk.chunk_type(),
            flags: chunk.flags(),
            payload: PayloadInput::Borrowed(chunk.payload()),
            policy: RawChunkPolicy::infer(),
        })
    }

    /// 追加一个编码后的分块，不复制其负载字节。
    ///
    /// 若文档为 FLAT 布局，会在追加前原子地提升为 CHUNK 布局。返回的身份属于新追加的节点；
    /// 若同时需要提升后的 IMAGE 身份，请使用 [`Document::promote_to_chunk`]。
    pub(crate) fn push_raw(&mut self, input: RawChunkInput<'a>) -> Result<ChunkId, EditError> {
        self.insert_raw_at(InsertPosition::End, input)
    }

    /// 在 `anchor` 紧邻之前插入一个编码后的分块。
    pub(crate) fn insert_raw_before(
        &mut self,
        anchor: ChunkId,
        input: RawChunkInput<'a>,
    ) -> Result<ChunkId, EditError> {
        self.insert_raw_at(InsertPosition::Before(anchor), input)
    }

    /// 在 `anchor` 紧邻之后插入一个编码后的分块。
    pub(crate) fn insert_raw_after(
        &mut self,
        anchor: ChunkId,
        input: RawChunkInput<'a>,
    ) -> Result<ChunkId, EditError> {
        self.insert_raw_at(InsertPosition::After(anchor), input)
    }

    /// 按下标替换指定分块的原始负载与策略，仅用于测试。
    #[cfg(test)]
    pub(super) fn replace_raw_at(
        &mut self,
        index: usize,
        payload: PayloadInput<'a>,
        policy: RawChunkPolicy,
    ) -> Result<(), EditError> {
        let limits = self.payload_limits;
        self.replace_payload_at_with(
            index,
            || Ok(payload),
            |chunk_type, flags, payload| {
                prepare_replacement(chunk_type, flags, payload, policy, limits)
            },
        )
    }

    /// 按下标替换扩展分块的类型、标志与负载，负载相同时不产生修改。
    pub(super) fn replace_extension_at(
        &mut self,
        index: usize,
        input: RawChunkInput<'a>,
    ) -> Result<(), EditError> {
        self.ensure_mutable()?;
        let limits = self.payload_limits;
        let prepared = prepare_raw(input, limits)?;
        let (is_primary, unchanged) = {
            let DocumentState::Chunk(chunks) = &self.state else {
                unreachable!("layout checked before preparing extension replacement");
            };
            ensure_primary_projection(
                chunks,
                PrimaryProjection::SetType {
                    index,
                    chunk_type: prepared.chunk_type,
                },
            )?;
            let node = &chunks.chunks[index];
            let payload = resolve_node_payload(self, node).map_err(EditError::InvalidPayload)?;
            let candidate = prepared
                .payload
                .resolve_contiguous(&self.origin)
                .expect("prepared extension payload is contiguous");
            (
                chunks.primary == Some(node.id),
                node.chunk_type == prepared.chunk_type
                    && node.flags == prepared.flags
                    && node.capability == prepared.capability
                    && payload.equals(candidate),
            )
        };
        if unchanged {
            return Ok(());
        }
        self.commit_prepared_replacement(index, is_primary, prepared)
    }

    /// 按身份替换指定类型分块的拥有负载，并先比较现有负载以判断是否无需修改。
    pub(super) fn replace_typed_owned_with<P, Plan, Equal, Encode, ResolveError>(
        &mut self,
        id: ChunkId,
        chunk_type: ChunkType,
        plan: Plan,
        equal: Equal,
        encode: Encode,
        resolve_error: ResolveError,
    ) -> Result<(), EditError>
    where
        Plan: FnOnce() -> Result<P, EditError>,
        for<'payload> Equal: FnOnce(&P, ResolvedNodePayload<'payload>) -> Result<bool, EditError>,
        Encode: FnOnce(P) -> Result<Vec<u8>, EditError>,
        ResolveError: FnOnce(ImagePayloadError) -> EditError,
    {
        self.ensure_mutable()?;
        let index = chunk_index(&self.state, id)?;
        let (actual_type, flags, capability, is_primary) = {
            let DocumentState::Chunk(chunks) = &self.state else {
                unreachable!("layout checked before preparing typed replacement");
            };
            let node = &chunks.chunks[index];
            (
                node.chunk_type,
                node.flags,
                node.capability,
                chunks.primary == Some(node.id),
            )
        };
        if actual_type != chunk_type {
            return Err(EditError::InvalidChunkType);
        }

        let plan = plan()?;
        let matches_existing = {
            let DocumentState::Chunk(chunks) = &self.state else {
                unreachable!("layout checked before comparing typed replacement");
            };
            let existing =
                resolve_node_payload(self, &chunks.chunks[index]).map_err(resolve_error)?;
            equal(&plan, existing)?
        };
        if matches_existing {
            return Ok(());
        }

        let reserved_policy = if capability.preserves_reserved_bits() {
            ReservedBitsPolicy::Preserve
        } else {
            ReservedBitsPolicy::Reject
        };
        let flags = reserved_policy.apply(flags)?.flags;
        let payload = encode(plan)?;
        self.commit_prepared_replacement(
            index,
            is_primary,
            PreparedRaw {
                chunk_type,
                flags,
                payload: PayloadStorage::Owned(payload),
                capability: RewriteCapability::new(
                    true,
                    true,
                    capability.preserves_reserved_bits(),
                ),
            },
        )
    }

    /// 按下标替换负载，先比较现有字节，再在提交前准备新节点，仅用于测试。
    #[cfg(test)]
    fn replace_payload_at_with<C, P>(
        &mut self,
        index: usize,
        candidate: C,
        prepare: P,
    ) -> Result<(), EditError>
    where
        C: FnOnce() -> Result<PayloadInput<'a>, EditError>,
        P: FnOnce(ChunkType, ChunkFlags, PayloadInput<'a>) -> Result<PreparedRaw<'a>, EditError>,
    {
        self.ensure_mutable()?;
        let (chunk_type, flags, is_primary) = {
            let DocumentState::Chunk(chunks) = &self.state else {
                unreachable!("layout checked before preparing replacement");
            };
            let node = &chunks.chunks[index];
            (node.chunk_type, node.flags, chunks.primary == Some(node.id))
        };
        let payload = candidate()?;
        let matches_existing = {
            let DocumentState::Chunk(chunks) = &self.state else {
                unreachable!("layout checked before comparing replacement");
            };
            resolve_node_payload(self, &chunks.chunks[index])
                .map_err(EditError::InvalidPayload)?
                .equals(payload.as_bytes())
        };

        if matches_existing {
            return Ok(());
        }

        let prepared = prepare(chunk_type, flags, payload)?;
        self.commit_prepared_replacement(index, is_primary, prepared)
    }

    /// 提交准备好的分块替换，必要时同步更新主分块提示并清除提升伴生记录。
    fn commit_prepared_replacement(
        &mut self,
        index: usize,
        is_primary: bool,
        prepared: PreparedRaw<'a>,
    ) -> Result<(), EditError> {
        let primary_hints = if is_primary {
            let payload = match &prepared.payload {
                PayloadStorage::Borrowed(bytes) => *bytes,
                PayloadStorage::Owned(bytes) => bytes.as_slice(),
                PayloadStorage::SourceRange(_) => {
                    unreachable!("replacement input cannot produce source-backed storage")
                }
                PayloadStorage::PromotedFlat => {
                    unreachable!("replacement input cannot produce promoted storage")
                }
            };
            Some(changed_primary_hint_state(
                prepared.chunk_type,
                ResolvedNodePayload::Contiguous {
                    bytes: payload,
                    placement: PayloadPlacement::Unplaced,
                },
                self.payload_limits,
            ))
        } else {
            None
        };
        let DocumentState::Chunk(chunks) = &mut self.state else {
            unreachable!("layout checked before committing replacement");
        };
        let node = &mut chunks.chunks[index];
        let replaced_promoted = matches!(node.payload, PayloadStorage::PromotedFlat);
        node.chunk_type = prepared.chunk_type;
        node.flags = prepared.flags;
        node.payload = prepared.payload;
        node.capability = prepared.capability;
        if replaced_promoted {
            chunks
                .promoted_flat
                .take()
                .expect("promoted payload tag requires its FLAT sidecar");
        }
        if let Some(primary_hints) = primary_hints {
            chunks.primary_hints = primary_hints;
        }
        self.dirty = true;
        Ok(())
    }

    /// 移除 `id` 对应的分块，不物化其负载字节。
    pub fn remove(&mut self, id: ChunkId) -> Result<(), EditError> {
        self.ensure_mutable()?;
        let index = chunk_index(&self.state, id)?;
        self.remove_at(index);
        Ok(())
    }

    /// 移除 `id` 对应的分块并返回其编码后负载的拥有副本。
    ///
    /// 已拥有的负载会直接移动而不改变内存分配；借用与源内负载会在修改文档前先复制，
    /// 因此分配失败时文档保持不变。
    pub fn remove_to_vec(&mut self, id: ChunkId) -> Result<Vec<u8>, EditError> {
        self.remove_to_vec_with(id, copy_payload)
    }

    /// 在指定位置插入原始分块，使用默认的单节点预留策略。
    fn insert_raw_at(
        &mut self,
        position: InsertPosition,
        input: RawChunkInput<'a>,
    ) -> Result<ChunkId, EditError> {
        self.insert_raw_at_with(position, input, reserve_one_node)
    }

    /// 在指定位置插入原始分块，并允许调用方自定义向量预留方式。
    fn insert_raw_at_with<R>(
        &mut self,
        position: InsertPosition,
        input: RawChunkInput<'a>,
        reserve: R,
    ) -> Result<ChunkId, EditError>
    where
        R: FnOnce(&mut Vec<ChunkNode<'a>>, usize) -> Result<(), EditError>,
    {
        let chunk_type = input.chunk_type;
        let limits = self.payload_limits;
        self.insert_prepared_at_with(position, chunk_type, || prepare_raw(input, limits), reserve)
    }

    /// 在指定位置插入已准备的分块，处理 FLAT 提升与主分块投影，并允许自定义预留。
    fn insert_prepared_at_with<P, R>(
        &mut self,
        position: InsertPosition,
        chunk_type: ChunkType,
        prepare: P,
        reserve: R,
    ) -> Result<ChunkId, EditError>
    where
        P: FnOnce() -> Result<PreparedRaw<'a>, EditError>,
        R: FnOnce(&mut Vec<ChunkNode<'a>>, usize) -> Result<(), EditError>,
    {
        self.ensure_mutable()?;
        match (&self.state, position) {
            (DocumentState::Flat(_), InsertPosition::End) => {
                return self.insert_prepared_into_flat_with(prepare, reserve);
            }
            (DocumentState::Flat(_), _) => {
                return Err(EditError::ChunkLayoutRequired);
            }
            (DocumentState::Chunk(_), _) => {}
        }
        let index = insertion_index(&self.state, position)?;
        let ids = ChunkIdPlan::new(self.next_id, 1)?;
        let id = ids.get(0).expect("one planned chunk ID must exist");
        let DocumentState::Chunk(chunks) = &self.state else {
            unreachable!("layout checked before projecting insertion");
        };
        ensure_primary_projection(chunks, PrimaryProjection::Insert { index, chunk_type })?;
        let prepared = prepare()?;
        debug_assert_eq!(prepared.chunk_type, chunk_type);
        let node = prepared.into_node(id);

        let DocumentState::Chunk(chunks) = &mut self.state else {
            unreachable!("layout checked before preparing insertion");
        };
        reserve(&mut chunks.chunks, 1)?;
        chunks.chunks.insert(index, node);

        self.next_id = ids.next_counter();
        self.dirty = true;
        Ok(id)
    }

    /// 追加一个由编码函数生成的类型化拥有分块。
    pub(super) fn push_typed_owned_with<F>(
        &mut self,
        chunk_type: ChunkType,
        flags: ChunkFlags,
        encode: F,
    ) -> Result<ChunkId, EditError>
    where
        F: FnOnce() -> Result<Vec<u8>, EditError>,
    {
        self.insert_prepared_at_with(
            InsertPosition::End,
            chunk_type,
            || prepare_typed_owned_with(chunk_type, flags, encode),
            reserve_one_node,
        )
    }

    /// 在文档末尾插入原始分块并允许自定义预留，仅用于测试。
    #[cfg(test)]
    pub(super) fn insert_raw_at_end_with<R>(
        &mut self,
        input: RawChunkInput<'a>,
        reserve: R,
    ) -> Result<ChunkId, EditError>
    where
        R: FnOnce(&mut Vec<ChunkNode<'a>>, usize) -> Result<(), EditError>,
    {
        self.insert_raw_at_with(InsertPosition::End, input, reserve)
    }

    /// 向 FLAT 文档末尾插入分块，同时提升原图像并规划两个新 ID。
    fn insert_prepared_into_flat_with<P, R>(
        &mut self,
        prepare: P,
        reserve: R,
    ) -> Result<ChunkId, EditError>
    where
        P: FnOnce() -> Result<PreparedRaw<'a>, EditError>,
        R: FnOnce(&mut Vec<ChunkNode<'a>>, usize) -> Result<(), EditError>,
    {
        let ids = ChunkIdPlan::new(self.next_id, 2)?;
        let promoted_id = ids.get(0).expect("first planned chunk ID must exist");
        let inserted_id = ids.get(1).expect("second planned chunk ID must exist");
        let prepared = prepare()?;

        let mut nodes = Vec::new();
        reserve(&mut nodes, 2)?;
        nodes.push(promoted_flat_node(promoted_id));
        nodes.push(prepared.into_node(inserted_id));

        let previous = core::mem::replace(
            &mut self.state,
            DocumentState::Chunk(ChunkSet {
                chunks: Vec::new(),
                primary: None,
                primary_hints: PrimaryHintState::Missing,
                promoted_flat: None,
            }),
        );
        let DocumentState::Flat(record) = previous else {
            unreachable!("FLAT layout was checked before raw insertion")
        };
        self.state = DocumentState::Chunk(promoted_chunk_set(record, nodes, promoted_id));
        self.next_id = ids.next_counter();
        self.dirty = true;
        Ok(inserted_id)
    }

    /// 移除分块并返回负载拥有副本，允许调用方自定义负载复制方式。
    pub(super) fn remove_to_vec_with<C>(
        &mut self,
        id: ChunkId,
        copy: C,
    ) -> Result<Vec<u8>, EditError>
    where
        C: FnOnce(ResolvedNodePayload<'_>) -> Result<Vec<u8>, EditError>,
    {
        self.ensure_mutable()?;
        let index = chunk_index(&self.state, id)?;
        let copied = {
            let DocumentState::Chunk(chunks) = &self.state else {
                unreachable!("layout checked before materializing removal");
            };
            match &chunks.chunks[index].payload {
                PayloadStorage::Owned(_) => None,
                PayloadStorage::Borrowed(_)
                | PayloadStorage::SourceRange(_)
                | PayloadStorage::PromotedFlat => Some(copy(
                    resolve_node_payload(self, &chunks.chunks[index])
                        .map_err(EditError::InvalidPayload)?,
                )?),
            }
        };

        let node = self.remove_at(index);
        match (copied, node.payload) {
            (Some(bytes), PayloadStorage::SourceRange(_) | PayloadStorage::Borrowed(_)) => {
                Ok(bytes)
            }
            (Some(bytes), PayloadStorage::PromotedFlat) => Ok(bytes),
            (None, PayloadStorage::Owned(bytes)) => Ok(bytes),
            _ => unreachable!("payload storage cannot change during removal"),
        }
    }

    /// 按下标移除节点，清理提升伴生记录并在必要时重置主分块状态。
    fn remove_at(&mut self, index: usize) -> ChunkNode<'a> {
        let DocumentState::Chunk(chunks) = &mut self.state else {
            unreachable!("layout checked before committing removal");
        };
        let node = chunks.chunks.remove(index);
        if matches!(node.payload, PayloadStorage::PromotedFlat) {
            chunks
                .promoted_flat
                .take()
                .expect("promoted payload tag requires its FLAT sidecar");
        }
        let was_primary = chunks.primary == Some(node.id);
        if was_primary {
            chunks.primary = None;
            chunks.primary_hints = super::PrimaryHintState::Missing;
        }
        self.dirty = true;
        node
    }
}

/// 在 CHUNK 状态中查找指定分块身份对应的下标。
fn chunk_index(state: &DocumentState<'_>, id: ChunkId) -> Result<usize, EditError> {
    let DocumentState::Chunk(chunks) = state else {
        return Err(EditError::ChunkLayoutRequired);
    };
    chunks
        .chunks
        .iter()
        .position(|node| node.id == id)
        .ok_or(EditError::InvalidChunkId)
}

/// 根据插入位置计算新节点应插入的向量下标。
fn insertion_index(
    state: &DocumentState<'_>,
    position: InsertPosition,
) -> Result<usize, EditError> {
    let DocumentState::Chunk(chunks) = state else {
        return Err(EditError::ChunkLayoutRequired);
    };
    match position {
        InsertPosition::End => Ok(chunks.chunks.len()),
        InsertPosition::Before(anchor) => chunks
            .chunks
            .iter()
            .position(|node| node.id == anchor)
            .ok_or(EditError::InvalidChunkId),
        InsertPosition::After(anchor) => chunks
            .chunks
            .iter()
            .position(|node| node.id == anchor)
            .and_then(|index| index.checked_add(1))
            .ok_or(EditError::InvalidChunkId),
    }
}

/// 根据策略评估原始分块输入，生成待插入的节点数据。
fn prepare_raw(
    input: RawChunkInput<'_>,
    limits: crate::PayloadLimits,
) -> Result<PreparedRaw<'_>, EditError> {
    let descriptor = input.policy.evaluate(
        input.chunk_type,
        input.flags,
        input.payload.as_bytes(),
        limits,
    )?;

    Ok(PreparedRaw {
        chunk_type: descriptor.chunk_type,
        flags: descriptor.flags,
        payload: input.payload.into_storage(),
        capability: descriptor.capability,
    })
}

/// 评估替换分块的策略与标志位，拒绝规范化后发生变化的保留位。
#[cfg(test)]
fn prepare_replacement(
    chunk_type: ChunkType,
    flags: ChunkFlags,
    payload: PayloadInput<'_>,
    policy: RawChunkPolicy,
    limits: crate::PayloadLimits,
) -> Result<PreparedRaw<'_>, EditError> {
    let evaluated_flags = policy.reserved_flag_bits.apply(flags)?;
    if evaluated_flags.flags != flags {
        return Err(EditError::ReservedFlagBits {
            bits: flags.bits() & !ChunkFlags::CRITICAL.bits(),
        });
    }
    let descriptor =
        policy.evaluate_with_flags(chunk_type, evaluated_flags, payload.as_bytes(), limits)?;

    Ok(PreparedRaw {
        chunk_type: descriptor.chunk_type,
        flags: descriptor.flags,
        payload: payload.into_storage(),
        capability: descriptor.capability,
    })
}

/// 拒绝保留位并调用编码函数生成拥有负载的待插入节点。
fn prepare_typed_owned_with<'a, F>(
    chunk_type: ChunkType,
    flags: ChunkFlags,
    encode: F,
) -> Result<PreparedRaw<'a>, EditError>
where
    F: FnOnce() -> Result<Vec<u8>, EditError>,
{
    let flags = ReservedBitsPolicy::Reject.apply(flags)?.flags;
    let payload = encode()?;
    Ok(PreparedRaw {
        chunk_type,
        flags,
        payload: PayloadStorage::Owned(payload),
        capability: RewriteCapability::new(true, true, false),
    })
}

/// 将已解析负载复制为拥有字节向量，并将编码错误映射为编辑错误。
fn copy_payload(payload: ResolvedNodePayload<'_>) -> Result<Vec<u8>, EditError> {
    payload.to_vec().map_err(|error| match error {
        EncodeError::AllocationFailed => EditError::AllocationFailed,
        _ => EditError::InvalidPayload(ImagePayloadError::SizeOverflow),
    })
}

/// 为节点向量精确预留额外容量，分配失败时返回错误。
fn reserve_one_node(chunks: &mut Vec<ChunkNode<'_>>, additional: usize) -> Result<(), EditError> {
    chunks
        .try_reserve_exact(additional)
        .map_err(|_| EditError::AllocationFailed)
}

#[cfg(test)]
#[path = "../../tests/unit/document/raw/tests.rs"]
mod tests;
