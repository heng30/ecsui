#[cfg(test)]
mod atomic_tests;
mod chunk_mut;
mod demotion;
#[cfg(test)]
mod demotion_tests;
mod descriptor;
mod edit;
#[cfg(test)]
mod flat_tests;
mod font;
mod frames;
#[cfg(test)]
mod hint_tests;
mod image;
mod meta;
mod module;
mod options;
mod palette;
mod payload;
#[cfg(test)]
mod policy_tests;
mod primary;
#[cfg(test)]
mod promotion_tests;
mod query;
pub(crate) mod raw;
mod reorder;
mod source;
mod vector;
mod writer;

pub use crate::error::{DocumentError, EditError, EncodeError};
pub use chunk_mut::DocumentChunkMut;
pub use edit::ChunkEdit;
pub use options::{EncodeOptions, LayoutPolicy, OpenOptions};
pub use query::{ChunkIter, ChunksOfType, DocumentChunkRef, PayloadOrigin};
pub(crate) use raw::RawChunkPolicy;
#[cfg(test)]
pub(crate) use raw::{
    CriticalAssumption, PayloadInput, RawChunkInput, RelocationAssumption, ReservedBitsPolicy,
};

use alloc::{borrow::Cow, vec::Vec};

use descriptor::EvaluatedDescriptor;
use primary::open_primary_hint_state;
use source::{Origin, SourceRange};

use crate::payload::image::{ImageAssetParts, ImageMeta, validate_image_planes};
use crate::reader::{PreflightStatus, ReadError, preflight_chunk, require_understood_critical};
use crate::{
    ChunkFlags, ChunkId, ChunkType, FLAT_HEADER_LEN, ImageAsset, ImageView, Layout, PayloadLimits,
    PrimaryHints, ReadOptions, Reader,
};

/// 测试用例预期的默认最大分块数，与 `OpenOptions::DEFAULT_MAX_CHUNKS` 保持一致。
#[cfg(test)]
const DEFAULT_MAX_CHUNKS: u16 = OpenOptions::DEFAULT_MAX_CHUNKS;

#[derive(Debug, Eq, PartialEq)]
enum PlaneStorage<'a> {
    SourceRange(SourceRange),
    Borrowed(&'a [u8]),
    Owned(Vec<u8>),
}

impl<'a> PlaneStorage<'a> {
    /// 将拥有或借用的平面数据转换为对应的存储形式。
    fn from_cow(plane: Cow<'a, [u8]>) -> Self {
        match plane {
            Cow::Borrowed(bytes) => Self::Borrowed(bytes),
            Cow::Owned(bytes) => Self::Owned(bytes),
        }
    }

    /// 从源中解析出该平面存储对应的字节切片。
    ///
    /// `SourceRange` 变体在源范围无效时返回 `None`，借用于拥有变体总能解析。
    fn resolve<'document>(
        &'document self,
        origin: &'document Origin<'_>,
    ) -> Option<&'document [u8]> {
        match self {
            Self::SourceRange(range) => origin.resolve(*range),
            Self::Borrowed(bytes) => Some(bytes),
            Self::Owned(bytes) => Some(bytes.as_slice()),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
enum FlatStorage<'a> {
    Planes {
        main: PlaneStorage<'a>,
        extra: Option<PlaneStorage<'a>>,
    },
    Payload {
        backing: PayloadStorage<'a>,
        main: SourceRange,
        extra: Option<SourceRange>,
    },
}

impl FlatStorage<'_> {
    /// 解析 FLAT 存储中的主平面与可选额外平面，任一部分无法解析时返回 `None`。
    fn resolve_planes<'document>(
        &'document self,
        origin: &'document Origin<'_>,
    ) -> Option<(&'document [u8], Option<&'document [u8]>)> {
        match self {
            Self::Planes { main, extra } => {
                let main = main.resolve(origin)?;
                let extra = match extra {
                    Some(plane) => Some(plane.resolve(origin)?),
                    None => None,
                };
                Some((main, extra))
            }
            Self::Payload {
                backing,
                main,
                extra,
            } => {
                let payload = backing.resolve_contiguous(origin)?;
                let main = main.get(payload)?;
                let extra = match extra {
                    Some(range) => Some(range.get(payload)?),
                    None => None,
                };
                Some((main, extra))
            }
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct FlatRecord<'a> {
    image: ImageMeta,
    storage: FlatStorage<'a>,
}

impl FlatRecord<'_> {
    /// 用图像元数据与主/额外平面存储构造 FLAT 记录。
    fn from_planes<'a>(
        image: ImageMeta,
        main: PlaneStorage<'a>,
        extra: Option<PlaneStorage<'a>>,
    ) -> FlatRecord<'a> {
        FlatRecord {
            image,
            storage: FlatStorage::Planes { main, extra },
        }
    }

    /// 用负载存储与主/额外平面在负载中的源范围构造 FLAT 记录。
    ///
    /// 调用前必须确保 `backing` 不是已提升的 FLAT 占位存储。
    fn from_payload<'a>(
        image: ImageMeta,
        backing: PayloadStorage<'a>,
        main: SourceRange,
        extra: Option<SourceRange>,
    ) -> FlatRecord<'a> {
        debug_assert!(!matches!(backing, PayloadStorage::PromotedFlat));
        FlatRecord {
            image,
            storage: FlatStorage::Payload {
                backing,
                main,
                extra,
            },
        }
    }

    /// 委托底层存储解析出该记录的主平面与可选额外平面。
    fn resolve_planes<'document>(
        &'document self,
        origin: &'document Origin<'_>,
    ) -> Option<(&'document [u8], Option<&'document [u8]>)> {
        self.storage.resolve_planes(origin)
    }

    /// 若记录使用平面存储则返回主/额外平面存储引用，否则返回 `None`。
    #[cfg(test)]
    fn plane_storage(&self) -> Option<(&PlaneStorage<'_>, Option<&PlaneStorage<'_>>)> {
        match &self.storage {
            FlatStorage::Planes { main, extra } => Some((main, extra.as_ref())),
            FlatStorage::Payload { .. } => None,
        }
    }

    /// 返回主平面存储；记录不是平面存储形就会 panic。
    #[cfg(test)]
    fn main_storage(&self) -> &PlaneStorage<'_> {
        self.plane_storage()
            .expect("expected plane-backed FLAT storage")
            .0
    }

    /// 返回可选的额外平面存储；记录不是平面存储形就会 panic。
    #[cfg(test)]
    fn extra_storage(&self) -> Option<&PlaneStorage<'_>> {
        self.plane_storage()
            .expect("expected plane-backed FLAT storage")
            .1
    }
}

#[derive(Debug, Eq, PartialEq)]
struct ChunkNode<'a> {
    id: ChunkId,
    chunk_type: ChunkType,
    flags: ChunkFlags,
    payload: PayloadStorage<'a>,
    capability: RewriteCapability,
}

