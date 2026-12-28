use alloc::vec::Vec;

use super::{
    ByteSink, CodecError, DEFAULT_SCALE, FIELD_ALPHA, FIELD_COMPOSITE, FIELD_QUAD, FIELD_RADIUS,
    FIELD_TRANSFORM, SLOT_CLIP, SLOT_DISJOINT_HINT, SLOT_FILTER, SLOT_MASK, SLOT_OPACITY,
    SLOT_PROJECTIVE, SLOT_TRANSFORM, TAG_EOF, TAG_GROUP_BEGIN, TAG_GROUP_END, VERSION, field_bits,
    write_op, write_resource_ref, write_transform, write_transform_3d, write_varuint,
};
use crate::path::{Path, PathCmd};
use crate::scene::{
    GlyphPlacement, GlyphPose, Paint, ResourceRef, Scene, SceneOp, VectorChunkHeader,
    VectorReadError,
};

/// 编码规范 MIRX VECTOR 载荷失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum VectorEncodeError {
    /// 场景无法生成结构合法的 VECTOR 载荷。
    InvalidPayload(VectorReadError),
    /// 调用方提供的输出切片容纳不下完整载荷。
    BufferTooSmall { needed: usize, available: usize },
    /// 无法预留精确大小的输出分配。
    AllocationFailed,
}

impl From<VectorReadError> for VectorEncodeError {
    /// 把 `VectorReadError` 包装为 `VectorEncodeError::InvalidPayload`。
    ///
    /// # 参数
    /// - `value`: 底层读取错误
    ///
    /// # 返回值
    /// 包装后的编码错误
    fn from(value: VectorReadError) -> Self {
        Self::InvalidPayload(value)
    }
}

impl Scene {
    /// 返回该场景规范 VECTOR 载荷的精确字节数。
    pub fn encoded_payload_len(&self) -> Result<usize, VectorEncodeError> {
        Ok(self.payload_plan()?.encoded_len())
    }

    /// 把规范 VECTOR 载荷编码到 `out` 的起始位置。
    ///
    /// 在检查输出容量之前会完整校验场景。出错时 `out` 保持不变，成功时保留未使用的尾部字节。
    pub fn encode_payload_into(&self, out: &mut [u8]) -> Result<usize, VectorEncodeError> {
        self.payload_plan()?.copy_payload_into(out)
    }

    /// 分配并编码一份长度精确的规范 VECTOR 载荷。
    pub fn encode_payload(&self) -> Result<Vec<u8>, VectorEncodeError> {
        self.payload_plan()?.payload_to_vec()
    }

    /// 校验场景并计算长度，返回可复用的载荷编码计划。
    ///
    /// # 返回值
    /// 包含场景引用、操作体长度与载荷总长度的 `VectorPayloadPlan`
    ///
    /// # 错误
    /// 场景结构非法（如分组不平衡、`ppem` 为 0、字形方向非法）或长度溢出时返回对应的 `VectorEncodeError`
    pub(crate) fn payload_plan(&self) -> Result<VectorPayloadPlan<'_>, VectorEncodeError> {
        VectorPayloadPlan::new(self)
    }

    /// 使用可注入的预留回调编码一份精确长度的 VECTOR 载荷。
    ///
    /// # 参数
    /// - `reserve`: 接收输出向量与所需字节数的预留回调
    ///
    /// # 返回值
    /// 编码完成的载荷字节向量
    ///
    /// # 错误
    /// 场景规划失败或预留回调返回错误时返回对应的 `VectorEncodeError`
    #[cfg(test)]
    fn encode_payload_with(
        &self,
        reserve: impl FnOnce(&mut Vec<u8>, usize) -> Result<(), VectorEncodeError>,
    ) -> Result<Vec<u8>, VectorEncodeError> {
        self.payload_plan()?.payload_to_vec_with(reserve)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct VectorPayloadPlan<'a> {
    scene: &'a Scene,
    body_len: usize,
    payload_len: usize,
}

impl<'a> VectorPayloadPlan<'a> {
    /// 校验场景操作并计算操作体与载荷长度。
    ///
    /// # 参数
    /// - `scene`: 待编码的场景
    ///
    /// # 错误
    /// 场景结构非法或长度溢出时返回对应的 `VectorEncodeError`
    fn new(scene: &'a Scene) -> Result<Self, VectorEncodeError> {
        let body_len = checked_body_len(scene)?;
        let payload_len = checked_payload_len(body_len)?;
        Ok(Self {
            scene,
            body_len,
            payload_len,
        })
    }

    /// 返回规划阶段计算好的载荷总字节数。
    pub(crate) const fn encoded_len(self) -> usize {
        self.payload_len
    }

    /// 把载荷写入 `out` 的起始位置并返回写入的字节数。
    ///
    /// # 参数
    /// - `out`: 目标字节切片
    ///
    /// # 返回值
    /// 写入的载荷字节数
    ///
    /// # 错误
    /// `out` 长度不足时返回 `VectorEncodeError::BufferTooSmall`
    pub(crate) fn copy_payload_into(self, out: &mut [u8]) -> Result<usize, VectorEncodeError> {
        let needed = self.encoded_len();
        if out.len() < needed {
            return Err(VectorEncodeError::BufferTooSmall {
                needed,
                available: out.len(),
            });
        }
        self.emit_payload(&mut out[..needed]);
        Ok(needed)
    }

    /// 分配精确长度的向量并写入载荷。
    ///
    /// # 返回值
    /// 完整的载荷字节向量
    ///
    /// # 错误
    /// 容量预留失败时返回 `VectorEncodeError::AllocationFailed`
    pub(crate) fn payload_to_vec(self) -> Result<Vec<u8>, VectorEncodeError> {
        self.payload_to_vec_with(|out, needed| {
            out.try_reserve_exact(needed)
                .map_err(|_| VectorEncodeError::AllocationFailed)
        })
    }

