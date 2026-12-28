use super::Fixed;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    pub x: Fixed,
    pub y: Fixed,
}

impl Point {
    /// 坐标原点 `(0, 0)` 对应的常量。
    pub const ZERO: Self = Self {
        x: Fixed::ZERO,
        y: Fixed::ZERO,
    };

    /// 用给定的 `x`、`y` 定点分量构造点。
    pub const fn new(x: Fixed, y: Fixed) -> Self {
        Self { x, y }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 断言 `Point::ZERO` 与零分量构造出的点相等。
    #[test]
    fn zero_is_constructible() {
        assert_eq!(Point::ZERO, Point::new(Fixed::ZERO, Fixed::ZERO));
    }
}
