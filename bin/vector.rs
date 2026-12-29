//! `vector` 子命令：SVG 子集 → MIRX VECTOR。
//!
//! 支持 `<svg>`/`<g>` 的 `fill`、`stroke`、`stroke-width`、`opacity`、
//! `fill-opacity`、`stroke-opacity`、`fill-rule`、`transform` 与
//! `<path>`、`<rect>`、`<line>`、`<circle>`、`<ellipse>`、`<polyline>`、`<polygon>`。

use std::borrow::Cow;
use std::path::Path as FsPath;

use ecsx::scene::{
    FillRule, LineCap, LineJoin, Paint, Path as VectorPath, PathCmd, Scene, SceneOp,
};
use ecsx::types::{Color, Fixed, Point, Rect, Transform};

use crate::{output, parse};

/// 把 SVG 文件转换为 `.mirx` 的 VECTOR 分块。
pub fn run(input: &FsPath, out: &FsPath) -> Result<(), String> {
    let source =
        std::fs::read_to_string(input).map_err(|error| format!("{}: {error}", input.display()))?;
    let scene = parse_svg(&source).map_err(|error| format!("{}: {error}", input.display()))?;
    if scene.ops.is_empty() {
        return Err(format!("{}: no drawable SVG shapes", input.display()));
    }
    let mut document = output::new_document();
    let id = document
        .push_vector_with_flags(&scene, output::FLAGS)
        .map_err(|error| format!("push vector: {error:?}"))?;
    document
        .set_primary(id)
        .map_err(|error| format!("set primary: {error:?}"))?;
    let bytes = output::write_document(&document, out)?;
    println!(
        "{} vector ops from {} → {} ({bytes} bytes)",
        scene.ops.len(),
        input.display(),
        out.display()
    );
    Ok(())
}

#[derive(Clone, Copy, Debug)]
struct Mat {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Mat {
    const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    fn translate(x: f64, y: f64) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: x,
            f: y,
        }
    }

    fn mul(self, other: Self) -> Self {
        Self {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }

    fn is_identity(self) -> bool {
        (self.a - 1.0).abs() < 1e-9
            && self.b.abs() < 1e-9
            && self.c.abs() < 1e-9
            && (self.d - 1.0).abs() < 1e-9
            && self.e.abs() < 1e-9
            && self.f.abs() < 1e-9
    }

    fn to_transform(self) -> Result<Transform, String> {
        if self.is_identity() {
            return Ok(Transform::IDENTITY);
        }
        Ok(Transform {
            m00: parse::fixed_from_f64(self.a)?,
            m01: parse::fixed_from_f64(self.c)?,
            tx: parse::fixed_from_f64(self.e)?,
            m10: parse::fixed_from_f64(self.b)?,
            m11: parse::fixed_from_f64(self.d)?,
            ty: parse::fixed_from_f64(self.f)?,
        })
    }
}

#[derive(Clone)]
struct Style {
    fill: Option<Color>,
    stroke: Option<Color>,
    fill_opacity: f64,
    stroke_opacity: f64,
    stroke_width: f64,
    fill_rule: FillRule,
    transform: Mat,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fill: Some(Color::rgb(0, 0, 0)),
            stroke: None,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            fill_rule: FillRule::NonZero,
            transform: Mat::IDENTITY,
        }
    }
}

struct Frame {
    parent_style: Style,
    close_group: bool,
}

struct Tag {
    name: String,
    attrs: Vec<(String, String)>,
    closing: bool,
    self_closing: bool,
}

fn parse_svg(source: &str) -> Result<Scene, String> {
    let tags = tokenize(source)?;
    let mut ops = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    let mut style = Style::default();
    let mut skip_depth = 0_u32;

    for tag in tags {
        if skip_depth > 0 {
            if tag.closing {
                skip_depth -= 1;
            } else if !tag.self_closing {
                skip_depth += 1;
            }
            continue;
        }
        if tag.closing {
            if let Some(frame) = stack.pop() {
                if frame.close_group {
                    ops.push(SceneOp::GroupEnd);
                }
                style = frame.parent_style;
            }
            continue;
        }
        let name = tag.name.as_str();
        if is_ignored(name) {
            if !tag.self_closing {
                skip_depth = 1;
            }
            continue;
        }
        if name == "svg" || name == "g" {
            let parent = style.clone();
            let (next, opacity) = apply_element_attrs(&parent, &tag.attrs)?;
            let close_group = match opacity {
                Some(value) if value < 1.0 => {
                    ops.push(SceneOp::GroupBegin {
                        transform: None,
                        projective: None,
                        opacity: Some((value * 255.0).round().clamp(0.0, 255.0) as u8),
                        clip: None,
                        mask: None,
                        filter: None,
                        disjoint_hint: false,
                    });
                    true
                }
                _ => false,
            };
            if !tag.self_closing {
                stack.push(Frame {
                    parent_style: parent,
                    close_group,
                });
                style = next;
            }
            continue;
        }
        if is_shape(name) {
            draw_shape(name, &tag.attrs, &style, &mut ops)?;
            if !tag.self_closing {
                stack.push(Frame {
                    parent_style: style.clone(),
                    close_group: false,
                });
            }
            continue;
        }
        if !tag.self_closing {
            stack.push(Frame {
                parent_style: style.clone(),
                close_group: false,
            });
        }
    }
    Ok(Scene::from_ops(ops))
}

