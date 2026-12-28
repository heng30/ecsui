use crate::path::Path;
use crate::scene::paint::Paint;
use crate::types::{Color, Fixed, Point, Rect, Transform, Transform3D};
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Debug, PartialEq)]
pub enum ResourceRef {
    Token(String),
    Index(u32),
    Inline(Path),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillRule {
    EvenOdd,
    NonZero,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompositeMode {
    SourceOver,
    Add,
    Screen,
    Multiply,
    Darken,
    Lighten,
    Difference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineCap {
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineJoin {
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlyphPlacement {
    glyph_id: u16,
    origin: Point,
    offset: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlyphPose {
    glyph_id: u16,
    origin: Point,
    tangent: Point,
}

impl GlyphPose {
    /// 线格式中单个 `GlyphPose` 记录的字节长度。
    pub const WIRE_SIZE: usize = 18;

    /// 构造带方向切线的字形姿态，`tangent` 应接近单位向量（Q24.8 分量）。
    pub const fn new(glyph_id: u16, origin: Point, tangent: Point) -> Self {
        Self {
            glyph_id,
            origin,
            tangent,
        }
    }

    /// 返回字形在字体中的 ID。
    pub const fn glyph_id(self) -> u16 {
        self.glyph_id
    }

    /// 返回字形在场景中的原点位置。
    pub const fn origin(self) -> Point {
        self.origin
    }

    /// 返回字形朝向的切线向量。
    pub const fn tangent(self) -> Point {
        self.tangent
    }

    /// 判断切线的分量平方和是否落在单位向量附近的容差范围内（254..=258 的平方）。
    pub(crate) const fn has_unit_tangent(self) -> bool {
        let x = i32::from_le_bytes(self.tangent.x.to_le_bytes());
        let y = i32::from_le_bytes(self.tangent.y.to_le_bytes());
        let magnitude = x as i64 * x as i64 + y as i64 * y as i64;
        magnitude >= 254_i64 * 254_i64 && magnitude <= 258_i64 * 258_i64
    }
}

impl GlyphPlacement {
    /// 线格式中单个 `GlyphPlacement` 记录的字节长度。
    pub const WIRE_SIZE: usize = 18;

    /// 构造零偏移的字形放置，`offset` 初值为 `Point::ZERO`。
    pub const fn new(glyph_id: u16, origin: Point) -> Self {
        Self {
            glyph_id,
            origin,
            offset: Point::ZERO,
        }
    }

    /// 返回字形在字体中的 ID。
    pub const fn glyph_id(self) -> u16 {
        self.glyph_id
    }

    /// 返回字形在场景中的原点位置。
    pub const fn origin(self) -> Point {
        self.origin
    }

    /// 返回叠加在原点上的字形偏移。
    pub const fn offset(self) -> Point {
        self.offset
    }

    /// 设置字形偏移并返回更新后的自身。
    pub const fn with_offset(mut self, offset: Point) -> Self {
        self.offset = offset;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SceneOp {
    GroupBegin {
        transform: Option<Transform>,
        projective: Option<Transform3D>,
        opacity: Option<u8>,
        clip: Option<ResourceRef>,
        mask: Option<ResourceRef>,
        filter: Option<ResourceRef>,
        disjoint_hint: bool,
    },
    GroupEnd,
    PushClip {
        path: Path,
        transform: Transform,
        fill_rule: FillRule,
    },
    PopClip,
    FillPath {
        path: Path,
        transform: Transform,
        paint: Paint,
        opa: u8,
        fill_rule: FillRule,
    },
    StrokePath {
        path: Path,
        transform: Transform,
        paint: Paint,
        width: Fixed,
        opa: u8,
        line_cap: LineCap,
        line_join: LineJoin,
        miter_limit: Fixed,
        dash: Cow<'static, [Fixed]>,
    },
    FillRect {
        area: Rect,
        transform: Transform,
        quad: Option<[Point; 4]>,
        color: Color,
        radius: Fixed,
        opa: u8,
    },
    Border {
        area: Rect,
        transform: Transform,
        quad: Option<[Point; 4]>,
        color: Color,
        width: Fixed,
        radius: Fixed,
        opa: u8,
    },
    GlyphRun {
        font: ResourceRef,
        ppem: u16,
        pos: Point,
        transform: Transform,
        color: Color,
        opa: u8,
        glyphs: Vec<GlyphPlacement>,
    },
    PosedGlyphRun {
        font: ResourceRef,
        ppem: u16,
        pos: Point,
        transform: Transform,
        color: Color,
        opa: u8,
        glyphs: Vec<GlyphPose>,
    },
    Line {
        p1: Point,
        p2: Point,
        transform: Transform,
        color: Color,
        width: Fixed,
        opa: u8,
    },
    Arc {
        center: Point,
        transform: Transform,
        radius: Fixed,
        start_angle: Fixed,
        end_angle: Fixed,
        color: Color,
        width: Fixed,
        opa: u8,
    },
    Blit {
        texture: ResourceRef,
        pos: Point,
        size: Point,
        transform: Transform,
        quad: Option<[Point; 4]>,
        opa: u8,
        radius: Fixed,
        composite: CompositeMode,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub ops: Vec<SceneOp>,
}

impl Scene {
    /// 创建一个不含任何操作的空场景。
    pub fn new() -> Self {
        Self::default()
    }

    /// 用给定的操作列表直接构造场景。
    pub fn from_ops(ops: Vec<SceneOp>) -> Self {
        Self { ops }
    }

    /// 追加一个操作，并返回场景自身以便继续链式构建。
    pub fn push(&mut self, op: SceneOp) -> &mut Self {
        self.ops.push(op);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{Scene, SceneOp};

    /// 断言 `push` 会按顺序追加操作并支持链式调用。
    #[test]
    fn push_appends_and_chains() {
        let mut scene = Scene::new();
        scene.push(SceneOp::GroupEnd).push(SceneOp::PopClip);

        assert_eq!(scene.ops, [SceneOp::GroupEnd, SceneOp::PopClip]);
    }
}
