use alloc::string::String;
use alloc::vec::Vec;

use crate::crc32;
use crate::path::{Path, PathCmd};
use crate::scene::header::VectorChunkHeader;
use crate::scene::op::{
    CompositeMode, FillRule, GlyphPlacement, GlyphPose, LineCap, LineJoin, ResourceRef, Scene,
    SceneOp,
};
use crate::scene::paint::{
    GradientStop, GradientUnits, LinearGradient, Paint, RadialGradient, SpreadMode,
};
use crate::types::{Color, Fixed, Fixed64, Point, Rect, Transform, Transform3D};

mod encoder;
mod preflight;

pub use encoder::VectorEncodeError;
pub use preflight::VectorReadError;

/// 操作体结束标记。
const TAG_EOF: u8 = 0x00;
/// 分组开始操作标签。
const TAG_GROUP_BEGIN: u8 = 0x01;
/// 分组结束操作标签。
const TAG_GROUP_END: u8 = 0x02;
/// 填充路径操作标签。
const TAG_FILL_PATH: u8 = 0x03;
/// 填充矩形操作标签。
const TAG_FILL_RECT: u8 = 0x04;
/// 边框操作标签。
const TAG_BORDER: u8 = 0x05;
/// 直线操作标签。
const TAG_LINE: u8 = 0x07;
/// 圆弧操作标签。
const TAG_ARC: u8 = 0x08;
/// 贴图绘制操作标签。
const TAG_BLIT: u8 = 0x09;
/// 描边路径操作标签。
const TAG_STROKE_PATH: u8 = 0x0A;
/// 压入裁剪区操作标签。
const TAG_PUSH_CLIP: u8 = 0x0B;
/// 弹出裁剪区操作标签。
const TAG_POP_CLIP: u8 = 0x0C;
/// 字形运行操作标签。
const TAG_GLYPH_RUN: u8 = 0x0D;
/// 带朝向字形运行操作标签。
const TAG_POSED_GLYPH_RUN: u8 = 0x0E;

/// 字段位标志：操作后附有 2D 仿射变换。
const FIELD_TRANSFORM: u8 = 1 << 0;
/// 字段位标志：操作带有四边形。
const FIELD_QUAD: u8 = 1 << 1;
/// 字段位标志：操作带有圆角半径。
const FIELD_RADIUS: u8 = 1 << 2;
/// 字段位标志：操作带有独立不透明度字节。
const FIELD_ALPHA: u8 = 1 << 3;
/// 字段位标志：操作带有合成模式字节。
const FIELD_COMPOSITE: u8 = 1 << 4;

/// 分组位标志：带有 2D 仿射变换。
const SLOT_TRANSFORM: u32 = 1 << 0;
/// 分组位标志：带有不透明度字节。
const SLOT_OPACITY: u32 = 1 << 1;
/// 分组位标志：带有裁剪资源引用。
const SLOT_CLIP: u32 = 1 << 2;
/// 分组位标志：带有蒙版资源引用。
const SLOT_MASK: u32 = 1 << 3;
/// 分组位标志：带有滤镜资源引用。
const SLOT_FILTER: u32 = 1 << 4;
/// 分组位标志：子操作互不相交的提示。
const SLOT_DISJOINT_HINT: u32 = 1 << 5;
/// 分组位标志：带有 3D 透视变换。
const SLOT_PROJECTIVE: u32 = 1 << 6;

/// 资源引用类型：资源索引。
const RES_KIND_INDEX: u8 = 0;
/// 资源引用类型：令牌字符串。
const RES_KIND_TOKEN: u8 = 1;
/// 资源引用类型：内联路径。
const RES_KIND_INLINE: u8 = 2;

/// 填充规则取值：奇偶填充。
const FILL_RULE_EVEN_ODD: u8 = 0;
/// 填充规则取值：非零环绕填充。
const FILL_RULE_NON_ZERO: u8 = 1;

/// 合成模式取值：`SourceOver`。
const COMPOSITE_SOURCE_OVER: u8 = 0;
/// 合成模式取值：`Add`。
const COMPOSITE_ADD: u8 = 1;
/// 合成模式取值：`Screen`。
const COMPOSITE_SCREEN: u8 = 2;
/// 合成模式取值：`Multiply`。
const COMPOSITE_MULTIPLY: u8 = 3;
/// 合成模式取值：`Darken`。
const COMPOSITE_DARKEN: u8 = 4;
/// 合成模式取值：`Lighten`。
const COMPOSITE_LIGHTEN: u8 = 5;
/// 合成模式取值：`Difference`。
const COMPOSITE_DIFFERENCE: u8 = 6;

/// 线帽取值：平头。
const LINE_CAP_BUTT: u8 = 0;
/// 线帽取值：圆头。
const LINE_CAP_ROUND: u8 = 1;
/// 线帽取值：方头。
const LINE_CAP_SQUARE: u8 = 2;

/// 线连接取值：尖角。
const LINE_JOIN_MITER: u8 = 0;
/// 线连接取值：圆角。
const LINE_JOIN_ROUND: u8 = 1;
/// 线连接取值：斜切。
const LINE_JOIN_BEVEL: u8 = 2;

/// 把线帽样式编码为线格式中的线帽字节。
///
/// # 参数
/// - `c`: 要编码的线帽样式
///
/// # 返回值
/// `LINE_CAP_BUTT`、`LINE_CAP_ROUND` 或 `LINE_CAP_SQUARE`
fn line_cap_to_u8(c: LineCap) -> u8 {
    match c {
        LineCap::Butt => LINE_CAP_BUTT,
        LineCap::Round => LINE_CAP_ROUND,
        LineCap::Square => LINE_CAP_SQUARE,
    }
}

/// 从线格式字节解码线帽样式。
///
/// # 参数
/// - `v`: 线帽字节
///
/// # 返回值
/// 对应的 `LineCap` 变体
///
/// # 错误
/// 取值未知时返回 `CodecError::BadComposite`
fn line_cap_from_u8(v: u8) -> Result<LineCap, CodecError> {
    match v {
        LINE_CAP_BUTT => Ok(LineCap::Butt),
        LINE_CAP_ROUND => Ok(LineCap::Round),
        LINE_CAP_SQUARE => Ok(LineCap::Square),
        other => Err(CodecError::BadComposite(other)),
    }
}

/// 把线连接样式编码为线格式中的线连接字节。
///
/// # 参数
/// - `j`: 要编码的线连接样式
///
/// # 返回值
/// `LINE_JOIN_MITER`、`LINE_JOIN_ROUND` 或 `LINE_JOIN_BEVEL`
fn line_join_to_u8(j: LineJoin) -> u8 {
    match j {
        LineJoin::Miter => LINE_JOIN_MITER,
        LineJoin::Round => LINE_JOIN_ROUND,
        LineJoin::Bevel => LINE_JOIN_BEVEL,
    }
}

/// 从线格式字节解码线连接样式。
///
/// # 参数
/// - `v`: 线连接字节
///
/// # 返回值
/// 对应的 `LineJoin` 变体
///
/// # 错误
/// 取值未知时返回 `CodecError::BadComposite`
fn line_join_from_u8(v: u8) -> Result<LineJoin, CodecError> {
    match v {
        LINE_JOIN_MITER => Ok(LineJoin::Miter),
        LINE_JOIN_ROUND => Ok(LineJoin::Round),
        LINE_JOIN_BEVEL => Ok(LineJoin::Bevel),
        other => Err(CodecError::BadComposite(other)),
    }
}

