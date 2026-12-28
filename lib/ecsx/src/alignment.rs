/// 内存与存储契约使用的 2 的幂字节对齐。
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ByteAlignment(u32);

impl ByteAlignment {
    /// 1 字节对齐，也是最小可取的对齐值。
    pub const ONE: Self = Self(1);

    /// 创建经过校验的字节对齐。
    ///
    /// MIRX 以二进制指数存储对齐值，因此最大可表示的对齐为 2^31 字节。
    pub const fn new(bytes: u32) -> Result<Self, InvalidByteAlignment> {
        if bytes == 0 {
            return Err(InvalidByteAlignment::Zero);
        }
        if !bytes.is_power_of_two() {
            return Err(InvalidByteAlignment::NotPowerOfTwo { bytes });
        }
        Ok(Self(bytes))
    }

    /// 返回以字节为单位的对齐值。
    ///
    /// # 返回值
    /// 返回 `2^n` 字节的对齐值（`1..=2^31`）。
    pub const fn get(self) -> u32 {
        self.0
    }

    /// 返回自身与 `other` 中较大的对齐值。
    ///
    /// # 参数
    /// - `other`: 用于比较的另一个字节对齐。
    ///
    /// # 返回值
    /// 返回两者中数值较大的对齐。
    pub const fn max(self, other: Self) -> Self {
        if self.0 >= other.0 { self } else { other }
    }

    /// 返回以 2 为底的对数，即线格式中存储的对齐指数。
    ///
    /// # 返回值
    /// 返回 `0..=31` 的对齐指数。
    pub const fn log2(self) -> u8 {
        self.0.trailing_zeros() as u8
    }
}

impl Default for ByteAlignment {
    /// 返回默认的 1 字节对齐。
    ///
    /// # 返回值
    /// 返回 `ByteAlignment::ONE`。
    fn default() -> Self {
        Self::ONE
    }
}

impl TryFrom<u32> for ByteAlignment {
    type Error = InvalidByteAlignment;

    /// 调用 `ByteAlignment::new` 校验并转换字节数。
    ///
    /// # 参数
    /// - `bytes`: 待校验的字节对齐值。
    ///
    /// # 返回值
    /// 校验通过时返回对应的 `ByteAlignment`。
    ///
    /// # 错误
    /// 值为 0 或不是 2 的幂时返回 `InvalidByteAlignment`。
    fn try_from(bytes: u32) -> Result<Self, Self::Error> {
        Self::new(bytes)
    }
}

impl From<ByteAlignment> for u32 {
    /// 返回对齐值对应的字节数。
    ///
    /// # 参数
    /// - `alignment`: 待转换的字节对齐。
    ///
    /// # 返回值
    /// 返回以字节为单位的对齐数值。
    fn from(alignment: ByteAlignment) -> Self {
        alignment.get()
    }
}

impl PartialEq<u32> for ByteAlignment {
    /// 判断对齐的字节数是否等于给定值。
    ///
    /// # 参数
    /// - `other`: 待比较的 `u32` 值。
    ///
    /// # 返回值
    /// 相等时返回 `true`，否则返回 `false`。
    fn eq(&self, other: &u32) -> bool {
        self.0 == *other
    }
}

impl PartialEq<ByteAlignment> for u32 {
    /// 判断给定值是否等于对齐的字节数。
    ///
    /// # 参数
    /// - `other`: 待比较的字节对齐。
    ///
    /// # 返回值
    /// 相等时返回 `true`，否则返回 `false`。
    fn eq(&self, other: &ByteAlignment) -> bool {
        *self == other.0
    }
}

impl core::fmt::Display for ByteAlignment {
    /// 将字节对齐值格式化为十进制整数。
    ///
    /// # 参数
    /// - `formatter`: 目标格式化器。
    ///
    /// # 返回值
    /// 格式化成功时返回 `Ok`。
    ///
    /// # 错误
    /// 底层格式化器写入失败时返回错误。
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(formatter)
    }
}

/// 字节对齐无法被 MIRX 表示的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum InvalidByteAlignment {
    Zero,
    NotPowerOfTwo { bytes: u32 },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证构造可接受完整的线格式取值范围（1 到 2^31）。
    #[test]
    fn accepts_the_complete_wire_range() {
        assert_eq!(ByteAlignment::new(1), Ok(ByteAlignment::ONE));
        assert_eq!(ByteAlignment::new(64).unwrap().get(), 64);
        assert_eq!(ByteAlignment::new(1 << 31).unwrap().log2(), 31);
    }

    /// 验证零与非 2 的幂值在构造时被拒绝。
    #[test]
    fn rejects_invalid_values_at_construction() {
        assert_eq!(ByteAlignment::new(0), Err(InvalidByteAlignment::Zero));
        assert_eq!(
            ByteAlignment::new(48),
            Err(InvalidByteAlignment::NotPowerOfTwo { bytes: 48 })
        );
    }
}
