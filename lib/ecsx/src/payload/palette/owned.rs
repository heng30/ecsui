use alloc::vec::Vec;
use core::{mem, mem::size_of};

use super::{COLOR_LEN, HEADER_LEN, PaletteDecodeError, PaletteView, validate_payload_layout};
use crate::{
    payload::envelope::{VERSION, checked_payload_len, write_crc_trailer},
    reader::PayloadLimits,
    types::Color,
};

/// 可编辑的有序 PALETTE 颜色表。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Palette {
    pub colors: Vec<Color>,
}

/// 按位置修改内存中 PALETTE 时的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PaletteMutationError {
    IndexOutOfBounds { index: usize, len: usize },
    AllocationFailed,
}

/// 校验或编码可编辑 PALETTE 值时发生的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PaletteEncodeError {
    InvalidPayload(PaletteDecodeError),
    ColorCountOverflow { actual: usize },
    BufferTooSmall { needed: usize, available: usize },
    AllocationFailed,
}

impl From<PaletteDecodeError> for PaletteEncodeError {
    /// 将 `PaletteDecodeError` 包装为 `PaletteEncodeError::InvalidPayload`。
    ///
    /// # 参数
    /// - `value`: 底层解码错误。
    ///
    /// # 返回值
    /// 对应的编码错误。
    fn from(value: PaletteDecodeError) -> Self {
        Self::InvalidPayload(value)
    }
}

impl Palette {
    /// 创建一个不含任何颜色的调色板。
    ///
    /// # 返回值
    /// 颜色表为空的 `Palette`。
    pub const fn new() -> Self {
        Self { colors: Vec::new() }
    }

    /// 用给定颜色表构造一个调色板。
    ///
    /// # 参数
    /// - `colors`: 按线格式顺序排列的颜色。
    ///
    /// # 返回值
    /// 直接持有该颜色表的 `Palette`。
    pub fn from_colors(colors: Vec<Color>) -> Self {
        Self { colors }
    }

    /// 在一次受限、可失败的颜色分配下解码一份完整的 PALETTE 负载。
    ///
    /// 结构、资源、精确结尾与解码字节检查都在 CRC 校验与首次预留之前完成。
    pub fn decode_with_limits(
        payload: &[u8],
        limits: &PayloadLimits,
    ) -> Result<Self, PaletteDecodeError> {
        decode_payload_with_allocator(payload, limits, &mut CheckedDecodeAllocator)
    }

    /// 从已校验的 `PaletteView` 解码拥有的 `Palette`，并检查解码字节预算。
    ///
    /// # 参数
    /// - `view`: 通过布局与 CRC 校验的调色板视图。
    /// - `limits`: 负载上限，提供解码字节预算。
    ///
    /// # 返回值
    /// 成功时返回包含视图全部颜色的 `Palette`。
    ///
    /// # 错误
    /// 解码字节超限返回 `DecodedBytesLimitExceeded`，分配失败返回 `AllocationFailed`。
    pub(crate) fn decode_view_with_limits(
        view: PaletteView<'_>,
        limits: &PayloadLimits,
    ) -> Result<Self, PaletteDecodeError> {
        validate_decoded_budget(view.len(), limits)?;
        decode_view_with_allocator(view, &mut CheckedDecodeAllocator)
    }

    /// 可失败地预留槽位后追加一个颜色。
    pub fn push(&mut self, color: Color) -> Result<(), PaletteMutationError> {
        self.insert(self.colors.len(), color)
    }

    /// 在精确位置插入一个颜色，位置允许等于 `len()` 表示追加。
    pub fn insert(&mut self, index: usize, color: Color) -> Result<(), PaletteMutationError> {
        self.insert_with(index, color, |colors| {
            colors
                .try_reserve(1)
                .map_err(|_| PaletteMutationError::AllocationFailed)
        })
    }