#[derive(Debug, Eq, PartialEq)]
struct ChunkSet<'a> {
    chunks: Vec<ChunkNode<'a>>,
    primary: Option<ChunkId>,
    primary_hints: PrimaryHintState,
    promoted_flat: Option<FlatRecord<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PrimaryHintState {
    Derived,
    Explicit(PrimaryHints),
    PreservedOpaque(PrimaryHints),
    KnownNonImageDefault,
    Missing,
}

#[derive(Debug, Eq, PartialEq)]
enum DocumentState<'a> {
    Flat(FlatRecord<'a>),
    Chunk(ChunkSet<'a>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TrailingState {
    None,
    Preserved,
    Discarded,
}

impl DocumentState<'_> {
    /// 返回该文档状态对应的容器布局（FLAT 或 CHUNK）。
    const fn layout(&self) -> Layout {
        match self {
            Self::Flat(_) => Layout::Flat,
            Self::Chunk(_) => Layout::Chunk,
        }
    }
}

struct OpenedDocument<'a> {
    logical_len: usize,
    state: DocumentState<'a>,
    trailing: TrailingState,
    dirty: bool,
    next_id: u32,
}

#[derive(Debug, Eq, PartialEq)]
enum PayloadStorage<'a> {
    SourceRange(SourceRange),
    Borrowed(&'a [u8]),
    Owned(Vec<u8>),
    PromotedFlat,
}

impl PayloadStorage<'_> {
    /// 解析出连续负载字节；`PromotedFlat` 占位存储返回 `None`。
    ///
    /// `SourceRange` 变体在源范围无效时也返回 `None`。
    fn resolve_contiguous<'document>(
        &'document self,
        origin: &'document Origin<'_>,
    ) -> Option<&'document [u8]> {
        match self {
            Self::SourceRange(range) => origin.resolve(*range),
            Self::Borrowed(bytes) => Some(bytes),
            Self::Owned(bytes) => Some(bytes.as_slice()),
            Self::PromotedFlat => None,
        }
    }
}

/// 重写单个原始负载时已确立的能力集合。
///
/// 打开的不透明源节点默认为仅可保留。类型化预检与显式策略只会授予它们实际确认的属性。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
struct RewriteCapability(u8);

impl RewriteCapability {
    /// 测试用的仅保留能力，不授予任何重写属性。
    #[cfg(test)]
    const PRESERVE_ONLY: Self = Self(0);
    /// 表示分块可重定位的位掩码。
    const RELOCATABLE: u8 = 1 << 0;
    /// 表示关键分块语义已理解的位掩码。
    const CRITICAL_UNDERSTOOD: u8 = 1 << 1;
    /// 表示重写时需保留保留位字段的位掩码。
    const PRESERVE_RESERVED_BITS: u8 = 1 << 2;

    /// 按三个布尔开关组装能力集合。
    ///
    /// # 参数
    /// - `relocatable`: 是否可重定位
    /// - `critical_understood`: 关键语义是否已被理解
    /// - `preserve_reserved_bits`: 是否需保留保留位
    const fn new(
        relocatable: bool,
        critical_understood: bool,
        preserve_reserved_bits: bool,
    ) -> Self {
        let mut bits = 0;
        if relocatable {
            bits |= Self::RELOCATABLE;
        }
        if critical_understood {
            bits |= Self::CRITICAL_UNDERSTOOD;
        }
        if preserve_reserved_bits {
            bits |= Self::PRESERVE_RESERVED_BITS;
        }
        Self(bits)
    }

    /// 返回该能力集合是否允许重定位。
    const fn is_relocatable(self) -> bool {
        self.0 & Self::RELOCATABLE != 0
    }

    /// 返回该能力集合是否已理解关键语义。
    const fn critical_understood(self) -> bool {
        self.0 & Self::CRITICAL_UNDERSTOOD != 0
    }

    /// 返回该能力集合是否要求保留保留位。
    const fn preserves_reserved_bits(self) -> bool {
        self.0 & Self::PRESERVE_RESERVED_BITS != 0
    }
}

/// 由源数据供给的可编辑 MIRX 文档。
///
/// 从切片打开会借用原始输入，从 `Vec` 打开会把分配移交给文档。两条路径都不拷贝源字节。
pub struct Document<'a> {
    origin: Origin<'a>,
    logical_len: usize,
    state: DocumentState<'a>,
    trailing: TrailingState,
    payload_limits: PayloadLimits,
    dirty: bool,
    next_id: u32,
}

impl<'a> Document<'a> {
    /// 在借用精确源字节的前提下打开文档。
    ///
    /// # 参数
    /// - `source`: 待解析的 MIRX 字节切片
    ///
    /// # 错误
    /// 魔数、版本、校验和、结构或负载校验失败时返回 `DocumentError`。
    pub fn open(source: &'a [u8]) -> Result<Self, DocumentError> {
        Self::open_with(source, &OpenOptions::new())
    }

    /// 以显式的资源与重写策略打开一个借用源文档。
    ///
    /// 负载上限会被复制到文档中，供后续类型化访问与编辑使用。尾部字节与原始能力
    /// 遵循对应的打开选项。
    ///
    /// # 参数
    /// - `source`: 待解析的 MIRX 字节切片
    /// - `options`: 打开选项，控制资源上限、尾部字节策略与原始分块策略
    ///
    /// # 错误
    /// 结构、版本、校验和、负载或限额校验失败时返回 `DocumentError`。
    pub fn open_with(source: &'a [u8], options: &OpenOptions<'_>) -> Result<Self, DocumentError> {
        Self::from_origin(Origin::Borrowed(source), options)
    }

    /// 通过移动精确的源分配（不拷贝）打开文档。
    ///
    /// # 参数
    /// - `source`: 待解析的 MIRX 字节向量
    ///
    /// # 错误
    /// 魔数、版本、校验和、结构或负载校验失败时返回 `DocumentError`。
    pub fn from_vec(source: Vec<u8>) -> Result<Self, DocumentError> {
        Self::from_vec_with(source, &OpenOptions::new())
    }

    /// 以显式的资源与重写策略打开一个拥有源文档。
    ///
    /// 负载上限会被复制到文档中，供后续类型化访问与编辑使用。尾部字节与原始能力
    /// 遵循对应的打开选项。
    ///
    /// # 参数
    /// - `source`: 待解析的 MIRX 字节向量，其分配会被移入文档
    /// - `options`: 打开选项，控制资源上限、尾部字节策略与原始分块策略
    ///
    /// # 错误
    /// 结构、版本、校验和、负载或限额校验失败时返回 `DocumentError`。
    pub fn from_vec_with(
        source: Vec<u8>,
        options: &OpenOptions<'_>,
    ) -> Result<Self, DocumentError> {
        Self::from_origin(Origin::Owned(source), options)
    }

    /// 根据已校验的图像元数据与平面数据创建 MIRX 1.0 FLAT 文档。
    ///
    /// 借用的平面保持借用，拥有所有权的平面移入文档且不改变其分配。
    ///
    /// # 参数
    /// - `image`: 已拆分为元数据与平面的图像资源
    ///
    /// # 错误
    /// 平面尺寸或布局校验失败时返回 `EditError::InvalidPayload`。
    pub fn new_flat(image: ImageAsset<'a>) -> Result<Self, EditError> {
        Self::new_flat_with_limits(image, PayloadLimits::EMBEDDED)
    }

