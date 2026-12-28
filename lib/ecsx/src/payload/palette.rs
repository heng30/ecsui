#[path = "color_table.rs"]
mod color_table;
#[path = "palette/owned.rs"]
mod owned;

pub use crate::error::PaletteAccessError;
pub use color_table::{ColorTableIter, ColorTableView};
pub use owned::{Palette, PaletteEncodeError, PaletteMutationError};

use crate::payload::envelope::{Envelope, EnvelopeError, ExactEnvelope};
use crate::{ColorFormat, reader::PayloadLimits, wire::read_u32_le};

/// PALETTE 负载头部长度（字节）。
const HEADER_LEN: usize = 8;
/// 单个 RGBA8888 颜色在线格式中的字节数。
const COLOR_LEN: usize = 4;

/// 校验或打开 PALETTE 负载时的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PaletteDecodeError {
    Truncated { needed: usize, available: usize },
    UnsupportedVersion(u8),
    UnsupportedColorFormat(u8),
    UnknownFlags(u16),
    TooManyColors { count: u32, limit: u32 },
    PayloadLengthMismatch { expected: usize, actual: usize },
    CrcMismatch { expected: u32, actual: u32 },
    DecodedBytesLimitExceeded { needed: usize, limit: usize },
    AllocationFailed,
    SizeOverflow,
}

/// 对一份已校验有序 PALETTE 负载的零分配视图。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PaletteView<'a> {
    colors: ColorTableView<'a>,
}

impl<'a> PaletteView<'a> {
    /// 不分配内存地打开并校验一份完整的 PALETTE 负载。
    pub fn open_payload(
        payload: &'a [u8],
        limits: &PayloadLimits,
    ) -> Result<Self, PaletteDecodeError> {
        validate_payload_layout(payload, limits)?.validate_crc()
    }

    /// 返回按线格式顺序排列的颜色数量。
    pub const fn len(&self) -> usize {
        self.colors.len()
    }

    /// 返回该 PALETTE 是否不包含任何颜色。
    pub const fn is_empty(&self) -> bool {
        self.colors.is_empty()
    }

    /// 返回借用的有序直通 alpha RGBA 颜色表。
    pub const fn colors(&self) -> ColorTableView<'a> {
        self.colors
    }
}

pub(crate) struct ValidatedPaletteLayout<'a> {
    exact: ExactEnvelope<'a>,
    colors: ColorTableView<'a>,
}

impl<'a> ValidatedPaletteLayout<'a> {
    /// 返回已验证布局中的颜色数量。
    pub(crate) const fn color_count(&self) -> usize {
        self.colors.len()
    }

    /// 校验头部覆盖区域的 CRC，并构造借用的 `PaletteView`。
    ///
    /// # 返回值
    /// 成功时返回已校验 CRC 的调色板视图。
    ///
    /// # 错误
    /// CRC 不匹配或封装错误时返回对应的 `PaletteDecodeError`。
    pub(crate) fn validate_crc(self) -> Result<PaletteView<'a>, PaletteDecodeError> {
        self.exact.validate_crc().map_err(map_envelope_error)?;
        Ok(PaletteView {
            colors: self.colors,
        })
    }
}

/// 校验 PALETTE 负载的封装、头部、颜色格式、flags、数量上限与精确长度。
///
/// # 参数
/// - `payload`: 完整的 PALETTE 负载字节。
/// - `limits`: 负载上限，提供最大颜色数。
///
/// # 返回值
/// 成功时返回带有精确长度封装的已验证布局。
///
/// # 错误
/// 封装、格式、flags、数量、长度或大小溢出不合规定时返回对应的 `PaletteDecodeError`。
pub(crate) fn validate_payload_layout<'a>(
    payload: &'a [u8],
    limits: &PayloadLimits,
) -> Result<ValidatedPaletteLayout<'a>, PaletteDecodeError> {
    let envelope = Envelope::open_v1(payload, HEADER_LEN).map_err(map_envelope_error)?;
    let covered = envelope.covered();

    let color_format = covered[1];
    if color_format != ColorFormat::RGBA8888.to_u8() {
        return Err(PaletteDecodeError::UnsupportedColorFormat(color_format));
    }

    let flags = u16::from_le_bytes([covered[2], covered[3]]);
    if flags != 0 {
        return Err(PaletteDecodeError::UnknownFlags(flags));
    }

    let color_count = read_u32_le(covered, 4).ok_or(PaletteDecodeError::SizeOverflow)?;
    let limit = limits.max_palette_colors();
    if color_count > limit {
        return Err(PaletteDecodeError::TooManyColors {
            count: color_count,
            limit,
        });
    }

    let colors_len = usize::try_from(color_count)
        .ok()
        .and_then(|count| count.checked_mul(COLOR_LEN))
        .ok_or(PaletteDecodeError::SizeOverflow)?;
    let covered_len = HEADER_LEN
        .checked_add(colors_len)
        .ok_or(PaletteDecodeError::SizeOverflow)?;
    let exact = envelope
        .validate_exact_end(covered_len)
        .map_err(map_envelope_error)?;
    let colors = exact
        .covered()
        .get(HEADER_LEN..covered_len)
        .and_then(ColorTableView::from_rgba_bytes)
        .ok_or(PaletteDecodeError::SizeOverflow)?;

    Ok(ValidatedPaletteLayout { exact, colors })
}