    /// 替换一个颜色并返回原值。
    pub fn replace(&mut self, index: usize, color: Color) -> Result<Color, PaletteMutationError> {
        let len = self.colors.len();
        let current = self
            .colors
            .get_mut(index)
            .ok_or(PaletteMutationError::IndexOutOfBounds { index, len })?;
        Ok(mem::replace(current, color))
    }

    /// 移除并返回精确位置上的颜色。
    pub fn remove(&mut self, index: usize) -> Result<Color, PaletteMutationError> {
        let len = self.colors.len();
        if index >= len {
            return Err(PaletteMutationError::IndexOutOfBounds { index, len });
        }
        Ok(self.colors.remove(index))
    }

    /// 不分配内存地将一个颜色移到目标序号位置。
    pub fn move_color(&mut self, from: usize, to: usize) -> Result<(), PaletteMutationError> {
        let len = self.colors.len();
        if from >= len {
            return Err(PaletteMutationError::IndexOutOfBounds { index: from, len });
        }
        if to >= len {
            return Err(PaletteMutationError::IndexOutOfBounds { index: to, len });
        }
        if from < to {
            self.colors[from..=to].rotate_left(1);
        } else if to < from {
            self.colors[to..=from].rotate_right(1);
        }
        Ok(())
    }

    /// 返回该值规范 PALETTE 负载的精确字节数。
    pub fn encoded_payload_len(&self) -> Result<usize, PaletteEncodeError> {
        Ok(self.payload_plan()?.encoded_len())
    }

    /// 将规范 PALETTE 负载编码写入 `out` 开头。
    ///
    /// 完整尺寸计算先于容量检查。出错时不修改 `out` 的任何字节，成功时保留未使用的后缀。
    pub fn encode_payload_into(&self, out: &mut [u8]) -> Result<usize, PaletteEncodeError> {
        self.payload_plan()?.copy_payload_into(out)
    }

    /// 分配并编码一份精确长度的规范 PALETTE 负载。
    pub fn encode_payload(&self) -> Result<Vec<u8>, PaletteEncodeError> {
        self.payload_plan()?.payload_to_vec()
    }

    /// 构造用于计算编码长度与写出负载的编码计划。
    ///
    /// # 返回值
    /// 成功时返回借用 `self` 的 `PalettePayloadPlan`。
    ///
    /// # 错误
    /// 颜色数量超限或长度计算溢出时返回对应的 `PaletteEncodeError`。
    pub(crate) fn payload_plan(&self) -> Result<PalettePayloadPlan<'_>, PaletteEncodeError> {
        PalettePayloadPlan::new(self)
    }

    /// 用调用方提供的预留策略在指定位置插入颜色。
    ///
    /// # 参数
    /// - `index`: 插入位置，允许等于当前长度表示追加。
    /// - `color`: 要插入的颜色。
    /// - `reserve`: 插入前为颜色数组预留空间的可失败回调。
    ///
    /// # 错误
    /// 位置越界或预留失败时返回 `PaletteMutationError`，且不修改颜色表。
    fn insert_with(
        &mut self,
        index: usize,
        color: Color,
        reserve: impl FnOnce(&mut Vec<Color>) -> Result<(), PaletteMutationError>,
    ) -> Result<(), PaletteMutationError> {
        let len = self.colors.len();
        if index > len {
            return Err(PaletteMutationError::IndexOutOfBounds { index, len });
        }
        reserve(&mut self.colors)?;
        self.colors.insert(index, color);
        Ok(())
    }

    /// 使用自定义预留策略编码规范 PALETTE 负载。
    ///
    /// # 参数
    /// - `reserve`: 接收输出缓冲与所需字节数的预留回调。
    ///
    /// # 返回值
    /// 成功时返回恰好 `encoded_payload_len()` 字节的负载。
    ///
    /// # 错误
    /// 校验或分配失败时返回 `PaletteEncodeError`。
    #[cfg(test)]
    fn encode_payload_with(
        &self,
        reserve: impl FnOnce(&mut Vec<u8>, usize) -> Result<(), PaletteEncodeError>,
    ) -> Result<Vec<u8>, PaletteEncodeError> {
        self.payload_plan()?.payload_to_vec_with(reserve)
    }
}