    /// 以显式类型化操作预算创建 MIRX 1.0 FLAT 文档。
    ///
    /// # 参数
    /// - `image`: 已拆分为元数据与平面的图像资源
    /// - `payload_limits`: 后续类型化操作需遵循的负载上限
    ///
    /// # 错误
    /// 平面尺寸或布局校验失败时返回 `EditError::InvalidPayload`。
    pub fn new_flat_with_limits(
        image: ImageAsset<'a>,
        payload_limits: PayloadLimits,
    ) -> Result<Self, EditError> {
        let record = prepare_flat_record(image)?;
        Ok(Self {
            origin: Origin::New,
            logical_len: 0,
            state: DocumentState::Flat(record),
            trailing: TrailingState::None,
            payload_limits,
            dirty: true,
            next_id: 0,
        })
    }

    /// 创建空的 MIRX 1.0 CHUNK 文档。
    pub const fn new() -> Self {
        Self::new_with_limits(PayloadLimits::EMBEDDED)
    }

    /// 以显式类型化操作预算创建空的 MIRX 1.0 CHUNK 文档。
    ///
    /// # 参数
    /// - `payload_limits`: 后续类型化操作需遵循的负载上限
    pub const fn new_with_limits(payload_limits: PayloadLimits) -> Self {
        Self {
            origin: Origin::New,
            logical_len: 0,
            state: DocumentState::Chunk(ChunkSet {
                chunks: Vec::new(),
                primary: None,
                primary_hints: PrimaryHintState::Missing,
                promoted_flat: None,
            }),
            trailing: TrailingState::None,
            payload_limits,
            dirty: true,
            next_id: 0,
        }
    }

    /// 将当前的 FLAT 文档转换为可编辑的 CHUNK 文档。
    ///
    /// 图像平面保持其原有的源支持、借用或拥有型存储。转换成功时返回被提升的 IMAGE
    /// 节点的稳定标识。已经是 CHUNK 布局的文档保持不变并返回 `None`。
    ///
    /// # 返回值
    /// `Ok(Some(id))` 表示已提升并返回新 IMAGE 节点的标识；`Ok(None)` 表示文档本来就是
    /// CHUNK 布局，未做任何修改。
    ///
    /// # 错误
    /// 文档只读、分块 ID 规划失败或分块向量扩容失败时返回 `EditError`。
    pub fn promote_to_chunk(&mut self) -> Result<Option<ChunkId>, EditError> {
        self.promote_to_chunk_with(reserve_promoted_nodes)
    }

    /// 使用自定义容量预留回调将 FLAT 文档提升为 CHUNK 文档。
    ///
    /// # 参数
    /// - `reserve`: 向分块向量预留至少一个空位的回调，失败时返回 `EditError`
    ///
    /// # 返回值
    /// 已提升时返回新 IMAGE 节点的标识，原本就是 CHUNK 时返回 `None`。
    ///
    /// # 错误
    /// 文档只读、ID 规划失败或预留失败时返回 `EditError`。
    fn promote_to_chunk_with<R>(&mut self, reserve: R) -> Result<Option<ChunkId>, EditError>
    where
        R: FnOnce(&mut Vec<ChunkNode<'a>>, usize) -> Result<(), EditError>,
    {
        self.ensure_mutable()?;
        match &self.state {
            DocumentState::Chunk(_) => return Ok(None),
            DocumentState::Flat(_) => {}
        }

        let ids = raw::ChunkIdPlan::new(self.next_id, 1)?;
        let id = ids.get(0).expect("one planned chunk ID must exist");
        let mut nodes = Vec::new();
        reserve(&mut nodes, 1)?;
        nodes.push(promoted_flat_node(id));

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
            unreachable!("FLAT layout was checked before promotion")
        };
        self.state = DocumentState::Chunk(promoted_chunk_set(record, nodes, id));
        self.next_id = ids.next_counter();
        self.dirty = true;
        Ok(Some(id))
    }

    /// 测试入口：转发到 `promote_to_chunk_with`，便于注入自定义预留行为。
    #[cfg(test)]
    fn promote_to_chunk_with_reserve<R>(&mut self, reserve: R) -> Result<Option<ChunkId>, EditError>
    where
        R: FnOnce(&mut Vec<ChunkNode<'a>>, usize) -> Result<(), EditError>,
    {
        self.promote_to_chunk_with(reserve)
    }

    /// 返回文档当前的容器布局（FLAT 或 CHUNK）。
    pub const fn layout(&self) -> Layout {
        self.state.layout()
    }

    /// 返回文档自打开或上次编码后是否发生过修改。
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// 返回类型化操作所使用的逐负载资源配置。
    pub const fn payload_limits(&self) -> PayloadLimits {
        self.payload_limits
    }

    /// 替换当前 FLAT 文档中唯一的图像，不改变布局。
    ///
    /// 元数据与平面字节完全一致的图像视为无操作，并保留原有的源与平面存储。
    ///
    /// # 参数
    /// - `image`: 新的图像资源
    ///
    /// # 错误
    /// 文档只读返回只读错误；不是 FLAT 布局返回 `EditError::FlatLayoutRequired`；
    /// 新图像校验失败返回 `EditError::InvalidPayload`。
    pub fn replace_flat_image(&mut self, image: ImageAsset<'a>) -> Result<(), EditError> {
        self.ensure_mutable()?;
        if !matches!(&self.state, DocumentState::Flat(_)) {
            return Err(EditError::FlatLayoutRequired);
        }

        let candidate = prepare_flat_record(image)?;
        let unchanged = {
            let DocumentState::Flat(current) = &self.state else {
                unreachable!("FLAT layout checked before preparing replacement");
            };
            flat_records_equal(&self.origin, current, &candidate)
        };
        if unchanged {
            return Ok(());
        }

        self.state = DocumentState::Flat(candidate);
        self.dirty = true;
        Ok(())
    }

    /// 显式丢弃逻辑 MIRX 边界之后被保留的字节。
    ///
    /// 源分配仍然保留。此操作解除尾部字节对编辑的阻断，并把文档标记为待重写。
    ///
    /// # 返回值
    /// 无论原来是否有保留的尾部字节都返回 `Ok(())`。
    pub fn discard_trailing_bytes(&mut self) -> Result<(), EditError> {
        if matches!(self.trailing, TrailingState::Preserved) {
            self.trailing = TrailingState::Discarded;
            self.dirty = true;
        }
        Ok(())
    }

    /// 返回 FLAT 文档中已校验的图像平面。
    ///
    /// 文档不是 FLAT 布局或源范围无法解析时返回 `None`。
    pub fn flat_image(&self) -> Option<ImageView<'_>> {
        let DocumentState::Flat(record) = &self.state else {
            return None;
        };
        let (main, extra) = record.resolve_planes(&self.origin)?;
        Some(ImageView::from_validated_planes(record.image, main, extra))
    }

