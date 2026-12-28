use alloc::vec::Vec;

use crate::crc32;
#[cfg(test)]
use crate::error::ParseError;
use crate::format::ColorFormat;
use crate::header::{
    FILE_HEADER_LEN, FLAT_HEADER_LEN, FileHeader, Layout, VERSION_MAJOR, VERSION_MINOR,
};

/// 从输入缓冲区借用像素数据，不进行内存分配。
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(test)]
pub struct FlatImage<'a> {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: ColorFormat,
    /// 主像素流（`stride * height` 字节）；对于 RGB565A8，这里仅是 RGB565 流，
    /// A8 平面位于 `extra`。
    pub main: &'a [u8],
    /// 索引格式的调色板、RGB565A8 的 A8 平面，其它格式为 `None`。
    pub extra: Option<&'a [u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FlatImageInput<'a> {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: ColorFormat,
    pub main: &'a [u8],
    pub extra: Option<&'a [u8]>,
}

/// 解析 FLAT 布局的容器字节，返回借用的图像视图，结构非法时返回解析错误。
#[cfg(test)]
pub fn parse_flat(buf: &[u8]) -> Result<FlatImage<'_>, ParseError> {
    let file = FileHeader::parse(buf)?;
    if file.layout != Layout::Flat {
        return Err(ParseError::UnknownLayout(file.layout.to_u8()));
    }
    if buf.len() < FLAT_HEADER_LEN {
        return Err(ParseError::Truncated);
    }

    // 按规范，保留字节必须为零。
    if buf[9] != 0 || buf[10] != 0 || buf[11] != 0 {
        return Err(ParseError::ReservedNonZero);
    }

    let format_byte = buf[8];
    let format =
        ColorFormat::from_u8(format_byte).ok_or(ParseError::UnknownColorFormat(format_byte))?;
    let width = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
    let height = u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]);
    let stride = u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]);

    let stored_crc = u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]);
    let actual_crc = crc32(&buf[..24]);
    if stored_crc != actual_crc {
        return Err(ParseError::HeaderCrcMismatch {
            expected: stored_crc,
            actual: actual_crc,
        });
    }

    let main_size = (stride as usize)
        .checked_mul(height as usize)
        .ok_or(ParseError::DimensionOverflow)?;
    let extra_size = format
        .extra_size(width, height, stride)
        .ok_or(ParseError::DimensionOverflow)? as usize;

    let total_needed = FLAT_HEADER_LEN
        .checked_add(main_size)
        .and_then(|n| n.checked_add(extra_size))
        .ok_or(ParseError::DimensionOverflow)?;
    if buf.len() < total_needed {
        return Err(ParseError::Truncated);
    }

    let main = &buf[FLAT_HEADER_LEN..FLAT_HEADER_LEN + main_size];
    let extra = if extra_size > 0 {
        Some(&buf[FLAT_HEADER_LEN + main_size..FLAT_HEADER_LEN + main_size + extra_size])
    } else {
        None
    };

    Ok(FlatImage {
        width,
        height,
        stride,
        format,
        main,
        extra,
    })
}