trait DecodeAllocator {
    /// 为颜色数组预留精确容量。
    ///
    /// # 参数
    /// - `colors`: 待预留的颜色数组。
    /// - `count`: 需要预留的颜色数。
    ///
    /// # 错误
    /// 分配失败时返回 `PaletteDecodeError::AllocationFailed`。
    fn reserve_colors(
        &mut self,
        colors: &mut Vec<Color>,
        count: usize,
    ) -> Result<(), PaletteDecodeError>;
}

struct CheckedDecodeAllocator;

impl DecodeAllocator for CheckedDecodeAllocator {
    /// 用 `try_reserve_exact` 为颜色数组预留容量。
    ///
    /// # 参数
    /// - `colors`: 待预留的颜色数组。
    /// - `count`: 需要预留的颜色数。
    ///
    /// # 错误
    /// 分配失败时返回 `PaletteDecodeError::AllocationFailed`。
    fn reserve_colors(
        &mut self,
        colors: &mut Vec<Color>,
        count: usize,
    ) -> Result<(), PaletteDecodeError> {
        colors
            .try_reserve_exact(count)
            .map_err(|_| PaletteDecodeError::AllocationFailed)
    }
}

/// 校验负载布局、解码预算与 CRC 后，用指定分配器复制调色板颜色。
///
/// # 参数
/// - `payload`: 完整的 PALETTE 负载字节。
/// - `limits`: 颜色数量与解码字节上限。
/// - `allocator`: 负责预留与复制的分配器。
///
/// # 返回值
/// 成功时返回拥有的 `Palette`。
///
/// # 错误
/// 布局、预算、CRC 校验或分配失败时返回对应的 `PaletteDecodeError`。
fn decode_payload_with_allocator<A: DecodeAllocator>(
    payload: &[u8],
    limits: &PayloadLimits,
    allocator: &mut A,
) -> Result<Palette, PaletteDecodeError> {
    let layout = validate_payload_layout(payload, limits)?;
    validate_decoded_budget(layout.color_count(), limits)?;
    let view = layout.validate_crc()?;
    decode_view_with_allocator(view, allocator)
}

/// 用指定分配器将已校验的调色板视图复制为拥有的 `Palette`。
///
/// # 参数
/// - `view`: 通过布局与 CRC 校验的调色板视图。
/// - `allocator`: 负责预留与复制的分配器。
///
/// # 返回值
/// 成功时返回拥有的 `Palette`。
///
/// # 错误
/// 预留颜色存储失败时返回 `PaletteDecodeError::AllocationFailed`。
fn decode_view_with_allocator<A: DecodeAllocator>(
    view: PaletteView<'_>,
    allocator: &mut A,
) -> Result<Palette, PaletteDecodeError> {
    let mut colors = Vec::new();
    allocator.reserve_colors(&mut colors, view.len())?;
    colors.extend(view.colors());
    Ok(Palette { colors })
}

/// 检查解码后的颜色数组是否超出解码字节预算。
///
/// # 参数
/// - `color_count`: 颜色数量。
/// - `limits`: 提供 `max_decoded_bytes` 上限的负载限制。
///
/// # 错误
/// 超出预算返回 `DecodedBytesLimitExceeded`，大小计算溢出返回 `SizeOverflow`。
fn validate_decoded_budget(
    color_count: usize,
    limits: &PayloadLimits,
) -> Result<(), PaletteDecodeError> {
    let needed = checked_decoded_bytes(color_count)?;
    let limit = limits.max_decoded_bytes();
    if needed > limit {
        return Err(PaletteDecodeError::DecodedBytesLimitExceeded { needed, limit });
    }
    Ok(())
}