    /// 使用自定义预留回调分配精确长度的向量并写入载荷。
    ///
    /// # 参数
    /// - `reserve`: 接收输出向量与所需字节数的预留回调
    ///
    /// # 返回值
    /// 完整的载荷字节向量
    ///
    /// # 错误
    /// 预留回调返回的错误会原样向上传播
    fn payload_to_vec_with(
        self,
        reserve: impl FnOnce(&mut Vec<u8>, usize) -> Result<(), VectorEncodeError>,
    ) -> Result<Vec<u8>, VectorEncodeError> {
        let needed = self.encoded_len();
        let mut out = Vec::new();
        reserve(&mut out, needed)?;
        out.resize(needed, 0);
        self.emit_payload(&mut out);
        Ok(out)
    }

    /// 把头部与操作体写入已按载荷长度准备好的输出切片。
    ///
    /// # 参数
    /// - `out`: 长度恰好为载荷总字节数的输出切片
    ///
    /// # Panic
    /// `out` 长度与计划不符时触发 `debug_assert_eq!`；内部 `expect` 依赖前置的长度校验与分组平衡校验，违反时 panic
    fn emit_payload(self, out: &mut [u8]) {
        debug_assert_eq!(out.len(), self.payload_len);
        out.fill(0);
        let (header, body) = out.split_at_mut(VectorChunkHeader::SIZE);

        {
            let mut writer = SliceWriter::new(body);
            let mut group_head = None;
            for op in &self.scene.ops {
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
                        writer.push(TAG_GROUP_BEGIN);
                        let bits = group_bits(
                            transform,
                            projective,
                            opacity,
                            clip,
                            mask,
                            filter,
                            *disjoint_hint,
                        );
                        write_varuint(&mut writer, bits);
                        let patch_pos = writer.position();
                        let previous = group_head
                            .map(|position| {
                                u32::try_from(position).expect("validated VECTOR group offset")
                            })
                            .unwrap_or(0);
                        writer.extend_from_slice(&previous.to_le_bytes());
                        if let Some(transform) = transform {
                            write_transform(&mut writer, *transform);
                        }
                        if let Some(value) = projective.filter(|value| !value.is_identity()) {
                            write_transform_3d(&mut writer, value);
                        }
                        if let Some(opacity) = opacity {
                            writer.push(*opacity);
                        }
                        if let Some(clip) = clip {
                            write_resource_ref(&mut writer, clip);
                        }
                        if let Some(mask) = mask {
                            write_resource_ref(&mut writer, mask);
                        }
                        if let Some(filter) = filter {
                            write_resource_ref(&mut writer, filter);
                        }
                        group_head = Some(patch_pos);
                    }
                    SceneOp::GroupEnd => {
                        let patch_pos = group_head.expect("validated VECTOR group balance");
                        let previous = writer.read_u32(patch_pos);
                        group_head = if previous == 0 {
                            None
                        } else {
                            Some(usize::try_from(previous).expect("u32 fits usize"))
                        };
                        writer.push(TAG_GROUP_END);
                        let target = u32::try_from(writer.position())
                            .expect("validated VECTOR group target");
                        writer.patch_u32(patch_pos, target);
                    }
                    _ => write_op(&mut writer, op).expect("validated non-group VECTOR op"),
                }
            }
            debug_assert!(group_head.is_none());
            writer.push(TAG_EOF);
            debug_assert_eq!(writer.position(), self.body_len);
        }

        let crc = crate::crc32::compute(body);
        header[0] = VectorChunkHeader::MAGIC;
        header[1] = VERSION;
        header[2] = DEFAULT_SCALE;
        header[3] = 0;
        header[4..8].copy_from_slice(&crc.to_le_bytes());
    }
}

#[derive(Clone, Copy, Default)]
struct CheckedLen(usize);

impl CheckedLen {
    /// 用初始累计字节数创建长度累加器。
    const fn new(value: usize) -> Self {
        Self(value)
    }

    /// 累加字节数。
    ///
    /// # 参数
    /// - `bytes`: 追加的字节数
    ///
    /// # 错误
    /// 加法溢出时返回表示尺寸溢出的 `VectorEncodeError`
    fn add(&mut self, bytes: usize) -> Result<(), VectorEncodeError> {
        self.0 = self.0.checked_add(bytes).ok_or_else(size_overflow)?;
        Ok(())
    }

    /// 累加 `count * item_size` 字节。
    ///
    /// # 参数
    /// - `count`: 元素个数
    /// - `item_size`: 单个元素字节数
    ///
    /// # 错误
    /// 乘法或加法溢出时返回表示尺寸溢出的 `VectorEncodeError`
    fn add_product(&mut self, count: usize, item_size: usize) -> Result<(), VectorEncodeError> {
        let bytes = count.checked_mul(item_size).ok_or_else(size_overflow)?;
        self.add(bytes)
    }

    /// 返回累计的字节数。
    const fn get(self) -> usize {
        self.0
    }
}

