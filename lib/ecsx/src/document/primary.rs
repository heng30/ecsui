use super::descriptor::descriptor_payload;
use super::payload::ResolvedNodePayload;
use super::{ChunkNode, ChunkSet, Document, DocumentState, EditError, PrimaryHintState};
use crate::frames::FramesView;
use crate::{ChunkId, ChunkType, PayloadLimits, PrimaryHints};

/// 已知非图像主 chunk 的默认显示提示：无采样布局、零步长与零几何。
const KNOWN_NON_IMAGE_HINTS: PrimaryHints =
    PrimaryHints::new(crate::image::SampleLayout::NONE, 0, 0, 0);

/// 判断给定 chunk 类型是否属于已知的非图像类型。
///
/// # 参数
/// - `chunk_type`: 要分类的 chunk 类型。
///
/// # 返回值
/// 类型为 `FONT`、`MODULE`、`VECTOR`、`META` 或 `PALETTE` 时返回 `true`。
const fn is_known_non_image(chunk_type: ChunkType) -> bool {
    matches!(
        chunk_type,
        ChunkType::FONT
            | ChunkType::MODULE
            | ChunkType::VECTOR
            | ChunkType::META
            | ChunkType::PALETTE
    )
}

/// 确定刚打开文档时主 chunk 的提示状态。
///
/// # 参数
/// - `chunk_type`: 主 chunk 的类型。
/// - `known_contract`: 该负载契约是否已被显式策略确认。
/// - `preserve_opaque`: 是否允许保留不透明负载携带的线格式提示。
/// - `wire_hints`: 文件中携带的原始提示。
///
/// # 返回值
/// 图像/frames 且契约已知时为 `Derived`；已知非图像按线格式提示分类；
/// 否则按 `preserve_opaque` 返回 `PreservedOpaque` 或 `Missing`。
pub(super) const fn open_primary_hint_state(
    chunk_type: ChunkType,
    known_contract: bool,
    preserve_opaque: bool,
    wire_hints: PrimaryHints,
) -> PrimaryHintState {
    if matches!(chunk_type, ChunkType::IMAGE | ChunkType::FRAMES) && known_contract {
        PrimaryHintState::Derived
    } else if is_known_non_image(chunk_type) {
        known_non_image_hint_state(wire_hints)
    } else if preserve_opaque {
        PrimaryHintState::PreservedOpaque(wire_hints)
    } else {
        PrimaryHintState::Missing
    }
}

/// 校验已知非图像 chunk 的提示是否合法。
///
/// # 参数
/// - `hints`: 待校验的显示提示。
///
/// # 返回值
/// 采样布局为 `NONE`、步长为 0，且宽高同时为 0 或同时非 0 时返回 `true`。
const fn valid_known_non_image_hints(hints: PrimaryHints) -> bool {
    hints.sample_layout().raw() == crate::image::SampleLayout::NONE.raw()
        && hints.stride() == 0
        && ((hints.width() == 0 && hints.height() == 0)
            || (hints.width() != 0 && hints.height() != 0))
}

/// 将已知非图像 chunk 的线格式提示收敛为提示状态。
///
/// # 参数
/// - `hints`: 待分类的显示提示。
///
/// # 返回值
/// 合法且宽非零时为 `Explicit`，否则为 `KnownNonImageDefault`。
const fn known_non_image_hint_state(hints: PrimaryHints) -> PrimaryHintState {
    if valid_known_non_image_hints(hints) && hints.width() != 0 {
        PrimaryHintState::Explicit(hints)
    } else {
        PrimaryHintState::KnownNonImageDefault
    }
}

/// 计算负载变更后主 chunk 应处于的提示状态。
///
/// # 参数
/// - `chunk_type`: 主 chunk 的类型。
/// - `payload`: 变更后的解析后负载。
/// - `limits`: 推导提示时使用的负载上限。
///
/// # 返回值
/// 可推导时为 `Derived`；已知非图像回退为 `KnownNonImageDefault`；其余为 `Missing`。
pub(super) fn changed_primary_hint_state(
    chunk_type: ChunkType,
    payload: ResolvedNodePayload<'_>,
    limits: PayloadLimits,
) -> PrimaryHintState {
    if derived_primary_hints(chunk_type, payload, limits).is_ok() {
        PrimaryHintState::Derived
    } else if is_known_non_image(chunk_type) {
        PrimaryHintState::KnownNonImageDefault
    } else {
        PrimaryHintState::Missing
    }
}

/// 要求变更后主 chunk 能自动获得有效提示状态。
///
/// # 参数
/// - `chunk_type`: 主 chunk 的类型。
/// - `payload`: 解析后的负载。
/// - `limits`: 推导提示时使用的负载上限。
///
/// # 返回值
/// 非 `Missing` 的提示状态。
///
/// # 错误
/// 无法推导提示时返回 `EditError::PrimaryHintsRequired`。
fn selected_primary_hint_state(
    chunk_type: ChunkType,
    payload: ResolvedNodePayload<'_>,
    limits: PayloadLimits,
) -> Result<PrimaryHintState, EditError> {
    let state = changed_primary_hint_state(chunk_type, payload, limits);
    if matches!(state, PrimaryHintState::Missing) {
        Err(EditError::PrimaryHintsRequired { chunk_type })
    } else {
        Ok(state)
    }
}

