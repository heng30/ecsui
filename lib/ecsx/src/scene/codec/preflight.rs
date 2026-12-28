use core::{mem::size_of, str};

use super::{
    CheckedDecodeAllocator, CodecError, DEFAULT_SCALE, DecodeAllocator, FIELD_ALPHA,
    FIELD_COMPOSITE, FIELD_QUAD, FIELD_RADIUS, FIELD_TRANSFORM, PAINT_KIND_COLOR,
    PAINT_KIND_LINEAR, PAINT_KIND_RADIAL, RES_KIND_INDEX, RES_KIND_INLINE, RES_KIND_TOKEN,
    SLOT_CLIP, SLOT_FILTER, SLOT_MASK, SLOT_OPACITY, SLOT_PROJECTIVE, SLOT_TRANSFORM, TAG_ARC,
    TAG_BLIT, TAG_BORDER, TAG_EOF, TAG_FILL_PATH, TAG_FILL_RECT, TAG_GLYPH_RUN, TAG_GROUP_BEGIN,
    TAG_GROUP_END, TAG_LINE, TAG_POP_CLIP, TAG_POSED_GLYPH_RUN, TAG_PUSH_CLIP, TAG_STROKE_PATH,
    VERSION, composite_from_u8, decode_body_with, fill_rule_from_u8, line_cap_from_u8,
    line_join_from_u8, spread_from_u8, units_from_u8,
};
use crate::path::{Path, PathCmd};
use crate::reader::PayloadLimits;
use crate::scene::{
    GlyphPlacement, GlyphPose, GradientStop, Paint, ResourceRef, Scene, SceneOp, VectorChunkHeader,
};
use crate::types::Fixed;

/// 校验或读取 MIRX `VECTOR` 负载时的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum VectorReadError {
    /// 内置 `VECTOR` 编解码器拒绝了某个线格式取值或结构关系。
    Codec(CodecError),
    /// 第一个结束标记未与负载末尾重合。
    PayloadLengthMismatch { expected: usize, actual: usize },
    /// `VECTOR` 记录数超过了配置的场景操作扫描预算。
    TooManySceneOps { count: u32, limit: u32 },
    /// 路径命令总数超过了每个负载的聚合预算。
    TooManyPathCommands { count: u32, limit: u32 },
    /// 渐变色标总数超过了每个负载的聚合预算。
    TooManyGradientStops { count: u32, limit: u32 },
    /// 描边虚线元素总数超过了每个负载的聚合预算。
    TooManyDashElements { count: u32, limit: u32 },
    /// 定位字形总数超过了每个负载的聚合预算。
    TooManyPositionedGlyphs { count: u32, limit: u32 },
    /// 拥有所有权的 token 与标签字节总数超过了每个负载的聚合预算。
    StringBytesLimitExceeded { needed: usize, limit: usize },
    /// 拥有所有权的场景组件超过了聚合解码字节预算。
    DecodedBytesLimitExceeded { needed: usize, limit: usize },
    /// 某个拥有所有权的 `VECTOR` 组件无法预留其精确解码容量。
    AllocationFailed,
    /// 计数、字节长度或解码大小计算发生溢出。
    SizeOverflow,
}

impl From<CodecError> for VectorReadError {
    /// 把编解码器错误包装为 `VectorReadError::Codec`。
    fn from(value: CodecError) -> Self {
        Self::Codec(value)
    }
}

impl Scene {
    /// 不分配内存地校验一个完整的 `VECTOR` 负载。
    ///
    /// 扫描会检查现有线格式契约、内部 CRC、分组与跳过结构、UTF-8 字符串、
    /// 负载精确结束位置，以及所有配置的聚合资源预算。
    pub fn preflight(payload: &[u8], limits: &PayloadLimits) -> Result<(), VectorReadError> {
        validate_payload(payload, limits)
    }

    /// 在受限分配下校验并解码一个完整的 `VECTOR` 负载。
    ///
    /// 完整的线格式与预算校验会在任何拥有所有权的场景组件预留内存之前结束。
    pub fn decode_with_limits(
        payload: &[u8],
        limits: &PayloadLimits,
    ) -> Result<Self, VectorReadError> {
        decode_payload(payload, limits)
    }

    /// 打开一个完整的 MIRX 容器，并使用宿主资源配额解码其主（或首个）`VECTOR` 分块。
    pub fn from_ecsx(bytes: &[u8]) -> Result<Self, crate::scene::VectorLoadError> {
        Self::from_ecsx_with_limits(bytes, &PayloadLimits::HOST)
    }

    /// 打开一个完整的 MIRX 容器，并在显式资源限制下解码其主（或首个）`VECTOR` 分块。
    pub fn from_ecsx_with_limits(
        bytes: &[u8],
        limits: &PayloadLimits,
    ) -> Result<Self, crate::scene::VectorLoadError> {
        let reader = crate::Reader::open_with(
            bytes,
            &crate::ReadOptions::new().with_payload_limits(*limits),
        )?;
        let chunk = reader
            .primary()?
            .filter(|chunk| chunk.chunk_type() == crate::ChunkType::VECTOR)
            .or_else(|| {
                reader
                    .chunks()
                    .find(|chunk| chunk.chunk_type() == crate::ChunkType::VECTOR)
            })
            .ok_or(crate::scene::VectorLoadError::MissingVector)?;
        Self::decode_with_limits(chunk.payload(), limits)
            .map_err(crate::scene::VectorLoadError::InvalidVector)
    }

    /// 在 `limits` 预算下校验该场景的操作数量与聚合资源用量。
    pub(crate) fn validate_limits(&self, limits: &PayloadLimits) -> Result<(), VectorReadError> {
        validate_scene_limits(self, limits)
    }
}

/// 校验一个完整负载的头部、CRC 与内容预算，丢弃解码计数结果。
pub(super) fn validate_payload(
    payload: &[u8],
    limits: &PayloadLimits,
) -> Result<(), VectorReadError> {
    validate_payload_layout(payload, limits).map(|_| ())
}

struct ValidatedVectorPayload<'a> {
    body: &'a [u8],
    decoded_ops: usize,
}

/// 校验负载头部与 CRC，扫描主体并返回已校验的主体切片与操作计数。
fn validate_payload_layout<'a>(
    payload: &'a [u8],
    limits: &PayloadLimits,
) -> Result<ValidatedVectorPayload<'a>, VectorReadError> {
    let mut header = Cursor::new(payload);
    if header.u8()? != VectorChunkHeader::MAGIC {
        return Err(CodecError::BadMagic.into());
    }
    let version = header.u8()?;
    if version != VERSION {
        return Err(CodecError::UnknownVersion(version).into());
    }
    let scale = header.u8()?;
    if scale != DEFAULT_SCALE {
        return Err(CodecError::UnsupportedScale(scale).into());
    }
    let flags = header.u8()?;
    if flags != 0 {
        return Err(CodecError::UnknownFlags(flags).into());
    }
    let stored_crc = header.u32()?;

    let body = &payload[VectorChunkHeader::SIZE..];
    let actual_crc = crate::crc32::compute(body);
    if stored_crc != actual_crc {
        return Err(CodecError::CrcMismatch {
            expected: stored_crc,
            actual: actual_crc,
        }
        .into());
    }

    let budget = Scanner::new(body, *limits).scan(payload.len())?;
    let decoded_ops =
        usize::try_from(budget.decoded_ops).map_err(|_| VectorReadError::SizeOverflow)?;
    Ok(ValidatedVectorPayload { body, decoded_ops })
}

