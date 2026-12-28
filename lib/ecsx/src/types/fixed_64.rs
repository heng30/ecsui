//! 投影 `VECTOR` 状态使用的 48.16 定点数。

/// 3×3 单应变换使用的 Q48.16 标量。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fixed64(i64);

impl Fixed64 {
    /// 数值 0 对应的 Q48.16 常量。
    pub const ZERO: Self = Self(0);
    /// 数值 1 对应的 Q48.16 常量。
    pub const ONE: Self = Self(1 << 16);

    /// 把整数 `value` 左移 16 位转成 Q48.16 定点数。
    pub const fn from_int(value: i64) -> Self {
        Self(value << 16)
    }

    /// 计算 `numerator / denominator`，按 Q48.16 向零截断。
    ///
    /// # Panic
    ///
    /// 当 `denominator` 为零或缩放后的结果超出 Q48.16 范围时会 panic。
    pub const fn from_ratio(numerator: i64, denominator: i64) -> Self {
        assert!(denominator != 0, "fixed-point denominator must not be zero");
        let raw = (numerator as i128 * (1_i128 << 16)) / denominator as i128;
        assert!(
            raw >= i64::MIN as i128 && raw <= i64::MAX as i128,
            "fixed-point ratio is out of range"
        );
        Self(raw as i64)
    }

    /// 丢弃小数部分，返回算术右移 16 位后的整数部分。
    pub const fn to_int(self) -> i64 {
        self.0 >> 16
    }

    /// 把定点数拆成整数部分和 16 位小数部分。
    pub const fn to_parts(self) -> (i64, u16) {
        (self.to_int(), self.0 as u16)
    }

    /// 判断该定点数是否等于零。
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// 把定点数除以 65536 转换成 `f32`。
    pub fn to_f32(self) -> f32 {
        self.0 as f32 / 65_536.0
    }

    /// 把定点数除以 65536 转换成 `f64`。
    pub fn to_f64(self) -> f64 {
        self.0 as f64 / 65_536.0
    }

    /// 从八个小端字节解码 Q48.16 定点数。
    pub(crate) const fn from_le_bytes(bytes: [u8; 8]) -> Self {
        Self(i64::from_le_bytes(bytes))
    }

    /// 把 Q48.16 定点数编码为八个小端字节。
    pub(crate) const fn to_le_bytes(self) -> [u8; 8] {
        self.0.to_le_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 断言公开构造函数保留 Q48.16 数值，并校验 `to_parts` 对边界值的拆分。
    #[test]
    fn public_constructors_preserve_q48_16_values() {
        assert_eq!(Fixed64::from_int(7).to_int(), 7);
        assert!(
            (Fixed64::from_ratio(1, 800).to_f64() - 0.001_235_961_914_062_5).abs() < f64::EPSILON
        );
        assert!((Fixed64::from_ratio(1, 4).to_f64() - 0.25).abs() < f64::EPSILON);
        assert_eq!(Fixed64(i64::MAX).to_parts(), (i64::MAX >> 16, u16::MAX));
        assert_eq!(Fixed64(i64::MIN).to_parts(), (i64::MIN >> 16, 0));
        assert_eq!(Fixed64(-1).to_parts(), (-1, u16::MAX));
    }
}