/// 计算解码后颜色数组的字节需求。
///
/// # 参数
/// - `color_count`: 颜色数量。
///
/// # 返回值
/// 成功时返回 `color_count * size_of::<Color>()`。
///
/// # 错误
/// 乘法溢出时返回 `PaletteDecodeError::SizeOverflow`。
fn checked_decoded_bytes(color_count: usize) -> Result<usize, PaletteDecodeError> {
    color_count
        .checked_mul(size_of::<Color>())
        .ok_or(PaletteDecodeError::SizeOverflow)
}

#[derive(Clone, Copy)]
pub(crate) struct PalettePayloadPlan<'a> {
    palette: &'a Palette,
    color_count: u32,
    covered_len: usize,
    payload_len: usize,
}

impl<'a> PalettePayloadPlan<'a> {
    /// 为给定调色板计算颜色数量与编码长度。
    ///
    /// # 参数
    /// - `palette`: 要编码的调色板。
    ///
    /// # 错误
    /// 颜色数量或长度计算溢出时返回 `PaletteEncodeError`。
    fn new(palette: &'a Palette) -> Result<Self, PaletteEncodeError> {
        let color_count = checked_color_count(palette.colors.len())?;
        let colors_len = palette
            .colors
            .len()
            .checked_mul(COLOR_LEN)
            .ok_or_else(size_overflow)?;
        let covered_len = HEADER_LEN
            .checked_add(colors_len)
            .ok_or_else(size_overflow)?;
        let payload_len = checked_payload_len(covered_len).map_err(|_| size_overflow())?;
        Ok(Self {
            palette,
            color_count,
            covered_len,
            payload_len,
        })
    }

    /// 返回已计算的完整规范负载字节数，包含头部、颜色数据与 CRC 尾部。
    pub(crate) const fn encoded_len(self) -> usize {
        self.payload_len
    }

    /// 检查该计划的最大颜色数上限与解码字节预算。
    ///
    /// # 参数
    /// - `limits`: 负载上限。
    ///
    /// # 错误
    /// 颜色数或解码字节超限时返回对应的 `PaletteDecodeError`。
    pub(crate) fn validate_limits(self, limits: &PayloadLimits) -> Result<(), PaletteDecodeError> {
        if self.color_count > limits.max_palette_colors() {
            return Err(PaletteDecodeError::TooManyColors {
                count: self.color_count,
                limit: limits.max_palette_colors(),
            });
        }
        validate_decoded_budget(self.palette.colors.len(), limits)
    }

    /// 判断候选字节是否与计划的完整规范负载逐字节一致。
    ///
    /// 校验头部、每个颜色、精确长度与 CRC 尾部。
    ///
    /// # 参数
    /// - `candidate`: 待比较的负载字节。
    ///
    /// # 返回值
    /// 完全一致时返回 `true`。
    pub(crate) fn equals_payload(self, candidate: &[u8]) -> bool {
        if candidate.len() != self.payload_len {
            return false;
        }
        let count = self.color_count.to_le_bytes();
        if candidate[..HEADER_LEN]
            != [
                VERSION,
                crate::ColorFormat::RGBA8888.to_u8(),
                0,
                0,
                count[0],
                count[1],
                count[2],
                count[3],
            ]
        {
            return false;
        }
        let mut offset = HEADER_LEN;
        for color in &self.palette.colors {
            let end = offset + COLOR_LEN;
            if candidate[offset..end] != [color.r, color.g, color.b, color.a] {
                return false;
            }
            offset = end;
        }
        let expected_crc = crate::crc32(&candidate[..self.covered_len]).to_le_bytes();
        candidate[self.covered_len..] == expected_crc
    }