/// 使用默认的受检分配器校验并解码负载。
fn decode_payload(payload: &[u8], limits: &PayloadLimits) -> Result<Scene, VectorReadError> {
    decode_payload_with_allocator(payload, limits, &mut CheckedDecodeAllocator)
}

/// 用指定的分配器校验并解码负载，所有分配都经过 `allocator` 接口。
fn decode_payload_with_allocator<A>(
    payload: &[u8],
    limits: &PayloadLimits,
    allocator: &mut A,
) -> Result<Scene, VectorReadError>
where
    A: DecodeAllocator<Error = VectorReadError>,
{
    let validated = validate_payload_layout(payload, limits)?;
    decode_body_with(validated.body, Some(validated.decoded_ops), allocator)
}

#[derive(Clone, Copy)]
enum ItemKind {
    PathCommand,
    GradientStop,
    DashElement,
    PositionedGlyph,
}

struct Budget {
    limits: PayloadLimits,
    wire_ops: u32,
    decoded_ops: u32,
    path_commands: u32,
    gradient_stops: u32,
    dash_elements: u32,
    positioned_glyphs: u32,
    string_bytes: usize,
    decoded_bytes: usize,
}

impl Budget {
    /// 用给定的资源上限初始化所有计数器为零的预算状态。
    fn new(limits: PayloadLimits) -> Self {
        Self {
            limits,
            wire_ops: 0,
            decoded_ops: 0,
            path_commands: 0,
            gradient_stops: 0,
            dash_elements: 0,
            positioned_glyphs: 0,
            string_bytes: 0,
            decoded_bytes: 0,
        }
    }

    /// 计入一条线格式操作；超出场景操作上限时返回 `TooManySceneOps`。
    fn add_wire_op(&mut self) -> Result<(), VectorReadError> {
        let count = self
            .wire_ops
            .checked_add(1)
            .ok_or(VectorReadError::SizeOverflow)?;
        let limit = self.limits.max_scene_ops();
        if count > limit {
            return Err(VectorReadError::TooManySceneOps { count, limit });
        }
        self.wire_ops = count;
        Ok(())
    }

    /// 计入一条解码后的操作，并累加单个 `SceneOp` 的解码字节数。
    fn add_decoded_op(&mut self) -> Result<(), VectorReadError> {
        let count = self
            .decoded_ops
            .checked_add(1)
            .ok_or(VectorReadError::SizeOverflow)?;
        self.add_decoded_bytes(size_of::<SceneOp>())?;
        self.decoded_ops = count;
        Ok(())
    }

    /// 按类别累加条目数量与解码字节数，超出该类上限时返回对应错误。
    fn add_items(
        &mut self,
        kind: ItemKind,
        count: u32,
        item_size: usize,
    ) -> Result<(), VectorReadError> {
        let (current, limit) = match kind {
            ItemKind::PathCommand => (self.path_commands, self.limits.max_path_commands()),
            ItemKind::GradientStop => (self.gradient_stops, self.limits.max_gradient_stops()),
            ItemKind::DashElement => (self.dash_elements, self.limits.max_dash_elements()),
            ItemKind::PositionedGlyph => {
                (self.positioned_glyphs, self.limits.max_positioned_glyphs())
            }
        };
        let aggregate = current
            .checked_add(count)
            .ok_or(VectorReadError::SizeOverflow)?;
        if aggregate > limit {
            return Err(match kind {
                ItemKind::PathCommand => VectorReadError::TooManyPathCommands {
                    count: aggregate,
                    limit,
                },
                ItemKind::GradientStop => VectorReadError::TooManyGradientStops {
                    count: aggregate,
                    limit,
                },
                ItemKind::DashElement => VectorReadError::TooManyDashElements {
                    count: aggregate,
                    limit,
                },
                ItemKind::PositionedGlyph => VectorReadError::TooManyPositionedGlyphs {
                    count: aggregate,
                    limit,
                },
            });
        }
        match kind {
            ItemKind::PathCommand => self.path_commands = aggregate,
            ItemKind::GradientStop => self.gradient_stops = aggregate,
            ItemKind::DashElement => self.dash_elements = aggregate,
            ItemKind::PositionedGlyph => self.positioned_glyphs = aggregate,
        }

        let count = usize::try_from(count).map_err(|_| VectorReadError::SizeOverflow)?;
        let bytes = count
            .checked_mul(item_size)
            .ok_or(VectorReadError::SizeOverflow)?;
        self.add_decoded_bytes(bytes)
    }

    /// 累加字符串字节数并检查上限，同时计入解码字节预算。
    fn add_string_bytes(&mut self, bytes: usize) -> Result<(), VectorReadError> {
        let needed = self
            .string_bytes
            .checked_add(bytes)
            .ok_or(VectorReadError::SizeOverflow)?;
        let limit = self.limits.max_string_bytes();
        if needed > limit {
            return Err(VectorReadError::StringBytesLimitExceeded { needed, limit });
        }
        self.string_bytes = needed;
        self.add_decoded_bytes(bytes)
    }

    /// 累加解码后的字节数；超出上限时返回 `DecodedBytesLimitExceeded`。
    fn add_decoded_bytes(&mut self, bytes: usize) -> Result<(), VectorReadError> {
        let needed = self
            .decoded_bytes
            .checked_add(bytes)
            .ok_or(VectorReadError::SizeOverflow)?;
        let limit = self.limits.max_decoded_bytes();
        if needed > limit {
            return Err(VectorReadError::DecodedBytesLimitExceeded { needed, limit });
        }
        self.decoded_bytes = needed;
        Ok(())
    }
}

/// 按 `limits` 重算一个已构造场景的操作数、资源引用与各类聚合预算。
fn validate_scene_limits(scene: &Scene, limits: &PayloadLimits) -> Result<(), VectorReadError> {
    let mut budget = Budget::new(*limits);
    for op in &scene.ops {
        budget.add_wire_op()?;
        budget.add_decoded_op()?;
        match op {
            SceneOp::GroupBegin {
                clip, mask, filter, ..
            } => {
                if let Some(resource) = clip {
                    add_resource_ref(&mut budget, resource)?;
                }
                if let Some(resource) = mask {
                    add_resource_ref(&mut budget, resource)?;
                }
                if let Some(resource) = filter {
                    add_resource_ref(&mut budget, resource)?;
                }
            }
            SceneOp::FillPath { path, paint, .. } => {
                add_path(&mut budget, path)?;
                add_paint(&mut budget, paint)?;
            }
            SceneOp::StrokePath {
                path, paint, dash, ..
            } => {
                add_path(&mut budget, path)?;
                add_paint(&mut budget, paint)?;
                add_items(
                    &mut budget,
                    ItemKind::DashElement,
                    dash.len(),
                    size_of::<Fixed>(),
                )?;
            }
            SceneOp::PushClip { path, .. } => add_path(&mut budget, path)?,
            SceneOp::GlyphRun {
                font, ppem, glyphs, ..
            } => {
                if *ppem == 0 {
                    return Err(CodecError::InvalidPpem.into());
                }
                add_resource_ref(&mut budget, font)?;
                add_items(
                    &mut budget,
                    ItemKind::PositionedGlyph,
                    glyphs.len(),
                    size_of::<GlyphPlacement>(),
                )?;
            }
            SceneOp::PosedGlyphRun {
                font, ppem, glyphs, ..
            } => {
                if *ppem == 0 {
                    return Err(CodecError::InvalidPpem.into());
                }
                if glyphs.iter().any(|glyph| !glyph.has_unit_tangent()) {
                    return Err(CodecError::InvalidGlyphDirection.into());
                }
                add_resource_ref(&mut budget, font)?;
                add_items(
                    &mut budget,
                    ItemKind::PositionedGlyph,
                    glyphs.len(),
                    size_of::<GlyphPose>(),
                )?;
            }
            SceneOp::Blit { texture, .. } => add_resource_ref(&mut budget, texture)?,
            SceneOp::GroupEnd
            | SceneOp::PopClip
            | SceneOp::FillRect { .. }
            | SceneOp::Border { .. }
            | SceneOp::Line { .. }
            | SceneOp::Arc { .. } => {}
        }
    }
    Ok(())
}