/// 计算场景操作体编码后的精确字节数并校验结构合法。
///
/// # 参数
/// - `scene`: 待测量场景
///
/// # 返回值
/// 包含结束标记在内的操作体字节数
///
/// # 错误
/// 分组不平衡时返回 `CodecError::UnbalancedGroup` 对应的编码错误；操作长度计算失败时传播对应错误
fn checked_body_len(scene: &Scene) -> Result<usize, VectorEncodeError> {
    let mut len = CheckedLen::default();
    let mut depth = 0usize;
    for op in &scene.ops {
        match op {
            SceneOp::GroupBegin { .. } => {
                depth = depth.checked_add(1).ok_or_else(size_overflow)?;
                len.add(group_begin_len(op)?)?;
            }
            SceneOp::GroupEnd => {
                if depth == 0 {
                    return Err(invalid_scene(CodecError::UnbalancedGroup));
                }
                depth -= 1;
                len.add(1)?;
            }
            _ => len.add(op_len(op)?)?,
        }
    }
    if depth != 0 {
        return Err(invalid_scene(CodecError::UnbalancedGroup));
    }
    len.add(1)?;
    Ok(len.get())
}

/// 在操作体长度基础上加上头部并校验不超过 `u32` 表示范围。
///
/// # 参数
/// - `body_len`: 操作体字节数
///
/// # 错误
/// 加法溢出或长度超出 `u32` 时返回尺寸溢出错误
fn checked_payload_len(body_len: usize) -> Result<usize, VectorEncodeError> {
    let payload_len = VectorChunkHeader::SIZE
        .checked_add(body_len)
        .ok_or_else(size_overflow)?;
    u32::try_from(payload_len).map_err(|_| size_overflow())?;
    Ok(payload_len)
}

/// 计算单个分组开始操作编码后的字节数。
///
/// # 参数
/// - `op`: 分组开始操作
///
/// # 错误
/// 资源引用或长度计算溢出时返回尺寸溢出错误
///
/// # Panic
/// 传入非 `GroupBegin` 操作时触发 `unreachable!`
fn group_begin_len(op: &SceneOp) -> Result<usize, VectorEncodeError> {
    let SceneOp::GroupBegin {
        transform,
        projective,
        opacity,
        clip,
        mask,
        filter,
        disjoint_hint,
    } = op
    else {
        unreachable!("group size requires a group begin")
    };
    let bits = group_bits(
        transform,
        projective,
        opacity,
        clip,
        mask,
        filter,
        *disjoint_hint,
    );
    let mut len = CheckedLen::new(1 + varuint_len(bits) + 4);
    if transform.is_some() {
        len.add(24)?;
    }
    if projective.is_some_and(|value| !value.is_identity()) {
        len.add(crate::types::Transform3D::WIRE_SIZE)?;
    }
    if opacity.is_some() {
        len.add(1)?;
    }
    if let Some(resource) = clip {
        len.add(resource_ref_len(resource)?)?;
    }
    if let Some(resource) = mask {
        len.add(resource_ref_len(resource)?)?;
    }
    if let Some(resource) = filter {
        len.add(resource_ref_len(resource)?)?;
    }
    Ok(len.get())
}

/// 计算单个非分组操作编码后的字节数。
///
/// # 参数
/// - `op`: 待测量的场景操作
///
/// # 错误
/// `ppem` 为 0 时返回 `InvalidPpem`；字形方向非法时返回 `InvalidGlyphDirection`；长度溢出时返回尺寸溢出错误
///
/// # Panic
/// 传入分组操作时触发 `unreachable!`
fn op_len(op: &SceneOp) -> Result<usize, VectorEncodeError> {
    let mut len = CheckedLen::new(2);
    match op {
        SceneOp::GroupBegin { .. } | SceneOp::GroupEnd => {
            unreachable!("group ops have dedicated sizing")
        }
        SceneOp::FillPath {
            path,
            transform,
            paint,
            ..
        } => {
            len.add(path_len(path)?)?;
            len.add(paint_len(paint)?)?;
            len.add(2)?;
            if !transform.is_identity() {
                len.add(24)?;
            }
        }
        SceneOp::StrokePath {
            path,
            transform,
            paint,
            dash,
            ..
        } => {
            len.add(path_len(path)?)?;
            len.add(paint_len(paint)?)?;
            len.add(11)?;
            len.add(wire_collection_len(dash.len(), 4, 4)?)?;
            if !transform.is_identity() {
                len.add(24)?;
            }
        }
        SceneOp::PushClip {
            path, transform, ..
        } => {
            len.add(path_len(path)?)?;
            len.add(1)?;
            if !transform.is_identity() {
                len.add(24)?;
            }
        }
        SceneOp::PopClip => return Ok(1),
        SceneOp::FillRect {
            transform,
            quad,
            radius,
            ..
        } => {
            len.add(21)?;
            len.add(optional_len(field_bits(transform, quad, Some(*radius))))?;
        }
        SceneOp::Border {
            transform,
            quad,
            radius,
            ..
        } => {
            len.add(25)?;
            len.add(optional_len(field_bits(transform, quad, Some(*radius))))?;
        }
        SceneOp::GlyphRun {
            font,
            ppem,
            transform,
            glyphs,
            ..
        } => {
            if *ppem == 0 {
                return Err(invalid_scene(CodecError::InvalidPpem));
            }
            len.add(resource_ref_len(font)?)?;
            len.add(15)?;
            let count = checked_wire_len(glyphs.len())?;
            len.add(wire_collection_len(
                glyphs.len(),
                varuint_len(count),
                GlyphPlacement::WIRE_SIZE,
            )?)?;
            if !transform.is_identity() {
                len.add(24)?;
            }
        }
        SceneOp::PosedGlyphRun {
            font,
            ppem,
            transform,
            glyphs,
            ..
        } => {
            if *ppem == 0 {
                return Err(invalid_scene(CodecError::InvalidPpem));
            }
            if glyphs.iter().any(|glyph| !glyph.has_unit_tangent()) {
                return Err(invalid_scene(CodecError::InvalidGlyphDirection));
            }
            len.add(resource_ref_len(font)?)?;
            len.add(15)?;
            let count = checked_wire_len(glyphs.len())?;
            len.add(wire_collection_len(
                glyphs.len(),
                varuint_len(count),
                GlyphPose::WIRE_SIZE,
            )?)?;
            if !transform.is_identity() {
                len.add(24)?;
            }
        }
        SceneOp::Line { transform, .. } => {
            len.add(25)?;
            if !transform.is_identity() {
                len.add(24)?;
            }
        }
        SceneOp::Arc { transform, .. } => {
            len.add(29)?;
            if !transform.is_identity() {
                len.add(24)?;
            }
        }
        SceneOp::Blit {
            texture,
            transform,
            quad,
            opa,
            radius,
            composite,
            ..
        } => {
            len.add(resource_ref_len(texture)?)?;
            len.add(16)?;
            let bits = field_bits(transform, quad, Some(*radius))
                | if *opa != 255 { FIELD_ALPHA } else { 0 }
                | if matches!(composite, crate::scene::CompositeMode::SourceOver) {
                    0
                } else {
                    FIELD_COMPOSITE
                };
            len.add(optional_len(bits))?;
            if bits & FIELD_ALPHA != 0 {
                len.add(1)?;
            }
            if bits & FIELD_COMPOSITE != 0 {
                len.add(1)?;
            }
        }
    }
    Ok(len.get())
}

