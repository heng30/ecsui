//! 24.8 定点数。高 24 位为整数部分，低 8 位为小数部分。
//!
//! 线格式布局：四个小端字节，存放有符号的 Q24.8 值。
//! 整数表示保持私有，线格式实现通过 crate 内可见的字节转换方法访问。
//!
//! ecsx 有意**不**为 `Fixed` 实现算术运算。
//! 使用方通过 `From` 转成自己的 `Fixed`（带有 `Add` / `Mul`
//! / `Sub` 等实现）并在那边做运算。保持 ecsx 无算术实现
//! 可以让这个 crate 保持精简，并让每个使用方自行选择溢出 / 饱和策略。

/// `VECTOR` 与 `FONT` 线格式记录使用的 Q24.8 标量。
///
/// ```compile_fail
/// use ecsx::types::Fixed;
/// let value = Fixed(128);
/// ```
///
/// ```compile_fail
/// use ecsx::types::Fixed;
/// let value = Fixed::from_raw(128);
/// ```
///
/// ```compile_fail
/// use ecsx::types::Fixed;
/// let value = Fixed::ONE.raw();
/// ```
///
/// ```compile_fail
/// use ecsx::types::Fixed;
/// let value = Fixed::ONE.0;
/// ```
///
/// ```compile_fail
/// use ecsx::types::Fixed;
/// let value = Fixed::from_le_bytes(128_i32.to_le_bytes());
/// ```
///
/// ```compile_fail
/// use ecsx::types::Fixed;
/// let bytes = Fixed::ONE.to_le_bytes();
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fixed(i32);

impl Fixed {
    /// 数值 0 对应的 Q24.8 常量。
    pub const ZERO: Self = Fixed(0);
    /// 数值 1 对应的 Q24.8 常量。
    pub const ONE: Self = Fixed(256);

    /// 把整数 `v` 左移 8 位转成 Q24.8 定点数。
    pub const fn from_int(v: i32) -> Self {
        Fixed(v << 8)
    }

    /// 计算 `numerator / denominator`，按 Q24.8 向零截断。
    ///
    /// # Panic
    ///
    /// 当 `denominator` 为零或缩放后的结果超出 Q24.8 范围时会 panic。
    pub const fn from_ratio(numerator: i32, denominator: i32) -> Self {
        assert!(denominator != 0, "fixed-point denominator must not be zero");
        let raw = (numerator as i64 * 256) / denominator as i64;
        assert!(
            raw >= i32::MIN as i64 && raw <= i32::MAX as i64,
            "fixed-point ratio is out of range"
        );
        Self(raw as i32)
    }

    /// 丢弃小数部分，返回算术右移 8 位后的整数部分。
    pub const fn to_int(self) -> i32 {
        self.0 >> 8
    }

    /// 判断该定点数是否等于零。
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// 判断该定点数是否大于零。
    pub const fn is_positive(self) -> bool {
        self.0 > 0
    }

    /// 判断该定点数是否小于零。
    pub const fn is_negative(self) -> bool {
        self.0 < 0
    }

    /// 从四个小端字节解码 Q24.8 定点数。
    pub(crate) const fn from_le_bytes(bytes: [u8; 4]) -> Self {
        Self(i32::from_le_bytes(bytes))
    }

    /// 把 Q24.8 定点数编码为四个小端字节。
    pub(crate) const fn to_le_bytes(self) -> [u8; 4] {
        self.0.to_le_bytes()
    }

    /// 把定点数除以 256 转换成 `f32`。
    pub fn to_f32(self) -> f32 {
        self.0 as f32 / 256.0
    }

    /// 把定点数除以 256 转换成 `f64`。
    pub fn to_f64(self) -> f64 {
        self.0 as f64 / 256.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 断言 `from_int` 能正确平移位并在往返后还原整数部分。
    #[test]
    fn from_int_roundtrips() {
        assert_eq!(Fixed::from_int(0).to_le_bytes(), 0_i32.to_le_bytes());
        assert_eq!(Fixed::from_int(1).to_le_bytes(), 256_i32.to_le_bytes());
        assert_eq!(Fixed::from_int(-1).to_le_bytes(), (-256_i32).to_le_bytes());
        assert_eq!(Fixed::from_int(42).to_int(), 42);
    }

    /// 断言小端字节的编解码往返一致。
    #[test]
    fn wire_bytes_roundtrip() {
        assert_eq!(
            Fixed::from_le_bytes(1234_i32.to_le_bytes()).to_le_bytes(),
            1234_i32.to_le_bytes()
        );
        assert_eq!(
            Fixed::from_le_bytes((-7_i32).to_le_bytes()).to_le_bytes(),
            (-7_i32).to_le_bytes()
        );
    }

    /// 断言 `to_f32` 保留小数部分精度。
    #[test]
    fn to_f32_is_subpixel_aware() {
        let half = Fixed::from_ratio(1, 2);
        assert!((half.to_f32() - 0.5).abs() < 1e-6);
    }
}