    /// 由源与打开选项构造文档，并校验逻辑源范围落在源数据之内。
    ///
    /// # 错误
    /// 源长度溢出、结构校验失败或逻辑范围越界时返回 `DocumentError`。
    fn from_origin(origin: Origin<'a>, options: &OpenOptions<'_>) -> Result<Self, DocumentError> {
        let opened = {
            let source = origin
                .source()
                .ok_or(DocumentError::Read(ReadError::SizeOverflow))?;
            inspect_source(source, options)?
        };
        let document = Self {
            origin,
            logical_len: opened.logical_len,
            state: opened.state,
            trailing: opened.trailing,
            payload_limits: options.payload_limits(),
            dirty: opened.dirty,
            next_id: opened.next_id,
        };

        if let DocumentState::Chunk(chunks) = &document.state {
            debug_assert_eq!(
                usize::try_from(document.next_id).ok(),
                Some(chunks.chunks.len())
            );
        }

        if !document.origin_contains_logical_source() {
            return Err(DocumentError::Read(ReadError::SizeOverflow));
        }
        Ok(document)
    }

    /// 确认文档当前允许编辑：若仍保留着尾部字节则返回只读错误。
    pub(super) const fn ensure_mutable(&self) -> Result<(), EditError> {
        if matches!(self.trailing, TrailingState::Preserved) {
            return Err(EditError::PreservedTrailingBytesReadOnly);
        }
        Ok(())
    }

    /// 检查逻辑长度对应的字节范围是否存在于源中。
    ///
    /// 无源时仅在逻辑长度为 0 时返回 `true`。
    fn origin_contains_logical_source(&self) -> bool {
        let Some(source) = self.origin.source() else {
            return self.logical_len == 0;
        };
        let Some(range) = SourceRange::checked(0, self.logical_len, source.len()) else {
            return false;
        };
        self.origin.resolve(range).is_some()
    }
}

impl Default for Document<'_> {
    /// 返回与 `Document::new` 等价的空 CHUNK 文档。
    fn default() -> Self {
        Self::new()
    }
}

/// 为提升自 FLAT 的图像构造对应的 IMAGE 分块节点。
///
/// 节点使用 `PromotedFlat` 负载占位并声明已可重定位且关键语义已知。
fn promoted_flat_node<'a>(id: ChunkId) -> ChunkNode<'a> {
    ChunkNode {
        id,
        chunk_type: ChunkType::IMAGE,
        flags: ChunkFlags::NONE,
        payload: PayloadStorage::PromotedFlat,
        capability: RewriteCapability::new(true, true, false),
    }
}

/// 由提升后的 FLAT 记录与节点列表组装 CHUNK 文档状态。
///
/// 新集合把 `primary` 设为主节点、提示状态设为派生，并保留原始 FLAT 记录作为提升记录。
fn promoted_chunk_set<'a>(
    record: FlatRecord<'a>,
    chunks: Vec<ChunkNode<'a>>,
    primary: ChunkId,
) -> ChunkSet<'a> {
    debug_assert_eq!(
        chunks
            .iter()
            .filter(|node| matches!(node.payload, PayloadStorage::PromotedFlat))
            .count(),
        1
    );
    ChunkSet {
        chunks,
        primary: Some(primary),
        primary_hints: PrimaryHintState::Derived,
        promoted_flat: Some(record),
    }
}

/// 为分块向量精确预留指定数量的空位，失败时映射为 `EditError::AllocationFailed`。
///
/// # 参数
/// - `chunks`: 待预留的分块向量
/// - `additional`: 要预留的空位数量
fn reserve_promoted_nodes(
    chunks: &mut Vec<ChunkNode<'_>>,
    additional: usize,
) -> Result<(), EditError> {
    chunks
        .try_reserve_exact(additional)
        .map_err(|_| EditError::AllocationFailed)
}

/// 校验图像平面并拆分为 FLAT 记录。
///
/// 额外平面长度为 0 时不保留额外存储。
///
/// # 错误
/// 平面尺寸校验失败返回 `EditError::InvalidPayload`。
fn prepare_flat_record<'a>(image: ImageAsset<'a>) -> Result<FlatRecord<'a>, EditError> {
    let sizes = validate_image_planes(image.meta(), image.main(), image.extra())
        .map_err(EditError::InvalidPayload)?;
    let ImageAssetParts { meta, main, extra } = image.into_parts();
    let extra = if sizes.extra == 0 {
        None
    } else {
        Some(PlaneStorage::from_cow(
            extra.expect("validated nonempty extra plane must be present"),
        ))
    };
    Ok(FlatRecord::from_planes(
        meta,
        PlaneStorage::from_cow(main),
        extra,
    ))
}

/// 比较两个 FLAT 记录的元数据与解析后的主/额外平面字节是否完全相等。
///
/// 任一方无法解析平面时视为不相等。
fn flat_records_equal(
    origin: &Origin<'_>,
    current: &FlatRecord<'_>,
    candidate: &FlatRecord<'_>,
) -> bool {
    if current.image != candidate.image {
        return false;
    }
    let Some((current_main, current_extra)) = current.resolve_planes(origin) else {
        return false;
    };
    let Some((candidate_main, candidate_extra)) = candidate.resolve_planes(origin) else {
        return false;
    };
    if current_main != candidate_main {
        return false;
    }
    match (current_extra, candidate_extra) {
        (None, None) => true,
        (Some(current), Some(candidate)) => current == candidate,
        _ => false,
    }
}

/// 按打开选项检查源字节并生成待打开的文档状态。
///
/// 根据读到的布局分别处理 FLAT 或 CHUNK；同时记录尾部字节是否被保留。
fn inspect_source<'document>(
    source: &[u8],
    options: &OpenOptions<'_>,
) -> Result<OpenedDocument<'document>, DocumentError> {
    let read_options = ReadOptions::new()
        .with_max_chunks(options.max_chunks())
        .with_payload_limits(options.payload_limits())
        .with_trailing_bytes(options.trailing_bytes_policy());
    let reader = Reader::open_structural_with(source, &read_options)?;
    let trailing = if reader.has_trailing_bytes() {
        TrailingState::Preserved
    } else {
        TrailingState::None
    };
    let (state, next_id, state_dirty) = match (reader.layout(), reader.flat_image()) {
        (Layout::Flat, Some(image)) => (
            DocumentState::Flat(inspect_flat_image(image, reader.logical_len())?),
            0,
            false,
        ),
        (Layout::Flat, None) => unreachable!("validated FLAT documents expose an image"),
        (Layout::Chunk, _) => {
            let (chunks, next_id, dirty) = inspect_chunks(&reader, options, true, true)?;
            (DocumentState::Chunk(chunks), next_id, dirty)
        }
    };
    Ok(OpenedDocument {
        logical_len: reader.logical_len(),
        state,
        trailing,
        dirty: state_dirty,
        next_id,
    })
}