/// 校验调用方显式提供的主显示提示并得出提示状态。
///
/// # 参数
/// - `chunk_type`: 主 chunk 的类型。
/// - `payload`: 解析后的负载。
/// - `hints`: 调用方提供的显示提示。
/// - `limits`: 推导负载实际提示时使用的负载上限。
///
/// # 返回值
/// IMAGE/FRAMES 且与推导结果一致时为 `Derived`，无法推导时为 `Explicit`；
/// 已知非图像为对应的非图像状态；其他类型为 `Explicit`。
///
/// # 错误
/// 提示与推导结果矛盾，或已知非图像提示不合法时返回 `EditError::InvalidPrimaryHints`。
fn explicit_primary_hint_state(
    chunk_type: ChunkType,
    payload: ResolvedNodePayload<'_>,
    hints: PrimaryHints,
    limits: PayloadLimits,
) -> Result<PrimaryHintState, EditError> {
    if matches!(chunk_type, ChunkType::IMAGE | ChunkType::FRAMES) {
        return match derived_primary_hints(chunk_type, payload, limits) {
            Ok(actual) if actual == hints => Ok(PrimaryHintState::Derived),
            Ok(_) => Err(EditError::InvalidPrimaryHints { chunk_type }),
            Err(_) => Ok(PrimaryHintState::Explicit(hints)),
        };
    }
    if is_known_non_image(chunk_type) {
        return if valid_known_non_image_hints(hints) {
            Ok(known_non_image_hint_state(hints))
        } else {
            Err(EditError::InvalidPrimaryHints { chunk_type })
        };
    }
    Ok(PrimaryHintState::Explicit(hints))
}

/// 从已解析负载推导主显示提示。
///
/// # 参数
/// - `chunk_type`: 主 chunk 的类型。
/// - `payload`: 已解析的负载。
/// - `limits`: 帧序列打开与图像预检使用的负载上限。
///
/// # 返回值
/// IMAGE 或 FRAMES 负载的合法提示。
///
/// # 错误
/// 类型不可推导、负载无法解析或缺少主平面时返回 `()`。
fn derived_primary_hints(
    chunk_type: ChunkType,
    payload: ResolvedNodePayload<'_>,
    limits: PayloadLimits,
) -> Result<PrimaryHints, ()> {
    if chunk_type == ChunkType::IMAGE {
        return payload.validate_image_contract(&limits).map_err(|_| ());
    }
    if chunk_type != ChunkType::FRAMES {
        return Err(());
    }
    let bytes = payload.bytes().ok_or(())?;
    let frames = FramesView::open(bytes, &limits).map_err(|_| ())?;
    let surface = frames.surface();
    let stride = surface
        .plane(0)
        .and_then(|plane| plane.minimum_stride())
        .ok_or(())?;
    Ok(PrimaryHints::new(
        surface.sample_layout(),
        surface.width(),
        surface.height(),
        stride,
    ))
}

/// 投影到表顺序上的结构性编辑描述，不改变底层存储。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PrimaryProjection {
    Insert { index: usize, chunk_type: ChunkType },
    Move { source: usize, destination: usize },
    SetType { index: usize, chunk_type: ChunkType },
}

#[derive(Clone, Copy)]
struct ProjectedNode {
    id: Option<ChunkId>,
    chunk_type: ChunkType,
}

impl PrimaryProjection {
    /// 计算应用该投影后的节点表长度。
    ///
    /// # 参数
    /// - `input_len`: 投影前的节点数量。
    ///
    /// # 返回值
    /// 插入操作加 1，移动与改类型保持不变。
    ///
    /// # Panic
    /// 节点数量已为 `usize::MAX` 时 panic（活动 `Vec` 不可能达到）。
    fn output_len(self, input_len: usize) -> usize {
        match self {
            Self::Insert { .. } => input_len
                .checked_add(1)
                .expect("a live Vec cannot contain usize::MAX nodes"),
            Self::Move { .. } | Self::SetType { .. } => input_len,
        }
    }

