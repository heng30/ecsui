/// 已发布格式的磁盘判别值保持字节稳定。命名和字节序与 `ecsui::ColorFormat` 一致，
/// 使 ecsui 侧的读取结果为零拷贝。判别值按族划分：`byte >> 4` 标识所属族
/// （1 = 索引色，2 = 仅 alpha，3 = 亮度，4 = RGB565，5 = RGB888，6 = 32 位），
/// 每族 16 字节区间中剩余编码留给同族扩展。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
#[allow(non_camel_case_types)]
pub enum ColorFormat {
    I1 = 0x10,
    I2 = 0x11,
    I4 = 0x12,
    I8 = 0x13,

    A1 = 0x20,
    A2 = 0x21,
    A4 = 0x22,
    A8 = 0x23,

    L8 = 0x30,

    RGB565 = 0x40,
    RGB565Swapped = 0x41,
    RGB565A8 = 0x42,

    RGB888 = 0x50,

    XRGB8888 = 0x60,
    RGBA8888 = 0x61,
    BGRA8888 = 0x62,
}

impl ColorFormat {
    /// 将原始字节判别值解析为 `ColorFormat`。
    ///
    /// # 参数
    /// - `b`: 线格式中的格式判别字节
    ///
    /// # 返回值
    /// 命中已知判别值时返回对应的 `Some(ColorFormat)`，未知字节返回 `None`。
    pub const fn from_u8(b: u8) -> Option<Self> {
        Some(match b {
            0x10 => Self::I1,
            0x11 => Self::I2,
            0x12 => Self::I4,
            0x13 => Self::I8,
            0x20 => Self::A1,
            0x21 => Self::A2,
            0x22 => Self::A4,
            0x23 => Self::A8,
            0x30 => Self::L8,
            0x40 => Self::RGB565,
            0x41 => Self::RGB565Swapped,
            0x42 => Self::RGB565A8,
            0x50 => Self::RGB888,
            0x60 => Self::XRGB8888,
            0x61 => Self::RGBA8888,
            0x62 => Self::BGRA8888,
            _ => return None,
        })
    }

    /// 返回该格式的线格式判别字节。
    ///
    /// # 返回值
    /// 与 `from_u8` 互逆的 `u8` 判别值。
    pub const fn to_u8(self) -> u8 {
        self as u8
    }

    /// 索引色像素在比特上的位深。其他格式返回 `None`。
    pub const fn indexed_bit_depth(self) -> Option<u8> {
        if self.palette_entries().is_some() {
            Some(self.bits_per_pixel())
        } else {
            None
        }
    }

    /// 返回该格式调色板包含的条目数。
    ///
    /// # 返回值
    /// 索引格式返回对应的 `Some` 条目数（`I1` = 2、`I2` = 4、`I4` = 16、
    /// `I8` = 256），非索引格式返回 `None`。
    pub const fn palette_entries(self) -> Option<u32> {
        match self {
            Self::I1 => Some(2),
            Self::I2 => Some(4),
            Self::I4 => Some(16),
            Self::I8 => Some(256),
            _ => None,
        }
    }

    /// 主平面中一个像素占用的位数。
    ///
    /// 带额外平面的格式只报告其主平面的位深。
    pub const fn bits_per_pixel(self) -> u8 {
        match self {
            Self::I1 | Self::A1 => 1,
            Self::I2 | Self::A2 => 2,
            Self::I4 | Self::A4 => 4,
            Self::I8 | Self::A8 | Self::L8 => 8,
            Self::RGB565 | Self::RGB565Swapped | Self::RGB565A8 => 16,
            Self::RGB888 => 24,
            Self::XRGB8888 | Self::RGBA8888 | Self::BGRA8888 => 32,
        }
    }

    /// 一行 `width` 像素主平面的最小合法步长。
    pub const fn minimum_stride(self, width: u32) -> Option<u32> {
        minimum_stride_for_bits(width, self.bits_per_pixel())
    }

    /// FLAT 额外字节数；RGB565A8 有意沿用 v1 无填充的 alpha 平面，因此忽略
    /// `stride`。
    pub const fn extra_size(self, width: u32, height: u32, _stride: u32) -> Option<u32> {
        if let Some(entries) = self.palette_entries() {
            return entries.checked_mul(4);
        }
        match self {
            Self::RGB565A8 => match width.checked_mul(height) {
                Some(n) => Some(n),
                None => None,
            },
            _ => Some(0),
        }
    }
}