/// 逐一检查 CHUNK 文档中的分块，构建节点集合、下一个可用 ID 与脏标记。
///
/// 对每个分块执行类型化预检与策略评估；关键分块若语义未被理解则要求显式通过。
///
/// # 参数
/// - `reader`: 已通过结构检查的文档读取器
/// - `options`: 打开选项，提供负载上限与源策略
/// - `allow_reserved_normalize`: 是否允许按策略归一化保留位
/// - `preserve_current_opaque_hints`: 是否保留当前不透明主节点提示
///
/// # 返回值
/// 返回分块集合、下一个可用 ID 以及是否因归一化需要重写。
///
/// # 错误
/// 预检失败、ID 溢出、偏移越界或分块预留失败时返回 `DocumentError`。
fn inspect_chunks<'document>(
    reader: &Reader<'_>,
    options: &OpenOptions<'_>,
    allow_reserved_normalize: bool,
    preserve_current_opaque_hints: bool,
) -> Result<(ChunkSet<'document>, u32, bool), DocumentError> {
    let entries = reader.chunks();
    let count = entries.len();
    let primary_index = reader.primary()?.map(|chunk| chunk.index());
    let wire_primary_hints = reader.primary_hints();
    let mut chunks = Vec::new();
    reserve_chunk_nodes(&mut chunks, count)?;

    let mut next_id = 0;
    let mut dirty = false;
    let mut primary_hints = PrimaryHintState::Missing;
    for chunk in entries {
        let preflight = preflight_chunk(chunk, &options.payload_limits());
        let known_contract = matches!(preflight, Ok(PreflightStatus::Validated));
        let policy = extension_policy(options, chunk.chunk_type());
        let (descriptor, normalized) = EvaluatedDescriptor::for_open(
            chunk.chunk_type(),
            chunk.flags(),
            known_contract,
            policy,
            allow_reserved_normalize,
        );
        if chunk.flags().is_critical() && !descriptor.capability.critical_understood() {
            require_understood_critical(chunk, preflight)?;
        }

        let id =
            take_next_chunk_id(&mut next_id).ok_or(DocumentError::Read(ReadError::SizeOverflow))?;
        let payload_start = usize::try_from(chunk.payload_offset())
            .map_err(|_| DocumentError::Read(ReadError::SizeOverflow))?;
        let payload =
            SourceRange::checked(payload_start, chunk.payload().len(), reader.logical_len())
                .ok_or(DocumentError::Read(ReadError::SizeOverflow))?;
        chunks.push(ChunkNode {
            id,
            chunk_type: descriptor.chunk_type,
            flags: descriptor.flags,
            payload: PayloadStorage::SourceRange(payload),
            capability: descriptor.capability,
        });
        if primary_index == Some(chunk.index()) {
            primary_hints = if allow_reserved_normalize {
                open_primary_hint_state(
                    chunk.chunk_type(),
                    known_contract,
                    preserve_current_opaque_hints,
                    wire_primary_hints,
                )
            } else {
                PrimaryHintState::PreservedOpaque(wire_primary_hints)
            };
        }
        dirty |= normalized;
    }

    let primary = primary_index.and_then(|index| chunks.get(index).map(|node| node.id));
    Ok((
        ChunkSet {
            chunks,
            primary,
            primary_hints,
            promoted_flat: None,
        },
        next_id,
        dirty,
    ))
}

/// 在打开选项的源策略中查找匹配指定分块类型的策略，取最后一个匹配项。
fn extension_policy(options: &OpenOptions<'_>, chunk_type: ChunkType) -> Option<RawChunkPolicy> {
    options
        .source_policies()
        .iter()
        .rev()
        .find(|entry| entry.chunk_type == chunk_type)
        .map(|entry| entry.policy)
}

/// 为分块向量精确预留指定空位，失败时映射为 `DocumentError::AllocationFailed`。
fn reserve_chunk_nodes(
    chunks: &mut Vec<ChunkNode<'_>>,
    additional: usize,
) -> Result<(), DocumentError> {
    chunks
        .try_reserve_exact(additional)
        .map_err(|_| DocumentError::AllocationFailed)
}

/// 取用当前 ID 并将计数器加一，计数器溢出时不做回绕而返回 `None`。
fn take_next_chunk_id(next_id: &mut u32) -> Option<ChunkId> {
    let following = next_id.checked_add(1)?;
    let id = ChunkId::new(*next_id);
    *next_id = following;
    Some(id)
}