    /// 取得投影后指定输出位置对应的节点信息。
    ///
    /// # 参数
    /// - `nodes`: 投影前的节点切片。
    /// - `output`: 投影后的表下标。
    ///
    /// # 返回值
    /// 映射回原节点或插入/改类型后形成的 `ProjectedNode`。
    ///
    /// # Panic
    /// 下标与投影参数不匹配导致越界访问时 panic。
    fn node_at(self, nodes: &[ChunkNode<'_>], output: usize) -> ProjectedNode {
        match self {
            Self::Insert { index, chunk_type } if output == index => ProjectedNode {
                id: None,
                chunk_type,
            },
            Self::Insert { index, .. } => {
                projected_node(&nodes[if output < index { output } else { output - 1 }])
            }
            Self::Move {
                source,
                destination,
            } if output == destination => projected_node(&nodes[source]),
            Self::Move {
                source,
                destination,
            } if source < destination && (source..destination).contains(&output) => {
                projected_node(&nodes[output + 1])
            }
            Self::Move {
                source,
                destination,
            } if destination < source && (destination + 1..=source).contains(&output) => {
                projected_node(&nodes[output - 1])
            }
            Self::Move { .. } => projected_node(&nodes[output]),
            Self::SetType { index, chunk_type } if output == index => ProjectedNode {
                id: Some(nodes[output].id),
                chunk_type,
            },
            Self::SetType { .. } => projected_node(&nodes[output]),
        }
    }
}

/// 将现有 chunk 节点投影为 `ProjectedNode`。
///
/// # 参数
/// - `node`: 原始 chunk 节点。
///
/// # 返回值
/// 保留标识与类型的投影节点。
fn projected_node(node: &ChunkNode<'_>) -> ProjectedNode {
    ProjectedNode {
        id: Some(node.id),
        chunk_type: node.chunk_type,
    }
}

/// 拒绝类型与主 chunk 相同但会出现在主 chunk 之前的投影。
///
/// # 参数
/// - `chunks`: 当前 CHUNK 集合。
/// - `projection`: 待应用的结构性编辑投影。
///
/// # 返回值
/// 无主 chunk，或主 chunk 仍是该类型第一个出现位置时返回 `Ok(())`。
///
/// # 错误
/// 投影会让另一节点先于主 chunk 出现时返回 `EditError::WouldShadowPrimary`。
///
/// # Panic
/// 存在主 chunk 但其标识无法在节点表中定位时 panic。
pub(super) fn ensure_primary_projection(
    chunks: &ChunkSet<'_>,
    projection: PrimaryProjection,
) -> Result<(), EditError> {
    let Some(primary) = chunks.primary else {
        return Ok(());
    };
    let primary_index = chunks
        .chunks
        .iter()
        .position(|node| node.id == primary)
        .expect("document primary must identify a live node");
    let primary_type = match projection {
        PrimaryProjection::SetType { index, chunk_type } if index == primary_index => chunk_type,
        _ => chunks.chunks[primary_index].chunk_type,
    };

    for output in 0..projection.output_len(chunks.chunks.len()) {
        let node = projection.node_at(&chunks.chunks, output);
        if node.chunk_type == primary_type {
            return if node.id == Some(primary) {
                Ok(())
            } else {
                Err(EditError::WouldShadowPrimary)
            };
        }
    }
    unreachable!("a structural projection cannot remove the primary node")
}

impl Document<'_> {
    /// 返回生效的主 chunk 显示提示。
    ///
    /// 合法的 IMAGE 与 FRAMES 提示由经过校验的负载推导。已知非图像主 chunk 使用
    /// [`crate::image::SampleLayout::NONE`]、零步长，以及显式建议尺寸或零几何。
    /// 没有主 chunk 或提示缺失时返回 [`PrimaryHints::ZERO`]。
    pub fn primary_hints(&self) -> PrimaryHints {
        let DocumentState::Chunk(chunks) = &self.state else {
            return match &self.state {
                DocumentState::Flat(record) => PrimaryHints::new(
                    crate::image::SampleLayout::from_color_format(record.image.format),
                    record.image.width,
                    record.image.height,
                    record.image.stride,
                ),
                DocumentState::Chunk(_) => unreachable!("CHUNK handled before FLAT hints"),
            };
        };
        let Some(primary) = chunks.primary else {
            return PrimaryHints::ZERO;
        };
        match chunks.primary_hints {
            PrimaryHintState::Derived => {
                let node = chunks
                    .chunks
                    .iter()
                    .find(|node| node.id == primary)
                    .expect("document primary must identify a live node");
                derived_primary_hints(
                    node.chunk_type,
                    descriptor_payload(self, node)
                        .expect("derived primary payload must remain resolvable"),
                    self.payload_limits,
                )
                .expect("derived primary hints require a validated typed payload")
            }
            PrimaryHintState::Explicit(hints) | PrimaryHintState::PreservedOpaque(hints) => hints,
            PrimaryHintState::KnownNonImageDefault => KNOWN_NON_IMAGE_HINTS,
            PrimaryHintState::Missing => PrimaryHints::ZERO,
        }
    }

    /// 按稳定标识选择主 chunk。
    ///
    /// 当同类型节点已出现在更早位置时，被选节点会在不分配内存的情况下移动到该类型的
    /// 首个表位置，其他节点保持相对顺序。不透明的 IMAGE、FRAMES 与自定义负载必须
    /// 使用 [`Document::set_primary_with_hints`]。
    pub fn set_primary(&mut self, id: ChunkId) -> Result<(), EditError> {
        self.ensure_mutable()?;
        let (selected, first_of_type, primary_hints) = {
            let DocumentState::Chunk(chunks) = &self.state else {
                return Err(EditError::ChunkLayoutRequired);
            };
            let selected = chunks
                .chunks
                .iter()
                .position(|node| node.id == id)
                .ok_or(EditError::InvalidChunkId)?;
            if chunks.primary == Some(id)
                && !matches!(chunks.primary_hints, PrimaryHintState::Missing)
            {
                return Ok(());
            }
            let chunk_type = chunks.chunks[selected].chunk_type;
            let payload = descriptor_payload(self, &chunks.chunks[selected])?;
            let primary_hints =
                selected_primary_hint_state(chunk_type, payload, self.payload_limits)?;
            let first_of_type = chunks
                .chunks
                .iter()
                .position(|node| node.chunk_type == chunk_type)
                .expect("the selected node is a matching type occurrence");
            (selected, first_of_type, primary_hints)
        };

        let DocumentState::Chunk(chunks) = &mut self.state else {
            unreachable!("layout was checked before selecting primary");
        };
        if first_of_type != selected {
            chunks.chunks[first_of_type..=selected].rotate_right(1);
        }
        chunks.primary = Some(id);
        chunks.primary_hints = primary_hints;
        self.dirty = true;
        Ok(())
    }

