use super::Fixed;

/// 以行主序 3×3 形式表示、隐式底行为 `[0 0 1]` 的二维仿射变换。线格式为六个
/// `Fixed` 值，顺序是 `m00, m01, tx, m10, m11, ty`——与
/// `ecsui::types::Transform` 使用的字段顺序一致。
///
/// `Transform` 不携带投影四边形钩子；需要四边形的矢量场景操作
/// （Blit / FillRect / Border）把四边形作为独立的
/// `Option<[Point; 4]>` 字段保存在操作自身上。这与既有线格式
/// 和运行时类型保持一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transform {
    pub m00: Fixed,
    pub m01: Fixed,
    pub tx: Fixed,
    pub m10: Fixed,
    pub m11: Fixed,
    pub ty: Fixed,
}

impl Transform {
    /// 单位变换：对角线为 `Fixed::ONE`，其余分量为 `Fixed::ZERO`。
    pub const IDENTITY: Self = Self {
        m00: Fixed::ONE,
        m01: Fixed::ZERO,
        tx: Fixed::ZERO,
        m10: Fixed::ZERO,
        m11: Fixed::ONE,
        ty: Fixed::ZERO,
    };

    /// 用给定的 x、y 平移量构造只含平移的仿射变换，线性部分为单位矩阵。
    ///
    /// # 参数
    /// - `tx`: x 方向平移量。
    /// - `ty`: y 方向平移量。
    ///
    /// # 返回值
    /// 返回对应的 `Transform`。
    pub const fn translate(tx: Fixed, ty: Fixed) -> Self {
        Self {
            m00: Fixed::ONE,
            m01: Fixed::ZERO,
            tx,
            m10: Fixed::ZERO,
            m11: Fixed::ONE,
            ty,
        }
    }

    /// 判断当前变换是否与 `Transform::IDENTITY` 完全相等。
    ///
    /// # 返回值
    /// 为单位变换时返回 `true`，否则返回 `false`。
    #[inline]
    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }
}

impl Default for Transform {
    /// 返回单位变换 `Transform::IDENTITY`。
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证 `Transform::default()` 等于 `IDENTITY`。
    #[test]
    fn identity_is_default() {
        assert_eq!(Transform::default(), Transform::IDENTITY);
    }

    /// 验证零平移构造出的变换仍被判定为单位变换。
    #[test]
    fn translate_preserves_identity_classification() {
        let t = Transform::translate(Fixed::ZERO, Fixed::ZERO);
        assert!(t.is_identity());
    }

    /// 验证非零平移构造出的变换不再被判定为单位变换。
    #[test]
    fn non_zero_translate_breaks_identity() {
        let t = Transform::translate(Fixed::from_int(1), Fixed::ZERO);
        assert!(!t.is_identity());
    }
}