/// 将通用封装错误转换为调色板解码错误。
///
/// # 参数
/// - `error`: 封装层返回的错误。
///
/// # 返回值
/// 变体对应的 `PaletteDecodeError`。
fn map_envelope_error(error: EnvelopeError) -> PaletteDecodeError {
    match error {
        EnvelopeError::Truncated { needed, available } => {
            PaletteDecodeError::Truncated { needed, available }
        }
        EnvelopeError::UnsupportedVersion(version) => {
            PaletteDecodeError::UnsupportedVersion(version)
        }
        EnvelopeError::PayloadLengthMismatch { expected, actual } => {
            PaletteDecodeError::PayloadLengthMismatch { expected, actual }
        }
        EnvelopeError::CrcMismatch { expected, actual } => {
            PaletteDecodeError::CrcMismatch { expected, actual }
        }
        EnvelopeError::SizeOverflow => PaletteDecodeError::SizeOverflow,
    }
}

#[cfg(test)]
mod tests {
    use alloc::{vec, vec::Vec};
    use core::mem::{needs_drop, size_of};

    use super::*;
    use crate::header::chunk_type;
    use crate::{ChunkType, Reader, crc32, encode_chunks};

    /// 根据原始 RGBA 字节构造一份带头部与 CRC 尾部的 PALETTE 负载。
    ///
    /// # 参数
    /// - `colors`: 按 RGBA 四字节分组排列的颜色字节，长度必须为 4 的倍数。
    ///
    /// # 返回值
    /// 带版本、颜色格式、颜色数量与 CRC 校验和的完整负载。
    ///
    /// # Panic
    /// `colors` 长度不是 `COLOR_LEN` 的整数倍时 `assert!` 会 panic。
    fn palette_payload(colors: &[u8]) -> Vec<u8> {
        assert!(colors.chunks_exact(COLOR_LEN).remainder().is_empty());
        let mut covered = vec![0; HEADER_LEN];
        covered[0] = 1;
        covered[1] = ColorFormat::RGBA8888.to_u8();
        covered[4..8].copy_from_slice(
            &u32::try_from(colors.len() / COLOR_LEN)
                .unwrap()
                .to_le_bytes(),
        );
        covered.extend_from_slice(colors);
        let checksum = crc32(&covered);
        covered.extend_from_slice(&checksum.to_le_bytes());
        covered
    }

    /// 重新计算并覆写负载末尾四字节 CRC。
    ///
    /// # 参数
    /// - `payload`: 长度至少为 4 字节的完整负载。
    ///
    /// # Panic
    /// 当 `payload` 长度小于 4 时，减法会下溢 panic。
    fn refresh_crc(payload: &mut [u8]) {
        let crc_offset = payload.len() - 4;
        let checksum = crc32(&payload[..crc_offset]);
        payload[crc_offset..].copy_from_slice(&checksum.to_le_bytes());
    }