    /// 将规范负载写入 `out` 前缀并返回写入字节数。
    ///
    /// # 参数
    /// - `out`: 输出缓冲区，长度不足时不会被修改。
    ///
    /// # 返回值
    /// 成功时返回写入的负载字节数。
    ///
    /// # 错误
    /// 缓冲区不足时返回 `PaletteEncodeError::BufferTooSmall`。
    ///
    /// # Panic
    /// 若内部长度计算不一致导致尾部转换失败，`expect` 会 panic。
    fn copy_payload_into(self, out: &mut [u8]) -> Result<usize, PaletteEncodeError> {
        if out.len() < self.payload_len {
            return Err(PaletteEncodeError::BufferTooSmall {
                needed: self.payload_len,
                available: out.len(),
            });
        }

        let (payload, _) = out.split_at_mut(self.payload_len);
        payload[0] = VERSION;
        payload[1] = crate::ColorFormat::RGBA8888.to_u8();
        payload[2..4].fill(0);
        payload[4..8].copy_from_slice(&self.color_count.to_le_bytes());

        let mut offset = HEADER_LEN;
        for color in &self.palette.colors {
            payload[offset..offset + COLOR_LEN]
                .copy_from_slice(&[color.r, color.g, color.b, color.a]);
            offset += COLOR_LEN;
        }
        debug_assert_eq!(offset, self.covered_len);
        let (covered, trailer) = payload.split_at_mut(self.covered_len);
        let trailer: &mut [u8; 4] = trailer
            .try_into()
            .expect("planned PALETTE payload has one CRC trailer");
        write_crc_trailer(covered, trailer);
        Ok(self.payload_len)
    }

    /// 分配并写出恰好长度的规范负载。
    ///
    /// # 返回值
    /// 成功时返回编码后的负载字节向量。
    ///
    /// # 错误
    /// 分配失败时返回 `PaletteEncodeError::AllocationFailed`。
    pub(crate) fn payload_to_vec(self) -> Result<Vec<u8>, PaletteEncodeError> {
        self.payload_to_vec_with(|bytes, needed| {
            bytes
                .try_reserve_exact(needed)
                .map_err(|_| PaletteEncodeError::AllocationFailed)
        })
    }

    /// 使用自定义预留策略分配并写出规范负载。
    ///
    /// # 参数
    /// - `reserve`: 接收输出缓冲与所需字节数的预留回调。
    ///
    /// # 返回值
    /// 成功时返回编码后的负载字节向量。
    ///
    /// # 错误
    /// 预留失败时原样返回回调给出的 `PaletteEncodeError`。
    fn payload_to_vec_with(
        self,
        reserve: impl FnOnce(&mut Vec<u8>, usize) -> Result<(), PaletteEncodeError>,
    ) -> Result<Vec<u8>, PaletteEncodeError> {
        let mut payload = Vec::new();
        reserve(&mut payload, self.payload_len)?;
        payload.resize(self.payload_len, 0);
        self.copy_payload_into(&mut payload)?;
        Ok(payload)
    }
}

/// 将颜色数量转换为线格式使用的 `u32`。
///
/// # 参数
/// - `actual`: 实际颜色数量。
///
/// # 返回值
/// 不超过 `u32::MAX` 时返回 `Ok(count)`。
///
/// # 错误
/// 超出范围时返回 `PaletteEncodeError::ColorCountOverflow`。
fn checked_color_count(actual: usize) -> Result<u32, PaletteEncodeError> {
    u32::try_from(actual).map_err(|_| PaletteEncodeError::ColorCountOverflow { actual })
}