/// 计算路径编码后的字节数（变量长度前缀加各命令）。
///
/// # 参数
/// - `path`: 待测量路径
///
/// # 错误
/// 命令数量或长度超出 `u32` 表示范围时返回尺寸溢出错误
fn path_len(path: &Path) -> Result<usize, VectorEncodeError> {
    let count = checked_wire_len(path.cmds.len())?;
    let mut len = CheckedLen::new(varuint_len(count));
    for command in &path.cmds {
        len.add(match command {
            PathCmd::MoveTo(_) | PathCmd::LineTo(_) => 9,
            PathCmd::QuadTo { .. } => 17,
            PathCmd::CubicTo { .. } => 25,
            PathCmd::Close => 1,
        })?;
    }
    Ok(len.get())
}

/// 计算绘制属性编码后的字节数。
///
/// # 参数
/// - `paint`: 待测量绘制属性
///
/// # 错误
/// 渐变色标数量或长度超出 `u32` 表示范围时返回尺寸溢出错误
fn paint_len(paint: &Paint) -> Result<usize, VectorEncodeError> {
    match paint {
        Paint::Color(_) => Ok(5),
        Paint::LinearGradient(gradient) => {
            let mut len = CheckedLen::new(43);
            len.add(wire_collection_len(gradient.stops.len(), 4, 8)?)?;
            Ok(len.get())
        }
        Paint::RadialGradient(gradient) => {
            let mut len = CheckedLen::new(51);
            len.add(wire_collection_len(gradient.stops.len(), 4, 8)?)?;
            Ok(len.get())
        }
    }
}

/// 计算资源引用编码后的字节数。
///
/// # 参数
/// - `resource`: 待测量资源引用
///
/// # 错误
/// 令牌或内联路径长度计算溢出时返回尺寸溢出错误
fn resource_ref_len(resource: &ResourceRef) -> Result<usize, VectorEncodeError> {
    match resource {
        ResourceRef::Index(_) => Ok(5),
        ResourceRef::Token(token) => {
            let mut len = CheckedLen::new(1);
            len.add(string_len(token.len())?)?;
            Ok(len.get())
        }
        ResourceRef::Inline(path) => {
            let mut len = CheckedLen::new(1);
            len.add(path_len(path)?)?;
            Ok(len.get())
        }
    }
}

/// 计算带变长长度前缀的字符串编码字节数。
///
/// # 参数
/// - `bytes`: 字符串的 UTF-8 字节数
///
/// # 错误
/// 字节数超出 `u32` 表示范围或长度溢出时返回尺寸溢出错误
fn string_len(bytes: usize) -> Result<usize, VectorEncodeError> {
    let bytes_u32 = checked_wire_len(bytes)?;
    let mut len = CheckedLen::new(varuint_len(bytes_u32));
    len.add(bytes)?;
    Ok(len.get())
}

/// 计算集合编码后的字节数（固定前缀加 `count * item_size`）。
///
/// # 参数
/// - `count`: 集合元素个数
/// - `prefix_len`: 前缀字节数
/// - `item_size`: 单个元素字节数
///
/// # 错误
/// 数量超出 `u32` 表示范围或乘积溢出时返回尺寸溢出错误
fn wire_collection_len(
    count: usize,
    prefix_len: usize,
    item_size: usize,
) -> Result<usize, VectorEncodeError> {
    checked_wire_len(count)?;
    let mut len = CheckedLen::new(prefix_len);
    len.add_product(count, item_size)?;
    Ok(len.get())
}

/// 把元素数量转换为 `u32`。
///
/// # 参数
/// - `len`: 待转换的计数值
///
/// # 错误
/// 无法用 `u32` 表示时返回尺寸溢出错误
fn checked_wire_len(len: usize) -> Result<u32, VectorEncodeError> {
    u32::try_from(len).map_err(|_| size_overflow())
}

/// 计算 `u32` 按变长编码所需的字节数。
///
/// # 参数
/// - `value`: 待编码整数
///
/// # 返回值
/// 1 至 5 字节之间的编码长度
fn varuint_len(mut value: u32) -> usize {
    let mut len = 1;
    while value >= 0x80 {
        value >>= 7;
        len += 1;
    }
    len
}