/// 把资源引用的消耗计入预算：token 计字节，内联路径计命令数。
fn add_resource_ref(budget: &mut Budget, resource: &ResourceRef) -> Result<(), VectorReadError> {
    match resource {
        ResourceRef::Token(token) => budget.add_string_bytes(token.len()),
        ResourceRef::Index(_) => Ok(()),
        ResourceRef::Inline(path) => add_path(budget, path),
    }
}

/// 把路径命令数量计入预算。
fn add_path(budget: &mut Budget, path: &Path) -> Result<(), VectorReadError> {
    add_items(
        budget,
        ItemKind::PathCommand,
        path.cmds.len(),
        size_of::<PathCmd>(),
    )
}

/// 校验渐变颜色的色标序列，并把色标数量计入预算。
fn add_paint(budget: &mut Budget, paint: &Paint) -> Result<(), VectorReadError> {
    let stops = match paint {
        Paint::Color(_) => return Ok(()),
        Paint::LinearGradient(gradient) => &gradient.stops,
        Paint::RadialGradient(gradient) => &gradient.stops,
    };
    if !GradientStop::sequence_is_valid(stops) {
        return Err(CodecError::InvalidGradientStops.into());
    }
    add_items(
        budget,
        ItemKind::GradientStop,
        stops.len(),
        size_of::<GradientStop>(),
    )
}

/// 把 `usize` 计数转成 `u32` 后交给预算统计。
fn add_items(
    budget: &mut Budget,
    kind: ItemKind,
    count: usize,
    item_size: usize,
) -> Result<(), VectorReadError> {
    let count = u32::try_from(count).map_err(|_| VectorReadError::SizeOverflow)?;
    budget.add_items(kind, count, item_size)
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    /// 在给定字节切片上创建游标，初始位置为 0。
    const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    /// 取出接下来的 `len` 个字节并推进游标；超出切片范围时返回 `UnexpectedEof`。
    fn take(&mut self, len: usize) -> Result<&'a [u8], VectorReadError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(VectorReadError::SizeOverflow)?;
        if end > self.buf.len() {
            return Err(CodecError::UnexpectedEof.into());
        }
        let bytes = &self.buf[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    /// 检查游标后是否至少还剩 `len` 个字节，不推进游标。
    fn ensure_remaining(&self, len: usize) -> Result<(), VectorReadError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(VectorReadError::SizeOverflow)?;
        if end > self.buf.len() {
            return Err(CodecError::UnexpectedEof.into());
        }
        Ok(())
    }

    /// 读取 1 个字节。
    fn u8(&mut self) -> Result<u8, VectorReadError> {
        Ok(self.take(1)?[0])
    }

    /// 读取一个小端 `u16`。
    fn u16(&mut self) -> Result<u16, VectorReadError> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    /// 读取一个小端 `u32`。
    fn u32(&mut self) -> Result<u32, VectorReadError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// 读取一个 LEB128 变长 `u32`，并拒绝超过 32 位的高位溢出。
    fn varuint(&mut self) -> Result<u32, VectorReadError> {
        let mut value = 0u32;
        let mut shift = 0;
        loop {
            let byte = self.u8()?;
            if shift == 28 && byte & 0xf0 != 0 {
                return Err(VectorReadError::SizeOverflow);
            }
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
            if shift >= 32 {
                return Err(CodecError::UnexpectedEof.into());
            }
        }
    }

    /// 读取切片中指定位置的字节，越界时返回 `None`。
    fn byte_at(&self, index: usize) -> Option<u8> {
        self.buf.get(index).copied()
    }
}

struct Scanner<'a> {
    cursor: Cursor<'a>,
    budget: Budget,
    depth: u32,
}

impl<'a> Scanner<'a> {
    /// 在负载主体上创建扫描器，初始深度为 0。
    fn new(body: &'a [u8], limits: PayloadLimits) -> Self {
        Self {
            cursor: Cursor::new(body),
            budget: Budget::new(limits),
            depth: 0,
        }
    }

    /// 逐条扫描主体直到遇到 `TAG_EOF`，校验分组配平与负载长度并返回累计预算。
    fn scan(mut self, payload_len: usize) -> Result<Budget, VectorReadError> {
        loop {
            let tag_pos = self.cursor.pos;
            let tag = self.cursor.u8()?;
            match tag {
                TAG_EOF => {
                    if self.depth != 0 {
                        return Err(CodecError::UnbalancedGroup.into());
                    }
                    let expected = VectorChunkHeader::SIZE
                        .checked_add(self.cursor.pos)
                        .ok_or(VectorReadError::SizeOverflow)?;
                    if expected != payload_len {
                        return Err(VectorReadError::PayloadLengthMismatch {
                            expected,
                            actual: payload_len,
                        });
                    }
                    return Ok(self.budget);
                }
                TAG_GROUP_BEGIN => {
                    self.begin_decoded_op()?;
                    self.scan_group_begin(tag_pos)?;
                }
                TAG_GROUP_END => {
                    if self.depth == 0 {
                        return Err(CodecError::UnbalancedGroup.into());
                    }
                    self.begin_decoded_op()?;
                    self.depth -= 1;
                }
                TAG_FILL_PATH | TAG_STROKE_PATH | TAG_PUSH_CLIP | TAG_POP_CLIP | TAG_FILL_RECT
                | TAG_BORDER | TAG_GLYPH_RUN | TAG_POSED_GLYPH_RUN | TAG_LINE | TAG_ARC
                | TAG_BLIT => {
                    self.begin_decoded_op()?;
                    self.scan_op(tag)?;
                }
                0x40..=0x7f => {
                    self.budget.add_wire_op()?;
                    let len = self.cursor.varuint()?;
                    let len = usize::try_from(len).map_err(|_| VectorReadError::SizeOverflow)?;
                    let _ = self.cursor.take(len)?;
                }
                other => return Err(CodecError::UnknownTag(other).into()),
            }
        }
    }

    /// 同时计一条线格式操作和一条解码后操作。
    fn begin_decoded_op(&mut self) -> Result<(), VectorReadError> {
        self.budget.add_wire_op()?;
        self.budget.add_decoded_op()
    }

    /// 扫描分组开始标记的跳过偏移、各可选槽位与资源引用，并加深分组嵌套。
    fn scan_group_begin(&mut self, tag_pos: usize) -> Result<(), VectorReadError> {
        let bits = self.cursor.varuint()?;
        let target =
            usize::try_from(self.cursor.u32()?).map_err(|_| VectorReadError::SizeOverflow)?;
        if target <= tag_pos
            || target > self.cursor.buf.len()
            || self.cursor.byte_at(target - 1) != Some(TAG_GROUP_END)
        {
            return Err(CodecError::BadSkipOffset.into());
        }
        if bits & SLOT_TRANSFORM != 0 {
            self.skip_transform()?;
        }
        if bits & SLOT_PROJECTIVE != 0 {
            self.cursor.take(crate::types::Transform3D::WIRE_SIZE)?;
        }
        if bits & SLOT_OPACITY != 0 {
            let _ = self.cursor.u8()?;
        }
        if bits & SLOT_CLIP != 0 {
            self.scan_resource_ref()?;
        }
        if bits & SLOT_MASK != 0 {
            self.scan_resource_ref()?;
        }
        if bits & SLOT_FILTER != 0 {
            self.scan_resource_ref()?;
        }
        self.depth = self
            .depth
            .checked_add(1)
            .ok_or(VectorReadError::SizeOverflow)?;
        Ok(())
    }