/// 按位深计算 `width` 个像素一行的最小字节步长。
///
/// # 参数
/// - `width`: 一行中的像素数
/// - `bits_per_pixel`: 每像素位数
///
/// # 返回值
/// 位深换算后的向上取整字节数；超过 `u32` 上限时返回 `None`。
pub(crate) const fn minimum_stride_for_bits(width: u32, bits_per_pixel: u8) -> Option<u32> {
    let bits = width as u64 * bits_per_pixel as u64;
    let bytes = bits.div_ceil(8);
    if bytes > u32::MAX as u64 {
        None
    } else {
        Some(bytes as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证已知判别字节经 `from_u8` 与 `to_u8` 往返后保持不变。
    #[test]
    fn round_trip_byte_values() {
        for byte in 0u8..=255 {
            if let Some(fmt) = ColorFormat::from_u8(byte) {
                assert_eq!(fmt.to_u8(), byte, "from_u8({byte:#x}) round-trips");
            }
        }
    }

    /// 验证未分配的判别字节统一解析为 `None`。
    #[test]
    fn unknown_byte_is_none() {
        assert!(ColorFormat::from_u8(0x00).is_none());
        assert!(ColorFormat::from_u8(0x14).is_none());
        assert!(ColorFormat::from_u8(0x24).is_none());
        assert!(ColorFormat::from_u8(0x63).is_none());
        assert!(ColorFormat::from_u8(0xFF).is_none());
    }

    /// 验证各索引格式的调色板条目数与位深匹配。
    #[test]
    fn palette_entries_match_bpp() {
        assert_eq!(ColorFormat::I1.palette_entries(), Some(2));
        assert_eq!(ColorFormat::I2.palette_entries(), Some(4));
        assert_eq!(ColorFormat::I4.palette_entries(), Some(16));
        assert_eq!(ColorFormat::I8.palette_entries(), Some(256));
        assert_eq!(ColorFormat::RGB565.palette_entries(), None);
    }

    /// 验证索引格式的额外大小等于调色板字节数（条目数 × 4）。
    #[test]
    fn extra_size_for_indexed_formats() {
        assert_eq!(ColorFormat::I1.extra_size(64, 64, 8), Some(8));
        assert_eq!(ColorFormat::I2.extra_size(64, 64, 16), Some(16));
        assert_eq!(ColorFormat::I4.extra_size(64, 64, 32), Some(64));
        assert_eq!(ColorFormat::I8.extra_size(64, 64, 64), Some(1024));
    }

    /// 验证 RGB565A8 的额外大小是独立 alpha 平面的字节数。
    #[test]
    fn extra_size_for_rgb565a8_is_alpha_plane() {
        assert_eq!(ColorFormat::RGB565A8.extra_size(16, 16, 32), Some(256));
    }

    /// 验证无额外平面的格式额外大小为 0。
    #[test]
    fn extra_size_for_simple_formats_is_zero() {
        assert_eq!(ColorFormat::RGB565.extra_size(100, 50, 200), Some(0));
        assert_eq!(ColorFormat::RGBA8888.extra_size(1, 1, 4), Some(0));
        assert_eq!(ColorFormat::BGRA8888.extra_size(2, 2, 8), Some(0));
        assert_eq!(ColorFormat::A8.extra_size(8, 8, 8), Some(0));
    }

    /// 验证每个格式族的最小步长计算及溢出处理。
    #[test]
    fn minimum_stride_covers_every_format_family() {
        assert_eq!(ColorFormat::I1.minimum_stride(9), Some(2));
        assert_eq!(ColorFormat::A1.minimum_stride(8), Some(1));
        assert_eq!(ColorFormat::I2.minimum_stride(5), Some(2));
        assert_eq!(ColorFormat::A2.minimum_stride(4), Some(1));
        assert_eq!(ColorFormat::I4.minimum_stride(3), Some(2));
        assert_eq!(ColorFormat::A4.minimum_stride(2), Some(1));
        assert_eq!(ColorFormat::I8.minimum_stride(7), Some(7));
        assert_eq!(ColorFormat::A8.minimum_stride(7), Some(7));
        assert_eq!(ColorFormat::L8.minimum_stride(7), Some(7));
        assert_eq!(ColorFormat::RGB565.minimum_stride(7), Some(14));
        assert_eq!(ColorFormat::RGB565Swapped.minimum_stride(7), Some(14));
        assert_eq!(ColorFormat::RGB565A8.minimum_stride(7), Some(14));
        assert_eq!(ColorFormat::RGB888.minimum_stride(7), Some(21));
        assert_eq!(ColorFormat::XRGB8888.minimum_stride(7), Some(28));
        assert_eq!(ColorFormat::RGBA8888.minimum_stride(7), Some(28));
        assert_eq!(ColorFormat::BGRA8888.minimum_stride(7), Some(28));
        assert_eq!(ColorFormat::A8.minimum_stride(u32::MAX), Some(u32::MAX));
        assert_eq!(ColorFormat::RGBA8888.minimum_stride(u32::MAX), None);
        assert_eq!(ColorFormat::RGB565.minimum_stride(u32::MAX), None);
        assert_eq!(ColorFormat::RGB888.minimum_stride(u32::MAX), None);
    }

    /// 验证各格式主平面的每像素位数。
    #[test]
    fn bits_per_pixel_describes_the_main_plane() {
        assert_eq!(ColorFormat::I1.bits_per_pixel(), 1);
        assert_eq!(ColorFormat::A2.bits_per_pixel(), 2);
        assert_eq!(ColorFormat::I4.bits_per_pixel(), 4);
        assert_eq!(ColorFormat::L8.bits_per_pixel(), 8);
        assert_eq!(ColorFormat::RGB565.bits_per_pixel(), 16);
        assert_eq!(ColorFormat::RGB565A8.bits_per_pixel(), 16);
        assert_eq!(ColorFormat::RGB888.bits_per_pixel(), 24);
        assert_eq!(ColorFormat::RGBA8888.bits_per_pixel(), 32);
    }
}