fn is_ignored(name: &str) -> bool {
    matches!(
        name,
        "defs"
            | "title"
            | "desc"
            | "metadata"
            | "style"
            | "clippath"
            | "mask"
            | "pattern"
            | "symbol"
            | "lineargradient"
            | "radialgradient"
            | "marker"
            | "script"
            | "filter"
            | "foreignobject"
    )
}

fn is_shape(name: &str) -> bool {
    matches!(
        name,
        "path" | "rect" | "line" | "circle" | "ellipse" | "polyline" | "polygon"
    )
}

fn attr_value(attrs: &[(String, String)], name: &str) -> Option<String> {
    for (key, value) in attrs {
        if key == "style" {
            for decl in value.split(';') {
                if let Some((k, v)) = decl.split_once(':')
                    && k.trim().eq_ignore_ascii_case(name)
                {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

fn apply_element_attrs(
    parent: &Style,
    attrs: &[(String, String)],
) -> Result<(Style, Option<f64>), String> {
    let mut style = parent.clone();
    if let Some(value) = attr_value(attrs, "fill") {
        style.fill = parse_paint(&value)?;
    }
    if let Some(value) = attr_value(attrs, "stroke") {
        style.stroke = parse_paint(&value)?;
    }
    if let Some(value) = attr_value(attrs, "fill-rule") {
        style.fill_rule = if value.trim().eq_ignore_ascii_case("evenodd") {
            FillRule::EvenOdd
        } else {
            FillRule::NonZero
        };
    }
    if let Some(value) = attr_value(attrs, "stroke-width") {
        style.stroke_width = parse::parse_length(&value)?;
    }
    if let Some(value) = attr_value(attrs, "fill-opacity") {
        style.fill_opacity = parse_opacity(&value)?;
    }
    if let Some(value) = attr_value(attrs, "stroke-opacity") {
        style.stroke_opacity = parse_opacity(&value)?;
    }
    if let Some(value) = attr_value(attrs, "transform") {
        style.transform = parent.transform.mul(parse_transform(&value)?);
    }
    let opacity = attr_value(attrs, "opacity")
        .map(|value| parse_opacity(&value))
        .transpose()?;
    Ok((style, opacity))
}

fn parse_opacity(value: &str) -> Result<f64, String> {
    let trimmed = value.trim();
    let parsed = if let Some(percent) = trimmed.strip_suffix('%') {
        parse::parse_f64(percent)? / 100.0
    } else {
        parse::parse_f64(trimmed)?
    };
    Ok(parsed.clamp(0.0, 1.0))
}

fn parse_paint(value: &str) -> Result<Option<Color>, String> {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    if trimmed.eq_ignore_ascii_case("currentcolor") {
        return Ok(Some(Color::rgb(0, 0, 0)));
    }
    if trimmed.to_ascii_lowercase().starts_with("url(") {
        return Err(format!(
            "unsupported paint `{trimmed}` (gradients are not supported)"
        ));
    }
    parse::parse_color(trimmed).map(Some)
}

fn parse_transform(value: &str) -> Result<Mat, String> {
    let mut acc = Mat::IDENTITY;
    let mut rest = value.trim();
    while !rest.is_empty() {
        let open = rest
            .find('(')
            .ok_or_else(|| format!("invalid transform `{value}`"))?;
        let name = rest[..open].trim().to_ascii_lowercase();
        let close = rest[open + 1..]
            .find(')')
            .ok_or_else(|| format!("invalid transform `{value}`"))?;
        let args_text = &rest[open + 1..open + 1 + close];
        let args: Vec<f64> = args_text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.is_empty())
            .map(parse::parse_f64)
            .collect::<Result<_, _>>()?;
        let matrix = match name.as_str() {
            "matrix" if args.len() == 6 => Mat {
                a: args[0],
                b: args[1],
                c: args[2],
                d: args[3],
                e: args[4],
                f: args[5],
            },
            "translate" if args.len() == 1 || args.len() == 2 => {
                Mat::translate(args[0], args.get(1).copied().unwrap_or(0.0))
            }
            "scale" if args.len() == 1 || args.len() == 2 => Mat {
                a: args[0],
                b: 0.0,
                c: 0.0,
                d: args.get(1).copied().unwrap_or(args[0]),
                e: 0.0,
                f: 0.0,
            },
            "rotate" if args.len() == 1 || args.len() == 3 => {
                let rad = args[0].to_radians();
                let rot = Mat {
                    a: rad.cos(),
                    b: rad.sin(),
                    c: -rad.sin(),
                    d: rad.cos(),
                    e: 0.0,
                    f: 0.0,
                };
                if args.len() == 3 {
                    Mat::translate(args[1], args[2])
                        .mul(rot)
                        .mul(Mat::translate(-args[1], -args[2]))
                } else {
                    rot
                }
            }
            "skewx" if args.len() == 1 => Mat {
                a: 1.0,
                b: 0.0,
                c: args[0].to_radians().tan(),
                d: 1.0,
                e: 0.0,
                f: 0.0,
            },
            "skewy" if args.len() == 1 => Mat {
                a: 1.0,
                b: args[0].to_radians().tan(),
                c: 0.0,
                d: 1.0,
                e: 0.0,
                f: 0.0,
            },
            _ => return Err(format!("invalid transform function `{name}`")),
        };
        acc = acc.mul(matrix);
        rest = rest[open + 1 + close + 1..].trim_start();
    }
    Ok(acc)
}

fn attr_number(attrs: &[(String, String)], name: &str, default: f64) -> Result<f64, String> {
    match attr_value(attrs, name) {
        Some(value) => parse::parse_length(&value),
        None => Ok(default),
    }
}

fn fixed(value: f64) -> Result<Fixed, String> {
    parse::fixed_from_f64(value)
}

fn point(x: f64, y: f64) -> Result<Point, String> {
    Ok(Point::new(fixed(x)?, fixed(y)?))
}

fn alpha(color: Color, opacity: f64) -> Color {
    Color::rgba(
        color.r,
        color.g,
        color.b,
        (f64::from(color.a) * opacity).round().clamp(0.0, 255.0) as u8,
    )
}

fn draw_shape(
    name: &str,
    attrs: &[(String, String)],
    parent: &Style,
    ops: &mut Vec<SceneOp>,
) -> Result<(), String> {
    let (style, opacity) = apply_element_attrs(parent, attrs)?;
    let shape_opacity = opacity.unwrap_or(1.0);
    let transform = style.transform.to_transform()?;
    match name {
        "path" => {
            let d = attr_value(attrs, "d").unwrap_or_default();
            let path = parse_path_data(&d)?;
            emit_path(ops, &style, shape_opacity, transform, path)?;
        }
        "rect" => {
            let x = attr_number(attrs, "x", 0.0)?;
            let y = attr_number(attrs, "y", 0.0)?;
            let width = attr_number(attrs, "width", 0.0)?;
            let height = attr_number(attrs, "height", 0.0)?;
            if width <= 0.0 || height <= 0.0 {
                return Ok(());
            }
            let rx = attr_value(attrs, "rx")
                .map(|v| parse::parse_length(&v))
                .transpose()?;
            let ry = attr_value(attrs, "ry")
                .map(|v| parse::parse_length(&v))
                .transpose()?;
            let radius = rx
                .or(ry)
                .unwrap_or(0.0)
                .max(0.0)
                .min(width / 2.0)
                .min(height / 2.0);
            let area = Rect::new(fixed(x)?, fixed(y)?, fixed(width)?, fixed(height)?);
            let radius = fixed(radius)?;
            emit_rect(ops, &style, shape_opacity, transform, area, radius)?;
        }
        "line" => {
            if let Some(stroke) = style.stroke {
                let x1 = attr_number(attrs, "x1", 0.0)?;
                let y1 = attr_number(attrs, "y1", 0.0)?;
                let x2 = attr_number(attrs, "x2", 0.0)?;
                let y2 = attr_number(attrs, "y2", 0.0)?;
                let width = attr_number(attrs, "stroke-width", style.stroke_width)?;
                if width > 0.0 {
                    ops.push(SceneOp::Line {
                        p1: point(x1, y1)?,
                        p2: point(x2, y2)?,
                        transform,
                        color: alpha(stroke, style.stroke_opacity * shape_opacity),
                        width: fixed(width)?,
                        opa: 255,
                    });
                }
            }
        }
        "circle" => {
            let cx = attr_number(attrs, "cx", 0.0)?;
            let cy = attr_number(attrs, "cy", 0.0)?;
            let r = attr_number(attrs, "r", 0.0)?;
            if r > 0.0 {
                let path = ellipse_path(cx, cy, r, r)?;
                emit_path(ops, &style, shape_opacity, transform, path)?;
            }
        }
        "ellipse" => {
            let cx = attr_number(attrs, "cx", 0.0)?;
            let cy = attr_number(attrs, "cy", 0.0)?;
            let rx = attr_number(attrs, "rx", 0.0)?;
            let ry = attr_number(attrs, "ry", 0.0)?;
            if rx > 0.0 && ry > 0.0 {
                let path = ellipse_path(cx, cy, rx, ry)?;
                emit_path(ops, &style, shape_opacity, transform, path)?;
            }
        }
        "polyline" | "polygon" => {
            let points = attr_value(attrs, "points").unwrap_or_default();
            let nums: Vec<f64> = points
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|part| !part.is_empty())
                .map(parse::parse_f64)
                .collect::<Result<_, _>>()?;
            if nums.len() >= 4 {
                let mut cmds = Vec::with_capacity(nums.len());
                for pair in nums.as_chunks::<2>().0 {
                    let p = point(pair[0], pair[1])?;
                    if cmds.is_empty() {
                        cmds.push(PathCmd::MoveTo(p));
                    } else {
                        cmds.push(PathCmd::LineTo(p));
                    }
                }
                if name == "polygon" {
                    cmds.push(PathCmd::Close);
                }
                let path = VectorPath::from_cmds(cmds);
                emit_path(ops, &style, shape_opacity, transform, path)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn emit_rect(
    ops: &mut Vec<SceneOp>,
    style: &Style,
    opacity: f64,
    transform: Transform,
    area: Rect,
    radius: Fixed,
) -> Result<(), String> {
    if let Some(fill) = style.fill {
        ops.push(SceneOp::FillRect {
            area,
            transform,
            quad: None,
            color: alpha(fill, style.fill_opacity * opacity),
            radius,
            opa: 255,
        });
    }
    if let Some(stroke) = style.stroke
        && style.stroke_width > 0.0
    {
        ops.push(SceneOp::Border {
            area,
            transform,
            quad: None,
            color: alpha(stroke, style.stroke_opacity * opacity),
            width: fixed(style.stroke_width)?,
            radius,
            opa: 255,
        });
    }
    Ok(())
}

fn emit_path(
    ops: &mut Vec<SceneOp>,
    style: &Style,
    opacity: f64,
    transform: Transform,
    path: VectorPath,
) -> Result<(), String> {
    if path.cmds.is_empty() {
        return Ok(());
    }
    if let Some(fill) = style.fill {
        ops.push(SceneOp::FillPath {
            path: path.clone(),
            transform,
            paint: Paint::Color(alpha(fill, style.fill_opacity * opacity)),
            opa: 255,
            fill_rule: style.fill_rule,
        });
    }
    if let Some(stroke) = style.stroke
        && style.stroke_width > 0.0
    {
        ops.push(SceneOp::StrokePath {
            path,
            transform,
            paint: Paint::Color(alpha(stroke, style.stroke_opacity * opacity)),
            width: fixed(style.stroke_width)?,
            opa: 255,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Miter,
            miter_limit: Fixed::from_int(4),
            dash: Cow::Borrowed(&[]),
        });
    }
    Ok(())
}

fn ellipse_path(cx: f64, cy: f64, rx: f64, ry: f64) -> Result<VectorPath, String> {
    const K: f64 = 0.552_284_749_830_793_6;
    let cmds = vec![
        PathCmd::MoveTo(point(cx + rx, cy)?),
        PathCmd::CubicTo {
            ctrl1: point(cx + rx, cy + ry * K)?,
            ctrl2: point(cx + rx * K, cy + ry)?,
            end: point(cx, cy + ry)?,
        },
        PathCmd::CubicTo {
            ctrl1: point(cx - rx * K, cy + ry)?,
            ctrl2: point(cx - rx, cy + ry * K)?,
            end: point(cx - rx, cy)?,
        },
        PathCmd::CubicTo {
            ctrl1: point(cx - rx, cy - ry * K)?,
            ctrl2: point(cx - rx * K, cy - ry)?,
            end: point(cx, cy - ry)?,
        },
        PathCmd::CubicTo {
            ctrl1: point(cx + rx * K, cy - ry)?,
            ctrl2: point(cx + rx, cy - ry * K)?,
            end: point(cx + rx, cy)?,
        },
        PathCmd::Close,
    ];
    Ok(VectorPath::from_cmds(cmds))
}

struct SvgLexer<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> SvgLexer<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, pos: 0 }
    }

    fn at_end(&mut self) -> bool {
        self.skip_ws();
        self.pos >= self.text.len()
    }

    fn skip_ws(&mut self) {
        let bytes = self.text.as_bytes();
        while self.pos < bytes.len()
            && (bytes[self.pos].is_ascii_whitespace() || bytes[self.pos] == b',')
        {
            self.pos += 1;
        }
    }

    fn try_cmd(&mut self) -> Option<char> {
        self.skip_ws();
        let bytes = self.text.as_bytes();
        if self.pos < bytes.len() && bytes[self.pos].is_ascii_alphabetic() {
            let c = bytes[self.pos] as char;
            self.pos += 1;
            Some(c)
        } else {
            None
        }
    }

    fn num(&mut self) -> Result<f64, String> {
        self.skip_ws();
        let bytes = self.text.as_bytes();
        let start = self.pos;
        let mut i = start;
        if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
            i += 1;
        }
        let int_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let had_int = i > int_start;
        let mut had_frac = false;
        if i < bytes.len() && bytes[i] == b'.' {
            i += 1;
            let frac_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            had_frac = i > frac_start;
        }
        if !had_int && !had_frac {
            return Err(format!("expected number at offset {start}"));
        }
        if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
            i += 1;
            if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
                i += 1;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        let slice = &self.text[start..i];
        self.pos = i;
        slice
            .parse::<f64>()
            .map_err(|_| format!("invalid number `{slice}`"))
    }

    fn flag(&mut self) -> Result<bool, String> {
        self.skip_ws();
        let bytes = self.text.as_bytes();
        if self.pos < bytes.len() && (bytes[self.pos] == b'0' || bytes[self.pos] == b'1') {
            let value = bytes[self.pos] == b'1';
            self.pos += 1;
            Ok(value)
        } else {
            Err(format!("expected arc flag at offset {}", self.pos))
        }
    }
}

fn parse_path_data(data: &str) -> Result<VectorPath, String> {
    let mut lex = SvgLexer::new(data);
    let mut cmds = Vec::new();
    let mut cur_x = 0.0_f64;
    let mut cur_y = 0.0_f64;
    let mut sub_x = 0.0_f64;
    let mut sub_y = 0.0_f64;
    let mut prev_cmd: Option<char> = None;
    let mut last_was_close = false;
    let mut prev_cubic_ctrl: Option<(f64, f64)> = None;
    let mut prev_quad_ctrl: Option<(f64, f64)> = None;

    loop {
        if lex.at_end() {
            break;
        }
        let next = lex.try_cmd();
        let cmd = match (next, prev_cmd) {
            (Some(c), _) => {
                last_was_close = false;
                c
            }
            (None, Some(prev)) => {
                if last_was_close {
                    return Err("number after Z is not allowed".into());
                }
                match prev {
                    'M' => 'L',
                    'm' => 'l',
                    other => other,
                }
            }
            (None, None) => return Err("expected SVG path command".into()),
        };
        prev_cmd = Some(cmd);
        let last_cubic = prev_cubic_ctrl;
        let last_quad = prev_quad_ctrl;
        prev_cubic_ctrl = None;
        prev_quad_ctrl = None;

        match cmd {
            'M' | 'm' => {
                let x = lex.num()?;
                let y = lex.num()?;
                if cmd == 'm' {
                    cur_x += x;
                    cur_y += y;
                } else {
                    cur_x = x;
                    cur_y = y;
                }
                sub_x = cur_x;
                sub_y = cur_y;
                cmds.push(PathCmd::MoveTo(point(cur_x, cur_y)?));
            }
            'L' | 'l' => {
                let x = lex.num()?;
                let y = lex.num()?;
                if cmd == 'l' {
                    cur_x += x;
                    cur_y += y;
                } else {
                    cur_x = x;
                    cur_y = y;
                }
                cmds.push(PathCmd::LineTo(point(cur_x, cur_y)?));
            }
            'H' | 'h' => {
                let x = lex.num()?;
                if cmd == 'h' {
                    cur_x += x;
                } else {
                    cur_x = x;
                }
                cmds.push(PathCmd::LineTo(point(cur_x, cur_y)?));
            }
            'V' | 'v' => {
                let y = lex.num()?;
                if cmd == 'v' {
                    cur_y += y;
                } else {
                    cur_y = y;
                }
                cmds.push(PathCmd::LineTo(point(cur_x, cur_y)?));
            }
            'Q' | 'q' => {
                let cx = lex.num()?;
                let cy = lex.num()?;
                let x = lex.num()?;
                let y = lex.num()?;
                let (ctrl_x, ctrl_y, end_x, end_y) = if cmd == 'q' {
                    (cur_x + cx, cur_y + cy, cur_x + x, cur_y + y)
                } else {
                    (cx, cy, x, y)
                };
                cur_x = end_x;
                cur_y = end_y;
                prev_quad_ctrl = Some((ctrl_x, ctrl_y));
                cmds.push(PathCmd::QuadTo {
                    ctrl: point(ctrl_x, ctrl_y)?,
                    end: point(end_x, end_y)?,
                });
            }
            'T' | 't' => {
                let x = lex.num()?;
                let y = lex.num()?;
                let (end_x, end_y) = if cmd == 't' {
                    (cur_x + x, cur_y + y)
                } else {
                    (x, y)
                };
                let (ctrl_x, ctrl_y) = match last_quad {
                    Some((px, py)) => (2.0 * cur_x - px, 2.0 * cur_y - py),
                    None => (cur_x, cur_y),
                };
                cur_x = end_x;
                cur_y = end_y;
                prev_quad_ctrl = Some((ctrl_x, ctrl_y));
                cmds.push(PathCmd::QuadTo {
                    ctrl: point(ctrl_x, ctrl_y)?,
                    end: point(end_x, end_y)?,
                });
            }
            'C' | 'c' => {
                let c1x = lex.num()?;
                let c1y = lex.num()?;
                let c2x = lex.num()?;
                let c2y = lex.num()?;
                let x = lex.num()?;
                let y = lex.num()?;
                let (c1x, c1y, c2x, c2y, ex, ey) = if cmd == 'c' {
                    (
                        cur_x + c1x,
                        cur_y + c1y,
                        cur_x + c2x,
                        cur_y + c2y,
                        cur_x + x,
                        cur_y + y,
                    )
                } else {
                    (c1x, c1y, c2x, c2y, x, y)
                };
                cur_x = ex;
                cur_y = ey;
                prev_cubic_ctrl = Some((c2x, c2y));
                cmds.push(PathCmd::CubicTo {
                    ctrl1: point(c1x, c1y)?,
                    ctrl2: point(c2x, c2y)?,
                    end: point(ex, ey)?,
                });
            }
            'S' | 's' => {
                let c2x = lex.num()?;
                let c2y = lex.num()?;
                let x = lex.num()?;
                let y = lex.num()?;
                let (c1x, c1y) = match last_cubic {
                    Some((px, py)) => (2.0 * cur_x - px, 2.0 * cur_y - py),
                    None => (cur_x, cur_y),
                };
                let (c2x, c2y, ex, ey) = if cmd == 's' {
                    (cur_x + c2x, cur_y + c2y, cur_x + x, cur_y + y)
                } else {
                    (c2x, c2y, x, y)
                };
                cur_x = ex;
                cur_y = ey;
                prev_cubic_ctrl = Some((c2x, c2y));
                cmds.push(PathCmd::CubicTo {
                    ctrl1: point(c1x, c1y)?,
                    ctrl2: point(c2x, c2y)?,
                    end: point(ex, ey)?,
                });
            }
            'A' | 'a' => {
                let rx = lex.num()?;
                let ry = lex.num()?;
                let phi = lex.num()?;
                let large = lex.flag()?;
                let sweep = lex.flag()?;
                let x = lex.num()?;
                let y = lex.num()?;
                let (end_x, end_y) = if cmd == 'a' {
                    (cur_x + x, cur_y + y)
                } else {
                    (x, y)
                };
                emit_arc(
                    &mut cmds, cur_x, cur_y, end_x, end_y, rx, ry, phi, large, sweep,
                )?;
                cur_x = end_x;
                cur_y = end_y;
            }
            'Z' | 'z' => {
                cmds.push(PathCmd::Close);
                cur_x = sub_x;
                cur_y = sub_y;
                last_was_close = true;
            }
            other => return Err(format!("unsupported SVG path command `{other}`")),
        }
    }
    Ok(VectorPath::from_cmds(cmds))
}

#[allow(clippy::too_many_arguments)]
fn emit_arc(
    cmds: &mut Vec<PathCmd>,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    mut rx: f64,
    mut ry: f64,
    phi_deg: f64,
    large: bool,
    sweep: bool,
) -> Result<(), String> {
    rx = rx.abs();
    ry = ry.abs();
    if rx < 1e-9 || ry < 1e-9 || ((x1 - x2).abs() < 1e-9 && (y1 - y2).abs() < 1e-9) {
        cmds.push(PathCmd::LineTo(point(x2, y2)?));
        return Ok(());
    }
    let phi = phi_deg.to_radians();
    let (cos_p, sin_p) = (phi.cos(), phi.sin());
    let dx = (x1 - x2) * 0.5;
    let dy = (y1 - y2) * 0.5;
    let x1p = cos_p * dx + sin_p * dy;
    let y1p = -sin_p * dx + cos_p * dy;
    let mut lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let scale = lambda.sqrt();
        rx *= scale;
        ry *= scale;
        lambda = 1.0;
    }
    let num = (1.0 - lambda).max(0.0) * rx * rx * ry * ry;
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut coef = if den > 0.0 { (num / den).sqrt() } else { 0.0 };
    if large == sweep {
        coef = -coef;
    }
    let cxp = coef * rx * y1p / ry;
    let cyp = -coef * ry * x1p / rx;
    let cx = cos_p * cxp - sin_p * cyp + (x1 + x2) * 0.5;
    let cy = sin_p * cxp + cos_p * cyp + (y1 + y2) * 0.5;
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| -> f64 {
        let n = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
        let mut a = ((ux * vx + uy * vy) / n).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            a = -a;
        }
        a
    };
    let theta1 = angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut delta = angle(
        (x1p - cxp) / rx,
        (y1p - cyp) / ry,
        (-x1p - cxp) / rx,
        (-y1p - cyp) / ry,
    );
    if !sweep && delta > 0.0 {
        delta -= core::f64::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += core::f64::consts::TAU;
    }
    let segments = ((delta.abs() / core::f64::consts::FRAC_PI_2).ceil() as usize).max(1);
    let step = delta / segments as f64;
    let k = (4.0 / 3.0) * (step / 4.0).tan();
    let mut a = theta1;
    for _ in 0..segments {
        let next = a + step;
        let (sa, ca) = a.sin_cos();
        let (sb, cb) = next.sin_cos();
        let map = |ux: f64, uy: f64| -> (f64, f64) {
            let px = ux * rx;
            let py = uy * ry;
            (cos_p * px - sin_p * py + cx, sin_p * px + cos_p * py + cy)
        };
        let p1 = map(ca - k * sa, sa + k * ca);
        let p2 = map(cb + k * sb, sb - k * cb);
        let p3 = map(cb, sb);
        cmds.push(PathCmd::CubicTo {
            ctrl1: point(p1.0, p1.1)?,
            ctrl2: point(p2.0, p2.1)?,
            end: point(p3.0, p3.1)?,
        });
        a = next;
    }
    Ok(())
}

fn tokenize(source: &str) -> Result<Vec<Tag>, String> {
    let bytes = source.as_bytes();
    let mut tags = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let Some(open_rel) = bytes[pos..].iter().position(|&b| b == b'<') else {
            break;
        };
        let start = pos + open_rel;
        let rest = &source[start..];
        if let Some(after) = rest.strip_prefix("<!--") {
            let end = after
                .find("-->")
                .ok_or_else(|| "unterminated XML comment".to_string())?;
            pos = start + 4 + end + 3;
            continue;
        }
        if let Some(after) = rest.strip_prefix("<?") {
            let end = after
                .find("?>")
                .ok_or_else(|| "unterminated XML declaration".to_string())?;
            pos = start + 2 + end + 2;
            continue;
        }
        if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let end = after
                .find("]]>")
                .ok_or_else(|| "unterminated CDATA".to_string())?;
            pos = start + 9 + end + 3;
            continue;
        }
        if let Some(after) = rest.strip_prefix("<!") {
            let end = after
                .find('>')
                .ok_or_else(|| "unterminated XML declaration".to_string())?;
            pos = start + 2 + end + 1;
            continue;
        }
        let mut i = start + 1;
        let mut quote: Option<u8> = None;
        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                break;
            }
            i += 1;
        }
        if i >= bytes.len() {
            return Err("unterminated XML tag".into());
        }
        let inner = &source[start + 1..i];
        pos = i + 1;
        let mut inner = inner.trim();
        let closing = inner.starts_with('/');
        if closing {
            inner = inner[1..].trim_start();
        }
        let self_closing = inner.ends_with('/');
        if self_closing {
            inner = inner[..inner.len() - 1].trim_end();
        }
        let name_end = inner
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .map(|(index, _)| index)
            .unwrap_or(inner.len());
        let name = inner[..name_end].to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        let attrs = parse_attrs(inner[name_end..].trim_start())?;
        tags.push(Tag {
            name,
            attrs,
            closing,
            self_closing,
        });
    }
    Ok(tags)
}