    /// 根据标签跳过对应操作体的各字段并校验其中的枚举取值。
    fn scan_op(&mut self, tag: u8) -> Result<(), VectorReadError> {
        match tag {
            TAG_FILL_PATH => {
                let bits = self.cursor.u8()?;
                self.scan_path()?;
                self.scan_paint()?;
                let _ = self.cursor.u8()?;
                let _ = fill_rule_from_u8(self.cursor.u8()?)?;
                self.skip_transform_if(bits)
            }
            TAG_STROKE_PATH => {
                let bits = self.cursor.u8()?;
                self.scan_path()?;
                self.scan_paint()?;
                let _ = self.cursor.take(4)?;
                let _ = self.cursor.u8()?;
                let _ = line_cap_from_u8(self.cursor.u8()?)?;
                let _ = line_join_from_u8(self.cursor.u8()?)?;
                let _ = self.cursor.take(4)?;
                self.scan_dash_elements()?;
                self.skip_transform_if(bits)
            }
            TAG_PUSH_CLIP => {
                let bits = self.cursor.u8()?;
                self.scan_path()?;
                let _ = fill_rule_from_u8(self.cursor.u8()?)?;
                self.skip_transform_if(bits)
            }
            TAG_POP_CLIP => Ok(()),
            TAG_FILL_RECT => {
                let bits = self.cursor.u8()?;
                let _ = self.cursor.take(16 + 4 + 1)?;
                self.skip_optional(bits)
            }
            TAG_BORDER => {
                let bits = self.cursor.u8()?;
                let _ = self.cursor.take(16 + 4 + 4 + 1)?;
                self.skip_optional(bits)
            }
            TAG_GLYPH_RUN | TAG_POSED_GLYPH_RUN => {
                let bits = self.cursor.u8()?;
                self.scan_resource_ref()?;
                let ppem = self.cursor.u16()?;
                if ppem == 0 {
                    return Err(CodecError::InvalidPpem.into());
                }
                let _ = self.cursor.take(8 + 4 + 1)?;
                let count = self.cursor.varuint()?;
                let count_usize =
                    usize::try_from(count).map_err(|_| VectorReadError::SizeOverflow)?;
                if tag == TAG_POSED_GLYPH_RUN {
                    self.cursor.ensure_remaining(
                        count_usize
                            .checked_mul(GlyphPose::WIRE_SIZE)
                            .ok_or(VectorReadError::SizeOverflow)?,
                    )?;
                    for _ in 0..count_usize {
                        let record = self.cursor.take(GlyphPose::WIRE_SIZE)?;
                        let tangent = GlyphPose::new(
                            0,
                            crate::types::Point::ZERO,
                            crate::types::Point::new(
                                Fixed::from_le_bytes(record[10..14].try_into().unwrap()),
                                Fixed::from_le_bytes(record[14..18].try_into().unwrap()),
                            ),
                        );
                        if !tangent.has_unit_tangent() {
                            return Err(CodecError::InvalidGlyphDirection.into());
                        }
                    }
                } else {
                    let bytes = count_usize
                        .checked_mul(GlyphPlacement::WIRE_SIZE)
                        .ok_or(VectorReadError::SizeOverflow)?;
                    let _ = self.cursor.take(bytes)?;
                }
                self.budget.add_items(
                    ItemKind::PositionedGlyph,
                    count,
                    if tag == TAG_GLYPH_RUN {
                        size_of::<GlyphPlacement>()
                    } else {
                        size_of::<GlyphPose>()
                    },
                )?;
                self.skip_transform_if(bits)
            }
            TAG_LINE => {
                let bits = self.cursor.u8()?;
                let _ = self.cursor.take(8 + 8 + 4 + 4 + 1)?;
                self.skip_transform_if(bits)
            }
            TAG_ARC => {
                let bits = self.cursor.u8()?;
                let _ = self.cursor.take(8 + 4 + 4 + 4 + 4 + 4 + 1)?;
                self.skip_transform_if(bits)
            }
            TAG_BLIT => {
                let bits = self.cursor.u8()?;
                self.scan_resource_ref()?;
                let _ = self.cursor.take(8 + 8)?;
                self.skip_optional(bits)?;
                if bits & FIELD_ALPHA != 0 {
                    let _ = self.cursor.u8()?;
                }
                if bits & FIELD_COMPOSITE != 0 {
                    let _ = composite_from_u8(self.cursor.u8()?)?;
                }
                Ok(())
            }
            _ => Err(CodecError::UnknownTag(tag).into()),
        }
    }

    /// 扫描一个资源引用（索引、token 字符串或内联路径）。
    fn scan_resource_ref(&mut self) -> Result<(), VectorReadError> {
        match self.cursor.u8()? {
            RES_KIND_INDEX => {
                let _ = self.cursor.take(4)?;
                Ok(())
            }
            RES_KIND_TOKEN => self.scan_string(),
            RES_KIND_INLINE => self.scan_path(),
            other => Err(CodecError::BadResourceKind(other).into()),
        }
    }

    /// 扫描变长字符串，累计字节预算并校验 UTF-8。
    fn scan_string(&mut self) -> Result<(), VectorReadError> {
        let len = self.cursor.varuint()?;
        let len = usize::try_from(len).map_err(|_| VectorReadError::SizeOverflow)?;
        let bytes = self.cursor.take(len)?;
        self.budget.add_string_bytes(len)?;
        str::from_utf8(bytes)
            .map(|_| ())
            .map_err(|_| CodecError::BadUtf8.into())
    }

    /// 扫描路径命令数组，按命令标签跳过对应长度并计入命令预算。
    fn scan_path(&mut self) -> Result<(), VectorReadError> {
        let count = self.cursor.varuint()?;
        let minimum = usize::try_from(count).map_err(|_| VectorReadError::SizeOverflow)?;
        self.cursor.ensure_remaining(minimum)?;
        self.budget
            .add_items(ItemKind::PathCommand, count, size_of::<PathCmd>())?;
        for _ in 0..count {
            let bytes = match self.cursor.u8()? {
                0 | 1 => 8,
                2 => 16,
                3 => 24,
                4 => 0,
                other => return Err(CodecError::UnknownTag(other).into()),
            };
            let _ = self.cursor.take(bytes)?;
        }
        Ok(())
    }

    /// 扫描绘制属性，校验渐变模式、单位与变换。
    fn scan_paint(&mut self) -> Result<(), VectorReadError> {
        match self.cursor.u8()? {
            PAINT_KIND_COLOR => {
                let _ = self.cursor.take(4)?;
                Ok(())
            }
            PAINT_KIND_LINEAR => {
                let _ = self.cursor.take(8 + 8)?;
                self.scan_gradient_stops()?;
                let _ = spread_from_u8(self.cursor.u8()?)?;
                let _ = units_from_u8(self.cursor.u8()?)?;
                self.skip_transform()
            }
            PAINT_KIND_RADIAL => {
                let _ = self.cursor.take(8 + 4 + 8 + 4)?;
                self.scan_gradient_stops()?;
                let _ = spread_from_u8(self.cursor.u8()?)?;
                let _ = units_from_u8(self.cursor.u8()?)?;
                self.skip_transform()
            }
            other => Err(CodecError::UnknownTag(other).into()),
        }
    }