/// 按字段位掩码计算可选字段占用的字节数。
///
/// # 参数
/// - `bits`: 操作字段位掩码
///
/// # 返回值
/// 变换 24 字节、四边形 32 字节与圆角半径 4 字节的总和
fn optional_len(bits: u8) -> usize {
    let mut len = 0;
    if bits & FIELD_TRANSFORM != 0 {
        len += 24;
    }
    if bits & FIELD_QUAD != 0 {
        len += 32;
    }
    if bits & FIELD_RADIUS != 0 {
        len += 4;
    }
    len
}

/// 根据分组可选字段计算分组位标志。
///
/// # 参数
/// - `transform`: 可选 2D 仿射变换
/// - `projective`: 可选 3D 透视变换
/// - `opacity`: 可选不透明度
/// - `clip`: 可选裁剪资源引用
/// - `mask`: 可选蒙版资源引用
/// - `filter`: 可选滤镜资源引用
/// - `disjoint_hint`: 子操作互不相交提示
///
/// # 返回值
/// 置位的 `SLOT_*` 位标志组合
fn group_bits(
    transform: &Option<crate::types::Transform>,
    projective: &Option<crate::types::Transform3D>,
    opacity: &Option<u8>,
    clip: &Option<ResourceRef>,
    mask: &Option<ResourceRef>,
    filter: &Option<ResourceRef>,
    disjoint_hint: bool,
) -> u32 {
    let mut bits = 0;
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
    if disjoint_hint {
        bits |= SLOT_DISJOINT_HINT;
    }
    bits
}

/// 把编解码错误包装为场景非法的编码错误。
///
/// # 参数
/// - `error`: 底层编解码错误
fn invalid_scene(error: CodecError) -> VectorEncodeError {
    VectorReadError::Codec(error).into()
}

/// 构造表示长度溢出的编码错误。
fn size_overflow() -> VectorEncodeError {
    VectorReadError::SizeOverflow.into()
}

struct SliceWriter<'a> {
    out: &'a mut [u8],
    pos: usize,
}

impl<'a> SliceWriter<'a> {
    /// 在输出切片上创建写入位置为 0 的写入器。
    fn new(out: &'a mut [u8]) -> Self {
        Self { out, pos: 0 }
    }

    /// 返回当前写入位置。
    const fn position(&self) -> usize {
        self.pos
    }

    /// 在指定偏移读取小端 `u32`。
    ///
    /// # 参数
    /// - `offset`: 操作体偏移
    ///
    /// # Panic
    /// 偏移范围不足 4 字节时 `expect` panic（只应由已验证的补丁偏移调用）
    fn read_u32(&self, offset: usize) -> u32 {
        let bytes: [u8; 4] = self.out[offset..offset + 4]
            .try_into()
            .expect("validated VECTOR patch range");
        u32::from_le_bytes(bytes)
    }

    /// 在指定偏移写入小端 `u32`，用于回填分组偏移。
    ///
    /// # 参数
    /// - `offset`: 操作体偏移
    /// - `value`: 待写入的值
    ///
    /// # Panic
    /// 偏移范围不足 4 字节时切片区间 panic（由前置校验保证）
    fn patch_u32(&mut self, offset: usize, value: u32) {
        self.out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
}

impl ByteSink for SliceWriter<'_> {
    /// 在当前位置写入一个字节并推进写入位置。
    ///
    /// # 参数
    /// - `byte`: 待写入字节
    fn push(&mut self, byte: u8) {
        self.out[self.pos] = byte;
        self.pos += 1;
    }

    /// 从当前位置写入字节切片并推进写入位置。
    ///
    /// # 参数
    /// - `bytes`: 待写入字节
    ///
    /// # Panic
    /// 输出切片剩余空间不足时 `expect` panic（容量由规划阶段保证）
    fn extend_from_slice(&mut self, bytes: &[u8]) {
        let end = self
            .pos
            .checked_add(bytes.len())
            .expect("validated VECTOR output size");
        self.out[self.pos..end].copy_from_slice(bytes);
        self.pos = end;
    }
}

#[cfg(test)]
mod tests {
    use alloc::borrow::Cow;
    use alloc::string::String;
    use alloc::vec;

    use super::*;
    use crate::PayloadLimits;
    use crate::path::PathCmd;
    use crate::scene::codec::TAG_POP_CLIP;
    use crate::scene::{
        CompositeMode, FillRule, GradientStop, GradientUnits, LineCap, LineJoin, LinearGradient,
        RadialGradient, SpreadMode,
    };
    use crate::types::{Color, Fixed, Fixed64, Point, Rect, Transform, Transform3D};

    /// 把整数转换为定点数。
    ///
    /// # 参数
    /// - `value`: 整数数值
    ///
    /// # 返回值
    /// 对应的 `Fixed`
    fn fixed(value: i32) -> Fixed {
        Fixed::from_int(value)
    }

    /// 用两个整数坐标构造点。
    ///
    /// # 参数
    /// - `x`: 横坐标整数
    /// - `y`: 纵坐标整数
    fn point(x: i32, y: i32) -> Point {
        Point {
            x: fixed(x),
            y: fixed(y),
        }
    }

    /// 用通道递增的不透明颜色构造测试用 `Color`。
    ///
    /// # 参数
    /// - `value`: 红色通道值
    fn color(value: u8) -> Color {
        Color::rgba(value, value.wrapping_add(1), value.wrapping_add(2), 255)
    }

    /// 构造只含闭合命令的路径。
    fn close_path() -> Path {
        Path::from_cmds(vec![PathCmd::Close])
    }

    /// 构造不带可选字段的分组开始操作。
    fn empty_group() -> SceneOp {
        SceneOp::GroupBegin {
            transform: None,
            projective: None,
            opacity: None,
            clip: None,
            mask: None,
            filter: None,
            disjoint_hint: false,
        }
    }