/// 当前 VECTOR 载荷格式版本号。
const VERSION: u8 = 1;
/// 头部缩放字节默认值，解码时要求恰好为 `8`。
const DEFAULT_SCALE: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecError {
    UnexpectedEof,
    BadMagic,
    UnknownVersion(u8),
    UnknownTag(u8),
    CrcMismatch { expected: u32, actual: u32 },
    BadFillRule(u8),
    BadResourceKind(u8),
    BadUtf8,
    UnbalancedGroup,
    BadSkipOffset,
    UnsupportedScale(u8),
    UnknownFlags(u8),
    BadComposite(u8),
    InvalidGradientStops,
    InvalidPpem,
    InvalidGlyphDirection,
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    /// 基于字节切片创建读取器，游标初始为 0。
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    /// 从当前位置读取 `n` 字节并推进游标。
    ///
    /// # 参数
    /// - `n`: 要读取的字节数
    ///
    /// # 错误
    /// 长度加法溢出或剩余字节不足时返回 `CodecError::UnexpectedEof`
    fn take(&mut self, n: usize) -> Result<&'a [u8], CodecError> {
        let end = self.pos.checked_add(n).ok_or(CodecError::UnexpectedEof)?;
        if end > self.buf.len() {
            return Err(CodecError::UnexpectedEof);
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    /// 读取一个字节。
    ///
    /// # 错误
    /// 剩余字节不足时返回 `CodecError::UnexpectedEof`
    fn u8(&mut self) -> Result<u8, CodecError> {
        Ok(self.take(1)?[0])
    }

    /// 读取一个小端 `u32`。
    ///
    /// # 错误
    /// 剩余字节不足 4 个时返回 `CodecError::UnexpectedEof`
    fn u32(&mut self) -> Result<u32, CodecError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// 读取一个小端 `u16`。
    ///
    /// # 错误
    /// 剩余字节不足 2 个时返回 `CodecError::UnexpectedEof`
    fn u16(&mut self) -> Result<u16, CodecError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    /// 读取 LEB128 风格的变长 `u32`。
    ///
    /// # 错误
    /// 读越尾部或变长编码超过 32 位时返回 `CodecError::UnexpectedEof`
    fn varuint(&mut self) -> Result<u32, CodecError> {
        let mut value: u32 = 0;
        let mut shift = 0;
        loop {
            let byte = self.u8()?;
            value |= ((byte & 0x7F) as u32) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
            if shift >= 32 {
                return Err(CodecError::UnexpectedEof);
            }
        }
    }

    /// 读取一个小端 `Fixed` 定点数。
    ///
    /// # 错误
    /// 剩余字节不足 4 个时返回 `CodecError::UnexpectedEof`
    fn fixed(&mut self) -> Result<Fixed, CodecError> {
        let b = self.take(4)?;
        Ok(Fixed::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// 读取一个小端 `Fixed64` 定点数。
    ///
    /// # 错误
    /// 剩余字节不足 8 个时返回 `CodecError::UnexpectedEof`
    fn fixed64(&mut self) -> Result<Fixed64, CodecError> {
        let b = self.take(8)?;
        Ok(Fixed64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    /// 读取两个 `Fixed` 组成的点。
    ///
    /// # 错误
    /// 读取越界时返回 `CodecError::UnexpectedEof`
    fn point(&mut self) -> Result<Point, CodecError> {
        Ok(Point {
            x: self.fixed()?,
            y: self.fixed()?,
        })
    }

    /// 读取四个 `Fixed` 组成的矩形。
    ///
    /// # 错误
    /// 读取越界时返回 `CodecError::UnexpectedEof`
    fn rect(&mut self) -> Result<Rect, CodecError> {
        Ok(Rect {
            x: self.fixed()?,
            y: self.fixed()?,
            w: self.fixed()?,
            h: self.fixed()?,
        })
    }

    /// 读取 RGBA 四字节颜色。
    ///
    /// # 错误
    /// 剩余字节不足 4 个时返回 `CodecError::UnexpectedEof`
    fn color(&mut self) -> Result<Color, CodecError> {
        let b = self.take(4)?;
        Ok(Color {
            r: b[0],
            g: b[1],
            b: b[2],
            a: b[3],
        })
    }

    /// 读取六个 `Fixed` 组成的 2D 仿射变换。
    ///
    /// # 错误
    /// 读取越界时返回 `CodecError::UnexpectedEof`
    fn transform(&mut self) -> Result<Transform, CodecError> {
        Ok(Transform {
            m00: self.fixed()?,
            m01: self.fixed()?,
            tx: self.fixed()?,
            m10: self.fixed()?,
            m11: self.fixed()?,
            ty: self.fixed()?,
        })
    }

    /// 读取九个 `Fixed64` 组成的 3D 变换。
    ///
    /// # 错误
    /// 读取越界时返回 `CodecError::UnexpectedEof`
    fn transform_3d(&mut self) -> Result<Transform3D, CodecError> {
        Ok(Transform3D {
            m00: self.fixed64()?,
            m01: self.fixed64()?,
            m02: self.fixed64()?,
            m10: self.fixed64()?,
            m11: self.fixed64()?,
            m12: self.fixed64()?,
            m20: self.fixed64()?,
            m21: self.fixed64()?,
            m22: self.fixed64()?,
        })
    }

    /// 读取四个点组成的四边形。
    ///
    /// # 错误
    /// 读取越界时返回 `CodecError::UnexpectedEof`
    fn quad(&mut self) -> Result<[Point; 4], CodecError> {
        Ok([self.point()?, self.point()?, self.point()?, self.point()?])
    }
}

trait DecodeAllocator {
    type Error: From<CodecError>;

    /// 为 `values` 预留至少 `additional` 个元素的容量。
    ///
    /// # 参数
    /// - `values`: 待扩容的向量
    /// - `additional`: 需要新增的元素个数
    ///
    /// # 错误
    /// 分配失败时返回实现定义的错误
    fn reserve<T>(&mut self, values: &mut Vec<T>, additional: usize) -> Result<(), Self::Error>;
    /// 复制非空字符串到拥有所有权的 `String`。
    ///
    /// # 参数
    /// - `value`: 待复制的字符串切片
    ///
    /// # 错误
    /// 分配失败时返回实现定义的错误
    fn copy_string(&mut self, value: &str) -> Result<String, Self::Error>;
}

struct LegacyDecodeAllocator;

impl DecodeAllocator for LegacyDecodeAllocator {
    type Error = CodecError;

    /// 直接调用 `reserve_exact` 预留容量，不做分配失败检查。
    fn reserve<T>(&mut self, values: &mut Vec<T>, additional: usize) -> Result<(), Self::Error> {
        values.reserve_exact(additional);
        Ok(())
    }

    /// 以 `String::from` 复制字符串。
    fn copy_string(&mut self, value: &str) -> Result<String, Self::Error> {
        Ok(String::from(value))
    }
}

struct CheckedDecodeAllocator;

impl DecodeAllocator for CheckedDecodeAllocator {
    type Error = VectorReadError;

    /// 使用 `try_reserve_exact` 预留容量，失败转换为 `VectorReadError::AllocationFailed`。
    fn reserve<T>(&mut self, values: &mut Vec<T>, additional: usize) -> Result<(), Self::Error> {
        values
            .try_reserve_exact(additional)
            .map_err(|_| VectorReadError::AllocationFailed)
    }

    /// 用可失败分配复制字符串，预留失败转换为 `VectorReadError::AllocationFailed`。
    fn copy_string(&mut self, value: &str) -> Result<String, Self::Error> {
        let mut string = String::new();
        string
            .try_reserve_exact(value.len())
            .map_err(|_| VectorReadError::AllocationFailed)?;
        string.push_str(value);
        Ok(string)
    }
}

pub(super) trait ByteSink {
    /// 向输出追加一个字节。
    fn push(&mut self, byte: u8);
    /// 向输出追加一段字节切片。
    fn extend_from_slice(&mut self, bytes: &[u8]);
}

impl ByteSink for Vec<u8> {
    /// 调用 `Vec::push` 追加一个字节。
    fn push(&mut self, byte: u8) {
        Vec::push(self, byte);
    }

    /// 调用 `Vec::extend_from_slice` 追加字节切片。
    fn extend_from_slice(&mut self, bytes: &[u8]) {
        Vec::extend_from_slice(self, bytes);
    }
}

/// 把 `u32` 按 LEB128 变长编码写入输出。
///
/// # 参数
/// - `out`: 字节输出端
/// - `value`: 要编码的整数
pub(super) fn write_varuint<W: ByteSink>(out: &mut W, mut value: u32) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            return;
        }
    }
}

/// 把小端 `Fixed` 写入输出。
///
/// # 参数
/// - `out`: 字节输出端
/// - `f`: 要写入的定点数
fn write_fixed<W: ByteSink>(out: &mut W, f: Fixed) {
    out.extend_from_slice(&f.to_le_bytes());
}

/// 依次写入点的 x、y 坐标。
///
/// # 参数
/// - `out`: 字节输出端
/// - `p`: 要写入的点
fn write_point<W: ByteSink>(out: &mut W, p: Point) {
    write_fixed(out, p.x);
    write_fixed(out, p.y);
}

/// 依次写入矩形的 x、y、w、h 字段。
///
/// # 参数
/// - `out`: 字节输出端
/// - `r`: 要写入的矩形
fn write_rect<W: ByteSink>(out: &mut W, r: Rect) {
    write_fixed(out, r.x);
    write_fixed(out, r.y);
    write_fixed(out, r.w);
    write_fixed(out, r.h);
}

/// 按 RGBA 顺序写入四个颜色通道字节。
///
/// # 参数
/// - `out`: 字节输出端
/// - `c`: 要写入的颜色
fn write_color<W: ByteSink>(out: &mut W, c: Color) {
    out.extend_from_slice(&[c.r, c.g, c.b, c.a]);
}

/// 绘制类型取值：纯色。
const PAINT_KIND_COLOR: u8 = 0;
/// 绘制类型取值：线性渐变。
const PAINT_KIND_LINEAR: u8 = 1;
/// 绘制类型取值：径向渐变。
const PAINT_KIND_RADIAL: u8 = 2;

/// 渐变延伸模式取值：填充边缘。
const SPREAD_PAD: u8 = 0;
/// 渐变延伸模式取值：镜像重复。
const SPREAD_REFLECT: u8 = 1;
/// 渐变延伸模式取值：平铺重复。
const SPREAD_REPEAT: u8 = 2;

/// 渐变单位取值：用户空间坐标。
const UNITS_USER: u8 = 0;
/// 渐变单位取值：对象包围盒。
const UNITS_BBOX: u8 = 1;

/// 把渐变延伸模式编码为线格式字节。
///
/// # 参数
/// - `s`: 延伸模式
///
/// # 返回值
/// `SPREAD_PAD`、`SPREAD_REFLECT` 或 `SPREAD_REPEAT`
fn spread_to_u8(s: SpreadMode) -> u8 {
    match s {
        SpreadMode::Pad => SPREAD_PAD,
        SpreadMode::Reflect => SPREAD_REFLECT,
        SpreadMode::Repeat => SPREAD_REPEAT,
    }
}

/// 从线格式字节解码渐变延伸模式。
///
/// # 参数
/// - `v`: 延伸模式字节
///
/// # 返回值
/// 对应的 `SpreadMode` 变体
///
/// # 错误
/// 取值未知时返回 `CodecError::BadComposite`
fn spread_from_u8(v: u8) -> Result<SpreadMode, CodecError> {
    match v {
        SPREAD_PAD => Ok(SpreadMode::Pad),
        SPREAD_REFLECT => Ok(SpreadMode::Reflect),
        SPREAD_REPEAT => Ok(SpreadMode::Repeat),
        other => Err(CodecError::BadComposite(other)),
    }
}

/// 把渐变坐标单位编码为线格式字节。
///
/// # 参数
/// - `u`: 渐变单位
///
/// # 返回值
/// `UNITS_USER` 或 `UNITS_BBOX`
fn units_to_u8(u: GradientUnits) -> u8 {
    match u {
        GradientUnits::UserSpaceOnUse => UNITS_USER,
        GradientUnits::ObjectBoundingBox => UNITS_BBOX,
    }
}

/// 从线格式字节解码渐变坐标单位。
///
/// # 参数
/// - `v`: 渐变单位字节
///
/// # 返回值
/// 对应的 `GradientUnits` 变体
///
/// # 错误
/// 取值未知时返回 `CodecError::BadComposite`
fn units_from_u8(v: u8) -> Result<GradientUnits, CodecError> {
    match v {
        UNITS_USER => Ok(GradientUnits::UserSpaceOnUse),
        UNITS_BBOX => Ok(GradientUnits::ObjectBoundingBox),
        other => Err(CodecError::BadComposite(other)),
    }
}

/// 写入渐变色标数量及每个色标的偏移与颜色。
///
/// # 参数
/// - `out`: 字节输出端
/// - `stops`: 渐变色标切片
fn write_gradient_stops<W: ByteSink>(out: &mut W, stops: &[GradientStop]) {
    out.extend_from_slice(&(stops.len() as u32).to_le_bytes());
    for s in stops {
        write_fixed(out, s.offset);
        write_color(out, s.color);
    }
}

/// 读取并校验渐变色标列表。
///
/// # 参数
/// - `r`: 字节读取器
/// - `allocator`: 用于预留结果容量的分配策略
///
/// # 返回值
/// 拥有所有权的色标向量
///
/// # 错误
/// 数量为 0 或色标偏移未在 `0..=1` 内单调不减时返回 `CodecError::InvalidGradientStops`；读取越界返回 `CodecError::UnexpectedEof`；容量预留失败返回分配器错误
fn read_gradient_stops_with<A: DecodeAllocator>(
    r: &mut Reader,
    allocator: &mut A,
) -> Result<Vec<GradientStop>, A::Error> {
    let count = r.u32()? as usize;
    if count == 0 {
        return Err(CodecError::InvalidGradientStops.into());
    }
    let encoded_len = count.checked_mul(8).ok_or(CodecError::UnexpectedEof)?;
    let encoded = r.take(encoded_len)?;
    let mut previous = Fixed::ZERO;
    for stop in encoded.chunks_exact(8) {
        let offset = Fixed::from_le_bytes([stop[0], stop[1], stop[2], stop[3]]);
        if !GradientStop::offset_follows(previous, offset) {
            return Err(CodecError::InvalidGradientStops.into());
        }
        previous = offset;
    }
    let mut stops = Vec::new();
    allocator.reserve(&mut stops, count)?;
    for stop in encoded.chunks_exact(8) {
        stops.push(GradientStop {
            offset: Fixed::from_le_bytes([stop[0], stop[1], stop[2], stop[3]]),
            color: Color::rgba(stop[4], stop[5], stop[6], stop[7]),
        });
    }
    Ok(stops)
}

/// 按绘制类型写入纯色、线性渐变或径向渐变。
///
/// # 参数
/// - `out`: 字节输出端
/// - `paint`: 要写入的绘制属性
///
/// # 错误
/// 渐变色标序列无效时返回 `CodecError::InvalidGradientStops`
fn write_paint<W: ByteSink>(out: &mut W, paint: &Paint) -> Result<(), CodecError> {
    match paint {
        Paint::Color(c) => {
            out.push(PAINT_KIND_COLOR);
            write_color(out, *c);
        }
        Paint::LinearGradient(g) => {
            if !GradientStop::sequence_is_valid(&g.stops) {
                return Err(CodecError::InvalidGradientStops);
            }
            out.push(PAINT_KIND_LINEAR);
            write_point(out, g.start);
            write_point(out, g.end);
            write_gradient_stops(out, &g.stops);
            out.push(spread_to_u8(g.spread));
            out.push(units_to_u8(g.units));
            write_transform(out, g.transform);
        }
        Paint::RadialGradient(g) => {
            if !GradientStop::sequence_is_valid(&g.stops) {
                return Err(CodecError::InvalidGradientStops);
            }
            out.push(PAINT_KIND_RADIAL);
            write_point(out, g.center);
            write_fixed(out, g.radius);
            write_point(out, g.focal);
            write_fixed(out, g.focal_radius);
            write_gradient_stops(out, &g.stops);
            out.push(spread_to_u8(g.spread));
            out.push(units_to_u8(g.units));
            write_transform(out, g.transform);
        }
    }
    Ok(())
}

/// 读取绘制属性，首字节区分纯色、线性渐变与径向渐变。
///
/// # 参数
/// - `r`: 字节读取器
/// - `allocator`: 用于预留渐变结果的分配策略
///
/// # 返回值
/// 解码得到的 `Paint`
///
/// # 错误
/// 类型字节未知时返回 `CodecError::UnknownTag`；嵌套读取与容量预留失败按实现向上传播
fn read_paint_with<A: DecodeAllocator>(
    r: &mut Reader,
    allocator: &mut A,
) -> Result<Paint, A::Error> {
    let kind = r.u8()?;
    match kind {
        PAINT_KIND_COLOR => Ok(Paint::Color(r.color()?)),
        PAINT_KIND_LINEAR => {
            let start = r.point()?;
            let end = r.point()?;
            let stops = alloc::borrow::Cow::Owned(read_gradient_stops_with(r, allocator)?);
            let spread = spread_from_u8(r.u8()?)?;
            let units = units_from_u8(r.u8()?)?;
            let transform = read_transform_raw(r)?;
            Ok(Paint::LinearGradient(LinearGradient {
                start,
                end,
                stops,
                spread,
                units,
                transform,
            }))
        }
        PAINT_KIND_RADIAL => {
            let center = r.point()?;
            let radius = r.fixed()?;
            let focal = r.point()?;
            let focal_radius = r.fixed()?;
            let stops = alloc::borrow::Cow::Owned(read_gradient_stops_with(r, allocator)?);
            let spread = spread_from_u8(r.u8()?)?;
            let units = units_from_u8(r.u8()?)?;
            let transform = read_transform_raw(r)?;
            Ok(Paint::RadialGradient(RadialGradient {
                center,
                radius,
                focal,
                focal_radius,
                stops,
                spread,
                units,
                transform,
            }))
        }
        other => Err(CodecError::UnknownTag(other).into()),
    }
}

/// 读取六个小端 `Fixed` 组成的 2D 仿射变换。
///
/// # 参数
/// - `r`: 字节读取器
///
/// # 错误
/// 剩余字节不足时返回 `CodecError::UnexpectedEof`
fn read_transform_raw(r: &mut Reader) -> Result<Transform, CodecError> {
    Ok(Transform {
        m00: r.fixed()?,
        m01: r.fixed()?,
        tx: r.fixed()?,
        m10: r.fixed()?,
        m11: r.fixed()?,
        ty: r.fixed()?,
    })
}

/// 按 `m00`、`m01`、`tx`、`m10`、`m11`、`ty` 顺序写入 2D 仿射变换。
///
/// # 参数
/// - `out`: 字节输出端
/// - `t`: 要写入的变换
pub(super) fn write_transform<W: ByteSink>(out: &mut W, t: Transform) {
    for f in [t.m00, t.m01, t.tx, t.m10, t.m11, t.ty] {
        write_fixed(out, f);
    }
}

/// 按行主序写入 3D 变换的九个 `Fixed64` 分量。
///
/// # 参数
/// - `out`: 字节输出端
/// - `t`: 要写入的 3D 变换
pub(super) fn write_transform_3d<W: ByteSink>(out: &mut W, t: Transform3D) {
    for value in [
        t.m00, t.m01, t.m02, t.m10, t.m11, t.m12, t.m20, t.m21, t.m22,
    ] {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

/// 依次写入四边形的四个顶点。
///
/// # 参数
/// - `out`: 字节输出端
/// - `q`: 四个顶点
fn write_quad<W: ByteSink>(out: &mut W, q: &[Point; 4]) {
    for p in q {
        write_point(out, *p);
    }
}

/// 写入资源引用，按类型写入索引、令牌字符串或内联路径。
///
/// # 参数
/// - `out`: 字节输出端
/// - `r`: 要写入的资源引用
pub(super) fn write_resource_ref<W: ByteSink>(out: &mut W, r: &ResourceRef) {
    match r {
        ResourceRef::Index(i) => {
            out.push(RES_KIND_INDEX);
            out.extend_from_slice(&i.to_le_bytes());
        }
        ResourceRef::Token(s) => {
            out.push(RES_KIND_TOKEN);
            write_varuint(out, s.len() as u32);
            out.extend_from_slice(s.as_bytes());
        }
        ResourceRef::Inline(p) => {
            out.push(RES_KIND_INLINE);
            write_path(out, &p.cmds);
        }
    }
}

/// 读取资源引用，并分派索引、令牌字符串与内联路径三种编码。
///
/// # 参数
/// - `r`: 字节读取器
/// - `allocator`: 用于复制令牌字符串的分配策略
///
/// # 返回值
/// 解码得到的 `ResourceRef`
///
/// # 错误
/// 引用类型字节未知时返回 `CodecError::BadResourceKind`；令牌不是合法 UTF-8 时返回 `CodecError::BadUtf8`；其余读取与分配失败按实现传播
fn read_resource_ref_with<A: DecodeAllocator>(
    r: &mut Reader,
    allocator: &mut A,
) -> Result<ResourceRef, A::Error> {
    match r.u8()? {
        RES_KIND_INDEX => Ok(ResourceRef::Index(r.u32()?)),
        RES_KIND_TOKEN => {
            let len = r.varuint()? as usize;
            let bytes = r.take(len)?;
            let value = core::str::from_utf8(bytes).map_err(|_| CodecError::BadUtf8)?;
            Ok(ResourceRef::Token(allocator.copy_string(value)?))
        }
        RES_KIND_INLINE => Ok(ResourceRef::Inline(Path::from_cmds(read_path_with(
            r, allocator,
        )?))),
        other => Err(CodecError::BadResourceKind(other).into()),
    }
}

/// 把填充规则编码为线格式字节。
///
/// # 参数
/// - `r`: 填充规则
///
/// # 返回值
/// `FILL_RULE_EVEN_ODD` 或 `FILL_RULE_NON_ZERO`
fn fill_rule_to_u8(r: FillRule) -> u8 {
    match r {
        FillRule::EvenOdd => FILL_RULE_EVEN_ODD,
        FillRule::NonZero => FILL_RULE_NON_ZERO,
    }
}

/// 从线格式字节解码填充规则。
///
/// # 参数
/// - `b`: 填充规则字节
///
/// # 返回值
/// 对应的 `FillRule` 变体
///
/// # 错误
/// 取值未知时返回 `CodecError::BadFillRule`
fn fill_rule_from_u8(b: u8) -> Result<FillRule, CodecError> {
    match b {
        FILL_RULE_EVEN_ODD => Ok(FillRule::EvenOdd),
        FILL_RULE_NON_ZERO => Ok(FillRule::NonZero),
        other => Err(CodecError::BadFillRule(other)),
    }
}

/// 把合成模式编码为线格式字节。
///
/// # 参数
/// - `m`: 合成模式
///
/// # 返回值
/// 对应的 0 至 6 取值
fn composite_to_u8(m: CompositeMode) -> u8 {
    match m {
        CompositeMode::SourceOver => COMPOSITE_SOURCE_OVER,
        CompositeMode::Add => COMPOSITE_ADD,
        CompositeMode::Screen => COMPOSITE_SCREEN,
        CompositeMode::Multiply => COMPOSITE_MULTIPLY,
        CompositeMode::Darken => COMPOSITE_DARKEN,
        CompositeMode::Lighten => COMPOSITE_LIGHTEN,
        CompositeMode::Difference => COMPOSITE_DIFFERENCE,
    }
}

/// 从线格式字节解码合成模式。
///
/// # 参数
/// - `b`: 合成模式字节
///
/// # 返回值
/// 对应的 `CompositeMode` 变体
///
/// # 错误
/// 取值未知时返回 `CodecError::BadComposite`
fn composite_from_u8(b: u8) -> Result<CompositeMode, CodecError> {
    match b {
        COMPOSITE_SOURCE_OVER => Ok(CompositeMode::SourceOver),
        COMPOSITE_ADD => Ok(CompositeMode::Add),
        COMPOSITE_SCREEN => Ok(CompositeMode::Screen),
        COMPOSITE_MULTIPLY => Ok(CompositeMode::Multiply),
        COMPOSITE_DARKEN => Ok(CompositeMode::Darken),
        COMPOSITE_LIGHTEN => Ok(CompositeMode::Lighten),
        COMPOSITE_DIFFERENCE => Ok(CompositeMode::Difference),
        other => Err(CodecError::BadComposite(other)),
    }
}

/// 写入路径命令数量及每条命令的命令字节与坐标。
///
/// # 参数
/// - `out`: 字节输出端
/// - `cmds`: 路径命令切片
fn write_path<W: ByteSink>(out: &mut W, cmds: &[PathCmd]) {
    write_varuint(out, cmds.len() as u32);
    for cmd in cmds {
        match cmd {
            PathCmd::MoveTo(p) => {
                out.push(0);
                write_point(out, *p);
            }
            PathCmd::LineTo(p) => {
                out.push(1);
                write_point(out, *p);
            }
            PathCmd::QuadTo { ctrl, end } => {
                out.push(2);
                write_point(out, *ctrl);
                write_point(out, *end);
            }
            PathCmd::CubicTo { ctrl1, ctrl2, end } => {
                out.push(3);
                write_point(out, *ctrl1);
                write_point(out, *ctrl2);
                write_point(out, *end);
            }
            PathCmd::Close => out.push(4),
        }
    }
}

/// 读取路径命令列表。
///
/// # 参数
/// - `r`: 字节读取器
/// - `allocator`: 用于预留命令向量的分配策略
///
/// # 返回值
/// 解码得到的路径命令向量
///
/// # 错误
/// 命令字节未知时返回 `CodecError::UnknownTag`；读取越界返回 `CodecError::UnexpectedEof`；容量预留失败返回分配器错误
fn read_path_with<A: DecodeAllocator>(
    r: &mut Reader,
    allocator: &mut A,
) -> Result<Vec<PathCmd>, A::Error> {
    let count = r.varuint()? as usize;
    let mut cmds = Vec::new();
    allocator.reserve(&mut cmds, count)?;
    for _ in 0..count {
        let cmd = match r.u8()? {
            0 => PathCmd::MoveTo(r.point()?),
            1 => PathCmd::LineTo(r.point()?),
            2 => PathCmd::QuadTo {
                ctrl: r.point()?,
                end: r.point()?,
            },
            3 => PathCmd::CubicTo {
                ctrl1: r.point()?,
                ctrl2: r.point()?,
                end: r.point()?,
            },
            4 => PathCmd::Close,
            other => return Err(CodecError::UnknownTag(other).into()),
        };
        cmds.push(cmd);
    }
    Ok(cmds)
}

/// 把单个场景操作写入线格式，分组操作由 `Scene::encode` 单独处理。
///
/// # 参数
/// - `out`: 字节输出端
/// - `op`: 要写入的操作
///
/// # 错误
/// `ppem` 为 0 时返回 `CodecError::InvalidPpem`；朝向字形切线非单位向量时返回 `CodecError::InvalidGlyphDirection`；渐变色标无效时返回 `CodecError::InvalidGradientStops`
///
/// # Panic
/// 传入 `GroupBegin` 或 `GroupEnd` 时触发 `unreachable!`
pub(super) fn write_op<W: ByteSink>(out: &mut W, op: &SceneOp) -> Result<(), CodecError> {
    match op {
        SceneOp::GroupBegin { .. } | SceneOp::GroupEnd => {
            unreachable!("group ops are dispatched by encode, not write_op")
        }
        SceneOp::FillPath {
            path,
            transform,
            paint,
            opa,
            fill_rule,
        } => {
            out.push(TAG_FILL_PATH);
            let bits = if transform.is_identity() {
                0
            } else {
                FIELD_TRANSFORM
            };
            out.push(bits);
            write_path(out, &path.cmds);
            write_paint(out, paint)?;
            out.push(*opa);
            out.push(fill_rule_to_u8(*fill_rule));
            if bits & FIELD_TRANSFORM != 0 {
                write_transform(out, *transform);
            }
            Ok(())
        }
        SceneOp::StrokePath {
            path,
            transform,
            paint,
            width,
            opa,
            line_cap,
            line_join,
            miter_limit,
            dash,
        } => {
            out.push(TAG_STROKE_PATH);
            let bits = if transform.is_identity() {
                0
            } else {
                FIELD_TRANSFORM
            };
            out.push(bits);
            write_path(out, &path.cmds);
            write_paint(out, paint)?;
            write_fixed(out, *width);
            out.push(*opa);
            out.push(line_cap_to_u8(*line_cap));
            out.push(line_join_to_u8(*line_join));
            write_fixed(out, *miter_limit);
            out.extend_from_slice(&(dash.len() as u32).to_le_bytes());
            for d in dash.iter() {
                write_fixed(out, *d);
            }
            if bits & FIELD_TRANSFORM != 0 {
                write_transform(out, *transform);
            }
            Ok(())
        }
        SceneOp::PushClip {
            path,
            transform,
            fill_rule,
        } => {
            out.push(TAG_PUSH_CLIP);
            let bits = if transform.is_identity() {
                0
            } else {
                FIELD_TRANSFORM
            };
            out.push(bits);
            write_path(out, &path.cmds);
            out.push(fill_rule_to_u8(*fill_rule));
            if bits & FIELD_TRANSFORM != 0 {
                write_transform(out, *transform);
            }
            Ok(())
        }
        SceneOp::PopClip => {
            out.push(TAG_POP_CLIP);
            Ok(())
        }
        SceneOp::FillRect {
            area,
            transform,
            quad,
            color,
            radius,
            opa,
        } => {
            out.push(TAG_FILL_RECT);
            let bits = field_bits(transform, quad, Some(*radius));
            out.push(bits);
            write_rect(out, *area);
            write_color(out, *color);
            out.push(*opa);
            write_optional(out, bits, transform, quad, Some(*radius));
            Ok(())
        }
        SceneOp::Border {
            area,
            transform,
            quad,
            color,
            width,
            radius,
            opa,
        } => {
            out.push(TAG_BORDER);
            let bits = field_bits(transform, quad, Some(*radius));
            out.push(bits);
            write_rect(out, *area);
            write_fixed(out, *width);
            write_color(out, *color);
            out.push(*opa);
            write_optional(out, bits, transform, quad, Some(*radius));
            Ok(())
        }
        SceneOp::GlyphRun {
            font,
            ppem,
            pos,
            transform,
            color,
            opa,
            glyphs,
        } => {
            if *ppem == 0 {
                return Err(CodecError::InvalidPpem);
            }
            out.push(TAG_GLYPH_RUN);
            let bits = if transform.is_identity() {
                0
            } else {
                FIELD_TRANSFORM
            };
            out.push(bits);
            write_resource_ref(out, font);
            out.extend_from_slice(&ppem.to_le_bytes());
            write_point(out, *pos);
            write_color(out, *color);
            out.push(*opa);
            write_varuint(out, glyphs.len() as u32);
            for glyph in glyphs {
                out.extend_from_slice(&glyph.glyph_id().to_le_bytes());
                write_point(out, glyph.origin());
                write_point(out, glyph.offset());
            }
            if bits & FIELD_TRANSFORM != 0 {
                write_transform(out, *transform);
            }
            Ok(())
        }
        SceneOp::PosedGlyphRun {
            font,
            ppem,
            pos,
            transform,
            color,
            opa,
            glyphs,
        } => {
            if *ppem == 0 {
                return Err(CodecError::InvalidPpem);
            }
            if glyphs.iter().any(|glyph| !glyph.has_unit_tangent()) {
                return Err(CodecError::InvalidGlyphDirection);
            }
            out.push(TAG_POSED_GLYPH_RUN);
            let bits = if transform.is_identity() {
                0
            } else {
                FIELD_TRANSFORM
            };
            out.push(bits);
            write_resource_ref(out, font);
            out.extend_from_slice(&ppem.to_le_bytes());
            write_point(out, *pos);
            write_color(out, *color);
            out.push(*opa);
            write_varuint(out, glyphs.len() as u32);
            for glyph in glyphs {
                out.extend_from_slice(&glyph.glyph_id().to_le_bytes());
                write_point(out, glyph.origin());
                write_point(out, glyph.tangent());
            }
            if bits & FIELD_TRANSFORM != 0 {
                write_transform(out, *transform);
            }
            Ok(())
        }
        SceneOp::Line {
            p1,
            p2,
            transform,
            color,
            width,
            opa,
        } => {
            out.push(TAG_LINE);
            let bits = if transform.is_identity() {
                0
            } else {
                FIELD_TRANSFORM
            };
            out.push(bits);
            write_point(out, *p1);
            write_point(out, *p2);
            write_fixed(out, *width);
            write_color(out, *color);
            out.push(*opa);
            if bits & FIELD_TRANSFORM != 0 {
                write_transform(out, *transform);
            }
            Ok(())
        }
        SceneOp::Arc {
            center,
            transform,
            radius,
            start_angle,
            end_angle,
            color,
            width,
            opa,
        } => {
            out.push(TAG_ARC);
            let bits = if transform.is_identity() {
                0
            } else {
                FIELD_TRANSFORM
            };
            out.push(bits);
            write_point(out, *center);
            write_fixed(out, *radius);
            write_fixed(out, *start_angle);
            write_fixed(out, *end_angle);
            write_fixed(out, *width);
            write_color(out, *color);
            out.push(*opa);
            if bits & FIELD_TRANSFORM != 0 {
                write_transform(out, *transform);
            }
            Ok(())
        }
        SceneOp::Blit {
            texture,
            pos,
            size,
            transform,
            quad,
            opa,
            radius,
            composite,
        } => {
            out.push(TAG_BLIT);
            let mut bits = field_bits(transform, quad, Some(*radius));
            if *opa != 255 {
                bits |= FIELD_ALPHA;
            }
            if !matches!(composite, CompositeMode::SourceOver) {
                bits |= FIELD_COMPOSITE;
            }
            out.push(bits);
            write_resource_ref(out, texture);
            write_point(out, *pos);
            write_point(out, *size);
            write_optional(out, bits, transform, quad, Some(*radius));
            if bits & FIELD_ALPHA != 0 {
                out.push(*opa);
            }
            if bits & FIELD_COMPOSITE != 0 {
                out.push(composite_to_u8(*composite));
            }
            Ok(())
        }
    }
}

/// 根据变换、四边形与圆角半径计算操作字段位掩码。
///
/// # 参数
/// - `transform`: 2D 仿射变换
/// - `quad`: 可选四边形
/// - `radius`: 可选圆角半径
///
/// # 返回值
/// 置位的 `FIELD_*` 位掩码
fn field_bits(transform: &Transform, quad: &Option<[Point; 4]>, radius: Option<Fixed>) -> u8 {
    let mut bits = 0;
    if !transform.is_identity() {
        bits |= FIELD_TRANSFORM;
    }
    if quad.is_some() {
        bits |= FIELD_QUAD;
    }
    if matches!(radius, Some(r) if r != Fixed::ZERO) {
        bits |= FIELD_RADIUS;
    }
    bits
}

/// 按位掩码依次写入可选的变换、四边形与圆角半径。
///
/// # 参数
/// - `out`: 字节输出端
/// - `bits`: 操作字段位掩码
/// - `transform`: 2D 仿射变换
/// - `quad`: 可选四边形
/// - `radius`: 可选圆角半径
fn write_optional<W: ByteSink>(
    out: &mut W,
    bits: u8,
    transform: &Transform,
    quad: &Option<[Point; 4]>,
    radius: Option<Fixed>,
) {
    if bits & FIELD_TRANSFORM != 0 {
        write_transform(out, *transform);
    }
    if let (true, Some(q)) = (bits & FIELD_QUAD != 0, quad) {
        write_quad(out, q);
    }
    if let (true, Some(r)) = (bits & FIELD_RADIUS != 0, radius) {
        write_fixed(out, r);
    }
}

/// 按标签读取一个非分组场景操作。
///
/// # 参数
/// - `r`: 字节读取器
/// - `tag`: 操作标签字节
/// - `allocator`: 用于预留集合容量的分配策略
///
/// # 返回值
/// 解码得到的 `SceneOp`
///
/// # 错误
/// 标签未知时返回 `CodecError::UnknownTag`；各字段校验失败返回对应 `CodecError`；读取与分配失败按实现传播
///
/// # Panic
/// 传入分组标签时触发 `unreachable!`
fn read_op_with<A: DecodeAllocator>(
    r: &mut Reader,
    tag: u8,
    allocator: &mut A,
) -> Result<SceneOp, A::Error> {
    match tag {
        TAG_FILL_PATH => {
            let bits = r.u8()?;
            let path = Path::from_cmds(read_path_with(r, allocator)?);
            let paint = read_paint_with(r, allocator)?;
            let opa = r.u8()?;
            let fill_rule = fill_rule_from_u8(r.u8()?)?;
            let transform = read_transform_opt(r, bits)?;
            Ok(SceneOp::FillPath {
                path,
                transform,
                paint,
                opa,
                fill_rule,
            })
        }
        TAG_STROKE_PATH => {
            let bits = r.u8()?;
            let path = Path::from_cmds(read_path_with(r, allocator)?);
            let paint = read_paint_with(r, allocator)?;
            let width = r.fixed()?;
            let opa = r.u8()?;
            let line_cap = line_cap_from_u8(r.u8()?)?;
            let line_join = line_join_from_u8(r.u8()?)?;
            let miter_limit = r.fixed()?;
            let dash_count = r.u32()? as usize;
            let mut dash = Vec::new();
            allocator.reserve(&mut dash, dash_count)?;
            for _ in 0..dash_count {
                dash.push(r.fixed()?);
            }
            let dash = alloc::borrow::Cow::Owned(dash);
            let transform = read_transform_opt(r, bits)?;
            Ok(SceneOp::StrokePath {
                path,
                transform,
                paint,
                width,
                opa,
                line_cap,
                line_join,
                miter_limit,
                dash,
            })
        }
        TAG_PUSH_CLIP => {
            let bits = r.u8()?;
            let path = Path::from_cmds(read_path_with(r, allocator)?);
            let fill_rule = fill_rule_from_u8(r.u8()?)?;
            let transform = read_transform_opt(r, bits)?;
            Ok(SceneOp::PushClip {
                path,
                transform,
                fill_rule,
            })
        }
        TAG_POP_CLIP => Ok(SceneOp::PopClip),
        TAG_FILL_RECT => {
            let bits = r.u8()?;
            let area = r.rect()?;
            let color = r.color()?;
            let opa = r.u8()?;
            let (transform, quad, radius) = read_optional(r, bits)?;
            Ok(SceneOp::FillRect {
                area,
                transform,
                quad,
                color,
                radius: radius.unwrap_or(Fixed::ZERO),
                opa,
            })
        }
        TAG_BORDER => {
            let bits = r.u8()?;
            let area = r.rect()?;
            let width = r.fixed()?;
            let color = r.color()?;
            let opa = r.u8()?;
            let (transform, quad, radius) = read_optional(r, bits)?;
            Ok(SceneOp::Border {
                area,
                transform,
                quad,
                color,
                width,
                radius: radius.unwrap_or(Fixed::ZERO),
                opa,
            })
        }
        TAG_GLYPH_RUN => {
            let bits = r.u8()?;
            let font = read_resource_ref_with(r, allocator)?;
            let ppem = r.u16()?;
            if ppem == 0 {
                return Err(CodecError::InvalidPpem.into());
            }
            let pos = r.point()?;
            let color = r.color()?;
            let opa = r.u8()?;
            let count = r.varuint()? as usize;
            let mut glyphs = Vec::new();
            allocator.reserve(&mut glyphs, count)?;
            for _ in 0..count {
                glyphs.push(GlyphPlacement::new(r.u16()?, r.point()?).with_offset(r.point()?));
            }
            let transform = read_transform_opt(r, bits)?;
            Ok(SceneOp::GlyphRun {
                font,
                ppem,
                pos,
                transform,
                color,
                opa,
                glyphs,
            })
        }
        TAG_POSED_GLYPH_RUN => {
            let bits = r.u8()?;
            let font = read_resource_ref_with(r, allocator)?;
            let ppem = r.u16()?;
            if ppem == 0 {
                return Err(CodecError::InvalidPpem.into());
            }
            let pos = r.point()?;
            let color = r.color()?;
            let opa = r.u8()?;
            let count = r.varuint()? as usize;
            let mut glyphs = Vec::new();
            allocator.reserve(&mut glyphs, count)?;
            for _ in 0..count {
                let glyph = GlyphPose::new(r.u16()?, r.point()?, r.point()?);
                if !glyph.has_unit_tangent() {
                    return Err(CodecError::InvalidGlyphDirection.into());
                }
                glyphs.push(glyph);
            }
            let transform = read_transform_opt(r, bits)?;
            Ok(SceneOp::PosedGlyphRun {
                font,
                ppem,
                pos,
                transform,
                color,
                opa,
                glyphs,
            })
        }
        TAG_LINE => {
            let bits = r.u8()?;
            let p1 = r.point()?;
            let p2 = r.point()?;
            let width = r.fixed()?;
            let color = r.color()?;
            let opa = r.u8()?;
            let transform = read_transform_opt(r, bits)?;
            Ok(SceneOp::Line {
                p1,
                p2,
                transform,
                color,
                width,
                opa,
            })
        }
        TAG_ARC => {
            let bits = r.u8()?;
            let center = r.point()?;
            let radius = r.fixed()?;
            let start_angle = r.fixed()?;
            let end_angle = r.fixed()?;
            let width = r.fixed()?;
            let color = r.color()?;
            let opa = r.u8()?;
            let transform = read_transform_opt(r, bits)?;
            Ok(SceneOp::Arc {
                center,
                transform,
                radius,
                start_angle,
                end_angle,
                color,
                width,
                opa,
            })
        }
        TAG_BLIT => {
            let bits = r.u8()?;
            let texture = read_resource_ref_with(r, allocator)?;
            let pos = r.point()?;
            let size = r.point()?;
            let (transform, quad, radius_opt) = read_optional(r, bits)?;
            let opa = if bits & FIELD_ALPHA != 0 {
                r.u8()?
            } else {
                255
            };
            let composite = if bits & FIELD_COMPOSITE != 0 {
                composite_from_u8(r.u8()?)?
            } else {
                CompositeMode::SourceOver
            };
            Ok(SceneOp::Blit {
                texture,
                pos,
                size,
                transform,
                quad,
                opa,
                radius: radius_opt.unwrap_or(Fixed::ZERO),
                composite,
            })
        }
        TAG_GROUP_BEGIN | TAG_GROUP_END => {
            unreachable!("group tags are dispatched by decode, not read_op")
        }
        other => Err(CodecError::UnknownTag(other).into()),
    }
}

/// 位标志包含变换字段时读取变换，否则返回单位变换。
///
/// # 参数
/// - `r`: 字节读取器
/// - `bits`: 操作字段位掩码
///
/// # 错误
/// 读取越界时返回 `CodecError::UnexpectedEof`
fn read_transform_opt(r: &mut Reader, bits: u8) -> Result<Transform, CodecError> {
    if bits & FIELD_TRANSFORM != 0 {
        r.transform()
    } else {
        Ok(Transform::IDENTITY)
    }
}

/// 读取可选变换、四边形与圆角半径。
///
/// # 参数
/// - `r`: 字节读取器
/// - `bits`: 操作字段位掩码
///
/// # 返回值
/// 三元组 `(transform, quad, radius)`，缺失字段为 `None` 或单位变换
///
/// # 错误
/// 读取越界时返回 `CodecError::UnexpectedEof`
#[allow(clippy::type_complexity)]
fn read_optional(
    r: &mut Reader,
    bits: u8,
) -> Result<(Transform, Option<[Point; 4]>, Option<Fixed>), CodecError> {
    let transform = read_transform_opt(r, bits)?;
    let quad = if bits & FIELD_QUAD != 0 {
        Some(r.quad()?)
    } else {
        None
    };
    let radius = if bits & FIELD_RADIUS != 0 {
        Some(r.fixed()?)
    } else {
        None
    };
    Ok((transform, quad, radius))
}

/// 解码不含头部的场景操作体。
///
/// # 参数
/// - `body`: 操作体字节切片
/// - `decoded_ops`: 已知操作数量，提供时预分配结果容量
/// - `allocator`: 分配策略
///
/// # 返回值
/// 包含全部操作且以 `TAG_EOF` 结束的 `Scene`
///
/// # 错误
/// 分组未平衡时返回 `CodecError::UnbalancedGroup`；分组跳过偏移非法时返回 `CodecError::BadSkipOffset`；其余按操作解码错误与分配器错误传播
fn decode_body_with<A: DecodeAllocator>(
    body: &[u8],
    decoded_ops: Option<usize>,
    allocator: &mut A,
) -> Result<Scene, A::Error> {
    let mut r = Reader::new(body);
    let mut ops = Vec::new();
    if let Some(count) = decoded_ops {
        allocator.reserve(&mut ops, count)?;
    }
    let mut depth = 0usize;
    loop {
        let tag_pos = r.pos;
        let tag = r.u8()?;
        match tag {
            TAG_EOF => {
                if depth != 0 {
                    return Err(CodecError::UnbalancedGroup.into());
                }
                return Ok(Scene { ops });
            }
            TAG_GROUP_BEGIN => {
                let bits = r.varuint()?;
                let target = r.u32()? as usize;
                if target <= tag_pos || target > body.len() || body[target - 1] != TAG_GROUP_END {
                    return Err(CodecError::BadSkipOffset.into());
                }
                let transform = if bits & SLOT_TRANSFORM != 0 {
                    Some(r.transform()?)
                } else {
                    None
                };
                let projective = if bits & SLOT_PROJECTIVE != 0 {
                    Some(r.transform_3d()?)
                } else {
                    None
                };
                let opacity = if bits & SLOT_OPACITY != 0 {
                    Some(r.u8()?)
                } else {
                    None
                };
                let clip = if bits & SLOT_CLIP != 0 {
                    Some(read_resource_ref_with(&mut r, allocator)?)
                } else {
                    None
                };
                let mask = if bits & SLOT_MASK != 0 {
                    Some(read_resource_ref_with(&mut r, allocator)?)
                } else {
                    None
                };
                let filter = if bits & SLOT_FILTER != 0 {
                    Some(read_resource_ref_with(&mut r, allocator)?)
                } else {
                    None
                };
                let disjoint_hint = bits & SLOT_DISJOINT_HINT != 0;
                depth += 1;
                ops.push(SceneOp::GroupBegin {
                    transform,
                    projective,
                    opacity,
                    clip,
                    mask,
                    filter,
                    disjoint_hint,
                });
            }
            TAG_GROUP_END => {
                if depth == 0 {
                    return Err(CodecError::UnbalancedGroup.into());
                }
                depth -= 1;
                ops.push(SceneOp::GroupEnd);
            }
            0x40..=0x7F => {
                let len = r.varuint()? as usize;
                let _ = r.take(len)?;
            }
            _ => ops.push(read_op_with(&mut r, tag, allocator)?),
        }
    }
}

impl Scene {
    /// 把场景编码为完整 VECTOR 载荷（头部、操作体与 CRC32）。
    ///
    /// # 返回值
    /// 包含魔数、版本、缩放、标志、CRC32 与操作体的字节向量
    ///
    /// # 错误
    /// 分组未平衡时返回 `CodecError::UnbalancedGroup`；操作写入失败返回对应 `CodecError`
    pub fn encode(&self) -> Result<Vec<u8>, CodecError> {
        let mut body = Vec::new();
        let mut group_stack: Vec<usize> = Vec::new();
        for op in &self.ops {
            match op {
                SceneOp::GroupBegin {
                    transform,
                    projective,
                    opacity,
                    clip,
                    mask,
                    filter,
                    disjoint_hint,
                } => {
                    body.push(TAG_GROUP_BEGIN);
                    let mut bits = 0u32;
                    if transform.is_some() {
                        bits |= SLOT_TRANSFORM;
                    }
                    if projective.is_some_and(|value| !value.is_identity()) {
                        bits |= SLOT_PROJECTIVE;
                    }
                    if opacity.is_some() {
                        bits |= SLOT_OPACITY;
                    }
                    if clip.is_some() {
                        bits |= SLOT_CLIP;
                    }
                    if mask.is_some() {
                        bits |= SLOT_MASK;
                    }
                    if filter.is_some() {
                        bits |= SLOT_FILTER;
                    }
                    if *disjoint_hint {
                        bits |= SLOT_DISJOINT_HINT;
                    }
                    write_varuint(&mut body, bits);
                    let patch_pos = body.len();
                    body.extend_from_slice(&0u32.to_le_bytes());
                    if let Some(t) = transform {
                        write_transform(&mut body, *t);
                    }
                    if let Some(value) = projective.filter(|value| !value.is_identity()) {
                        write_transform_3d(&mut body, value);
                    }
                    if let Some(o) = opacity {
                        body.push(*o);
                    }
                    if let Some(c) = clip {
                        write_resource_ref(&mut body, c);
                    }
                    if let Some(m) = mask {
                        write_resource_ref(&mut body, m);
                    }
                    if let Some(f) = filter {
                        write_resource_ref(&mut body, f);
                    }
                    group_stack.push(patch_pos);
                }
                SceneOp::GroupEnd => {
                    let patch_pos = group_stack.pop().ok_or(CodecError::UnbalancedGroup)?;
                    body.push(TAG_GROUP_END);
                    let target = body.len() as u32;
                    body[patch_pos..patch_pos + 4].copy_from_slice(&target.to_le_bytes());
                }
                _ => write_op(&mut body, op)?,
            }
        }
        if !group_stack.is_empty() {
            return Err(CodecError::UnbalancedGroup);
        }
        body.push(TAG_EOF);

        let crc = crc32::compute(&body);
        let mut out = Vec::with_capacity(VectorChunkHeader::SIZE + body.len());
        out.push(VectorChunkHeader::MAGIC);
        out.push(VERSION);
        out.push(DEFAULT_SCALE);
        out.push(0);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&body);
        Ok(out)
    }

    /// 解码完整 VECTOR 载荷，校验头部字段与 CRC32 后解析操作体。
    ///
    /// # 参数
    /// - `payload`: 完整的 VECTOR 载荷字节
    ///
    /// # 返回值
    /// 解码得到的 `Scene`
    ///
    /// # 错误
    /// 魔数不符返回 `CodecError::BadMagic`；版本不符返回 `CodecError::UnknownVersion`；缩放不符返回 `CodecError::UnsupportedScale`；标志非零返回 `CodecError::UnknownFlags`；CRC 不符返回 `CodecError::CrcMismatch`；操作体解析失败返回对应 `CodecError`
    pub fn decode(payload: &[u8]) -> Result<Self, CodecError> {
        let mut head = Reader::new(payload);
        if head.u8()? != VectorChunkHeader::MAGIC {
            return Err(CodecError::BadMagic);
        }
        let version = head.u8()?;
        if version != VERSION {
            return Err(CodecError::UnknownVersion(version));
        }
        let scale = head.u8()?;
        if scale != DEFAULT_SCALE {
            return Err(CodecError::UnsupportedScale(scale));
        }
        let flags = head.u8()?;
        if flags != 0 {
            return Err(CodecError::UnknownFlags(flags));
        }
        let stored_crc = head.u32()?;

        let body = &payload[VectorChunkHeader::SIZE..];
        let actual_crc = crc32::compute(body);
        if stored_crc != actual_crc {
            return Err(CodecError::CrcMismatch {
                expected: stored_crc,
                actual: actual_crc,
            });
        }

        decode_body_with(body, None, &mut LegacyDecodeAllocator)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// 构造不透明红色，供测试使用。
    fn red() -> Color {
        Color::rgb(255, 0, 0)
    }

    /// 编码操作列表再解码，并断言解码结果与输入一致。
    ///
    /// # 参数
    /// - `ops`: 参与往返的操作列表
    ///
    /// # Panic
    /// 编码或解码失败、结果不一致时 panic
    fn roundtrip(ops: Vec<SceneOp>) {
        let scene = Scene { ops: ops.clone() };
        let bytes = scene.encode().unwrap();
        let back = Scene::decode(&bytes).unwrap();
        assert_eq!(back.ops, ops);
    }

    /// 验证单位变换下的 `FillRect` 往返编解码一致。
    #[test]
    fn fill_rect_identity_roundtrips() {
        roundtrip(vec![SceneOp::FillRect {
            area: Rect::new(
                Fixed::from_int(1),
                Fixed::from_int(2),
                Fixed::from_int(3),
                Fixed::from_int(4),
            ),
            transform: Transform::IDENTITY,
            quad: None,
            color: red(),
            radius: Fixed::ZERO,
            opa: 200,
        }]);
    }

    /// 验证带偏移的字形运行往返编解码一致。
    #[test]
    fn positioned_glyph_run_roundtrips() {
        roundtrip(vec![SceneOp::GlyphRun {
            font: ResourceRef::Index(7),
            ppem: 24,
            pos: Point::new(Fixed::from_int(2), Fixed::from_int(3)),
            transform: Transform::translate(Fixed::ONE, Fixed::from_int(2)),
            color: red(),
            opa: 211,
            glyphs: vec![
                GlyphPlacement::new(53, Point::new(Fixed::from_int(1), Fixed::from_int(18))),
                GlyphPlacement::new(54, Point::new(Fixed::from_int(12), Fixed::from_int(18)))
                    .with_offset(Point::new(
                        Fixed::from_ratio(1, 2),
                        Fixed::from_ratio(-1, 2),
                    )),
            ],
        }]);
    }

    /// 验证带 3D 透视矩阵的分组往返编解码一致。
    #[test]
    fn projective_group_roundtrips() {
        let projective = Transform3D {
            m20: Fixed64::from_ratio(1, 640),
            m21: Fixed64::from_ratio(-1, 960),
            ..Transform3D::IDENTITY
        };
        roundtrip(vec![
            SceneOp::GroupBegin {
                transform: None,
                projective: Some(projective),
                opacity: None,
                clip: None,
                mask: None,
                filter: None,
                disjoint_hint: false,
            },
            SceneOp::GroupEnd,
        ]);
    }

    /// 验证带朝向字形运行往返编解码一致，且支持输入切片非对齐。
    #[test]
    fn posed_glyph_run_roundtrips() {
        let scene = Scene::from_ops(vec![SceneOp::PosedGlyphRun {
            font: ResourceRef::Index(4),
            ppem: 18,
            pos: Point::new(Fixed::from_int(2), Fixed::from_int(3)),
            transform: Transform::translate(Fixed::ONE, Fixed::from_int(2)),
            color: red(),
            opa: 207,
            glyphs: vec![GlyphPose::new(
                71,
                Point::new(Fixed::from_int(12), Fixed::from_int(8)),
                Point::new(Fixed::ZERO, Fixed::ONE),
            )],
        }]);
        roundtrip(scene.ops.clone());

        let payload = scene.encode().unwrap();
        let mut unaligned = vec![0xa5];
        unaligned.extend_from_slice(&payload);
        assert_eq!(Scene::decode(&unaligned[1..]).unwrap(), scene);
    }

    /// 验证 `ppem` 为 0 时编码返回 `InvalidPpem`，经载荷路径返回嵌套错误。
    #[test]
    fn positioned_glyph_run_rejects_zero_ppem() {
        let scene = Scene::from_ops(vec![SceneOp::GlyphRun {
            font: ResourceRef::Index(0),
            ppem: 0,
            pos: Point::ZERO,
            transform: Transform::IDENTITY,
            color: red(),
            opa: 255,
            glyphs: Vec::new(),
        }]);

        assert_eq!(scene.encode(), Err(CodecError::InvalidPpem));
        assert!(matches!(
            scene.encode_payload(),
            Err(VectorEncodeError::InvalidPayload(VectorReadError::Codec(
                CodecError::InvalidPpem
            )))
        ));
    }

    /// 验证非默认合成模式的贴图操作往返编解码一致。
    #[test]
    fn blit_per_composite_mode_roundtrips() {
        for m in [
            CompositeMode::Add,
            CompositeMode::Screen,
            CompositeMode::Multiply,
            CompositeMode::Darken,
            CompositeMode::Lighten,
            CompositeMode::Difference,
        ] {
            roundtrip(vec![SceneOp::Blit {
                texture: ResourceRef::Index(3),
                pos: Point::ZERO,
                size: Point::new(Fixed::from_int(8), Fixed::from_int(8)),
                transform: Transform::IDENTITY,
                quad: None,
                opa: 255,
                radius: Fixed::ZERO,
                composite: m,
            }]);
        }
    }

    /// 验证所有线帽与线连接组合下的描边路径往返编解码一致。
    #[test]
    fn stroke_path_roundtrips() {
        for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
            for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
                roundtrip(vec![SceneOp::StrokePath {
                    path: Path::from_cmds(vec![
                        PathCmd::MoveTo(Point::new(Fixed::from_int(1), Fixed::from_int(2))),
                        PathCmd::LineTo(Point::new(Fixed::from_int(10), Fixed::from_int(20))),
                        PathCmd::Close,
                    ]),
                    transform: Transform::IDENTITY,
                    paint: Paint::Color(red()),
                    width: Fixed::from_int(3),
                    opa: 200,
                    line_cap: cap,
                    line_join: join,
                    miter_limit: Fixed::from_int(4),
                    dash: alloc::borrow::Cow::Borrowed(&[]),
                }]);
            }
        }
    }

    /// 验证固定场景编码结果与硬编码 golden 字节一致且可解码还原。
    #[test]
    fn golden_bytes_are_stable() {
        let ops = vec![
            SceneOp::FillRect {
                area: Rect::new(
                    Fixed::from_int(1),
                    Fixed::from_int(2),
                    Fixed::from_int(3),
                    Fixed::from_int(4),
                ),
                transform: Transform::IDENTITY,
                quad: None,
                color: Color::rgba(0x11, 0x22, 0x33, 0x44),
                radius: Fixed::ZERO,
                opa: 0xAB,
            },
            SceneOp::Line {
                p1: Point::ZERO,
                p2: Point::new(Fixed::from_int(5), Fixed::ZERO),
                transform: Transform::IDENTITY,
                color: Color::rgba(1, 2, 3, 4),
                width: Fixed::from_int(1),
                opa: 0xFF,
            },
        ];
        let golden: &[u8] = &[
            0x03, 0x01, 0x08, 0x00, 0x84, 0xcc, 0x5e, 0xd3, 0x04, 0x00, 0x00, 0x01, 0x00, 0x00,
            0x00, 0x02, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x11, 0x22,
            0x33, 0x44, 0xab, 0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x05, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0x02, 0x03,
            0x04, 0xff, 0x00,
        ];
        let scene = Scene { ops };
        assert_eq!(scene.encode().unwrap(), golden);
        assert_eq!(Scene::decode(golden).unwrap().ops, scene.ops);
    }

    /// 验证篡改载荷末尾字节后解码返回 `CrcMismatch`。
    #[test]
    fn corrupt_crc_is_rejected() {
        let scene = Scene {
            ops: vec![SceneOp::Line {
                p1: Point::ZERO,
                p2: Point::ZERO,
                transform: Transform::IDENTITY,
                color: red(),
                width: Fixed::from_int(1),
                opa: 255,
            }],
        };
        let mut bytes = scene.encode().unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        assert!(matches!(
            Scene::decode(&bytes),
            Err(CodecError::CrcMismatch { .. })
        ));
    }

    /// 验证缺少开始分组的 `GroupEnd` 在编码时返回 `UnbalancedGroup`。
    #[test]
    fn unbalanced_group_end_is_rejected_at_encode() {
        let scene = Scene {
            ops: vec![SceneOp::GroupEnd],
        };
        assert!(matches!(scene.encode(), Err(CodecError::UnbalancedGroup)));
    }

    /// 验证头部缩放字节被改动并重算 CRC 后解码返回 `UnsupportedScale`。
    #[test]
    fn unsupported_scale_is_rejected() {
        let scene = Scene::default();
        let mut bytes = scene.encode().unwrap();
        bytes[2] = 7;
        let new_crc = crc32::compute(&bytes[VectorChunkHeader::SIZE..]);
        bytes[4..8].copy_from_slice(&new_crc.to_le_bytes());
        assert!(matches!(
            Scene::decode(&bytes),
            Err(CodecError::UnsupportedScale(7))
        ));
    }
}