    /// 扫描色标数组，校验非空、偏移单调不减且不超 1，并计入色标预算。
    fn scan_gradient_stops(&mut self) -> Result<(), VectorReadError> {
        let count = self.cursor.u32()?;
        let count_usize = usize::try_from(count).map_err(|_| VectorReadError::SizeOverflow)?;
        let bytes = count_usize
            .checked_mul(8)
            .ok_or(VectorReadError::SizeOverflow)?;
        let encoded = self.cursor.take(bytes)?;
        if count == 0 {
            return Err(CodecError::InvalidGradientStops.into());
        }
        let mut previous = Fixed::ZERO;
        for stop in encoded.chunks_exact(8) {
            let offset = Fixed::from_le_bytes([stop[0], stop[1], stop[2], stop[3]]);
            if !GradientStop::offset_follows(previous, offset) {
                return Err(CodecError::InvalidGradientStops.into());
            }
            previous = offset;
        }
        self.budget
            .add_items(ItemKind::GradientStop, count, size_of::<GradientStop>())
    }

    /// 扫描虚线元素数组并计入预算。
    fn scan_dash_elements(&mut self) -> Result<(), VectorReadError> {
        let count = self.cursor.u32()?;
        let count_usize = usize::try_from(count).map_err(|_| VectorReadError::SizeOverflow)?;
        let bytes = count_usize
            .checked_mul(4)
            .ok_or(VectorReadError::SizeOverflow)?;
        let _ = self.cursor.take(bytes)?;
        self.budget
            .add_items(ItemKind::DashElement, count, size_of::<Fixed>())
    }

    /// 当 `bits` 设置了 `FIELD_TRANSFORM` 时跳过一个变换。
    fn skip_transform_if(&mut self, bits: u8) -> Result<(), VectorReadError> {
        if bits & FIELD_TRANSFORM != 0 {
            self.skip_transform()?;
        }
        Ok(())
    }

    /// 跳过 24 字节的变换数据。
    fn skip_transform(&mut self) -> Result<(), VectorReadError> {
        let _ = self.cursor.take(24)?;
        Ok(())
    }

