#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParseError {
    InvalidImage(crate::ImagePayloadError),
    Truncated,
    BadMagic,
    UnsupportedVersion { major: u8, minor: u8 },
    UnknownLayout(u8),
    HeaderCrcMismatch { expected: u32, actual: u32 },
    UnknownColorFormat(u8),
    DimensionOverflow,
    UnknownCriticalChunk(u16),
    ReservedNonZero,
}

use crate::font::FontError;
use crate::frames::FramesError;
use crate::meta::{MetaDecodeError, MetaEncodeError};
use crate::model::{ChunkType, InvalidChunkType};
use crate::palette::{PaletteDecodeError, PaletteEncodeError};
use crate::payload::image::ImagePayloadError;
use crate::reader::PayloadValidationError;
use crate::scene::{VectorEncodeError, VectorReadError};

/// 打开或结构检查 MIRX 字节时的失败原因。
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ReadError {
    Truncated {
        needed: usize,
        available: usize,
    },
    BadMagic,
    UnsupportedVersion {
        major: u8,
        minor: u8,
    },
    UnknownLayout(u8),
    ReservedNonZero {
        offset: usize,
    },
    HeaderCrcMismatch {
        expected: u32,
        actual: u32,
    },
    UnknownColorFormat(u8),
    StrideTooSmall {
        minimum: u32,
        actual: u32,
    },
    SizeOverflow,
    InvalidFileSize {
        declared: u32,
        minimum: u32,
    },
    TrailingBytes {
        logical_len: usize,
        actual_len: usize,
    },
    TooManyChunks {
        count: u16,
        limit: u16,
    },
    ChunkTableBeforeHeader {
        offset: u32,
    },
    ChunkTableOutOfBounds {
        offset: u32,
        count: u16,
        file_size: u32,
    },
    ChunkPayloadOutOfBounds {
        index: u16,
        offset: u32,
        size: u32,
    },
    ChunkPayloadOverlapsHeader {
        index: u16,
        offset: u32,
        size: u32,
    },
    ChunkPayloadOverlapsTable {
        index: u16,
        offset: u32,
        size: u32,
    },
    CriticalPayload(PayloadValidationError),
    UnknownCriticalChunk {
        index: u16,
        chunk_type: ChunkType,
        payload_offset: u32,
    },
    InvalidChunkType,
}

impl From<InvalidChunkType> for ReadError {
    /// 将无效的 `ChunkType` 解析错误映射为 `ReadError::InvalidChunkType`。
    fn from(_: InvalidChunkType) -> Self {
        Self::InvalidChunkType
    }
}

/// 构建可编辑文档时的失败原因。
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DocumentError {
    Read(ReadError),
    AllocationFailed,
}

impl From<ReadError> for DocumentError {
    /// 将读取错误包装为 `DocumentError::Read`。
    fn from(value: ReadError) -> Self {
        Self::Read(value)
    }
}

/// 内存中文档修改失败的原因。
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum EditError {
    /// 源数据在其逻辑 MIRX 边界之后仍保留有字节。
    PreservedTrailingBytesReadOnly,
    InvalidChunkId,
    InvalidChunkType,
    ChunkLayoutRequired,
    FlatLayoutRequired,
    /// 当前 CHUNK 状态无法无损地表示为一个 FLAT 图像。
    NotRepresentableAsFlat,
    /// 该修改会把另一个同类型节点放到主节点之前。
    WouldShadowPrimary,
    /// 所选负载无法自动给出主显示提示。
    PrimaryHintsRequired {
        chunk_type: ChunkType,
    },
    /// 显式设置的主显示提示与所选负载的契约不匹配。
    InvalidPrimaryHints {
        chunk_type: ChunkType,
    },
    ChunkIdExhausted,
    AllocationFailed,
    RelocationAssumptionRequired {
        chunk_type: ChunkType,
    },
    CriticalAssumptionRequired {
        chunk_type: ChunkType,
    },
    ReservedFlagBits {
        bits: u16,
    },
    InvalidPayload(ImagePayloadError),
    InvalidFont(FontError),
    InvalidVector(VectorEncodeError),
    InvalidMeta(MetaEncodeError),
    InvalidPalette(PaletteEncodeError),
    InvalidFrames(FramesError),
    InvalidModule(crate::module::ModuleReadError),
    NonContiguousPayload {
        chunk_type: ChunkType,
    },
}