/// 从已校验的 FLAT 图像视图推导主/额外平面的源范围并构建 FLAT 记录。
///
/// 平面范围必须恰好覆盖物流长度，否则视为尺寸溢出。
///
/// # 错误
/// 任一段范围越界或末尾与 `logical_len` 不一致时返回 `DocumentError`。
fn inspect_flat_image<'document>(
    image: ImageView<'_>,
    logical_len: usize,
) -> Result<FlatRecord<'document>, DocumentError> {
    let main_len = image.main().len();
    let main = SourceRange::checked(FLAT_HEADER_LEN, main_len, logical_len)
        .ok_or(DocumentError::Read(ReadError::SizeOverflow))?;
    let extra_start = FLAT_HEADER_LEN
        .checked_add(main_len)
        .ok_or(DocumentError::Read(ReadError::SizeOverflow))?;
    let (extra, end) = match image.extra() {
        Some(bytes) => {
            let range = SourceRange::checked(extra_start, bytes.len(), logical_len)
                .ok_or(DocumentError::Read(ReadError::SizeOverflow))?;
            let end = extra_start
                .checked_add(bytes.len())
                .ok_or(DocumentError::Read(ReadError::SizeOverflow))?;
            (Some(range), end)
        }
        None => (None, extra_start),
    };
    if end != logical_len {
        return Err(DocumentError::Read(ReadError::SizeOverflow));
    }

    Ok(FlatRecord::from_planes(
        ImageMeta {
            width: image.width(),
            height: image.height(),
            stride: image.stride(),
            format: image.format(),
        },
        PlaneStorage::SourceRange(main),
        extra.map(PlaneStorage::SourceRange),
    ))
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;
    use crate::{
        CHUNK_FILE_HEADER_LEN, CHUNK_TABLE_ENTRY_LEN, ColorFormat, FlatImageInput, ImageChunkInput,
        crc32, encode_chunk_image, encode_chunks, encode_flat,
        header::{VERSION_MINOR, chunk_type},
    };

    /// 生成一张 2x1 A8 图像的最小 FLAT 文件字节。
    fn flat_source() -> Vec<u8> {
        encode_flat(&FlatImageInput {
            width: 2,
            height: 1,
            stride: 2,
            format: ColorFormat::A8,
            main: &[7, 9],
            extra: None,
        })
    }

    /// 按给定格式与尺寸生成 FLAT 文件字节，主平面填 `0x5a`，额外平面填 `0xa5`。
    ///
    /// # 参数
    /// - `format`: 颜色格式
    /// - `width`: 图像宽度（像素）
    /// - `height`: 图像高度（像素）
    /// - `stride`: 行步长（字节）
    fn sized_flat_source(format: ColorFormat, width: u32, height: u32, stride: u32) -> Vec<u8> {
        let main_len = usize::try_from(stride.checked_mul(height).unwrap()).unwrap();
        let extra_len = usize::try_from(format.extra_size(width, height, stride).unwrap()).unwrap();
        let main = vec![0x5a; main_len];
        let extra = vec![0xa5; extra_len];
        encode_flat(&FlatImageInput {
            width,
            height,
            stride,
            format,
            main: &main,
            extra: if extra.is_empty() { None } else { Some(&extra) },
        })
    }

    /// 断言文档打开失败并取出其错误；成功打开时直接 panic。
    fn take_error(result: Result<Document<'_>, DocumentError>) -> DocumentError {
        match result {
            Ok(_) => panic!("expected document open failure"),
            Err(error) => error,
        }
    }

    /// 取出 CHUNK 文档的内部集合；非 CHUNK 布局时 panic。
    fn chunk_set<'document, 'source>(
        document: &'document Document<'source>,
    ) -> &'document ChunkSet<'source> {
        match &document.state {
            DocumentState::Chunk(chunks) => chunks,
            _ => panic!("expected CHUNK document"),
        }
    }

    /// 取出源支持节点的负载范围；非源支持负载时 panic。
    fn source_range(node: &ChunkNode<'_>) -> SourceRange {
        match &node.payload {
            PayloadStorage::SourceRange(range) => *range,
            _ => panic!("expected source-backed payload"),
        }
    }

    /// 写入 CHUNK 文件头的主节点类型字段并刷新校验和。
    ///
    /// # 参数
    /// - `source`: 可变的 CHUNK 文件字节
    /// - `chunk_type`: 要写入的主节点类型原始值
    fn set_primary(source: &mut [u8], chunk_type: u16) {
        source[20..22].copy_from_slice(&chunk_type.to_le_bytes());
        let checksum = crc32(&source[..40]);
        source[40..44].copy_from_slice(&checksum.to_le_bytes());
    }

    /// 根据分块表第 `index` 项的偏移与长度构造负载范围。
    fn table_payload_range(source: &[u8], index: usize) -> SourceRange {
        let entry = CHUNK_FILE_HEADER_LEN + index * CHUNK_TABLE_ENTRY_LEN;
        let start = table_payload_offset(source, index);
        let len = u32::from_le_bytes(source[entry + 8..entry + 12].try_into().unwrap()) as usize;
        SourceRange::checked(start, len, source.len()).unwrap()
    }

    /// 读取分块表第 `index` 项的负载偏移。
    fn table_payload_offset(source: &[u8], index: usize) -> usize {
        let entry = CHUNK_FILE_HEADER_LEN + index * CHUNK_TABLE_ENTRY_LEN;
        u32::from_le_bytes(source[entry + 4..entry + 8].try_into().unwrap()) as usize
    }

    /// 验证带行填充的 RGB565 图像无论来自借用还是拥有源都零拷贝借用主平面。
    #[test]
    fn flat_image_borrows_padded_rgb565_from_borrowed_and_owned_sources() {
        let borrowed_source = sized_flat_source(ColorFormat::RGB565, 3, 2, 8);
        let borrowed_pointer = borrowed_source[FLAT_HEADER_LEN..].as_ptr();
        let borrowed = Document::open(&borrowed_source).unwrap();
        let borrowed_image = borrowed.flat_image().unwrap();
        assert_eq!(borrowed_image.width(), 3);
        assert_eq!(borrowed_image.height(), 2);
        assert_eq!(borrowed_image.stride(), 8);
        assert_eq!(borrowed_image.format(), ColorFormat::RGB565);
        assert_eq!(borrowed_image.main().len(), 16);
        assert_eq!(borrowed_image.main().as_ptr(), borrowed_pointer);
        assert_eq!(borrowed_image.extra(), None);

        let owned_source = sized_flat_source(ColorFormat::RGB565, 3, 2, 8);
        let owned_pointer = owned_source[FLAT_HEADER_LEN..].as_ptr();
        let owned = Document::from_vec(owned_source).unwrap();
        let owned_image = owned.flat_image().unwrap();
        assert_eq!(owned_image.main().len(), 16);
        assert_eq!(owned_image.main().as_ptr(), owned_pointer);
        assert_eq!(owned_image.extra(), None);

        assert_eq!(borrowed.layout(), owned.layout());
        assert!(matches!(borrowed.state, DocumentState::Flat(_)));
        assert!(matches!(owned.state, DocumentState::Flat(_)));
        assert_eq!(borrowed.logical_len, owned.logical_len);
        assert_eq!(borrowed.next_id, 0);
        assert_eq!(owned.next_id, 0);
        assert!(!borrowed.is_dirty());
        assert!(!owned.is_dirty());
    }

    /// 验证拥有型文档在移动后，其源范围仍指向同一内存地址。
    #[test]
    fn owned_source_ranges_survive_document_moves() {
        /// 按值接收并返回文档，用于触发移动而非拷贝。
        fn move_document(document: Document<'_>) -> Document<'_> {
            document
        }

        let source = sized_flat_source(ColorFormat::RGB565A8, 3, 2, 8);
        let main_pointer = source[FLAT_HEADER_LEN..FLAT_HEADER_LEN + 16].as_ptr();
        let extra_pointer = source[FLAT_HEADER_LEN + 16..].as_ptr();
        let document = Document::from_vec(source).unwrap();
        let document = move_document(document);
        let image = document.flat_image().unwrap();

        assert_eq!(image.format(), ColorFormat::RGB565A8);
        assert_eq!(image.main().len(), 16);
        assert_eq!(image.main().as_ptr(), main_pointer);
        assert_eq!(image.extra().unwrap().len(), 6);
        assert_eq!(image.extra().unwrap().as_ptr(), extra_pointer);
    }

    /// 验证索引色 FLAT 图像能正确解析主平面与调色板的源范围。
    #[test]
    fn indexed_flat_image_resolves_main_and_palette_source_ranges() {
        let source = sized_flat_source(ColorFormat::I4, 3, 2, 2);
        let main_pointer = source[FLAT_HEADER_LEN..FLAT_HEADER_LEN + 4].as_ptr();
        let palette_pointer = source[FLAT_HEADER_LEN + 4..].as_ptr();
        let document = Document::open(&source).unwrap();
        let image = document.flat_image().unwrap();

        assert_eq!(image.format(), ColorFormat::I4);
        assert_eq!(image.main().len(), 4);
        assert_eq!(image.main().as_ptr(), main_pointer);
        assert_eq!(image.extra().unwrap().len(), 64);
        assert_eq!(image.extra().unwrap().as_ptr(), palette_pointer);
    }

    /// 验证空平面在合法边界处可解析，包括零尺寸与只有调色板的情形。
    #[test]
    fn empty_flat_planes_resolve_at_valid_boundaries() {
        let empty_source = sized_flat_source(ColorFormat::A8, 0, 0, 0);
        let empty_document = Document::open(&empty_source).unwrap();
        let empty_image = empty_document.flat_image().unwrap();
        assert!(empty_image.main().is_empty());
        assert_eq!(
            empty_image.main().as_ptr(),
            empty_source[FLAT_HEADER_LEN..].as_ptr()
        );
        assert_eq!(empty_image.extra(), None);

        let palette_source = sized_flat_source(ColorFormat::I4, 3, 0, 2);
        let palette_document = Document::open(&palette_source).unwrap();
        let palette_image = palette_document.flat_image().unwrap();
        assert!(palette_image.main().is_empty());
        assert_eq!(
            palette_image.main().as_ptr(),
            palette_source[FLAT_HEADER_LEN..FLAT_HEADER_LEN].as_ptr()
        );
        assert_eq!(palette_image.extra().unwrap().len(), 64);
        assert_eq!(
            palette_image.extra().unwrap().as_ptr(),
            palette_source[FLAT_HEADER_LEN..].as_ptr()
        );
    }

    /// 验证借用与拥有两条打开路径对同一畸形输入返回相同的读取错误。
    #[test]
    fn borrowed_and_owned_fail_with_the_same_reader_error() {
        let malformed = vec![0; 8];
        let borrowed = take_error(Document::open(&malformed));
        let owned = take_error(Document::from_vec(malformed));

        assert_eq!(borrowed, DocumentError::Read(ReadError::BadMagic));
        assert_eq!(owned, borrowed);
    }

    /// 验证不支持的次版本号与非法保留字节会被拒绝。
    #[test]
    fn rejects_noncurrent_container_semantics() {
        let mut higher_minor = flat_source();
        higher_minor[5] = VERSION_MINOR + 1;
        let checksum = crc32(&higher_minor[..24]);
        higher_minor[24..28].copy_from_slice(&checksum.to_le_bytes());
        assert!(matches!(
            take_error(Document::open(&higher_minor)),
            DocumentError::Read(ReadError::UnsupportedVersion { .. })
        ));

        let mut flagged = flat_source();
        flagged[7] = 1;
        let checksum = crc32(&flagged[..24]);
        flagged[24..28].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(
            take_error(Document::open(&flagged)),
            DocumentError::Read(ReadError::ReservedNonZero { offset: 7 })
        );
    }

    /// 验证 `Document::new` 在没有源的情况下产生可编辑且带脏标记的空 CHUNK 文档。
    #[test]
    fn new_has_current_editable_dirty_state_without_a_source() {
        let document = Document::new();

        assert_eq!(document.layout(), Layout::Chunk);
        assert_eq!(
            document.state,
            DocumentState::Chunk(ChunkSet {
                chunks: Vec::new(),
                primary: None,
                primary_hints: PrimaryHintState::Missing,
                promoted_flat: None,
            })
        );
        assert!(document.is_dirty());
        assert_eq!(document.logical_len, 0);
        assert_eq!(document.next_id, 0);
        assert!(document.origin.source().is_none());
        assert!(document.origin_contains_logical_source());
        assert_eq!(document.flat_image(), None);
    }

    /// 验证 `Document::default` 等价于使用 `EMBEDDED` 限额的空 CHUNK 文档。
    #[test]
    fn default_is_an_empty_chunk_document_with_embedded_limits() {
        let document = Document::default();

        assert_eq!(document.layout(), Layout::Chunk);
        assert_eq!(document.chunks().len(), 0);
        assert_eq!(document.primary(), None);
        assert_eq!(document.payload_limits(), PayloadLimits::EMBEDDED);
    }

    /// 验证默认配置接受 256 个分块，而 257 个会以 `TooManyChunks` 拒绝。
    #[test]
    fn document_default_accepts_256_chunks_and_rejects_257() {
        let chunks = vec![(chunk_type::META, 0, &[][..]); 256];
        let source = encode_chunks(&chunks);
        let document = Document::open(&source).unwrap();
        assert_eq!(chunk_set(&document).chunks.len(), 256);
        assert_eq!(document.next_id, 256);

        let chunks = vec![(chunk_type::META, 0, &[][..]); 257];
        let source = encode_chunks(&chunks);
        assert_eq!(
            take_error(Document::open(&source)),
            DocumentError::Read(ReadError::TooManyChunks {
                count: 257,
                limit: DEFAULT_MAX_CHUNKS,
            })
        );
    }

    /// 验证打开空 CHUNK 文件会得到一个节点集为空、未置脏的文档。
    #[test]
    fn opened_empty_chunk_materializes_an_empty_node_set() {
        let source = encode_chunks(&[]);
        let document = Document::open(&source).unwrap();

        assert_eq!(document.layout(), Layout::Chunk);
        assert_eq!(chunk_set(&document).chunks, []);
        assert_eq!(chunk_set(&document).primary, None);
        assert_eq!(document.next_id, 0);
        assert!(!document.is_dirty());
        assert_eq!(document.origin.source().unwrap().as_ptr(), source.as_ptr());
        assert_eq!(document.flat_image(), None);
    }

    /// 验证借用与拥有两种源都保留分块表顺序、ID 分配与源范围，且能力默认仅保留。
    #[test]
    fn borrowed_and_owned_chunks_keep_table_order_ids_and_source_ranges() {
        let source = encode_chunks(&[
            (0xbeef, 0xa500, b"alpha"),
            (chunk_type::FONT, 0, b"beta"),
            (chunk_type::FONT, 0, b"gamma"),
        ]);
        let expected_ranges = [
            table_payload_range(&source, 0),
            table_payload_range(&source, 1),
            table_payload_range(&source, 2),
        ];
        let borrowed = Document::open(&source).unwrap();

        let owned_source = source.clone();
        let owned_payload_pointer = owned_source[table_payload_offset(&owned_source, 1)..].as_ptr();
        let owned = Document::from_vec(owned_source).unwrap();
        let borrowed_chunks = chunk_set(&borrowed);
        let owned_chunks = chunk_set(&owned);

        assert_eq!(borrowed_chunks.chunks, owned_chunks.chunks);
        assert_eq!(borrowed_chunks.chunks.len(), 3);
        assert_eq!(borrowed_chunks.primary, Some(ChunkId::new(0)));
        assert_eq!(owned_chunks.primary, borrowed_chunks.primary);
        for (index, node) in borrowed_chunks.chunks.iter().enumerate() {
            assert_eq!(node.id, ChunkId::new(index as u32));
            assert_eq!(source_range(node), expected_ranges[index]);
            assert_eq!(node.capability, RewriteCapability::PRESERVE_ONLY);
        }
        assert_eq!(borrowed.next_id, 3);
        assert_eq!(owned.next_id, 3);
        assert_eq!(
            borrowed
                .origin
                .resolve(source_range(&borrowed_chunks.chunks[0]))
                .unwrap()
                .as_ptr(),
            source[table_payload_offset(&source, 0)..].as_ptr()
        );
        assert_eq!(
            owned
                .origin
                .resolve(source_range(&owned_chunks.chunks[1]))
                .unwrap()
                .as_ptr(),
            owned_payload_pointer
        );
    }

    /// 验证拥有型 CHUNK 文档在移动后其分块负载范围仍可正确解析。
    #[test]
    fn owned_chunk_ranges_survive_document_moves() {
        /// 按值接收并返回文档，用于触发移动而非拷贝。
        fn move_document(document: Document<'_>) -> Document<'_> {
            document
        }

        let source = encode_chunks(&[(0xbeef, 0, b"payload")]);
        let payload_pointer = source[table_payload_offset(&source, 0)..].as_ptr();
        let document = Document::from_vec(source).unwrap();
        let document = move_document(document);
        let node = &chunk_set(&document).chunks[0];

        assert_eq!(
            document
                .origin
                .resolve(source_range(node))
                .unwrap()
                .as_ptr(),
            payload_pointer
        );
        assert_eq!(
            document.origin.resolve(source_range(node)).unwrap(),
            b"payload"
        );
    }

    /// 验证存在多个同类型分块时，主节点类型选择第一个匹配的 ID。
    #[test]
    fn duplicate_primary_type_selects_the_first_matching_chunk_id() {
        let mut source = encode_chunks(&[
            (chunk_type::META, 0, b"meta"),
            (chunk_type::FONT, 0, b"first"),
            (chunk_type::FONT, 0, b"second"),
        ]);
        set_primary(&mut source, chunk_type::FONT);

        let document = Document::open(&source).unwrap();
        let chunks = chunk_set(&document);
        assert_eq!(chunks.primary, Some(ChunkId::new(1)));
        assert_eq!(chunks.chunks[1].chunk_type, ChunkType::FONT);
        assert_eq!(chunks.chunks[2].chunk_type, ChunkType::FONT);
    }

    /// 验证主节点类型为 0 或已过时时映射为 `None`，且不会丢弃任何分块。
    #[test]
    fn zero_and_stale_primary_types_map_to_none_without_dropping_chunks() {
        for primary_type in [0, chunk_type::VECTOR] {
            let mut source = encode_chunks(&[(chunk_type::META, 0, b"meta")]);
            set_primary(&mut source, primary_type);

            let document = Document::open(&source).unwrap();
            let chunks = chunk_set(&document);
            assert_eq!(chunks.primary, None);
            assert_eq!(chunks.chunks.len(), 1);
            assert_eq!(chunks.chunks[0].chunk_type, ChunkType::META);
        }
    }

    /// 验证空负载与重叠负载的范围都能被精确保留，不会合并或重算。
    #[test]
    fn empty_and_overlapping_payload_ranges_are_retained_exactly() {
        let empty_source =
            encode_chunks(&[(chunk_type::META, 0, b"body"), (chunk_type::FONT, 0, b"")]);
        let empty_document = Document::open(&empty_source).unwrap();
        let empty_node = &chunk_set(&empty_document).chunks[1];
        assert_eq!(
            source_range(empty_node),
            table_payload_range(&empty_source, 1)
        );
        assert!(
            empty_document
                .origin
                .resolve(source_range(empty_node))
                .unwrap()
                .is_empty()
        );

        let mut overlap_source =
            encode_chunks(&[(chunk_type::META, 0, b"abcd"), (chunk_type::FONT, 0, b"xy")]);
        let first = table_payload_range(&overlap_source, 0);
        let first_start = table_payload_offset(&overlap_source, 0);
        let second_entry = CHUNK_FILE_HEADER_LEN + CHUNK_TABLE_ENTRY_LEN;
        overlap_source[second_entry + 4..second_entry + 8]
            .copy_from_slice(&((first_start + 1) as u32).to_le_bytes());
        overlap_source[second_entry + 8..second_entry + 12].copy_from_slice(&2u32.to_le_bytes());

        let overlap_document = Document::open(&overlap_source).unwrap();
        let nodes = &chunk_set(&overlap_document).chunks;
        assert_eq!(source_range(&nodes[0]), first);
        assert_eq!(
            source_range(&nodes[1]),
            table_payload_range(&overlap_source, 1)
        );
        assert_eq!(
            overlap_document
                .origin
                .resolve(source_range(&nodes[0]))
                .unwrap(),
            b"abcd"
        );
        assert_eq!(
            overlap_document
                .origin
                .resolve(source_range(&nodes[1]))
                .unwrap(),
            b"bc"
        );
    }

    /// 验证分块节点预留失败会显式报错，且失败后向量保持为空。
    #[test]
    fn chunk_node_reservation_failure_is_explicit_and_failure_atomic() {
        let mut chunks = Vec::new();
        assert_eq!(
            reserve_chunk_nodes(&mut chunks, usize::MAX),
            Err(DocumentError::AllocationFailed)
        );
        assert!(chunks.is_empty());
    }

    /// 验证分块 ID 计数器在溢出时停止而不回绕。
    #[test]
    fn checked_chunk_id_counter_stops_without_wrapping() {
        let mut next_id = u32::MAX - 1;
        assert_eq!(
            take_next_chunk_id(&mut next_id),
            Some(ChunkId::new(u32::MAX - 1))
        );
        assert_eq!(next_id, u32::MAX);
        assert_eq!(take_next_chunk_id(&mut next_id), None);
        assert_eq!(next_id, u32::MAX);
    }

    /// 验证分块节点大小在 32/64 位目标上都满足嵌入式预算。
    #[test]
    fn chunk_node_size_stays_within_the_embedded_budget() {
        let size = core::mem::size_of::<ChunkNode>();
        match core::mem::size_of::<usize>() {
            4 => assert!(size <= 32),
            8 => assert!(size <= 48),
            _ => panic!("unsupported pointer width"),
        }
    }

    /// 验证关键分块的负载会在节点可用之前就完成校验。
    #[test]
    fn critical_payloads_are_validated_before_chunk_nodes_are_available() {
        let malformed =
            encode_chunks(&[(chunk_type::IMAGE, ChunkFlags::CRITICAL.bits(), b"short")]);
        assert!(matches!(
            take_error(Document::open(&malformed)),
            DocumentError::Read(ReadError::CriticalPayload(_))
        ));

        let pixels = [1, 2, 3, 4];
        let mut valid = encode_chunk_image(&ImageChunkInput {
            width: 2,
            height: 2,
            format: ColorFormat::A8,
            stride: 2,
            main: &pixels,
            extra: None,
        });
        valid[CHUNK_FILE_HEADER_LEN + 2..CHUNK_FILE_HEADER_LEN + 4]
            .copy_from_slice(&ChunkFlags::CRITICAL.bits().to_le_bytes());
        let document = Document::open(&valid).unwrap();
        let chunks = chunk_set(&document);
        assert_eq!(chunks.chunks.len(), 1);
        assert_eq!(chunks.chunks[0].chunk_type, ChunkType::IMAGE);
        assert!(chunks.chunks[0].flags.is_critical());
    }

    /// 验证 `Document::open` 默认采用精确长度策略，拒绝任何尾部字节。
    #[test]
    fn document_open_uses_exact_length_policy() {
        for mut source in [flat_source(), encode_chunks(&[])] {
            let logical_len = source.len();
            source.extend_from_slice(&[1, 2, 3]);

            assert_eq!(
                take_error(Document::open(&source)),
                DocumentError::Read(ReadError::TrailingBytes {
                    logical_len,
                    actual_len: source.len(),
                })
            );
        }
    }
}