    /// 根据 `bits` 依次跳过可选变换、四边形与圆角字段。
    fn skip_optional(&mut self, bits: u8) -> Result<(), VectorReadError> {
        if bits & FIELD_TRANSFORM != 0 {
            self.skip_transform()?;
        }
        if bits & FIELD_QUAD != 0 {
            let _ = self.cursor.take(32)?;
        }
        if bits & FIELD_RADIUS != 0 {
            let _ = self.cursor.take(4)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::borrow::Cow;
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;
    use crate::path::Path;
    use crate::scene::{
        CompositeMode, FillRule, GradientUnits, LinearGradient, Paint, RadialGradient, ResourceRef,
        SpreadMode,
    };
    use crate::types::{Color, Point, Rect, Transform};

    /// 代表性场景的操作总数。
    const OP_COUNT: u32 = 12;
    /// 代表性场景的路径命令总数。
    const PATH_COUNT: u32 = 6;
    /// 代表性场景的渐变色标总数。
    const STOP_COUNT: u32 = 3;
    /// 代表性场景的虚线元素总数。
    const DASH_COUNT: u32 = 2;
    /// 代表性场景的定位字形总数。
    const GLYPH_COUNT: u32 = 2;
    /// 代表性场景的拥有所有权的字符串字节总数。
    const STRING_BYTES: usize = 1;

    /// 把整数转成 Q24.8 定点数。
    fn fixed(value: i32) -> Fixed {
        Fixed::from_int(value)
    }

    /// 用两个整数坐标构造定点数点。
    fn point(x: i32, y: i32) -> Point {
        Point {
            x: fixed(x),
            y: fixed(y),
        }
    }

    /// 用给定种子派生一个各通道可区分的测试颜色，alpha 固定为 255。
    fn color(value: u8) -> Color {
        Color {
            r: value,
            g: value.wrapping_add(1),
            b: value.wrapping_add(2),
            a: 255,
        }
    }

    /// 构造只包含一条 `Close` 命令的路径。
    fn one_command_path() -> Path {
        Path::from_cmds(vec![PathCmd::Close])
    }

    /// 构造覆盖全部已发布操作类型的代表性场景。
    fn representative_scene() -> Scene {
        let transform = Transform::translate(fixed(1), fixed(2));
        let quad = Some([point(0, 0), point(2, 0), point(2, 2), point(0, 2)]);
        Scene::from_ops(vec![
            SceneOp::GroupBegin {
                transform: Some(transform),
                projective: None,
                opacity: Some(200),
                clip: Some(ResourceRef::Token(String::from("c"))),
                mask: Some(ResourceRef::Inline(one_command_path())),
                filter: Some(ResourceRef::Index(7)),
                disjoint_hint: true,
            },
            SceneOp::PushClip {
                path: one_command_path(),
                transform,
                fill_rule: FillRule::EvenOdd,
            },
            SceneOp::PopClip,
            SceneOp::FillPath {
                path: Path::from_cmds(vec![
                    PathCmd::MoveTo(point(0, 0)),
                    PathCmd::LineTo(point(3, 4)),
                ]),
                transform,
                paint: Paint::LinearGradient(LinearGradient {
                    start: point(0, 0),
                    end: point(4, 4),
                    stops: Cow::Owned(vec![
                        GradientStop {
                            offset: Fixed::ZERO,
                            color: color(1),
                        },
                        GradientStop {
                            offset: Fixed::ONE,
                            color: color(2),
                        },
                    ]),
                    spread: SpreadMode::Pad,
                    units: GradientUnits::UserSpaceOnUse,
                    transform,
                }),
                opa: 240,
                fill_rule: FillRule::NonZero,
            },
            SceneOp::StrokePath {
                path: one_command_path(),
                transform,
                paint: Paint::RadialGradient(RadialGradient {
                    center: point(2, 2),
                    radius: fixed(2),
                    focal: point(1, 1),
                    focal_radius: fixed(1),
                    stops: Cow::Owned(vec![GradientStop {
                        offset: Fixed::ZERO,
                        color: color(3),
                    }]),
                    spread: SpreadMode::Reflect,
                    units: GradientUnits::ObjectBoundingBox,
                    transform,
                }),
                width: fixed(1),
                opa: 230,
                line_cap: crate::scene::LineCap::Round,
                line_join: crate::scene::LineJoin::Bevel,
                miter_limit: fixed(4),
                dash: Cow::Owned(vec![fixed(1), fixed(2)]),
            },
            SceneOp::FillRect {
                area: Rect {
                    x: fixed(0),
                    y: fixed(0),
                    w: fixed(4),
                    h: fixed(3),
                },
                transform,
                quad,
                color: color(4),
                radius: fixed(1),
                opa: 220,
            },
            SceneOp::Border {
                area: Rect {
                    x: fixed(0),
                    y: fixed(0),
                    w: fixed(4),
                    h: fixed(3),
                },
                transform,
                quad,
                color: color(5),
                width: fixed(1),
                radius: fixed(1),
                opa: 210,
            },
            SceneOp::GlyphRun {
                font: ResourceRef::Index(3),
                ppem: 18,
                pos: point(1, 2),
                transform,
                color: color(7),
                opa: 195,
                glyphs: vec![
                    GlyphPlacement::new(42, point(0, 14)),
                    GlyphPlacement::new(43, point(9, 14)).with_offset(point(0, -1)),
                ],
            },
            SceneOp::Line {
                p1: point(0, 0),
                p2: point(3, 3),
                transform,
                color: color(7),
                width: fixed(1),
                opa: 190,
            },
            SceneOp::Arc {
                center: point(2, 2),
                transform,
                radius: fixed(2),
                start_angle: Fixed::ZERO,
                end_angle: fixed(1),
                color: color(8),
                width: fixed(1),
                opa: 180,
            },
            SceneOp::Blit {
                texture: ResourceRef::Inline(one_command_path()),
                pos: point(0, 0),
                size: point(2, 2),
                transform,
                quad,
                opa: 170,
                radius: fixed(1),
                composite: CompositeMode::Multiply,
            },
            SceneOp::GroupEnd,
        ])
    }

    /// 按代表性场景的各组件数量计算解码后的字节总量。
    fn decoded_bytes() -> usize {
        OP_COUNT as usize * size_of::<SceneOp>()
            + PATH_COUNT as usize * size_of::<PathCmd>()
            + STOP_COUNT as usize * size_of::<GradientStop>()
            + DASH_COUNT as usize * size_of::<Fixed>()
            + GLYPH_COUNT as usize * size_of::<GlyphPlacement>()
            + STRING_BYTES
    }

    /// 构造恰好等于代表性场景各项用量的预算上限。
    fn exact_limits() -> PayloadLimits {
        PayloadLimits::HOST
            .with_max_scene_ops(OP_COUNT)
            .with_max_path_commands(PATH_COUNT)
            .with_max_gradient_stops(STOP_COUNT)
            .with_max_dash_elements(DASH_COUNT)
            .with_max_positioned_glyphs(GLYPH_COUNT)
            .with_max_string_bytes(STRING_BYTES)
            .with_max_decoded_bytes(decoded_bytes())
    }

    /// 用给定主体构造带正确头部与 CRC 的 `VECTOR` 负载。
    fn payload_from_body(body: &[u8]) -> Vec<u8> {
        let mut payload = Vec::with_capacity(VectorChunkHeader::SIZE + body.len());
        payload.push(VectorChunkHeader::MAGIC);
        payload.push(VERSION);
        payload.push(DEFAULT_SCALE);
        payload.push(0);
        payload.extend_from_slice(&crate::crc32::compute(body).to_le_bytes());
        payload.extend_from_slice(body);
        payload
    }

    /// 重新计算并写回负载头部的 CRC32。
    fn refresh_payload_crc(payload: &mut [u8]) {
        let crc = crate::crc32::compute(&payload[VectorChunkHeader::SIZE..]);
        payload[4..8].copy_from_slice(&crc.to_le_bytes());
    }

    #[derive(Default)]
    struct TrackingAllocator {
        calls: usize,
        fail_at: Option<usize>,
        reserve_requests: Vec<usize>,
        string_requests: Vec<usize>,
    }

    impl TrackingAllocator {
        /// 构造一个在第 `call` 次分配时失败的分配器。
        fn failing_at(call: usize) -> Self {
            Self {
                fail_at: Some(call),
                ..Self::default()
            }
        }

        /// 记录一次分配调用，若命中失败位置则返回 `AllocationFailed`。
        fn begin_call(&mut self) -> Result<(), VectorReadError> {
            let call = self.calls;
            self.calls += 1;
            if self.fail_at == Some(call) {
                Err(VectorReadError::AllocationFailed)
            } else {
                Ok(())
            }
        }
    }

    impl DecodeAllocator for TrackingAllocator {
        type Error = VectorReadError;

        /// 记录预留请求数，经调用计数后尝试为向量精确预留额外容量。
        fn reserve<T>(
            &mut self,
            values: &mut Vec<T>,
            additional: usize,
        ) -> Result<(), Self::Error> {
            self.reserve_requests.push(additional);
            self.begin_call()?;
            values
                .try_reserve_exact(additional)
                .map_err(|_| VectorReadError::AllocationFailed)
        }

        /// 记录字符串长度，经调用计数后复制为拥有所有权的 `String`。
        fn copy_string(&mut self, value: &str) -> Result<String, Self::Error> {
            self.string_requests.push(value.len());
            self.begin_call()?;
            let mut string = String::new();
            string
                .try_reserve_exact(value.len())
                .map_err(|_| VectorReadError::AllocationFailed)?;
            string.push_str(value);
            Ok(string)
        }
    }

    /// 断言代表性场景在精确预算下能通过预检并成功往返解码。
    #[test]
    fn accepts_every_shipped_op_and_exact_component_budgets() {
        let scene = representative_scene();
        let payload = scene.encode().unwrap();
        assert_eq!(Scene::preflight(&payload, &exact_limits()), Ok(()));
        assert_eq!(
            Scene::decode_with_limits(&payload, &exact_limits()),
            Ok(scene)
        );
    }

    /// 断言类型化场景校验与预检预算模型对每种超限情况给出一致的错误。
    #[test]
    fn typed_scene_validation_uses_the_preflight_budget_model() {
        let scene = representative_scene();
        let exact = exact_limits();
        assert_eq!(scene.validate_limits(&exact), Ok(()));
        assert_eq!(
            scene.validate_limits(&exact.with_max_scene_ops(OP_COUNT - 1)),
            Err(VectorReadError::TooManySceneOps {
                count: OP_COUNT,
                limit: OP_COUNT - 1,
            })
        );
        assert_eq!(
            scene.validate_limits(&exact.with_max_path_commands(PATH_COUNT - 1)),
            Err(VectorReadError::TooManyPathCommands {
                count: PATH_COUNT,
                limit: PATH_COUNT - 1,
            })
        );
        assert_eq!(
            scene.validate_limits(&exact.with_max_gradient_stops(STOP_COUNT - 1)),
            Err(VectorReadError::TooManyGradientStops {
                count: STOP_COUNT,
                limit: STOP_COUNT - 1,
            })
        );
        assert_eq!(
            scene.validate_limits(&exact.with_max_dash_elements(DASH_COUNT - 1)),
            Err(VectorReadError::TooManyDashElements {
                count: DASH_COUNT,
                limit: DASH_COUNT - 1,
            })
        );
        assert_eq!(
            scene.validate_limits(&exact.with_max_string_bytes(STRING_BYTES - 1)),
            Err(VectorReadError::StringBytesLimitExceeded {
                needed: STRING_BYTES,
                limit: STRING_BYTES - 1,
            })
        );
        assert_eq!(
            scene.validate_limits(&exact.with_max_decoded_bytes(decoded_bytes() - 1)),
            Err(VectorReadError::DecodedBytesLimitExceeded {
                needed: decoded_bytes(),
                limit: decoded_bytes() - 1,
            })
        );
    }

    /// 断言每处拥有所有权的预留分配失败都被报告为 `AllocationFailed`。
    #[test]
    fn bounded_decode_reports_each_owned_reserve_failure() {
        let scene = representative_scene();
        let payload = scene.encode().unwrap();
        let mut successful = TrackingAllocator::default();
        assert_eq!(
            decode_payload_with_allocator(&payload, &exact_limits(), &mut successful),
            Ok(scene)
        );
        assert!(successful.calls > 1);

        for fail_at in 0..successful.calls {
            let mut failing = TrackingAllocator::failing_at(fail_at);
            assert_eq!(
                decode_payload_with_allocator(&payload, &exact_limits(), &mut failing),
                Err(VectorReadError::AllocationFailed),
                "allocation call {fail_at} did not fail"
            );
            assert_eq!(failing.calls, fail_at + 1);
        }
    }

    /// 断言预算超限时解码在首次内存预留之前就结束。
    #[test]
    fn bounded_decode_completes_preflight_before_the_first_reserve() {
        let payload = representative_scene().encode().unwrap();
        let limits = exact_limits().with_max_scene_ops(OP_COUNT - 1);
        let mut allocator = TrackingAllocator::failing_at(0);
        assert_eq!(
            decode_payload_with_allocator(&payload, &limits, &mut allocator),
            Err(VectorReadError::TooManySceneOps {
                count: OP_COUNT,
                limit: OP_COUNT - 1,
            })
        );
        assert_eq!(allocator.calls, 0);
    }

    /// 断言每一项聚合预算都能在预检阶段被拦截。
    #[test]
    fn enforces_every_aggregate_budget() {
        let payload = representative_scene().encode().unwrap();
        let exact = exact_limits();

        assert_eq!(
            Scene::preflight(&payload, &exact.with_max_scene_ops(OP_COUNT - 1)),
            Err(VectorReadError::TooManySceneOps {
                count: OP_COUNT,
                limit: OP_COUNT - 1,
            })
        );
        assert_eq!(
            Scene::preflight(&payload, &exact.with_max_path_commands(PATH_COUNT - 1),),
            Err(VectorReadError::TooManyPathCommands {
                count: PATH_COUNT,
                limit: PATH_COUNT - 1,
            })
        );
        assert_eq!(
            Scene::preflight(&payload, &exact.with_max_gradient_stops(STOP_COUNT - 1),),
            Err(VectorReadError::TooManyGradientStops {
                count: STOP_COUNT,
                limit: STOP_COUNT - 1,
            })
        );
        assert_eq!(
            Scene::preflight(&payload, &exact.with_max_dash_elements(DASH_COUNT - 1),),
            Err(VectorReadError::TooManyDashElements {
                count: DASH_COUNT,
                limit: DASH_COUNT - 1,
            })
        );
        assert_eq!(
            Scene::preflight(&payload, &exact.with_max_positioned_glyphs(GLYPH_COUNT - 1),),
            Err(VectorReadError::TooManyPositionedGlyphs {
                count: GLYPH_COUNT,
                limit: GLYPH_COUNT - 1,
            })
        );
        assert_eq!(
            Scene::preflight(&payload, &exact.with_max_string_bytes(STRING_BYTES - 1),),
            Err(VectorReadError::StringBytesLimitExceeded {
                needed: STRING_BYTES,
                limit: STRING_BYTES - 1,
            })
        );
        assert_eq!(
            Scene::preflight(&payload, &exact.with_max_decoded_bytes(decoded_bytes() - 1),),
            Err(VectorReadError::DecodedBytesLimitExceeded {
                needed: decoded_bytes(),
                limit: decoded_bytes() - 1,
            })
        );
    }

    /// 断言头部魔数、版本、缩放、标志、CRC 与负载精确结束位置都被校验。
    #[test]
    fn validates_fixed_header_crc_and_exact_payload_end() {
        let valid = payload_from_body(&[TAG_EOF]);
        let zero = PayloadLimits::HOST
            .with_max_scene_ops(0)
            .with_max_path_commands(0)
            .with_max_gradient_stops(0)
            .with_max_dash_elements(0)
            .with_max_string_bytes(0)
            .with_max_decoded_bytes(0);
        assert_eq!(Scene::preflight(&valid, &zero), Ok(()));
        for available in 0..VectorChunkHeader::SIZE {
            assert_eq!(
                Scene::preflight(&valid[..available], &PayloadLimits::HOST),
                Err(VectorReadError::Codec(CodecError::UnexpectedEof))
            );
        }

        let mut magic = valid.clone();
        magic[0] = 0xff;
        assert_eq!(
            Scene::preflight(&magic, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::BadMagic))
        );

        let mut version = valid.clone();
        version[1] = VERSION + 1;
        assert_eq!(
            Scene::preflight(&version, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::UnknownVersion(
                VERSION + 1
            )))
        );

        let mut scale = valid.clone();
        scale[2] = DEFAULT_SCALE + 1;
        assert_eq!(
            Scene::preflight(&scale, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::UnsupportedScale(
                DEFAULT_SCALE + 1
            )))
        );

