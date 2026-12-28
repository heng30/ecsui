//! `VECTOR` 与 `PALETTE` 记录使用的字节序 RGBA 颜色。
//!
//! 线格式布局：四个字节 `[r, g, b, a]`。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    /// 用 `r`、`g`、`b` 和不透明通道值 255 构造颜色。
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// 用给定的四个通道值构造颜色。
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}