/// 从文档中解析并解码 FONT 节点时的失败原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FontAccessError {
    /// 稳定的分块标识只在 CHUNK 布局中可用。
    ChunkLayoutRequired,
    /// 该标识未指向当前文档会话中的存活分块。
    InvalidChunkId,
    /// 所选分块不是 FONT 节点。
    UnexpectedChunkType { actual: ChunkType },
    /// 所选原始节点没有连续的 FONT 负载表示。
    NonContiguousPayload,
    /// 所选 FONT 负载违反了其类型化契约。
    InvalidPayload(FontError),
    /// 无法为拥有的度量或图集数据存储预留内存。
    AllocationFailed,
}

impl From<FontError> for FontAccessError {
    /// 将 `FontError` 映射为访问错误，分配失败单独保留。
    fn from(value: FontError) -> Self {
        match value {
            FontError::AllocationFailed => Self::AllocationFailed,
            error => Self::InvalidPayload(error),
        }
    }
}

/// 打开 MIRX 容器并解码其 FONT 分块时的失败原因。
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FontLoadError {
    /// 打开或结构校验 MIRX 容器失败。
    Container(ReadError),
    /// MIRX 容器中不包含 FONT 分块。
    MissingFont,
    /// 解码所选 FONT 负载失败。
    InvalidFont(FontError),
}

impl From<ReadError> for FontLoadError {
    /// 将容器读取错误包装为 `FontLoadError::Container`。
    fn from(value: ReadError) -> Self {
        Self::Container(value)
    }
}

impl From<FontError> for FontLoadError {
    /// 将字体解码错误包装为 `FontLoadError::InvalidFont`。
    fn from(value: FontError) -> Self {
        Self::InvalidFont(value)
    }
}

impl core::fmt::Display for FontLoadError {
    /// 以可读文本写出该容器字体加载错误。
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Container(err) => write!(f, "invalid MIRX container: {err:?}"),
            Self::MissingFont => f.write_str("MIRX container does not contain a FONT chunk"),
            Self::InvalidFont(err) => write!(f, "invalid MIRX FONT payload: {err:?}"),
        }
    }
}

impl core::error::Error for FontLoadError {}

/// 打开 MIRX 容器并解码其 VECTOR 分块时的失败原因。
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum VectorLoadError {
    /// 打开或结构校验 MIRX 容器失败。
    Container(ReadError),
    /// MIRX 容器中不包含 VECTOR 分块。
    MissingVector,
    /// 解码所选 VECTOR 负载失败。
    InvalidVector(VectorReadError),
}

impl From<ReadError> for VectorLoadError {
    /// 将容器读取错误包装为 `VectorLoadError::Container`。
    fn from(value: ReadError) -> Self {
        Self::Container(value)
    }
}

impl From<VectorReadError> for VectorLoadError {
    /// 将矢量解码错误包装为 `VectorLoadError::InvalidVector`。
    fn from(value: VectorReadError) -> Self {
        Self::InvalidVector(value)
    }
}

impl core::fmt::Display for VectorLoadError {
    /// 以可读文本写出该容器矢量加载错误。
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Container(err) => write!(f, "invalid MIRX container: {err:?}"),
            Self::MissingVector => f.write_str("MIRX container does not contain a VECTOR chunk"),
            Self::InvalidVector(err) => write!(f, "invalid MIRX VECTOR payload: {err:?}"),
        }
    }
}

impl core::error::Error for VectorLoadError {}

/// 从文档中解析并解码 VECTOR 节点时的失败原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum VectorAccessError {
    /// 稳定的分块标识只在 CHUNK 布局中可用。
    ChunkLayoutRequired,
    /// 该标识未指向当前文档会话中的存活分块。
    InvalidChunkId,
    /// 所选分块不是 VECTOR 节点。
    UnexpectedChunkType { actual: ChunkType },
    /// 所选原始节点没有连续的 VECTOR 负载表示。
    NonContiguousPayload,
    /// 所选 VECTOR 负载违反了其类型化契约。
    InvalidPayload(VectorReadError),
    /// 无法为拥有的场景存储预留内存。
    AllocationFailed,
}

/// 从文档中解析并校验 META 节点时的失败原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum MetaAccessError {
    /// 稳定的分块标识只在 CHUNK 布局中可用。
    ChunkLayoutRequired,
    /// 该标识未指向当前文档会话中的存活分块。
    InvalidChunkId,
    /// 所选分块不是 META 节点。
    UnexpectedChunkType { actual: ChunkType },
    /// 所选原始节点没有连续的 META 负载表示。
    NonContiguousPayload,
    /// 所选 META 负载违反了其类型化契约。
    InvalidPayload(MetaDecodeError),
}