    /// 使用调用方提供的显示提示选择主 chunk。
    ///
    /// 这是本 crate 无法推导提示的负载契约所走的显式路径。合法的 IMAGE 与 FRAMES 负载
    /// 只接受推导出的提示。已知非图像负载要求 [`crate::image::SampleLayout::NONE`]、
    /// 零步长，以及零几何或非零建议尺寸。被选节点会在不分配内存的情况下移动到其类型的
    /// 首个表位置。
    pub fn set_primary_with_hints(
        &mut self,
        id: ChunkId,
        hints: PrimaryHints,
    ) -> Result<(), EditError> {
        self.ensure_mutable()?;
        let (selected, first_of_type, primary_hints) = {
            let DocumentState::Chunk(chunks) = &self.state else {
                return Err(EditError::ChunkLayoutRequired);
            };
            let selected = chunks
                .chunks
                .iter()
                .position(|node| node.id == id)
                .ok_or(EditError::InvalidChunkId)?;
            let node = &chunks.chunks[selected];
            let payload = descriptor_payload(self, node)?;
            let primary_hints =
                explicit_primary_hint_state(node.chunk_type, payload, hints, self.payload_limits)?;
            let exact_preserved = matches!(
                chunks.primary_hints,
                PrimaryHintState::PreservedOpaque(preserved) if preserved == hints
            );
            if chunks.primary == Some(id)
                && (chunks.primary_hints == primary_hints || exact_preserved)
            {
                return Ok(());
            }
            let chunk_type = node.chunk_type;
            let first_of_type = chunks
                .chunks
                .iter()
                .position(|node| node.chunk_type == chunk_type)
                .expect("the selected node is a matching type occurrence");
            (selected, first_of_type, primary_hints)
        };

        let DocumentState::Chunk(chunks) = &mut self.state else {
            unreachable!("layout was checked before selecting explicit primary hints");
        };
        if first_of_type != selected {
            chunks.chunks[first_of_type..=selected].rotate_right(1);
        }
        chunks.primary = Some(id);
        chunks.primary_hints = primary_hints;
        self.dirty = true;
        Ok(())
    }