    /// 构造覆盖全部操作类型与可选字段的代表性场景。
    ///
    /// # 返回值
    /// 包含所有操作形状的 `Scene`
    fn representative_scene() -> Scene {
        let transform = Transform::translate(fixed(1), fixed(2));
        let quad = Some([point(0, 0), point(2, 0), point(2, 2), point(0, 2)]);
        Scene::from_ops(vec![
            SceneOp::GroupBegin {
                transform: Some(transform),
                projective: Some(Transform3D {
                    m20: Fixed64::from_ratio(1, 800),
                    ..Transform3D::IDENTITY
                }),
                opacity: Some(200),
                clip: Some(ResourceRef::Token(String::from("clip"))),
                mask: Some(ResourceRef::Inline(close_path())),
                filter: Some(ResourceRef::Index(7)),
                disjoint_hint: true,
            },
            empty_group(),
            SceneOp::GroupEnd,
            SceneOp::PushClip {
                path: close_path(),
                transform,
                fill_rule: FillRule::EvenOdd,
            },
            SceneOp::PopClip,
            SceneOp::FillPath {
                path: Path::from_cmds(vec![
                    PathCmd::MoveTo(point(0, 0)),
                    PathCmd::LineTo(point(3, 4)),
                    PathCmd::QuadTo {
                        ctrl: point(1, 2),
                        end: point(4, 5),
                    },
                    PathCmd::CubicTo {
                        ctrl1: point(1, 1),
                        ctrl2: point(2, 2),
                        end: point(5, 5),
                    },
                    PathCmd::Close,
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
            SceneOp::FillPath {
                path: Path::default(),
                transform: Transform::IDENTITY,
                paint: Paint::Color(color(3)),
                opa: 255,
                fill_rule: FillRule::EvenOdd,
            },
            SceneOp::StrokePath {
                path: close_path(),
                transform,
                paint: Paint::RadialGradient(RadialGradient {
                    center: point(2, 2),
                    radius: fixed(2),
                    focal: point(1, 1),
                    focal_radius: fixed(1),
                    stops: Cow::Owned(vec![GradientStop {
                        offset: Fixed::ZERO,
                        color: color(4),
                    }]),
                    spread: SpreadMode::Reflect,
                    units: GradientUnits::ObjectBoundingBox,
                    transform,
                }),
                width: fixed(1),
                opa: 230,
                line_cap: LineCap::Round,
                line_join: LineJoin::Bevel,
                miter_limit: fixed(4),
                dash: Cow::Owned(vec![fixed(1), fixed(2)]),
            },
            SceneOp::FillRect {
                area: Rect::new(fixed(0), fixed(0), fixed(4), fixed(3)),
                transform,
                quad,
                color: color(5),
                radius: fixed(1),
                opa: 220,
            },
            SceneOp::Border {
                area: Rect::new(fixed(0), fixed(0), fixed(4), fixed(3)),
                transform: Transform::IDENTITY,
                quad: None,
                color: color(6),
                width: fixed(1),
                radius: Fixed::ZERO,
                opa: 210,
            },
            SceneOp::GlyphRun {
                font: ResourceRef::Index(3),
                ppem: 18,
                pos: point(2, 3),
                transform,
                color: color(8),
                opa: 195,
                glyphs: vec![
                    crate::scene::GlyphPlacement::new(42, point(0, 14)),
                    crate::scene::GlyphPlacement::new(43, point(9, 14)).with_offset(point(0, -1)),
                ],
            },
            SceneOp::Line {
                p1: point(0, 0),
                p2: point(3, 3),
                transform,
                color: color(8),
                width: fixed(1),
                opa: 190,
            },
            SceneOp::Arc {
                center: point(2, 2),
                transform,
                radius: fixed(2),
                start_angle: Fixed::ZERO,
                end_angle: fixed(1),
                color: color(9),
                width: fixed(1),
                opa: 180,
            },
            SceneOp::Blit {
                texture: ResourceRef::Inline(close_path()),
                pos: point(0, 0),
                size: point(2, 2),
                transform,
                quad,
                opa: 170,
                radius: fixed(1),
                composite: CompositeMode::Multiply,
            },
            SceneOp::Blit {
                texture: ResourceRef::Index(9),
                pos: Point::ZERO,
                size: point(1, 1),
                transform: Transform::IDENTITY,
                quad: None,
                opa: 255,
                radius: Fixed::ZERO,
                composite: CompositeMode::SourceOver,
            },
            SceneOp::GroupEnd,
        ])
    }

    /// 断言新编码路径与旧 `Scene::encode` 输出字节一致。
    ///
    /// # 参数
    /// - `scene`: 待比较场景
    fn assert_same_bytes(scene: &Scene) {
        assert_eq!(scene.encode_payload().unwrap(), scene.encode().unwrap());
    }

    /// 验证精确长度、定长与切片编码路径对所有操作形状都与旧编码字节一致。
    #[test]
    fn checked_encoder_matches_legacy_for_every_wire_shape() {
        let scene = representative_scene();
        let legacy = scene.encode().unwrap();
        let needed = scene.encoded_payload_len().unwrap();
        assert_eq!(needed, legacy.len());
        assert_eq!(scene.encode_payload().unwrap(), legacy);
        assert_eq!(
            scene.encode_payload().unwrap(),
            scene.encode_payload().unwrap()
        );

        let mut out = vec![0xa5; needed + 3];
        assert_eq!(scene.encode_payload_into(&mut out), Ok(needed));
        assert_eq!(&out[..needed], legacy);
        assert_eq!(&out[needed..], &[0xa5; 3]);
        assert_eq!(Scene::preflight(&legacy, &PayloadLimits::HOST), Ok(()));
        assert_eq!(Scene::decode(&legacy).unwrap(), scene);
    }

    /// 验证单位 3D 变换被省略，非单位透视矩阵只增加一个 `Transform3D::WIRE_SIZE`。
    #[test]
    fn projective_group_costs_one_shared_matrix_and_omits_identity() {
        let without = Scene::from_ops(vec![empty_group(), SceneOp::GroupEnd]);
        let with_identity = Scene::from_ops(vec![
            SceneOp::GroupBegin {
                transform: None,
                projective: Some(Transform3D::IDENTITY),
                opacity: None,
                clip: None,
                mask: None,
                filter: None,
                disjoint_hint: false,
            },
            SceneOp::GroupEnd,
        ]);
        let with_perspective = Scene::from_ops(vec![
            SceneOp::GroupBegin {
                transform: None,
                projective: Some(Transform3D {
                    m20: Fixed64::from_ratio(1, 800),
                    ..Transform3D::IDENTITY
                }),
                opacity: None,
                clip: None,
                mask: None,
                filter: None,
                disjoint_hint: false,
            },
            SceneOp::GroupEnd,
        ]);

        assert_eq!(
            without.encode_payload().unwrap(),
            with_identity.encode_payload().unwrap()
        );
        assert_eq!(
            with_perspective.encoded_payload_len().unwrap(),
            without.encoded_payload_len().unwrap() + Transform3D::WIRE_SIZE
        );
        assert_eq!(
            Scene::decode(&with_perspective.encode_payload().unwrap()).unwrap(),
            with_perspective
        );
    }

    /// 验证朝向字形记录为固定大小，方向非法时在输出前失败且不改动缓冲。
    #[test]
    fn posed_records_are_fixed_size_and_validate_directions_before_output() {
        let make_scene = |glyphs| {
            Scene::from_ops(vec![SceneOp::PosedGlyphRun {
                font: ResourceRef::Index(1),
                ppem: 16,
                pos: Point::ZERO,
                transform: Transform::IDENTITY,
                color: color(1),
                opa: 255,
                glyphs,
            }])
        };
        let empty = make_scene(vec![]);
        let one = make_scene(vec![crate::scene::GlyphPose::new(
            5,
            point(2, 3),
            Point::new(Fixed::ONE, Fixed::ZERO),
        )]);
        assert_eq!(
            one.encoded_payload_len().unwrap(),
            empty.encoded_payload_len().unwrap() + crate::scene::GlyphPose::WIRE_SIZE
        );

        let invalid = make_scene(vec![crate::scene::GlyphPose::new(
            5,
            point(2, 3),
            Point::ZERO,
        )]);
        assert_eq!(
            invalid.encoded_payload_len(),
            Err(VectorEncodeError::InvalidPayload(VectorReadError::Codec(
                CodecError::InvalidGlyphDirection
            )))
        );
        let mut output = [0xa5; 64];
        let before = output;
        assert!(invalid.encode_payload_into(&mut output).is_err());
        assert_eq!(output, before);
    }

    /// 验证空场景的精确长度与独立的 golden 字节一致。
    #[test]
    fn empty_scene_checked_bytes_have_an_independent_golden() {
        let expected = [
            VectorChunkHeader::MAGIC,
            VERSION,
            DEFAULT_SCALE,
            0,
            0x8d,
            0xef,
            0x02,
            0xd2,
            TAG_EOF,
        ];
        let scene = Scene::default();
        assert_eq!(scene.encoded_payload_len(), Ok(expected.len()));
        assert_eq!(scene.encode_payload().as_deref(), Ok(expected.as_slice()));
    }

    /// 验证所有枚举取值在新编码路径下与旧编码字节一致。
    #[test]
    fn enum_values_keep_the_canonical_legacy_encoding() {
        for fill_rule in [FillRule::EvenOdd, FillRule::NonZero] {
            assert_same_bytes(&Scene::from_ops(vec![SceneOp::FillPath {
                path: Path::default(),
                transform: Transform::IDENTITY,
                paint: Paint::Color(color(1)),
                opa: 255,
                fill_rule,
            }]));
        }

        for spread in [SpreadMode::Pad, SpreadMode::Reflect, SpreadMode::Repeat] {
            for units in [
                GradientUnits::UserSpaceOnUse,
                GradientUnits::ObjectBoundingBox,
            ] {
                assert_same_bytes(&Scene::from_ops(vec![SceneOp::FillPath {
                    path: Path::default(),
                    transform: Transform::IDENTITY,
                    paint: Paint::LinearGradient(LinearGradient {
                        start: Point::ZERO,
                        end: point(1, 1),
                        stops: Cow::Owned(vec![GradientStop {
                            offset: Fixed::ZERO,
                            color: color(1),
                        }]),
                        spread,
                        units,
                        transform: Transform::IDENTITY,
                    }),
                    opa: 255,
                    fill_rule: FillRule::NonZero,
                }]));
            }
        }

        for line_cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
            for line_join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
                assert_same_bytes(&Scene::from_ops(vec![SceneOp::StrokePath {
                    path: Path::default(),
                    transform: Transform::IDENTITY,
                    paint: Paint::Color(color(2)),
                    width: fixed(1),
                    opa: 255,
                    line_cap,
                    line_join,
                    miter_limit: fixed(4),
                    dash: Cow::Borrowed(&[]),
                }]));
            }
        }

        for composite in [
            CompositeMode::SourceOver,
            CompositeMode::Add,
            CompositeMode::Screen,
            CompositeMode::Multiply,
            CompositeMode::Darken,
            CompositeMode::Lighten,
            CompositeMode::Difference,
        ] {
            assert_same_bytes(&Scene::from_ops(vec![SceneOp::Blit {
                texture: ResourceRef::Index(1),
                pos: Point::ZERO,
                size: point(1, 1),
                transform: Transform::IDENTITY,
                quad: None,
                opa: 255,
                radius: Fixed::ZERO,
                composite,
            }]));
        }
    }

    /// 验证嵌套分组偏移相对操作体，且 CRC 覆盖最终回填结果。
    #[test]
    fn nested_group_targets_are_body_relative_and_crc_covers_final_patches() {
        let scene = Scene::from_ops(vec![
            empty_group(),
            empty_group(),
            SceneOp::PopClip,
            SceneOp::GroupEnd,
            SceneOp::GroupEnd,
        ]);
        let payload = scene.encode_payload().unwrap();
        let body = &payload[VectorChunkHeader::SIZE..];
        assert_eq!(body[0], TAG_GROUP_BEGIN);
        assert_eq!(body[6], TAG_GROUP_BEGIN);
        assert_eq!(body[12], TAG_POP_CLIP);
        assert_eq!(body[13], TAG_GROUP_END);
        assert_eq!(body[14], TAG_GROUP_END);
        assert_eq!(body[15], TAG_EOF);
        assert_eq!(u32::from_le_bytes(body[2..6].try_into().unwrap()), 15);
        assert_eq!(u32::from_le_bytes(body[8..12].try_into().unwrap()), 14);
        assert_eq!(
            u32::from_le_bytes(payload[4..8].try_into().unwrap()),
            crate::crc32::compute(body)
        );
        assert_eq!(payload, scene.encode().unwrap());
    }

    /// 验证规划与容量错误时输出缓冲区完全不变。
    #[test]
    fn planning_and_capacity_failures_leave_the_complete_backing_unchanged() {
        let group_error =
            VectorEncodeError::InvalidPayload(VectorReadError::Codec(CodecError::UnbalancedGroup));
        for invalid in [
            Scene::from_ops(vec![SceneOp::GroupEnd]),
            Scene::from_ops(vec![empty_group()]),
        ] {
            assert_eq!(invalid.encoded_payload_len(), Err(group_error));

            let mut reserve_called = false;
            assert_eq!(
                invalid.encode_payload_with(|_, _| {
                    reserve_called = true;
                    Err(VectorEncodeError::AllocationFailed)
                }),
                Err(group_error)
            );
            assert!(!reserve_called);

            let mut backing = [0xa5; 16];
            let before = backing;
            assert_eq!(
                invalid.encode_payload_into(&mut backing[3..13]),
                Err(group_error)
            );
            assert_eq!(backing, before);
        }

        let scene = representative_scene();
        let needed = scene.encoded_payload_len().unwrap();
        let mut backing = vec![0xa5; needed + 8];
        let before = backing.clone();
        assert_eq!(
            scene.encode_payload_into(&mut backing[3..3 + needed - 1]),
            Err(VectorEncodeError::BufferTooSmall {
                needed,
                available: needed - 1,
            })
        );
        assert_eq!(backing, before);

        assert_eq!(
            scene.encode_payload_into(&mut backing[3..3 + needed + 2]),
            Ok(needed)
        );
        assert_eq!(&backing[..3], &[0xa5; 3]);
        assert_eq!(&backing[3 + needed..], &[0xa5; 5]);
    }

    /// 验证预留回调在精确计算长度后调用，且分配失败向上传播。
    #[test]
    fn allocation_failure_is_reported_after_exact_sizing() {
        let scene = representative_scene();
        let needed = scene.encoded_payload_len().unwrap();
        let mut reserve_called = false;
        assert_eq!(
            scene.encode_payload_with(|out, requested| {
                reserve_called = true;
                assert!(out.is_empty());
                assert_eq!(requested, needed);
                Err(VectorEncodeError::AllocationFailed)
            }),
            Err(VectorEncodeError::AllocationFailed)
        );
        assert!(reserve_called);
    }

    /// 验证变长整数与线格式边界长度计算不分配内存且结果正确。
    #[test]
    fn sizing_helpers_cover_varuint_and_wire_boundaries_without_allocating() {
        for (value, expected) in [
            (0, 1),
            (1, 1),
            (127, 1),
            (128, 2),
            (16_383, 2),
            (16_384, 3),
            (u32::MAX, 5),
        ] {
            assert_eq!(varuint_len(value), expected);
            let mut encoded = Vec::new();
            write_varuint(&mut encoded, value);
            assert_eq!(encoded.len(), expected);
        }
        for bytes in [0usize, 1, 127, 128, 16_383, 16_384] {
            assert_eq!(
                string_len(bytes),
                Ok(bytes + varuint_len(u32::try_from(bytes).unwrap()))
            );
        }

        assert_eq!(checked_wire_len(u32::MAX as usize), Ok(u32::MAX));
        #[cfg(target_pointer_width = "64")]
        assert_eq!(
            checked_wire_len(u32::MAX as usize + 1),
            Err(size_overflow())
        );

        assert_eq!(
            checked_payload_len(u32::MAX as usize - VectorChunkHeader::SIZE),
            Ok(u32::MAX as usize)
        );
        assert_eq!(
            checked_payload_len(u32::MAX as usize - VectorChunkHeader::SIZE + 1),
            Err(size_overflow())
        );
        assert_eq!(wire_collection_len(2, 4, 8), Ok(20));

        let mut len = CheckedLen::new(usize::MAX);
        assert_eq!(len.add(1), Err(size_overflow()));
        let mut len = CheckedLen::default();
        assert_eq!(len.add_product(usize::MAX, 2), Err(size_overflow()));
    }
}