impl From<MetaDecodeError> for MetaAccessError {
    /// 将元数据解码错误包装为 `MetaAccessError::InvalidPayload`。
    fn from(value: MetaDecodeError) -> Self {
        Self::InvalidPayload(value)
    }
}

/// 从文档中解析并校验 PALETTE 节点时的失败原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PaletteAccessError {
    /// 稳定的分块标识只在 CHUNK 布局中可用。
    ChunkLayoutRequired,
    /// 该标识未指向当前文档会话中的存活分块。
    InvalidChunkId,
    /// 所选分块不是 PALETTE 节点。
    UnexpectedChunkType { actual: ChunkType },
    /// 所选原始节点没有连续的 PALETTE 负载表示。
    NonContiguousPayload,
    /// 所选 PALETTE 负载违反了其类型化契约。
    InvalidPayload(PaletteDecodeError),
}

impl From<PaletteDecodeError> for PaletteAccessError {
    /// 将调色板解码错误包装为 `PaletteAccessError::InvalidPayload`。
    fn from(value: PaletteDecodeError) -> Self {
        Self::InvalidPayload(value)
    }
}

/// 从文档中解析并校验 FRAMES 节点时的失败原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FramesAccessError {
    /// 稳定的分块标识只在 CHUNK 布局中可用。
    ChunkLayoutRequired,
    /// 该标识未指向当前文档会话中的存活分块。
    InvalidChunkId,
    /// 所选分块不是 FRAMES 节点。
    UnexpectedChunkType { actual: ChunkType },
    /// 所选原始节点没有连续的 FRAMES 负载表示。
    NonContiguousPayload,
    /// 所选 FRAMES 负载违反了其类型化契约。
    InvalidPayload(FramesError),
}

impl From<FramesError> for FramesAccessError {
    /// 将帧序列错误包装为 `FramesAccessError::InvalidPayload`。
    fn from(value: FramesError) -> Self {
        Self::InvalidPayload(value)
    }
}

impl From<VectorReadError> for VectorAccessError {
    /// 将 `VectorReadError` 映射为访问错误，分配失败单独保留。
    fn from(value: VectorReadError) -> Self {
        match value {
            VectorReadError::AllocationFailed => Self::AllocationFailed,
            error => Self::InvalidPayload(error),
        }
    }
}

/// 从文档中解析并解码 IMAGE 节点时的失败原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ImageAccessError {
    /// 稳定的分块标识只在 CHUNK 布局中可用。
    ChunkLayoutRequired,
    /// 该标识未指向当前文档会话中的存活分块。
    InvalidChunkId,
    /// 所选分块不是 IMAGE 节点。
    UnexpectedChunkType { actual: ChunkType },
    /// 所选 IMAGE 负载违反了其类型化契约。
    InvalidPayload(ImagePayloadError),
}

impl From<ImagePayloadError> for ImageAccessError {
    /// 将图像负载错误包装为 `ImageAccessError::InvalidPayload`。
    fn from(value: ImagePayloadError) -> Self {
        Self::InvalidPayload(value)
    }
}

/// 规划或写出 MIRX 字节时的失败原因。
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum EncodeError {
    /// 源数据在其逻辑 MIRX 边界之后仍保留有字节。
    PreservedTrailingBytesReadOnly,
    /// 所选输出布局无法无损地表示该文档。
    NotRepresentableAsFlat,
    /// 文档的分块表记录数超过 CHUNK 线格式字段的容量。
    TooManyChunks {
        count: usize,
    },
    /// 所选主负载没有可序列化的显示提示。
    PrimaryHintsRequired {
        chunk_type: ChunkType,
    },
    /// 原始负载尚未声明在重写时允许移动。
    RelocationAssumptionRequired {
        index: u16,
        chunk_type: ChunkType,
    },
    /// 关键原始负载尚未声明其语义已被理解。
    CriticalAssumptionRequired {
        index: u16,
        chunk_type: ChunkType,
    },
    /// 保留的 MIRX 1.0 标志位缺少显式的保留决策。
    ReservedFlagBits {
        index: u16,
        chunk_type: ChunkType,
        bits: u16,
    },
    /// 结构化负载表示违反了自身的编码契约。
    InvalidPayload {
        chunk_type: ChunkType,
    },
    SizeOverflow,
    BufferTooSmall {
        needed: usize,
        available: usize,
    },
    AllocationFailed,
}