    /// 清除当前选中的主 chunk，但不改变表顺序。
    pub fn clear_primary(&mut self) -> Result<(), EditError> {
        self.ensure_mutable()?;
        let DocumentState::Chunk(chunks) = &mut self.state else {
            return Err(EditError::ChunkLayoutRequired);
        };
        if chunks.primary.take().is_some() {
            chunks.primary_hints = PrimaryHintState::Missing;
            self.dirty = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::super::{
        Origin, PayloadInput, PayloadStorage, RawChunkInput, RawChunkPolicy, RelocationAssumption,
        RewriteCapability, TrailingState,
    };
    use super::*;
    use crate::document::{CriticalAssumption, ReservedBitsPolicy};
    use crate::{ChunkFlags, FlatImageInput, crc32, encode_chunks, encode_flat};

    /// 测试用类型码 `0xa001` 的合法 `ChunkType`。
    const TYPE_A: ChunkType = match ChunkType::new(0xa001) {
        Some(chunk_type) => chunk_type,
        None => panic!("nonzero chunk type"),
    };
    /// 测试用类型码 `0xb001` 的合法 `ChunkType`。
    const TYPE_B: ChunkType = match ChunkType::new(0xb001) {
        Some(chunk_type) => chunk_type,
        None => panic!("nonzero chunk type"),
    };
    /// 测试用类型码 `0xc001` 的合法 `ChunkType`。
    const TYPE_C: ChunkType = match ChunkType::new(0xc001) {
        Some(chunk_type) => chunk_type,
        None => panic!("nonzero chunk type"),
    };
    /// 测试用类型码 `0xd001` 的合法 `ChunkType`。
    const TYPE_D: ChunkType = match ChunkType::new(0xd001) {
        Some(chunk_type) => chunk_type,
        None => panic!("nonzero chunk type"),
    };
    /// 测试用的显式提示：自定义采样布局、宽 13、高 21、步长 55。
    const EXPLICIT_HINTS: PrimaryHints =
        PrimaryHints::new(crate::image::SampleLayout::new(0xa5), 13, 21, 55);

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct NodeSnapshot {
        id: ChunkId,
        chunk_type: ChunkType,
        flags: ChunkFlags,
        capability: RewriteCapability,
        storage_kind: u8,
        payload_pointer: usize,
        payload_len: usize,
        owned_capacity: Option<usize>,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct DocumentSnapshot {
        logical_len: usize,
        trailing: TrailingState,
        dirty: bool,
        next_id: u32,
        primary: Option<ChunkId>,
        primary_hints: PrimaryHintState,
        origin_kind: u8,
        origin_pointer: usize,
        origin_len: usize,
        origin_capacity: Option<usize>,
        vector_pointer: usize,
        vector_capacity: usize,
        nodes: Vec<NodeSnapshot>,
    }

    /// 构造显式接受负载但不授予保留位能力的原始 chunk 策略。
    ///
    /// # 返回值
    /// 可重定位、语义已知且拒绝保留位的 `RawChunkPolicy`。
    const fn explicit_policy() -> RawChunkPolicy {
        RawChunkPolicy {
            relocation: RelocationAssumption::AssumeRelocatable,
            critical_semantics: CriticalAssumption::AssumeCriticalUnderstood,
            reserved_flag_bits: ReservedBitsPolicy::Reject,
        }
    }

    /// 构造使用借用负载且无标志的原始 chunk 输入。
    ///
    /// # 参数
    /// - `chunk_type`: chunk 类型。
    /// - `payload`: 借用的静态负载字节。
    /// - `policy`: 该 chunk 的原始策略。
    ///
    /// # 返回值
    /// 可直接传给 `push_raw` 的 `RawChunkInput`。
    fn raw(
        chunk_type: ChunkType,
        payload: &'static [u8],
        policy: RawChunkPolicy,
    ) -> RawChunkInput<'static> {
        RawChunkInput {
            chunk_type,
            flags: ChunkFlags::NONE,
            payload: PayloadInput::Borrowed(payload),
            policy,
        }
    }

    /// 改写源文件头部的主 chunk 类型字段并重算校验和。
    ///
    /// # 参数
    /// - `source`: 待修改的完整文件字节。
    /// - `chunk_type`: 要写入的主 chunk 类型。
    fn set_wire_primary(source: &mut [u8], chunk_type: ChunkType) {
        source[20..22].copy_from_slice(&chunk_type.raw().to_le_bytes());
        let checksum = crc32(&source[..40]);
        source[40..44].copy_from_slice(&checksum.to_le_bytes());
    }

    /// 清除源文件头部的主 chunk 类型字段并重算校验和。
    ///
    /// # 参数
    /// - `source`: 待修改的完整文件字节。
    fn clear_wire_primary(source: &mut [u8]) {
        source[20..22].copy_from_slice(&0u16.to_le_bytes());
        let checksum = crc32(&source[..40]);
        source[40..44].copy_from_slice(&checksum.to_le_bytes());
    }

    /// 用给定序号构造 chunk 标识。
    ///
    /// # 参数
    /// - `index`: 标识序号。
    ///
    /// # 返回值
    /// 序号对应的 `ChunkId`。
    fn id(index: u32) -> ChunkId {
        ChunkId::new(index)
    }

    /// 按表顺序收集文档中各 chunk 的标识。
    ///
    /// # 参数
    /// - `document`: 待读取的文档。
    ///
    /// # 返回值
    /// 节点表顺序的标识列表。
    fn ids(document: &Document<'_>) -> Vec<ChunkId> {
        document.chunks().map(|chunk| chunk.id()).collect()
    }

    /// 按表顺序收集文档中各 chunk 的类型。
    ///
    /// # 参数
    /// - `document`: 待读取的文档。
    ///
    /// # 返回值
    /// 节点表顺序的类型列表。
    fn types(document: &Document<'_>) -> Vec<ChunkType> {
        document.chunks().map(|chunk| chunk.chunk_type()).collect()
    }

    /// 抓取文档当前全部可观察状态用于比较，包括节点、来源与主提示信息。
    ///
    /// # 参数
    /// - `document`: 待快照的文档。
    ///
    /// # 返回值
    /// 文档状态的完整 `DocumentSnapshot`。
    fn snapshot(document: &Document<'_>) -> DocumentSnapshot {
        let (origin_kind, origin_pointer, origin_len, origin_capacity) = match &document.origin {
            Origin::New => (0, 0, 0, None),
            Origin::Borrowed(bytes) => (1, bytes.as_ptr() as usize, bytes.len(), None),
            Origin::Owned(bytes) => (
                2,
                bytes.as_ptr() as usize,
                bytes.len(),
                Some(bytes.capacity()),
            ),
        };
        let (primary, primary_hints, vector_pointer, vector_capacity, nodes) = match &document.state
        {
            DocumentState::Chunk(chunks) => {
                let nodes = chunks
                    .chunks
                    .iter()
                    .map(|node| {
                        let (storage_kind, payload, owned_capacity) = match &node.payload {
                            PayloadStorage::SourceRange(range) => (
                                0,
                                document
                                    .origin
                                    .resolve(*range)
                                    .expect("validated source range"),
                                None,
                            ),
                            PayloadStorage::Borrowed(bytes) => (1, *bytes, None),
                            PayloadStorage::Owned(bytes) => {
                                (2, bytes.as_slice(), Some(bytes.capacity()))
                            }
                            PayloadStorage::PromotedFlat => (3, &[] as &[u8], None),
                        };
                        NodeSnapshot {
                            id: node.id,
                            chunk_type: node.chunk_type,
                            flags: node.flags,
                            capability: node.capability,
                            storage_kind,
                            payload_pointer: payload.as_ptr() as usize,
                            payload_len: payload.len(),
                            owned_capacity,
                        }
                    })
                    .collect();
                (
                    chunks.primary,
                    chunks.primary_hints,
                    chunks.chunks.as_ptr() as usize,
                    chunks.chunks.capacity(),
                    nodes,
                )
            }
            DocumentState::Flat(_) => (None, PrimaryHintState::Missing, 0, 0, Vec::new()),
        };
        DocumentSnapshot {
            logical_len: document.logical_len,
            trailing: document.trailing,
            dirty: document.dirty,
            next_id: document.next_id,
            primary,
            primary_hints,
            origin_kind,
            origin_pointer,
            origin_len,
            origin_capacity,
            vector_pointer,
            vector_capacity,
            nodes,
        }
    }

    /// 将快照中的节点副本按标识排序。
    ///
    /// # 参数
    /// - `snapshot`: 文档快照。
    ///
    /// # 返回值
    /// 按 `ChunkId` 升序排列的节点快照列表。
    fn nodes_by_id(snapshot: &DocumentSnapshot) -> Vec<NodeSnapshot> {
        let mut nodes = snapshot.nodes.clone();
        nodes.sort_by_key(|node| node.id);
        nodes
    }

    /// 断言快照间只有节点顺序、主选择与脏标记发生变化，分配与负载指针保持不变。
    ///
    /// # 参数
    /// - `before`: 操作前快照。
    /// - `after`: 操作后快照。
    fn assert_only_order_primary_and_dirty_changed(
        before: &DocumentSnapshot,
        after: &DocumentSnapshot,
    ) {
        assert_eq!(after.logical_len, before.logical_len);
        assert_eq!(after.trailing, before.trailing);
        assert_eq!(after.next_id, before.next_id);
        assert_eq!(after.origin_kind, before.origin_kind);
        assert_eq!(after.origin_pointer, before.origin_pointer);
        assert_eq!(after.origin_len, before.origin_len);
        assert_eq!(after.origin_capacity, before.origin_capacity);
        assert_eq!(after.vector_pointer, before.vector_pointer);
        assert_eq!(after.vector_capacity, before.vector_capacity);
        assert_eq!(nodes_by_id(after), nodes_by_id(before));
    }

    /// 验证设置重复类型的主 chunk 只旋转而不重新分配，清除主 chunk 时状态精确。
    #[test]
    fn set_primary_rotates_a_duplicate_without_reallocating_and_clear_is_exact() {
        let source = encode_chunks(&[
            (TYPE_A.raw(), 0, b"a0"),
            (TYPE_B.raw(), 0, b"b"),
            (TYPE_A.raw(), 0, b"a1"),
            (TYPE_C.raw(), 0, b"c"),
            (TYPE_A.raw(), 0, b"a2"),
        ]);
        let mut document = Document::open(&source).unwrap();
        let before = snapshot(&document);

        document
            .set_primary_with_hints(id(4), EXPLICIT_HINTS)
            .unwrap();
        let selected = snapshot(&document);
        assert_eq!(document.primary(), Some(id(4)));
        assert_eq!(ids(&document), [id(4), id(0), id(1), id(2), id(3)]);
        assert!(document.is_dirty());
        assert_only_order_primary_and_dirty_changed(&before, &selected);

        document.dirty = false;
        let before_noop = snapshot(&document);
        document
            .set_primary_with_hints(id(4), EXPLICIT_HINTS)
            .unwrap();
        assert_eq!(snapshot(&document), before_noop);

        document.clear_primary().unwrap();
        assert_eq!(document.primary(), None);
        assert_eq!(ids(&document), [id(4), id(0), id(1), id(2), id(3)]);
        assert!(document.is_dirty());
        let cleared = snapshot(&document);
        assert_only_order_primary_and_dirty_changed(&before_noop, &cleared);

        document.dirty = false;
        let before_clear_noop = snapshot(&document);
        document.clear_primary().unwrap();
        assert_eq!(snapshot(&document), before_clear_noop);

        let first_owned = alloc::vec![1, 2, 3];
        let first_pointer = first_owned.as_ptr();
        let first_capacity = first_owned.capacity();
        let selected_owned = alloc::vec![7, 8, 9, 10];
        let selected_pointer = selected_owned.as_ptr();
        let selected_capacity = selected_owned.capacity();
        let mut mixed = Document::new();
        let first = mixed
            .push_raw(RawChunkInput {
                chunk_type: TYPE_A,
                flags: ChunkFlags::NONE,
                payload: PayloadInput::Owned(first_owned),
                policy: explicit_policy(),
            })
            .unwrap();
        mixed
            .push_raw(raw(TYPE_B, b"borrowed", explicit_policy()))
            .unwrap();
        let selected = mixed
            .push_raw(RawChunkInput {
                chunk_type: TYPE_A,
                flags: ChunkFlags::NONE,
                payload: PayloadInput::Owned(selected_owned),
                policy: explicit_policy(),
            })
            .unwrap();
        mixed.dirty = false;
        let before_mixed = snapshot(&mixed);
        mixed
            .set_primary_with_hints(selected, EXPLICIT_HINTS)
            .unwrap();
        let after_mixed = snapshot(&mixed);
        assert_eq!(ids(&mixed), [selected, first, id(1)]);
        assert_only_order_primary_and_dirty_changed(&before_mixed, &after_mixed);
        let by_id = nodes_by_id(&after_mixed);
        assert_eq!(by_id[0].payload_pointer, first_pointer as usize);
        assert_eq!(by_id[0].owned_capacity, Some(first_capacity));
        assert_eq!(by_id[2].payload_pointer, selected_pointer as usize);
        assert_eq!(by_id[2].owned_capacity, Some(selected_capacity));
    }

    /// 验证从无主状态设置主 chunk 时会旋转另一种类型的后续重复节点。
    #[test]
    fn set_primary_from_none_rotates_a_later_duplicate_of_another_type() {
        let mut source = encode_chunks(&[
            (TYPE_A.raw(), 0, b"a0"),
            (TYPE_B.raw(), 0, b"b0"),
            (TYPE_C.raw(), 0, b"c"),
            (TYPE_A.raw(), 0, b"a1"),
            (TYPE_B.raw(), 0, b"b1"),
        ]);
        clear_wire_primary(&mut source);
        let mut document = Document::open(&source).unwrap();
        let before = snapshot(&document);
        assert_eq!(document.primary(), None);

        document
            .set_primary_with_hints(id(4), EXPLICIT_HINTS)
            .unwrap();
        let after = snapshot(&document);
        assert_eq!(document.primary(), Some(id(4)));
        assert_eq!(ids(&document), [id(0), id(4), id(1), id(2), id(3)]);
        assert_eq!(types(&document), [TYPE_A, TYPE_B, TYPE_B, TYPE_C, TYPE_A]);
        assert_only_order_primary_and_dirty_changed(&before, &after);
    }

    /// 验证选择主 chunk 时会在改变状态前校验布局与标识。
    #[test]
    fn primary_selection_validates_layout_and_id_before_changing_state() {
        let flat_source = encode_flat(&FlatImageInput {
            width: 1,
            height: 1,
            stride: 1,
            format: crate::ColorFormat::A8,
            main: &[7],
            extra: None,
        });
        let mut flat = Document::open(&flat_source).unwrap();
        let before_flat = snapshot(&flat);
        assert_eq!(flat.set_primary(id(0)), Err(EditError::ChunkLayoutRequired));
        assert_eq!(snapshot(&flat), before_flat);
        assert_eq!(flat.clear_primary(), Err(EditError::ChunkLayoutRequired));
        assert_eq!(snapshot(&flat), before_flat);

        let mut source = encode_chunks(&[(TYPE_A.raw(), 0, b"a")]);
        clear_wire_primary(&mut source);
        let mut document = Document::open(&source).unwrap();
        let before = snapshot(&document);
        document.clear_primary().unwrap();
        assert_eq!(snapshot(&document), before);
        assert_eq!(document.set_primary(id(99)), Err(EditError::InvalidChunkId));
        assert_eq!(snapshot(&document), before);

        let mut empty = Document::new();
        empty.dirty = false;
        let before_empty = snapshot(&empty);
        empty.clear_primary().unwrap();
        assert_eq!(snapshot(&empty), before_empty);
        assert_eq!(empty.set_primary(id(0)), Err(EditError::InvalidChunkId));
        assert_eq!(snapshot(&empty), before_empty);
    }

    /// 验证没有主 chunk 的文档不会对插入、移动或改类型施加遮蔽限制。
    #[test]
    fn documents_without_a_primary_do_not_apply_shadow_restrictions() {
        let mut source = encode_chunks(&[
            (TYPE_A.raw(), 0, b"a0"),
            (TYPE_B.raw(), 0, b"b"),
            (TYPE_A.raw(), 0, b"a1"),
        ]);
        clear_wire_primary(&mut source);
        let mut document = Document::open(&source).unwrap();
        assert_eq!(document.primary(), None);

        let inserted = document
            .insert_raw_before(id(0), raw(TYPE_A, b"new", explicit_policy()))
            .unwrap();
        assert_eq!(ids(&document), [inserted, id(0), id(1), id(2)]);
        assert_eq!(document.primary(), None);

        document.dirty = false;
        document.move_after(inserted, id(2)).unwrap();
        assert_eq!(ids(&document), [id(0), id(1), id(2), inserted]);
        assert!(document.is_dirty());
        assert_eq!(document.primary(), None);

        document.dirty = false;
        document.set_type(id(1), TYPE_A, explicit_policy()).unwrap();
        assert_eq!(types(&document), [TYPE_A, TYPE_A, TYPE_A, TYPE_A]);
        assert!(document.is_dirty());
        assert_eq!(document.primary(), None);
    }

    /// 验证插入会在策略检查与容量预留之前拒绝两个可能的遮蔽位置。
    #[test]
    fn insert_rejects_both_shadowing_positions_before_policy_and_reserve() {
        let mut source = encode_chunks(&[
            (TYPE_B.raw(), 0, b"b"),
            (TYPE_A.raw(), 0, b"primary"),
            (TYPE_C.raw(), 0, b"c"),
            (TYPE_A.raw(), 0, b"duplicate"),
        ]);
        set_wire_primary(&mut source, TYPE_A);
        let mut document = Document::open(&source).unwrap();
        let before = snapshot(&document);

        assert_eq!(
            document.insert_raw_before(id(1), raw(TYPE_A, b"new", RawChunkPolicy::infer())),
            Err(EditError::WouldShadowPrimary)
        );
        assert_eq!(snapshot(&document), before);
        assert_eq!(
            document.insert_raw_after(id(0), raw(TYPE_A, b"new", RawChunkPolicy::infer())),
            Err(EditError::WouldShadowPrimary)
        );
        assert_eq!(snapshot(&document), before);

        document.next_id = u32::MAX;
        let exhausted = snapshot(&document);
        assert_eq!(
            document.insert_raw_before(id(1), raw(TYPE_A, b"new", RawChunkPolicy::infer())),
            Err(EditError::ChunkIdExhausted)
        );
        assert_eq!(snapshot(&document), exhausted);
        document.next_id = before.next_id;

        let inserted = document
            .insert_raw_after(id(1), raw(TYPE_A, b"allowed", explicit_policy()))
            .unwrap();
        assert_eq!(inserted, id(4));
        assert_eq!(document.primary(), Some(id(1)));
        assert_eq!(ids(&document), [id(0), id(1), id(4), id(2), id(3)]);
        assert_eq!(types(&document), [TYPE_B, TYPE_A, TYPE_A, TYPE_C, TYPE_A]);
    }

    /// 验证移动会投影双向位置，并让自身或相邻空操作保持文档干净。
    #[test]
    fn moves_project_both_directions_and_keep_self_and_adjacent_noops_clean() {
        let mut source = encode_chunks(&[
            (TYPE_B.raw(), 0, b"b"),
            (TYPE_A.raw(), 0, b"primary"),
            (TYPE_C.raw(), 0, b"c"),
            (TYPE_A.raw(), 0, b"duplicate"),
            (TYPE_D.raw(), 0, b"d"),
        ]);
        set_wire_primary(&mut source, TYPE_A);
        let mut document = Document::open(&source).unwrap();
        let before = snapshot(&document);

        assert_eq!(
            document.move_before(id(3), id(1)),
            Err(EditError::WouldShadowPrimary)
        );
        assert_eq!(snapshot(&document), before);
        assert_eq!(
            document.move_after(id(3), id(0)),
            Err(EditError::WouldShadowPrimary)
        );
        assert_eq!(snapshot(&document), before);
        assert_eq!(
            document.move_after(id(1), id(3)),
            Err(EditError::WouldShadowPrimary)
        );
        assert_eq!(snapshot(&document), before);
        assert_eq!(
            document.move_before(id(1), id(4)),
            Err(EditError::WouldShadowPrimary)
        );
        assert_eq!(snapshot(&document), before);
        assert_eq!(
            document.move_before(id(99), id(1)),
            Err(EditError::InvalidChunkId)
        );
        assert_eq!(snapshot(&document), before);
        assert_eq!(
            document.move_after(id(3), id(99)),
            Err(EditError::InvalidChunkId)
        );
        assert_eq!(snapshot(&document), before);

        document.move_after(id(1), id(2)).unwrap();
        let moved = snapshot(&document);
        assert_eq!(ids(&document), [id(0), id(2), id(1), id(3), id(4)]);
        assert_eq!(document.primary(), Some(id(1)));
        assert!(document.is_dirty());
        assert_only_order_primary_and_dirty_changed(&before, &moved);

        document.dirty = false;
        let before_noops = snapshot(&document);
        document.move_before(id(1), id(3)).unwrap();
        assert_eq!(snapshot(&document), before_noops);
        document.move_after(id(3), id(1)).unwrap();
        assert_eq!(snapshot(&document), before_noops);
        document.move_before(id(1), id(1)).unwrap();
        assert_eq!(snapshot(&document), before_noops);
        document.move_after(id(1), id(1)).unwrap();
        assert_eq!(snapshot(&document), before_noops);
    }

    /// 验证类型变更会在负载策略检查前投影主 chunk 标识并维护遮蔽约束。
    #[test]
    fn type_changes_project_primary_identity_before_payload_policy() {
        let mut source = encode_chunks(&[
            (TYPE_B.raw(), 0, b"b"),
            (TYPE_A.raw(), 0, b"primary"),
            (TYPE_C.raw(), 0, b"c"),
            (TYPE_D.raw(), 0, b"d"),
        ]);
        set_wire_primary(&mut source, TYPE_A);
        let mut document = Document::open(&source).unwrap();
        let before = snapshot(&document);

        assert_eq!(
            document.set_type(id(0), TYPE_A, RawChunkPolicy::infer()),
            Err(EditError::WouldShadowPrimary)
        );
        assert_eq!(snapshot(&document), before);
        assert_eq!(
            document.set_type(id(1), TYPE_B, RawChunkPolicy::infer()),
            Err(EditError::WouldShadowPrimary)
        );
        assert_eq!(snapshot(&document), before);

        document.set_type(id(2), TYPE_A, explicit_policy()).unwrap();
        assert_eq!(types(&document), [TYPE_B, TYPE_A, TYPE_A, TYPE_D]);
        assert_eq!(document.primary(), Some(id(1)));
        assert!(document.is_dirty());
        let changed_duplicate = snapshot(&document);
        assert_eq!(changed_duplicate.vector_pointer, before.vector_pointer);
        assert_eq!(changed_duplicate.vector_capacity, before.vector_capacity);
        assert_eq!(changed_duplicate.next_id, before.next_id);
        assert_eq!(
            changed_duplicate.nodes[2].payload_pointer,
            before.nodes[2].payload_pointer
        );

        document.dirty = false;
        let before_exact = snapshot(&document);
        document
            .set_type(id(1), TYPE_A, RawChunkPolicy::infer())
            .unwrap();
        assert_eq!(snapshot(&document), before_exact);

        document.set_type(id(1), TYPE_D, explicit_policy()).unwrap();
        assert_eq!(types(&document), [TYPE_B, TYPE_D, TYPE_A, TYPE_D]);
        assert_eq!(document.primary(), Some(id(1)));
    }
}