        let mut flags = valid.clone();
        flags[3] = 1;
        assert_eq!(
            Scene::preflight(&flags, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::UnknownFlags(1)))
        );

        let mut crc = valid.clone();
        crc[8] = TAG_POP_CLIP;
        assert!(matches!(
            Scene::preflight(&crc, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::CrcMismatch { .. }))
        ));

        let trailing = payload_from_body(&[TAG_EOF, 0xaa]);
        assert_eq!(
            Scene::preflight(&trailing, &PayloadLimits::HOST),
            Err(VectorReadError::PayloadLengthMismatch {
                expected: VectorChunkHeader::SIZE + 1,
                actual: VectorChunkHeader::SIZE + 2,
            })
        );
        assert_eq!(Scene::decode(&trailing), Ok(Scene::default()));

        let empty_body = payload_from_body(&[]);
        assert_eq!(
            Scene::preflight(&empty_body, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::UnexpectedEof))
        );
    }

    /// 断言未知扩展记录受操作数预算约束，但不计入解码字节。
    #[test]
    fn bounds_extension_records_without_charging_decoded_bytes() {
        let payload = payload_from_body(&[0x40, 0, 0x7f, 1, 0xaa, TAG_EOF]);
        let exact = PayloadLimits::HOST
            .with_max_scene_ops(2)
            .with_max_decoded_bytes(0);
        assert_eq!(Scene::preflight(&payload, &exact), Ok(()));
        let mut allocator = TrackingAllocator::default();
        assert_eq!(
            decode_payload_with_allocator(&payload, &exact, &mut allocator),
            Ok(Scene::default())
        );
        assert_eq!(allocator.reserve_requests, vec![0]);
        assert!(allocator.string_requests.is_empty());
        assert_eq!(
            Scene::preflight(&payload, &exact.with_max_scene_ops(1)),
            Err(VectorReadError::TooManySceneOps { count: 2, limit: 1 })
        );

        let truncated = payload_from_body(&[0x40, 2, 0xaa]);
        assert_eq!(
            Scene::preflight(&truncated, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::UnexpectedEof))
        );
    }

    /// 断言声明的变长长度必须在应用调用方上限前位于负载范围内，溢出时报 `SizeOverflow`。
    #[test]
    fn declared_lengths_must_fit_before_caller_limits_are_applied() {
        let mut path = vec![TAG_PUSH_CLIP, 0];
        super::super::write_varuint(&mut path, u32::MAX);
        let path = payload_from_body(&path);
        assert_eq!(
            Scene::preflight(&path, &PayloadLimits::HOST.with_max_path_commands(0),),
            Err(VectorReadError::Codec(CodecError::UnexpectedEof))
        );

        let mut token = vec![TAG_GLYPH_RUN, 0, RES_KIND_TOKEN];
        super::super::write_varuint(&mut token, u32::MAX);
        let token = payload_from_body(&token);
        assert_eq!(
            Scene::preflight(&token, &PayloadLimits::HOST.with_max_string_bytes(0)),
            Err(VectorReadError::Codec(CodecError::UnexpectedEof))
        );

        let overflow = payload_from_body(&[0x40, 0xff, 0xff, 0xff, 0xff, 0x10]);
        assert_eq!(
            Scene::preflight(&overflow, &PayloadLimits::HOST),
            Err(VectorReadError::SizeOverflow)
        );
    }

    /// 断言非法 UTF-8、未知标签、不配平分组与错误跳过偏移都会被拒绝。
    #[test]
    fn validates_utf8_tags_groups_and_skip_offsets() {
        let invalid_token =
            payload_from_body(&[TAG_GLYPH_RUN, 0, RES_KIND_TOKEN, 1, 0xff, TAG_EOF]);
        assert_eq!(
            Scene::preflight(&invalid_token, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::BadUtf8))
        );

        let unknown = payload_from_body(&[0x3f, TAG_EOF]);
        assert_eq!(
            Scene::preflight(&unknown, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::UnknownTag(0x3f)))
        );

        let unbalanced = payload_from_body(&[TAG_GROUP_END, TAG_EOF]);
        assert_eq!(
            Scene::preflight(&unbalanced, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::UnbalancedGroup))
        );

        let mut bad_skip = vec![TAG_GROUP_BEGIN, 0];
        bad_skip.extend_from_slice(&2u32.to_le_bytes());
        bad_skip.push(TAG_EOF);
        let bad_skip = payload_from_body(&bad_skip);
        assert_eq!(
            Scene::preflight(&bad_skip, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::BadSkipOffset))
        );
    }

    /// 断言任意前缀截断的复杂主体都会被拒绝而不会 panic。
    #[test]
    fn every_truncated_complex_body_is_rejected_without_panicking() {
        let payload = representative_scene().encode().unwrap();
        let body = &payload[VectorChunkHeader::SIZE..];
        for available in 0..body.len() {
            let truncated = payload_from_body(&body[..available]);
            assert!(
                Scene::preflight(&truncated, &PayloadLimits::HOST).is_err(),
                "accepted body prefix of {available} bytes"
            );
        }
    }

    /// 断言带方向字形的预检会拒绝截断主体与非单位切线方向。
    #[test]
    fn posed_run_preflight_rejects_truncation_and_non_unit_direction() {
        let scene = Scene::from_ops(vec![SceneOp::PosedGlyphRun {
            font: ResourceRef::Index(1),
            ppem: 16,
            pos: Point::ZERO,
            transform: Transform::IDENTITY,
            color: color(1),
            opa: 255,
            glyphs: vec![GlyphPose::new(
                7,
                point(2, 3),
                Point::new(Fixed::ONE, Fixed::ZERO),
            )],
        }]);
        let payload = scene.encode().unwrap();
        let body = &payload[VectorChunkHeader::SIZE..];
        for available in 0..body.len() {
            let truncated = payload_from_body(&body[..available]);
            assert!(Scene::preflight(&truncated, &PayloadLimits::HOST).is_err());
        }

        let mut invalid = payload;
        invalid[VectorChunkHeader::SIZE + 33..VectorChunkHeader::SIZE + 41].fill(0);
        refresh_payload_crc(&mut invalid);
        assert_eq!(
            Scene::preflight(&invalid, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::InvalidGlyphDirection))
        );
    }

    /// 断言保留字段位与非最短编码的变长整数与旧版编解码器行为一致。
    #[test]
    fn retained_field_bits_and_nonminimal_varuint_match_the_legacy_codec() {
        let scene = Scene::from_ops(vec![SceneOp::FillRect {
            area: Rect {
                x: Fixed::ZERO,
                y: Fixed::ZERO,
                w: Fixed::ONE,
                h: Fixed::ONE,
            },
            transform: Transform::IDENTITY,
            quad: None,
            color: color(9),
            radius: Fixed::ZERO,
            opa: 255,
        }]);
        let mut unknown_field = scene.encode().unwrap();
        unknown_field[VectorChunkHeader::SIZE + 1] |= 0x80;
        refresh_payload_crc(&mut unknown_field);
        assert_eq!(
            Scene::preflight(&unknown_field, &PayloadLimits::HOST),
            Ok(())
        );
        assert!(Scene::decode(&unknown_field).is_ok());

        let unknown_slot = payload_from_body(&[
            TAG_GROUP_BEGIN,
            0x80,
            0x01,
            8,
            0,
            0,
            0,
            TAG_GROUP_END,
            TAG_EOF,
        ]);
        assert_eq!(
            Scene::preflight(&unknown_slot, &PayloadLimits::HOST),
            Ok(())
        );
        assert!(Scene::decode(&unknown_slot).is_ok());

        let nonminimal = payload_from_body(&[0x40, 0x80, 0, TAG_EOF]);
        assert_eq!(Scene::preflight(&nonminimal, &PayloadLimits::HOST), Ok(()));
        assert!(Scene::decode(&nonminimal).is_ok());
    }

    /// 断言非法色标序列在分配内存或写出输出之前就报错，且输出缓冲保持不变。
    #[test]
    fn gradient_stops_fail_before_allocating_or_writing_output() {
        let mut scene = representative_scene();
        let gradient = scene
            .ops
            .iter_mut()
            .find_map(|op| match op {
                SceneOp::FillPath {
                    paint: Paint::LinearGradient(gradient),
                    ..
                } => Some(gradient),
                _ => None,
            })
            .unwrap();
        gradient.stops = Cow::Owned(vec![
            GradientStop {
                offset: Fixed::ONE,
                color: color(1),
            },
            GradientStop {
                offset: Fixed::ZERO,
                color: color(2),
            },
        ]);

        assert_eq!(scene.encode(), Err(CodecError::InvalidGradientStops));
        assert_eq!(
            scene.validate_limits(&PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::InvalidGradientStops))
        );
        let mut output = [0xa5; 512];
        assert!(scene.encode_payload_into(&mut output).is_err());
        assert!(output.iter().all(|byte| *byte == 0xa5));

        let stop_bytes = |offsets: &[Fixed]| {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(&(offsets.len() as u32).to_le_bytes());
            for offset in offsets {
                bytes.extend_from_slice(&offset.to_le_bytes());
                bytes.extend_from_slice(&[1, 2, 3, 4]);
            }
            bytes
        };
        for offsets in [
            &[][..],
            &[Fixed::from_int(-1)][..],
            &[Fixed::from_int(2)][..],
            &[Fixed::ONE, Fixed::ZERO][..],
        ] {
            let bytes = stop_bytes(offsets);
            assert_eq!(
                Scanner::new(&bytes, PayloadLimits::HOST).scan_gradient_stops(),
                Err(VectorReadError::Codec(CodecError::InvalidGradientStops))
            );
        }
        let valid = stop_bytes(&[Fixed::ZERO, Fixed::ZERO, Fixed::ONE]);
        assert_eq!(
            Scanner::new(&valid, PayloadLimits::HOST).scan_gradient_stops(),
            Ok(())
        );

        let mut payload = representative_scene().encode().unwrap();
        let encoded_stops = [
            2, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 255, 0, 1, 0, 0, 2, 3, 4, 255,
        ];
        let offset = payload
            .windows(encoded_stops.len())
            .position(|window| window == encoded_stops)
            .unwrap();
        payload[offset + 4..offset + 8].copy_from_slice(&Fixed::from_int(2).to_le_bytes());
        refresh_payload_crc(&mut payload);
        assert_eq!(
            Scene::preflight(&payload, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::InvalidGradientStops))
        );
        assert_eq!(
            Scene::decode_with_limits(&payload, &PayloadLimits::HOST),
            Err(VectorReadError::Codec(CodecError::InvalidGradientStops))
        );
        assert_eq!(
            Scene::decode(&payload),
            Err(CodecError::InvalidGradientStops)
        );
    }
}
