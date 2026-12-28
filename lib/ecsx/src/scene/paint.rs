use alloc::borrow::Cow;

use crate::types::{Color, Fixed, Point, Transform};

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Color(Color),
    LinearGradient(LinearGradient),
    RadialGradient(RadialGradient),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinearGradient {
    pub start: Point,
    pub end: Point,
    pub stops: Cow<'static, [GradientStop]>,
    pub spread: SpreadMode,
    pub units: GradientUnits,
    pub transform: Transform,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RadialGradient {
    pub center: Point,
    pub radius: Fixed,
    pub focal: Point,
    pub focal_radius: Fixed,
    pub stops: Cow<'static, [GradientStop]>,
    pub spread: SpreadMode,
    pub units: GradientUnits,
    pub transform: Transform,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GradientStop {
    pub offset: Fixed,
    pub color: Color,
}

impl GradientStop {
    /// 判断 `offset` 是否不小于 `previous` 且不超过 `Fixed::ONE`。
    pub(crate) fn offset_follows(previous: Fixed, offset: Fixed) -> bool {
        offset >= previous && offset <= Fixed::ONE
    }

    /// 检查非空色标序列的偏移是否在 0..=1 内单调不减。
    pub fn sequence_is_valid(stops: &[Self]) -> bool {
        let mut previous = Fixed::ZERO;
        !stops.is_empty()
            && stops.iter().all(|stop| {
                let valid = Self::offset_follows(previous, stop.offset);
                previous = stop.offset;
                valid
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpreadMode {
    Pad,
    Reflect,
    Repeat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientUnits {
    UserSpaceOnUse,
    ObjectBoundingBox,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 断言色标序列必须非空、偏移单调不减且不超过 1。
    #[test]
    fn stop_sequence_requires_bounded_ascending_offsets() {
        let stop = |offset| GradientStop {
            offset,
            color: Color::rgba(0, 0, 0, 255),
        };
        let negative = Fixed::from_int(-1);
        let too_large = Fixed::from_int(2);
        assert!(!GradientStop::sequence_is_valid(&[]));
        assert!(GradientStop::sequence_is_valid(&[
            stop(Fixed::ZERO),
            stop(Fixed::ONE),
        ]));
        assert!(GradientStop::sequence_is_valid(&[
            stop(Fixed::ZERO),
            stop(Fixed::ZERO),
        ]));
        assert!(!GradientStop::sequence_is_valid(&[
            stop(Fixed::ONE),
            stop(Fixed::ZERO),
        ]));
        assert!(!GradientStop::sequence_is_valid(&[stop(negative)]));
        assert!(!GradientStop::sequence_is_valid(&[stop(too_large)]));
    }
}