    /// 断言可打开空颜色表与含重复项的有序直通 RGBA 颜色表。
    #[test]
    fn opens_empty_and_ordered_duplicate_straight_rgba_tables() {
        let empty_payload = palette_payload(&[]);
        let empty = PaletteView::open_payload(&empty_payload, &PayloadLimits::EMBEDDED).unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert!(empty.colors().as_bytes().is_empty());

        let rgba = [
            0x10, 0x20, 0x30, 0x40, 0xaa, 0xbb, 0xcc, 0xdd, 0x10, 0x20, 0x30, 0x40,
        ];
        let payload = palette_payload(&rgba);
        let palette = PaletteView::open_payload(&payload, &PayloadLimits::EMBEDDED).unwrap();

        assert_eq!(palette.len(), 3);
        assert_eq!(palette.colors().as_bytes(), rgba);
        assert_eq!(
            palette.colors().as_bytes().as_ptr(),
            payload[HEADER_LEN..].as_ptr()
        );
        assert_eq!(
            palette.colors().iter().collect::<Vec<_>>(),
            vec![
                crate::types::Color::rgba(0x10, 0x20, 0x30, 0x40),
                crate::types::Color::rgba(0xaa, 0xbb, 0xcc, 0xdd),
                crate::types::Color::rgba(0x10, 0x20, 0x30, 0x40),
            ]
        );
        assert!(!needs_drop::<PaletteView<'_>>());
        assert!(size_of::<PaletteView<'_>>() <= 16);
    }

    /// 断言色数预算会被执行，且不占用拥有解码的字节预算。
    #[test]
    fn enforces_color_budget_without_charging_owned_decode_bytes() {
        let payload = palette_payload(&[0; 12]);
        let limits = PayloadLimits::EMBEDDED
            .with_max_palette_colors(3)
            .with_max_decoded_bytes(0);
        assert!(PaletteView::open_payload(&payload, &limits).is_ok());
        assert_eq!(
            PaletteView::open_payload(&payload, &limits.with_max_palette_colors(2)),
            Err(PaletteDecodeError::TooManyColors { count: 3, limit: 2 })
        );
    }

    /// 断言头部与颜色数量校验先于 CRC 校验。
    #[test]
    fn validates_header_and_count_before_crc() {
        let complete = palette_payload(&[]);
        for available in 0..complete.len() {
            let expected_needed = if available == 0 { 1 } else { complete.len() };
            assert_eq!(
                PaletteView::open_payload(&complete[..available], &PayloadLimits::HOST),
                Err(PaletteDecodeError::Truncated {
                    needed: expected_needed,
                    available,
                })
            );
        }

        let mut payload = palette_payload(&[]);
        payload[0] = 2;
        assert_eq!(
            PaletteView::open_payload(&payload, &PayloadLimits::HOST),
            Err(PaletteDecodeError::UnsupportedVersion(2))
        );

        let mut payload = palette_payload(&[]);
        payload[1] = ColorFormat::BGRA8888.to_u8();
        assert_eq!(
            PaletteView::open_payload(&payload, &PayloadLimits::HOST),
            Err(PaletteDecodeError::UnsupportedColorFormat(
                ColorFormat::BGRA8888.to_u8()
            ))
        );

        let mut payload = palette_payload(&[]);
        payload[2..4].copy_from_slice(&0x8001u16.to_le_bytes());
        assert_eq!(
            PaletteView::open_payload(&payload, &PayloadLimits::HOST),
            Err(PaletteDecodeError::UnknownFlags(0x8001))
        );

        let mut payload = palette_payload(&[]);
        payload[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            PaletteView::open_payload(&payload, &PayloadLimits::HOST),
            Err(PaletteDecodeError::TooManyColors {
                count: u32::MAX,
                limit: PayloadLimits::HOST.max_palette_colors(),
            })
        );
        assert_eq!(
            PaletteView::open_payload(
                &payload,
                &PayloadLimits::HOST.with_max_palette_colors(u32::MAX),
            ),
            Err(PaletteDecodeError::SizeOverflow)
        );
    }

    /// 断言精确长度校验先于 CRC，且 CRC 覆盖头部与颜色数据。
    #[test]
    fn exact_length_precedes_crc_and_crc_covers_header_and_colors() {
        let payload = palette_payload(&[1, 2, 3, 4]);

        let mut short = payload.clone();
        short.pop();
        assert_eq!(
            PaletteView::open_payload(&short, &PayloadLimits::HOST),
            Err(PaletteDecodeError::PayloadLengthMismatch {
                expected: payload.len(),
                actual: short.len(),
            })
        );

        let mut trailing = payload.clone();
        trailing.push(0);
        assert_eq!(
            PaletteView::open_payload(&trailing, &PayloadLimits::HOST),
            Err(PaletteDecodeError::PayloadLengthMismatch {
                expected: payload.len(),
                actual: trailing.len(),
            })
        );

        for index in 1..payload.len() {
            let mut corrupted = payload.clone();
            corrupted[index] ^= 0x80;
            if index < 8 {
                continue;
            }
            assert!(matches!(
                PaletteView::open_payload(&corrupted, &PayloadLimits::HOST),
                Err(PaletteDecodeError::CrcMismatch { .. })
            ));
        }

        let mut count_mismatch = payload.clone();
        count_mismatch[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(
            PaletteView::open_payload(&count_mismatch, &PayloadLimits::HOST),
            Err(PaletteDecodeError::PayloadLengthMismatch {
                expected: 12,
                actual: payload.len(),
            })
        );

        let mut valid_change = payload.clone();
        valid_change[8] ^= 0x80;
        refresh_crc(&mut valid_change);
        assert_eq!(
            PaletteView::open_payload(&valid_change, &PayloadLimits::HOST)
                .unwrap()
                .colors()
                .as_bytes(),
            &[0x81, 2, 3, 4]
        );
    }

    /// 断言分块访问器是类型化的，并保留指向源负载的借用身份。
    #[test]
    fn chunk_accessor_is_typed_and_preserves_source_identity() {
        let payload = palette_payload(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let bytes = encode_chunks(&[(chunk_type::PALETTE, 0, &payload)]);
        let reader = Reader::open(&bytes).unwrap();
        let chunk = reader.chunks().next().unwrap();
        let palette = chunk.palette(&PayloadLimits::EMBEDDED).unwrap().unwrap();

        assert_eq!(chunk.chunk_type(), ChunkType::PALETTE);
        assert_eq!(
            palette.colors().as_bytes(),
            &payload[HEADER_LEN..HEADER_LEN + 8]
        );
        assert_eq!(
            palette.colors().as_bytes().as_ptr(),
            chunk.payload()[HEADER_LEN..].as_ptr()
        );

        let other = encode_chunks(&[(chunk_type::META, 0, b"not a palette")]);
        let other = Reader::open(&other).unwrap().chunks().next().unwrap();
        assert_eq!(other.palette(&PayloadLimits::EMBEDDED), Ok(None));
    }
}