fn parse_attrs(source: &str) -> Result<Vec<(String, String)>, String> {
    let bytes = source.as_bytes();
    let mut attrs = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let name_start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'=' {
            pos += 1;
        }
        if name_start == pos {
            break;
        }
        let name = source[name_start..pos].to_ascii_lowercase();
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let value = if pos < bytes.len() && bytes[pos] == b'=' {
            pos += 1;
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos < bytes.len() && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
                let quote = bytes[pos];
                pos += 1;
                let start = pos;
                while pos < bytes.len() && bytes[pos] != quote {
                    pos += 1;
                }
                let value = decode_entities(&source[start..pos]);
                if pos < bytes.len() {
                    pos += 1;
                }
                value
            } else {
                let start = pos;
                while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
                    pos += 1;
                }
                decode_entities(&source[start..pos])
            }
        } else {
            String::new()
        };
        if !name.is_empty() {
            attrs.push((name, value));
        }
    }
    Ok(attrs)
}

fn decode_numeric_entity(entity: &str) -> Option<char> {
    if let Some(hex) = entity.strip_prefix("#x") {
        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
    } else if let Some(decimal) = entity.strip_prefix('#') {
        decimal.parse::<u32>().ok().and_then(char::from_u32)
    } else {
        None
    }
}

fn decode_entities(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos + 1..];
        if let Some(end) = rest.find(';') {
            let entity = &rest[..end];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => decode_numeric_entity(entity),
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &rest[end + 1..];
                continue;
            }
        }
        out.push('&');
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rect_path_circle_and_groups() {
        let svg = r##"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg">
  <rect x="1" y="2" width="10" height="5" rx="2" fill="#ff0000"/>
  <path d="M 0 0 L 5 0 L 5 5 Z" fill="none" stroke="#00ff00" stroke-width="2"/>
  <g opacity="0.5" transform="translate(10 20)">
    <circle cx="0" cy="0" r="3" fill="blue"/>
    <line x1="0" y1="0" x2="9" y2="9" stroke="black" stroke-width="1"/>
  </g>
</svg>"##;
        let scene = parse_svg(svg).unwrap();
        assert!(
            scene
                .ops
                .iter()
                .any(|op| matches!(op, SceneOp::FillRect { .. }))
        );
        assert!(
            scene
                .ops
                .iter()
                .any(|op| matches!(op, SceneOp::StrokePath { .. }))
        );
        assert!(scene.ops.iter().any(|op| matches!(
            op,
            SceneOp::GroupBegin {
                opacity: Some(128),
                ..
            }
        )));
        assert!(scene.ops.iter().any(|op| matches!(op, SceneOp::GroupEnd)));
        assert!(
            scene
                .ops
                .iter()
                .any(|op| matches!(op, SceneOp::Line { .. }))
        );
    }

    #[test]
    fn path_parser_handles_relative_and_arc_commands() {
        let path = parse_path_data("M 10 10 l 5 0 v 5 h -5 z M 0 0 A 5 5 0 0 1 10 0").unwrap();
        assert!(
            path.cmds
                .iter()
                .any(|c| matches!(c, PathCmd::CubicTo { .. }))
        );
        assert!(matches!(path.cmds.last(), Some(PathCmd::CubicTo { .. })));
    }

    #[test]
    fn writes_vector_chunk() {
        let dir = std::env::temp_dir();
        let src = dir.join(format!("ecsui-tool-vec-{}.svg", std::process::id()));
        let out = dir.join(format!("ecsui-tool-vec-{}.mirx", std::process::id()));
        std::fs::write(
            &src,
            "<svg><rect width=\"4\" height=\"3\" fill=\"#112233\"/></svg>",
        )
        .unwrap();
        run(&src, &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&out);
        let document = ecsx::Document::open(&bytes).unwrap();
        let scene = document.chunks().next().unwrap().decode_vector().unwrap();
        assert_eq!(scene.ops.len(), 1);
    }
}
