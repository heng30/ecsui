use crate::ColorFormat;
use crate::header::{ChunkEntry, chunk_type};

/// 开放的 MIRX 分块类型。
///
/// 每个非零 `u16` 都可表示，应用可以保留并编辑自定义分块，无需等待 crate 发版。
/// 零由 CHUNK 头部保留，表示未选择主分块。
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ChunkType(u16);

impl ChunkType {
    /// 图像分块类型。
    pub const IMAGE: Self = Self(chunk_type::IMAGE);
    /// 帧序列分块类型。
    pub const FRAMES: Self = Self(chunk_type::FRAMES);
    /// 矢量分块类型。
    pub const VECTOR: Self = Self(chunk_type::VECTOR);
    /// 字体分块类型。
    pub const FONT: Self = Self(chunk_type::FONT);
    /// 字节码模块分块类型。
    pub const MODULE: Self = Self(chunk_type::MODULE);
    /// 元数据分块类型。
    pub const META: Self = Self(chunk_type::META);
    /// 调色板分块类型。
    pub const PALETTE: Self = Self(chunk_type::PALETTE);

    /// 从原始 `u16` 构造分块类型；零值返回 `None`。
    pub const fn new(value: u16) -> Option<Self> {
        if value == 0 { None } else { Some(Self(value)) }
    }

    /// 返回分块类型的原始 `u16` 值。
    pub const fn raw(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for ChunkType {
    type Error = InvalidChunkType;

    /// 将 `u16` 转换为分块类型；零值返回 `InvalidChunkType`。
    fn try_from(value: u16) -> Result<Self, Self::Error> {
        Self::new(value).ok_or(InvalidChunkType)
    }
}

impl From<ChunkType> for u16 {
    /// 返回分块类型的原始 `u16` 值。
    fn from(value: ChunkType) -> Self {
        value.raw()
    }
}

/// 将零用作表项分块类型时返回的错误。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidChunkType;

/// 开放的 MIRX 分块标志。
///
/// 为兼容未来的原始编辑，未知位会被有意保留。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ChunkFlags(u16);

impl ChunkFlags {
    /// 无任何标志位。
    pub const NONE: Self = Self(0);
    /// 关键分块标志位。
    pub const CRITICAL: Self = Self(ChunkEntry::FLAG_CRITICAL);

    /// 从原始位构造标志集合，保留未知位。
    pub const fn from_bits_retain(bits: u16) -> Self {
        Self(bits)
    }

    /// 返回原始标志位。
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// 返回是否设置了关键分块标志位。
    pub const fn is_critical(self) -> bool {
        self.0 & Self::CRITICAL.0 != 0
    }
}

/// 单个可编辑文档会话内一个分块的稳定标识。
///
/// 该值有意保持不透明，且永不序列化到 MIRX 字节中。
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ChunkId(u32);

impl ChunkId {
    /// 用原始值构造分块标识。
    pub(crate) const fn new(value: u32) -> Self {
        Self(value)
    }
}

/// 与所选主分块一起存储的原始显示提示。
///
/// 即使样本布局标识未知，也会完整保留其原始值。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct PrimaryHints {
    sample_layout: u16,
    width: u32,
    height: u32,
    stride: u32,
}

impl PrimaryHints {
    /// 所有提示字段均为零的默认实例。
    pub const ZERO: Self = Self::new(crate::image::SampleLayout::new(0), 0, 0, 0);

    /// 用样本布局、宽高和步长构造显示提示。
    pub const fn new(
        sample_layout: crate::image::SampleLayout,
        width: u32,
        height: u32,
        stride: u32,
    ) -> Self {
        Self {
            sample_layout: sample_layout.raw(),
            width,
            height,
            stride,
        }
    }

    /// 返回由原始标识重建的样本布局。
    pub const fn sample_layout(self) -> crate::image::SampleLayout {
        crate::image::SampleLayout::new(self.sample_layout)
    }

    /// 返回样本布局对应的已知颜色格式；布局未知时返回 `None`。
    pub const fn known_color_format(self) -> Option<ColorFormat> {
        self.sample_layout().color_format()
    }

    /// 返回提示中的宽度。
    pub const fn width(self) -> u32 {
        self.width
    }

    /// 返回提示中的高度。
    pub const fn height(self) -> u32 {
        self.height
    }

    /// 返回提示中的行步长。
    pub const fn stride(self) -> u32 {
        self.stride
    }

    /// 返回所有提示字段是否均为零。
    pub const fn is_zero(self) -> bool {
        self.sample_layout == 0 && self.width == 0 && self.height == 0 && self.stride == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证分块类型覆盖标准值与非零自定义值，并拒绝零值。
    #[test]
    fn chunk_type_covers_standard_and_custom_nonzero_values() {
        assert_eq!(ChunkType::IMAGE.raw(), chunk_type::IMAGE);
        assert_eq!(ChunkType::new(0), None);
        assert_eq!(ChunkType::new(0xbeef).map(ChunkType::raw), Some(0xbeef));
        assert_eq!(ChunkType::try_from(0), Err(InvalidChunkType));
    }

    /// 验证分块标志会保留未知位并能识别关键标志。
    #[test]
    fn chunk_flags_retain_unknown_bits() {
        let flags = ChunkFlags::from_bits_retain(0xa501);
        assert_eq!(flags.bits(), 0xa501);
        assert!(flags.is_critical());
        assert!(!ChunkFlags::NONE.is_critical());
    }

    /// 验证主分块提示完整保留样本布局标识并能区分零值。
    #[test]
    fn primary_hints_retain_full_sample_layout() {
        let known = PrimaryHints::new(
            crate::image::SampleLayout::from_color_format(ColorFormat::RGB565),
            8,
            4,
            16,
        );
        assert_eq!(known.known_color_format(), Some(ColorFormat::RGB565));
        assert_eq!(known.width(), 8);
        assert_eq!(known.height(), 4);
        assert_eq!(known.stride(), 16);

        let unknown = PrimaryHints::new(crate::image::SampleLayout::new(0xfedc), 0, 0, 0);
        assert_eq!(unknown.sample_layout().raw(), 0xfedc);
        assert_eq!(unknown.known_color_format(), None);
        assert!(!unknown.is_zero());
        assert!(PrimaryHints::ZERO.is_zero());
    }
}
