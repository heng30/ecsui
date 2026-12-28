use super::Fixed64;

/// 使用 Q48.16 分量的行主序 3×3 单应变换。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Transform3D {
    pub m00: Fixed64,
    pub m01: Fixed64,
    pub m02: Fixed64,
    pub m10: Fixed64,
    pub m11: Fixed64,
    pub m12: Fixed64,
    pub m20: Fixed64,
    pub m21: Fixed64,
    pub m22: Fixed64,
}

impl Transform3D {
    /// 线格式中该变换占用的字节数：9 个 `i64` 分量。
    pub const WIRE_SIZE: usize = 9 * core::mem::size_of::<i64>();

    /// 单位单应变换：长度为 9 的 3×3 单位矩阵。
    pub const IDENTITY: Self = Self {
        m00: Fixed64::ONE,
        m01: Fixed64::ZERO,
        m02: Fixed64::ZERO,
        m10: Fixed64::ZERO,
        m11: Fixed64::ONE,
        m12: Fixed64::ZERO,
        m20: Fixed64::ZERO,
        m21: Fixed64::ZERO,
        m22: Fixed64::ONE,
    };

    /// 逐项比较九个分量，判断是否为单位单应变换。
    ///
    /// # 返回值
    /// 主对角线为 `Fixed64::ONE` 且其余分量均为零时返回 `true`，否则返回 `false`。
    pub fn is_identity(self) -> bool {
        self.m00 == Fixed64::ONE
            && self.m01.is_zero()
            && self.m02.is_zero()
            && self.m10.is_zero()
            && self.m11 == Fixed64::ONE
            && self.m12.is_zero()
            && self.m20.is_zero()
            && self.m21.is_zero()
            && self.m22 == Fixed64::ONE
    }
}

impl Default for Transform3D {
    /// 返回单位单应变换 `Transform3D::IDENTITY`。
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证 `Transform3D::default()` 与 `IDENTITY` 相等，且 `IDENTITY` 被判定为单位变换。
    #[test]
    fn identity_is_default() {
        assert_eq!(Transform3D::default(), Transform3D::IDENTITY);
        assert!(Transform3D::IDENTITY.is_identity());
    }

    /// 验证设置透视项 `m20` 后不再被判定为单位变换。
    #[test]
    fn perspective_term_changes_identity() {
        let transform = Transform3D {
            m20: Fixed64::from_ratio(1, 800),
            ..Transform3D::IDENTITY
        };
        assert!(!transform.is_identity());
    }
}