/// 将图像平面编码为 FLAT 布局的字节缓冲区。
pub(crate) fn encode_flat(input: &FlatImageInput<'_>) -> Vec<u8> {
    let main_size = (input.stride as usize) * (input.height as usize);
    let expected_extra_size = input
        .format
        .extra_size(input.width, input.height, input.stride)
        .unwrap_or(0) as usize;

    debug_assert_eq!(
        input.main.len(),
        main_size,
        "main buffer size mismatches stride*height"
    );
    debug_assert_eq!(
        input.extra.map(|e| e.len()).unwrap_or(0),
        expected_extra_size,
        "extra buffer size mismatches format-derived size",
    );

    let total_size = FLAT_HEADER_LEN + main_size + expected_extra_size;
    let mut out = Vec::with_capacity(total_size);
    out.resize(FLAT_HEADER_LEN, 0);

    let file = FileHeader {
        version_major: VERSION_MAJOR,
        version_minor: VERSION_MINOR,
        layout: Layout::Flat,
        flags: 0,
    };
    let mut prefix = [0u8; FILE_HEADER_LEN];
    file.write_into(&mut prefix);
    out[0..FILE_HEADER_LEN].copy_from_slice(&prefix);

    out[8] = input.format.to_u8();
    out[12..16].copy_from_slice(&input.width.to_le_bytes());
    out[16..20].copy_from_slice(&input.height.to_le_bytes());
    out[20..24].copy_from_slice(&input.stride.to_le_bytes());

    let crc = crc32(&out[..24]);
    out[24..28].copy_from_slice(&crc.to_le_bytes());

    out.extend_from_slice(input.main);
    if let Some(extra) = input.extra {
        out.extend_from_slice(extra);
    }

    debug_assert_eq!(out.len(), total_size);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// 一个 2x1 像素的 RGB565 原始图像测试数据。
    static RGB565_2X1: [u8; 4] = [0x00, 0xF8, 0xE0, 0x07];

    /// 构造对应的 RGB565 测试输入。
    fn rgb565_2x1_input() -> FlatImageInput<'static> {
        FlatImageInput {
            width: 2,
            height: 1,
            stride: 4,
            format: ColorFormat::RGB565,
            main: &RGB565_2X1,
            extra: None,
        }
    }

    /// 验证 RGB565 图像经过编码与解析后字段与像素保持一致。
    #[test]
    fn flat_round_trip_rgb565() {
        let input = rgb565_2x1_input();
        let encoded = encode_flat(&input);
        let parsed = parse_flat(&encoded).unwrap();
        assert_eq!(parsed.width, 2);
        assert_eq!(parsed.height, 1);
        assert_eq!(parsed.stride, 4);
        assert_eq!(parsed.format, ColorFormat::RGB565);
        assert_eq!(parsed.main, input.main);
        assert!(parsed.extra.is_none());
    }

    /// 验证带调色板的 I4 索引图像往返后像素与调色板保持一致。
    #[test]
    fn flat_round_trip_indexed_with_palette() {
        // I4：4 位索引、16 项调色板，8 个像素占 4 字节
        static PIXELS: [u8; 4] = [0x12, 0x34, 0x56, 0x78];
        static PALETTE: [u8; 64] = [0xFF; 64];

        let input = FlatImageInput {
            width: 8,
            height: 1,
            stride: 4,
            format: ColorFormat::I4,
            main: &PIXELS,
            extra: Some(&PALETTE),
        };
        let encoded = encode_flat(&input);
        let parsed = parse_flat(&encoded).unwrap();
        assert_eq!(parsed.format, ColorFormat::I4);
        assert_eq!(parsed.main, &PIXELS);
        assert_eq!(parsed.extra, Some(&PALETTE[..]));
    }

    /// 验证 RGB565A8 图像往返后主平面与 alpha 平面保持一致。
    #[test]
    fn flat_round_trip_rgb565a8() {
        // 4x2 图像：RGB565 主平面大小为 stride*h = 8*2 = 16，alpha 平面为 w*h = 8
        let main = vec![0xAAu8; 16];
        let alpha = vec![0x80u8; 8];

        let input = FlatImageInput {
            width: 4,
            height: 2,
            stride: 8,
            format: ColorFormat::RGB565A8,
            main: &main,
            extra: Some(&alpha),
        };
        let encoded = encode_flat(&input);
        let parsed = parse_flat(&encoded).unwrap();
        assert_eq!(parsed.format, ColorFormat::RGB565A8);
        assert_eq!(parsed.main, main.as_slice());
        assert_eq!(parsed.extra, Some(alpha.as_slice()));
    }

    /// 验证解析出的 `main` 直接借用编码缓冲区而非重新分配。
    #[test]
    fn flat_zero_copy_main_borrow() {
        let input = rgb565_2x1_input();
        let encoded = encode_flat(&input);
        let parsed = parse_flat(&encoded).unwrap();
        // 解析出的 `main` 必须是指向 `encoded` 的切片，而不是新建的 `Vec`。
        let main_ptr = parsed.main.as_ptr();
        let buf_start = encoded.as_ptr();
        let offset = main_ptr as usize - buf_start as usize;
        assert_eq!(offset, FLAT_HEADER_LEN);
    }

    /// 验证截断的缓冲区会被拒绝。
    #[test]
    fn truncated_buffer_is_rejected() {
        let input = rgb565_2x1_input();
        let encoded = encode_flat(&input);
        let truncated = &encoded[..encoded.len() - 1];
        assert!(matches!(parse_flat(truncated), Err(ParseError::Truncated)));
    }

    /// 验证文件头 CRC 不匹配时会被拒绝。
    #[test]
    fn header_crc_mismatch_is_rejected() {
        let input = rgb565_2x1_input();
        let mut encoded = encode_flat(&input);
        // 在 CRC 字段之前翻转一个文件头位，CRC 将不匹配
        encoded[12] ^= 0xFF;
        assert!(matches!(
            parse_flat(&encoded),
            Err(ParseError::HeaderCrcMismatch { .. })
        ));
    }

    /// 验证未知颜色格式字节会被拒绝。
    #[test]
    fn unknown_color_format_is_rejected() {
        let input = rgb565_2x1_input();
        let mut encoded = encode_flat(&input);
        encoded[8] = 0x99;
        // 重新计算 CRC，以便命中格式检查而不是 CRC 检查
        let crc = crc32(&encoded[..24]);
        encoded[24..28].copy_from_slice(&crc.to_le_bytes());
        assert!(matches!(
            parse_flat(&encoded),
            Err(ParseError::UnknownColorFormat(0x99))
        ));
    }

    /// 验证保留字节非零时会被拒绝。
    #[test]
    fn reserved_bytes_must_be_zero() {
        let input = rgb565_2x1_input();
        let mut encoded = encode_flat(&input);
        encoded[9] = 0x42;
        let crc = crc32(&encoded[..24]);
        encoded[24..28].copy_from_slice(&crc.to_le_bytes());
        assert!(matches!(
            parse_flat(&encoded),
            Err(ParseError::ReservedNonZero)
        ));
    }

    /// 验证非 FLAT 布局会被拒绝。
    #[test]
    fn wrong_layout_is_rejected() {
        let input = rgb565_2x1_input();
        let mut encoded = encode_flat(&input);
        encoded[6] = 0x01;
        // 在布局变更后重新计算 CRC，以便命中布局检查
        let crc = crc32(&encoded[..24]);
        encoded[24..28].copy_from_slice(&crc.to_le_bytes());
        assert!(matches!(
            parse_flat(&encoded),
            Err(ParseError::UnknownLayout(0x01))
        ));
    }
}