/// 构造表示长度计算溢出的编码错误。
const fn size_overflow() -> PaletteEncodeError {
    PaletteEncodeError::InvalidPayload(PaletteDecodeError::SizeOverflow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// 构造包含三个颜色（首尾重复）的测试用调色板。
    ///
    /// # 返回值
    /// 颜色表为 `[0x10203040, 0xaabbccdd, 0x10203040]` 的 `Palette`。
    fn sample() -> Palette {
        Palette::from_colors(vec![
            Color::rgba(0x10, 0x20, 0x30, 0x40),
            Color::rgba(0xaa, 0xbb, 0xcc, 0xdd),
            Color::rgba(0x10, 0x20, 0x30, 0x40),
        ])
    }

    struct RejectDecodeReserve;

    impl DecodeAllocator for RejectDecodeReserve {
        /// 总是返回 `AllocationFailed`，用于验证预留失败路径。
        fn reserve_colors(
            &mut self,
            _: &mut Vec<Color>,
            _: usize,
        ) -> Result<(), PaletteDecodeError> {
            Err(PaletteDecodeError::AllocationFailed)
        }
    }

    /// 断言拥有的解码与规范编码保持颜色顺序和重复项。
    ///
    /// # Panic
    /// 编码成功路径均以 `unwrap` 取值，若编码失败会 panic。
    #[test]
    fn owned_decode_and_canonical_encode_preserve_order_and_duplicates() {
        let palette = sample();
        let payload = palette.encode_payload().unwrap();
        assert_eq!(payload.len(), 24);
        assert_eq!(payload[..8], [1, 0x61, 0, 0, 3, 0, 0, 0]);
        assert_eq!(
            &payload[8..20],
            &[
                0x10, 0x20, 0x30, 0x40, 0xaa, 0xbb, 0xcc, 0xdd, 0x10, 0x20, 0x30, 0x40
            ]
        );
        assert_eq!(
            Palette::decode_with_limits(&payload, &PayloadLimits::HOST),
            Ok(palette.clone())
        );
        assert!(palette.payload_plan().unwrap().equals_payload(&payload));

        let empty = Palette::new();
        let payload = empty.encode_payload().unwrap();
        assert_eq!(payload.len(), 12);
        assert_eq!(
            Palette::decode_with_limits(&payload, &PayloadLimits::EMBEDDED),
            Ok(empty)
        );
    }

    /// 断言解码预算检查先于 CRC 校验与解码预留。
    #[test]
    fn owned_budget_precedes_crc_and_decode_reserve() {
        let payload = sample().encode_payload().unwrap();
        let limit = size_of::<Color>() * 3 - 1;
        let limits = PayloadLimits::HOST.with_max_decoded_bytes(limit);
        assert_eq!(
            Palette::decode_with_limits(&payload, &limits),
            Err(PaletteDecodeError::DecodedBytesLimitExceeded {
                needed: size_of::<Color>() * 3,
                limit,
            })
        );

        let mut corrupt = payload.clone();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0x80;
        assert_eq!(
            Palette::decode_with_limits(&corrupt, &limits),
            Err(PaletteDecodeError::DecodedBytesLimitExceeded {
                needed: size_of::<Color>() * 3,
                limit,
            })
        );

        let layout = validate_payload_layout(&payload, &PayloadLimits::HOST).unwrap();
        let view = layout.validate_crc().unwrap();
        assert_eq!(
            decode_view_with_allocator(view, &mut RejectDecodeReserve),
            Err(PaletteDecodeError::AllocationFailed)
        );
    }

    /// 断言按位置增删改与移动颜色是精确的，且失败时不修改颜色表。
    #[test]
    fn positional_crud_and_move_are_exact_and_failure_atomic() {
        let a = Color::rgba(1, 2, 3, 4);
        let b = Color::rgba(5, 6, 7, 8);
        let c = Color::rgba(9, 10, 11, 12);
        let d = Color::rgba(13, 14, 15, 16);
        let mut palette = Palette::from_colors(vec![a, b, c]);

        palette.push(d).unwrap();
        palette.move_color(3, 1).unwrap();
        assert_eq!(palette.colors, [a, d, b, c]);
        assert_eq!(palette.replace(2, a), Ok(b));
        assert_eq!(palette.colors, [a, d, a, c]);
        assert_eq!(palette.remove(1), Ok(d));
        assert_eq!(palette.colors, [a, a, c]);
        palette.move_color(2, 0).unwrap();
        assert_eq!(palette.colors, [c, a, a]);
        palette.move_color(0, 2).unwrap();
        assert_eq!(palette.colors, [a, a, c]);
        palette.move_color(1, 1).unwrap();
        assert_eq!(palette.colors, [a, a, c]);

        let snapshot = palette.clone();
        assert_eq!(
            palette.insert(4, d),
            Err(PaletteMutationError::IndexOutOfBounds { index: 4, len: 3 })
        );
        for error in [
            palette.replace(3, d).unwrap_err(),
            palette.remove(3).unwrap_err(),
            palette.move_color(3, 0).unwrap_err(),
            palette.move_color(0, 3).unwrap_err(),
        ] {
            assert_eq!(
                error,
                PaletteMutationError::IndexOutOfBounds { index: 3, len: 3 }
            );
            assert_eq!(palette, snapshot);
        }

        assert_eq!(
            palette.insert_with(0, d, |_: &mut Vec<Color>| Err(
                PaletteMutationError::AllocationFailed
            )),
            Err(PaletteMutationError::AllocationFailed)
        );
        assert_eq!(palette, snapshot);
    }

    /// 断言写入编码保持失败原子性、保留未用后缀，且分配可失败。
    #[test]
    fn encode_into_is_atomic_suffix_safe_and_reserve_fallible() {
        let palette = sample();
        let needed = palette.encoded_payload_len().unwrap();
        let mut short = vec![0xa5; needed - 1];
        let before = short.clone();
        assert_eq!(
            palette.encode_payload_into(&mut short),
            Err(PaletteEncodeError::BufferTooSmall {
                needed,
                available: needed - 1,
            })
        );
        assert_eq!(short, before);

        let mut out = vec![0xa5; needed + 7];
        assert_eq!(palette.encode_payload_into(&mut out), Ok(needed));
        assert_eq!(&out[needed..], &[0xa5; 7]);
        assert_eq!(
            Palette::decode_with_limits(&out[..needed], &PayloadLimits::HOST),
            Ok(palette.clone())
        );

        assert_eq!(
            palette.encode_payload_with(|_, _| Err(PaletteEncodeError::AllocationFailed)),
            Err(PaletteEncodeError::AllocationFailed)
        );
    }

    /// 断言尺寸与上限辅助函数覆盖线格式边界。
    #[test]
    fn sizing_and_limit_helpers_cover_wire_boundaries() {
        assert_eq!(checked_color_count(u32::MAX as usize), Ok(u32::MAX));
        if usize::BITS > 32 {
            let overflow = u32::MAX as usize + 1;
            assert_eq!(
                checked_color_count(overflow),
                Err(PaletteEncodeError::ColorCountOverflow { actual: overflow })
            );
        }
        assert_eq!(
            checked_decoded_bytes(usize::MAX),
            Err(PaletteDecodeError::SizeOverflow)
        );

        let palette = sample();
        let plan = palette.payload_plan().unwrap();
        let exact = PayloadLimits::HOST
            .with_max_palette_colors(3)
            .with_max_decoded_bytes(size_of::<Color>() * 3);
        assert_eq!(plan.validate_limits(&exact), Ok(()));
        assert_eq!(
            plan.validate_limits(&exact.with_max_palette_colors(2)),
            Err(PaletteDecodeError::TooManyColors { count: 3, limit: 2 })
        );
        assert!(matches!(
            plan.validate_limits(&exact.with_max_decoded_bytes(size_of::<Color>() * 3 - 1)),
            Err(PaletteDecodeError::DecodedBytesLimitExceeded { .. })
        ));

        let payload = palette.encode_payload().unwrap();
        let mut wrong_header = payload.clone();
        wrong_header[2] = 1;
        assert!(!plan.equals_payload(&wrong_header));
        let mut wrong_color = payload.clone();
        wrong_color[8] ^= 1;
        assert!(!plan.equals_payload(&wrong_color));
        let mut wrong_crc = payload.clone();
        *wrong_crc.last_mut().unwrap() ^= 1;
        assert!(!plan.equals_payload(&wrong_crc));
        assert!(!plan.equals_payload(&payload[..payload.len() - 1]));
    }
}
