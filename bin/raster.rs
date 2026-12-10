//! 把 TrueType/OpenType 字形轮廓栅格化成 A8 覆盖率位图。

use ttf_parser::{Face, GlyphId, OutlineBuilder};

/// 每个像素的每边采样数：`8×8` 给出 65 级灰度，正好填满 A8。
const SUPERSAMPLE: u32 = 8;

/// 一个栅格化后的字形。
pub struct Rasterized {
    /// 水平步进，字体设计单位。
    pub advance: u16,
    /// 位图宽度（像素）。
    pub width: u32,
    /// 位图高度（像素）。
    pub height: u32,
    /// 位图左边相对笔原点的偏移（设计 ppem 像素，向右为正）。
    pub left: i32,
    /// 位图顶边相对基线的偏移（设计 ppem 像素，向上为正）。
    pub top: i32,
    /// `width * height` 个 A8 采样，行优先、从上到下。
    pub samples: Vec<u8>,
}

/// 空的字形（空格之类没有轮廓的字符）：只有步进，没有像素。
pub fn empty(advance: u16) -> Rasterized {
    Rasterized {
        advance,
        width: 0,
        height: 0,
        left: 0,
        top: 0,
        samples: Vec::new(),
    }
}

/// 栅格化 `glyph`；没有轮廓时返回 `None`。
pub fn rasterize(face: &Face<'_>, glyph: GlyphId, ppem: u16) -> Option<Rasterized> {
    let advance = face.glyph_hor_advance(glyph).unwrap_or(0);
    let scale = f32::from(ppem) / f32::from(face.units_per_em());
    let mut flattener = Flattener::new(scale);
    face.outline_glyph(glyph, &mut flattener)?;
    let contours = flattener.finish();
    if contours.is_empty() {
        return None;
    }

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for point in contours.iter().flatten() {
        min_x = min_x.min(point.0);
        min_y = min_y.min(point.1);
        max_x = max_x.max(point.0);
        max_y = max_y.max(point.1);
    }
    // 网格对齐到整像素，避免位图边缘出现半像素采样。
    let left = min_x.floor();
    let top = max_y.ceil();
    let width = (max_x.ceil() - left).max(0.0) as u32;
    let height = (top - min_y.floor()).max(0.0) as u32;
    if width == 0 || height == 0 {
        return Some(empty(advance));
    }

    let samples = coverage(&contours, left, top, width, height);

    Some(Rasterized {
        advance,
        width,
        height,
        left: left as i32,
        top: top as i32,
        samples,
    })
}

/// 把轮廓渲染成 A8 覆盖率位图；`left` / `top` 是位图左上角在字形坐标里的位置。
fn coverage(contours: &[Vec<(f32, f32)>], left: f32, top: f32, width: u32, height: u32) -> Vec<u8> {
    let mut samples = vec![0u8; (width * height) as usize];
    let step = 1.0 / SUPERSAMPLE as f32;
    let total = (SUPERSAMPLE * SUPERSAMPLE) as f32;
    for py in 0..height {
        for px in 0..width {
            let mut hits = 0u32;
            for sy in 0..SUPERSAMPLE {
                // 位图自上而下，字形坐标向上，所以采样点要翻转。
                let y = top - py as f32 - step * (sy as f32 + 0.5);
                for sx in 0..SUPERSAMPLE {
                    let x = left + px as f32 + step * (sx as f32 + 0.5);
                    if winding(contours, x, y) != 0 {
                        hits += 1;
                    }
                }
            }
            samples[(py * width + px) as usize] = (hits as f32 * 255.0 / total).round() as u8;
        }
    }
    samples
}

/// 非零环绕规则：从采样点向右射线，统计穿过的边。
fn winding(contours: &[Vec<(f32, f32)>], x: f32, y: f32) -> i32 {
    let mut winding = 0;
    for contour in contours {
        for (i, a) in contour.iter().enumerate() {
            let b = &contour[(i + 1) % contour.len()];
            if a.1 <= y {
                if b.1 > y && cross(*a, *b, x, y) > 0.0 {
                    winding += 1;
                }
            } else if b.1 <= y && cross(*a, *b, x, y) < 0.0 {
                winding -= 1;
            }
        }
    }
    winding
}

/// 叉积判采样点在边的哪一侧。
fn cross(a: (f32, f32), b: (f32, f32), x: f32, y: f32) -> f32 {
    (b.0 - a.0) * (y - a.1) - (x - a.0) * (b.1 - a.1)
}

/// 把轮廓的二次/三次贝塞尔按固定段数展平成折线。
struct Flattener {
    scale: f32,
    contours: Vec<Vec<(f32, f32)>>,
    current: Vec<(f32, f32)>,
    start: (f32, f32),
}

impl Flattener {
    fn new(scale: f32) -> Self {
        Self {
            scale,
            contours: Vec::new(),
            current: Vec::new(),
            start: (0.0, 0.0),
        }
    }

    fn scaled(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.scale, y * self.scale)
    }

    fn flush(&mut self) {
        if self.current.len() > 2 {
            self.contours.push(core::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
    }

    fn finish(mut self) -> Vec<Vec<(f32, f32)>> {
        self.flush();
        self.contours
    }
}

impl OutlineBuilder for Flattener {
    fn move_to(&mut self, x: f32, y: f32) {
        self.flush();
        let point = self.scaled(x, y);
        self.start = point;
        self.current.push(point);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.current.push(self.scaled(x, y));
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let from = *self.current.last().unwrap_or(&self.start);
        let control = self.scaled(x1, y1);
        let to = self.scaled(x, y);
        // 二次贝塞尔展平：段数按控制多边形长度估算，最少 4 段。
        let steps = curve_steps(from, control, to);
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let u = 1.0 - t;
            self.current.push((
                u * u * from.0 + 2.0 * u * t * control.0 + t * t * to.0,
                u * u * from.1 + 2.0 * u * t * control.1 + t * t * to.1,
            ));
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let from = *self.current.last().unwrap_or(&self.start);
        let c1 = self.scaled(x1, y1);
        let c2 = self.scaled(x2, y2);
        let to = self.scaled(x, y);
        let steps = curve_steps(from, c1, c2).max(curve_steps(from, c2, to));
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let u = 1.0 - t;
            let (u2, t2) = (u * u, t * t);
            self.current.push((
                u2 * u * from.0 + 3.0 * u2 * t * c1.0 + 3.0 * u * t2 * c2.0 + t2 * t * to.0,
                u2 * u * from.1 + 3.0 * u2 * t * c1.1 + 3.0 * u * t2 * c2.1 + t2 * t * to.1,
            ));
        }
    }

    fn close(&mut self) {
        self.flush();
    }
}

/// 按控制多边形长度选展平段数：每段不超过 1 像素，4..=32 段。
fn curve_steps(a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> u32 {
    let length = (b.0 - a.0).hypot(b.1 - a.1) + (c.0 - b.0).hypot(c.1 - b.1);
    (length.ceil() as u32).clamp(4, 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个矩形轮廓；`clockwise` 决定绕向，用于构造洞。
    fn square(x0: f32, y0: f32, x1: f32, y1: f32, clockwise: bool) -> Vec<(f32, f32)> {
        let mut points = vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
        if clockwise {
            points.reverse();
        }
        points
    }

    #[test]
    fn fully_covered_pixels_reach_full_alpha() {
        let contours = vec![square(0.0, 0.0, 8.0, 8.0, false)];
        let samples = coverage(&contours, 0.0, 8.0, 8, 8);
        assert!(samples.iter().all(|sample| *sample == 255));
    }

    #[test]
    fn pixels_outside_the_outline_stay_empty() {
        // 方块贴着基线（y 0..2），位图顶边在 y=8，所以墨迹落在最下面两行。
        let contours = vec![square(0.0, 0.0, 2.0, 2.0, false)];
        let samples = coverage(&contours, 0.0, 8.0, 8, 8);
        assert_eq!(samples[8 * 6], 255);
        assert_eq!(samples[8 * 7 + 1], 255);
        assert_eq!(samples[0], 0);
        assert_eq!(samples[8 * 6 + 2], 0);
        assert_eq!(samples[8 * 5], 0);
    }

    #[test]
    fn partially_covered_pixels_get_partial_alpha() {
        // 一个只占半像素宽的条带，覆盖率应落在中间值。
        let contours = vec![square(0.0, 0.0, 0.5, 8.0, false)];
        let samples = coverage(&contours, 0.0, 8.0, 1, 8);
        assert!(
            samples.iter().all(|sample| (127..=128).contains(sample)),
            "expected half coverage, got {samples:?}"
        );
    }

    #[test]
    fn reverse_wound_inner_contour_leaves_a_hole() {
        let contours = vec![
            square(0.0, 0.0, 8.0, 8.0, false),
            square(2.0, 2.0, 6.0, 6.0, true),
        ];
        let samples = coverage(&contours, 0.0, 8.0, 8, 8);
        // 外沿一圈满，内圈 4×4 为空。
        assert_eq!(samples[0], 255);
        assert_eq!(samples[8 * 3 + 3], 0);
        assert_eq!(samples[8 * 4 + 4], 0);
        assert_eq!(samples[8 * 7 + 7], 255);
    }

    #[test]
    fn winding_counts_spans_passed_by_a_ray() {
        let contours = vec![square(0.0, 0.0, 4.0, 4.0, false)];
        assert_ne!(winding(&contours, 2.0, 2.0), 0);
        assert_eq!(winding(&contours, 5.0, 2.0), 0);
        assert_eq!(winding(&contours, 2.0, 5.0), 0);
    }

    #[test]
    fn flattening_budget_stays_within_bounds() {
        let still = (0.0, 0.0);
        assert_eq!(curve_steps(still, still, still), 4);
        let far = (0.0, 200.0);
        assert_eq!(curve_steps(still, far, (0.0, 400.0)), 32);
    }

    #[test]
    fn empty_glyph_has_advance_but_no_samples() {
        let glyph = empty(600);
        assert_eq!(glyph.advance, 600);
        assert_eq!((glyph.width, glyph.height), (0, 0));
        assert!(glyph.samples.is_empty());
    }
}
