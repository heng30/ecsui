use alloc::vec;
use alloc::vec::Vec;

use crate::crc32;
#[cfg(test)]
use crate::error::ParseError;
#[cfg(test)]
use crate::format::ColorFormat;
use crate::header::{
    CHUNK_FILE_HEADER_LEN, CHUNK_TABLE_ENTRY_LEN, FILE_HEADER_LEN, FileHeader, Layout,
    VERSION_MAJOR, VERSION_MINOR,
};
#[cfg(test)]
use crate::header::{ChunkEntry, ChunkFileHeader, chunk_type};

/// 从输入缓冲区借用分块表与 IMAGE 分块像素数据。
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(test)]
pub struct ChunkFile<'a> {
    pub header: ChunkFileHeader,
    pub entries: Vec<ChunkEntry>,
    /// `None` 并不表示“没有分块”：调用方仍可遍历 `entries` 手动解析
    /// 非 IMAGE 分块。
    pub primary_image: Option<ImageChunk<'a>>,
}

#[cfg(test)]
impl<'a> ChunkFile<'a> {
    /// 返回首个类型为 `chunk_type`、引用原始缓冲区 `buf` 的分块负载。
    /// 若不存在该类型的条目，或条目的声明偏移与大小超出缓冲区，则返回 `None`。
    pub fn chunk_payload(&self, buf: &'a [u8], chunk_type: u16) -> Option<&'a [u8]> {
        let entry = self.entries.iter().find(|e| e.chunk_type == chunk_type)?;
        let start = entry.chunk_offset as usize;
        let end = start.checked_add(entry.chunk_size as usize)?;
        buf.get(start..end)
    }

    /// 按表顺序返回类型为 `chunk_type` 的每个分块负载。让调用方可通过
    /// 检查每个负载，在多个同类型分块（例如多份 FONT 字面）之间选择。
    /// 声明范围超出 `buf` 的条目会被跳过。
    pub fn chunk_payloads(
        &self,
        buf: &'a [u8],
        chunk_type: u16,
    ) -> impl Iterator<Item = &'a [u8]> + '_ {
        self.entries
            .iter()
            .filter(move |e| e.chunk_type == chunk_type)
            .filter_map(move |e| {
                let start = e.chunk_offset as usize;
                let end = start.checked_add(e.chunk_size as usize)?;
                buf.get(start..end)
            })
    }
}

/// 只解码带紧密排列表面的 RAW IMAGE 负载；其他负载会以
/// [`ParseError::InvalidImage`] 返回。
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(test)]
pub struct ImageChunk<'a> {
    pub width: u32,
    pub height: u32,
    pub format: ColorFormat,
    pub stride: u32,
    /// 主像素流；对于 RGB565A8，这是 RGB565 流，而 A8 平面位于 `extra`。
    pub data: &'a [u8],
    /// 内联索引色表或 RGB565A8 的 alpha 平面。
    pub extra: Option<&'a [u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(test)]
pub(crate) struct ImageChunkInput<'a> {
    pub width: u32,
    pub height: u32,
    pub format: ColorFormat,
    pub stride: u32,
    pub main: &'a [u8],
    pub extra: Option<&'a [u8]>,
}

/// 解析完整的分块容器文件，返回分块表及首个主 IMAGE 分块。
///
/// # 参数
/// - `buf`: 待解析的完整文件字节，布局必须为 `Layout::Chunk`。
///
/// # 返回值
/// 返回借用 `buf` 的 `ChunkFile`，包含文件头、分块表和主 IMAGE 分块。
///
/// # 错误
/// 文件头无效、CRC 不匹配、保留字段非零、未知关键分块、表越界或 IMAGE
/// 负载不符合格式时返回对应的 `ParseError`。
#[cfg(test)]
pub fn parse_chunk(buf: &[u8]) -> Result<ChunkFile<'_>, ParseError> {
    let file = FileHeader::parse(buf)?;
    if file.layout != Layout::Chunk {
        return Err(ParseError::UnknownLayout(file.layout.to_u8()));
    }
    if buf.len() < CHUNK_FILE_HEADER_LEN {
        return Err(ParseError::Truncated);
    }

    if buf[10] != 0 || buf[11] != 0 {
        return Err(ParseError::ReservedNonZero);
    }
    if buf[36..40].iter().any(|b| *b != 0) {
        return Err(ParseError::ReservedNonZero);
    }

    let chunk_count = u16::from_le_bytes([buf[8], buf[9]]);
    let chunk_table_offset = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
    let file_size = u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]);
    let primary_chunk_type = u16::from_le_bytes([buf[20], buf[21]]);
    let primary_sample_layout = u16::from_le_bytes([buf[22], buf[23]]);
    let primary_width = u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]);
    let primary_height = u32::from_le_bytes([buf[28], buf[29], buf[30], buf[31]]);
    let primary_stride = u32::from_le_bytes([buf[32], buf[33], buf[34], buf[35]]);

    let stored_crc = u32::from_le_bytes([buf[40], buf[41], buf[42], buf[43]]);
    let actual_crc = crc32(&buf[..40]);
    if stored_crc != actual_crc {
        return Err(ParseError::HeaderCrcMismatch {
            expected: stored_crc,
            actual: actual_crc,
        });
    }

    let header = ChunkFileHeader {
        file,
        chunk_count,
        chunk_table_offset,
        file_size,
        primary_chunk_type,
        primary_sample_layout,
        primary_width,
        primary_height,
        primary_stride,
        header_crc32: stored_crc,
    };

    let table_start = chunk_table_offset as usize;
    let table_bytes_needed = (chunk_count as usize)
        .checked_mul(CHUNK_TABLE_ENTRY_LEN)
        .ok_or(ParseError::DimensionOverflow)?;
    let table_end = table_start
        .checked_add(table_bytes_needed)
        .ok_or(ParseError::DimensionOverflow)?;
    if buf.len() < table_end {
        return Err(ParseError::Truncated);
    }

    let mut entries = Vec::with_capacity(chunk_count as usize);
    for i in 0..chunk_count as usize {
        let entry_start = table_start + i * CHUNK_TABLE_ENTRY_LEN;
        let e = &buf[entry_start..entry_start + CHUNK_TABLE_ENTRY_LEN];
        if e[12..16].iter().any(|b| *b != 0) {
            return Err(ParseError::ReservedNonZero);
        }
        let entry = ChunkEntry {
            chunk_type: u16::from_le_bytes([e[0], e[1]]),
            chunk_flags: u16::from_le_bytes([e[2], e[3]]),
            chunk_offset: u32::from_le_bytes([e[4], e[5], e[6], e[7]]),
            chunk_size: u32::from_le_bytes([e[8], e[9], e[10], e[11]]),
        };
        if entry.chunk_type != chunk_type::IMAGE
            && entry.chunk_type != chunk_type::FONT
            && entry.chunk_type != chunk_type::META
            && entry.chunk_type != chunk_type::VECTOR
            && entry.is_critical()
        {
            return Err(ParseError::UnknownCriticalChunk(entry.chunk_type));
        }
        entries.push(entry);
    }

    // 定位并解析主 IMAGE 分块（若其声明的 chunk_type 与提示一致）。
    // 其他分块仅通过 `entries` 呈现。
    let primary_image = entries
        .iter()
        .find(|e| e.chunk_type == chunk_type::IMAGE && e.chunk_type == primary_chunk_type)
        .map(|e| parse_image_chunk(buf, e))
        .transpose()?;

    Ok(ChunkFile {
        header,
        entries,
        primary_image,
    })
}

/// 解析指定分块条目对应的 RAW IMAGE 负载。
///
/// # 参数
/// - `buf`: 原始文件缓冲区。
/// - `entry`: 指向 IMAGE 分块表条目的引用。
///
/// # 返回值
/// 返回尺寸、格式、行步长、主像素流与可选附加平面。
///
/// # 错误
/// 偏移或大小溢出返回 `ParseError::DimensionOverflow`，范围越界返回
/// `ParseError::Truncated`，负载无效时返回 `ParseError::InvalidImage`。
#[cfg(test)]
fn parse_image_chunk<'a>(buf: &'a [u8], entry: &ChunkEntry) -> Result<ImageChunk<'a>, ParseError> {
    let start = entry.chunk_offset as usize;
    let end = start
        .checked_add(entry.chunk_size as usize)
        .ok_or(ParseError::DimensionOverflow)?;
    let payload = buf.get(start..end).ok_or(ParseError::Truncated)?;
    let image = crate::ImageView::open_payload_at(payload, entry.chunk_offset)
        .map_err(ParseError::InvalidImage)?;
    Ok(ImageChunk {
        width: image.width(),
        height: image.height(),
        format: image.format(),
        stride: image.stride(),
        data: image.main(),
        extra: image.extra(),
    })
}

/// 将一张紧密排列的 RAW IMAGE 编码为单分块容器文件。
///
/// # 参数
/// - `image`: 输入图像分块，包含尺寸、格式、步长与主/附加平面。
///
/// # 返回值
/// 返回包含文件头、单个 IMAGE 条目和负载的完整文件字节。
///
/// # Panic
/// 当输入不是合法 RAW IMAGE、负载长度或文件大小超出线格式字段时触发
/// `expect` panic。
#[cfg(test)]
pub(crate) fn encode_chunk_image(image: &ImageChunkInput<'_>) -> Vec<u8> {
    use crate::image::ImageSource;
    use crate::wire::{write_u16_le, write_u32_le};
    let mut asset = crate::ImageAsset::new(
        image.width,
        image.height,
        image.format,
        image.stride,
        alloc::borrow::Cow::Borrowed(image.main),
    );
    if let Some(extra) = image.extra {
        asset = asset.with_extra(alloc::borrow::Cow::Borrowed(extra));
    }
    let surface = asset.view().expect("valid RAW IMAGE input");
    let payload_size = surface
        .encoded_len()
        .expect("IMAGE payload length fits wire fields");
    let chunk_start = CHUNK_FILE_HEADER_LEN + CHUNK_TABLE_ENTRY_LEN;
    let file_size = chunk_start
        .checked_add(payload_size)
        .expect("IMAGE file size fits usize");
    let wire_file_size = u32::try_from(file_size).expect("IMAGE file size fits u32");
    let mut out = vec![0; file_size];
    let file_header = FileHeader {
        version_major: VERSION_MAJOR,
        version_minor: VERSION_MINOR,
        layout: Layout::Chunk,
        flags: 0,
    };
    let mut prefix = [0; FILE_HEADER_LEN];
    file_header.write_into(&mut prefix);
    out[..FILE_HEADER_LEN].copy_from_slice(&prefix);
    write_u16_le(&mut out, 8, 1);
    write_u32_le(&mut out, 12, CHUNK_FILE_HEADER_LEN as u32);
    write_u32_le(&mut out, 16, wire_file_size);
    write_u16_le(&mut out, 20, chunk_type::IMAGE);
    write_u16_le(&mut out, 22, surface.surface().sample_layout().raw());
    write_u32_le(&mut out, 24, image.width);
    write_u32_le(&mut out, 28, image.height);
    write_u32_le(&mut out, 32, image.stride);
    let crc = crc32::compute(&out[..40]);
    write_u32_le(&mut out, 40, crc);
    write_u16_le(&mut out, CHUNK_FILE_HEADER_LEN, chunk_type::IMAGE);
    write_u32_le(&mut out, CHUNK_FILE_HEADER_LEN + 4, chunk_start as u32);
    write_u32_le(&mut out, CHUNK_FILE_HEADER_LEN + 8, payload_size as u32);
    surface
        .encode_into(&mut out[chunk_start..])
        .expect("exact IMAGE output capacity");
    out
}

/// 将单个任意类型分块编码为分块容器文件。
///
/// # 参数
/// - `chunk_type`: 分块类型标识。
/// - `flags`: 分块标志位（如 `ChunkEntry::FLAG_CRITICAL`）。
/// - `payload`: 原始分块负载。
///
/// # 返回值
/// 返回包含文件头、一个分块条目和负载的完整文件字节。
#[cfg(test)]
pub(crate) fn encode_chunk_generic(chunk_type: u16, flags: u16, payload: &[u8]) -> Vec<u8> {
    let chunk_table_offset = CHUNK_FILE_HEADER_LEN as u32;
    let chunk_start = chunk_table_offset as usize + CHUNK_TABLE_ENTRY_LEN;
    let chunk_size = payload.len();
    let file_size = chunk_start + chunk_size;

    let mut out = vec![0u8; file_size];

    let file_header = FileHeader {
        version_major: VERSION_MAJOR,
        version_minor: VERSION_MINOR,
        layout: Layout::Chunk,
        flags: 0,
    };
    let mut prefix = [0u8; FILE_HEADER_LEN];
    file_header.write_into(&mut prefix);
    out[0..FILE_HEADER_LEN].copy_from_slice(&prefix);

    out[8..10].copy_from_slice(&1u16.to_le_bytes());
    out[12..16].copy_from_slice(&chunk_table_offset.to_le_bytes());
    out[16..20].copy_from_slice(&(file_size as u32).to_le_bytes());
    out[20..22].copy_from_slice(&chunk_type.to_le_bytes());
    let crc = crc32(&out[..40]);
    out[40..44].copy_from_slice(&crc.to_le_bytes());

    let entry_off = chunk_table_offset as usize;
    out[entry_off..entry_off + 2].copy_from_slice(&chunk_type.to_le_bytes());
    out[entry_off + 2..entry_off + 4].copy_from_slice(&flags.to_le_bytes());
    out[entry_off + 4..entry_off + 8].copy_from_slice(&(chunk_start as u32).to_le_bytes());
    out[entry_off + 8..entry_off + 12].copy_from_slice(&(chunk_size as u32).to_le_bytes());

    out[chunk_start..chunk_start + chunk_size].copy_from_slice(payload);

    out
}

/// 将多个分块顺序编码为单个分块容器文件。
///
/// # 参数
/// - `chunks`: 由 `(chunk_type, flags, payload)` 组成的切片，按给定顺序写入表与负载区。
///
/// # 返回值
/// 返回包含文件头、分块表与全部负载的完整文件字节。
pub(crate) fn encode_chunks(chunks: &[(u16, u16, &[u8])]) -> Vec<u8> {
    let count = chunks.len();
    let chunk_table_offset = CHUNK_FILE_HEADER_LEN;
    let payloads_start = chunk_table_offset + count * CHUNK_TABLE_ENTRY_LEN;
    let total_payload: usize = chunks.iter().map(|(_, _, p)| p.len()).sum();
    let file_size = payloads_start + total_payload;

    let mut out = vec![0u8; file_size];

    let file_header = FileHeader {
        version_major: VERSION_MAJOR,
        version_minor: VERSION_MINOR,
        layout: Layout::Chunk,
        flags: 0,
    };
    let mut prefix = [0u8; FILE_HEADER_LEN];
    file_header.write_into(&mut prefix);
    out[0..FILE_HEADER_LEN].copy_from_slice(&prefix);

    out[8..10].copy_from_slice(&(count as u16).to_le_bytes());
    out[12..16].copy_from_slice(&(chunk_table_offset as u32).to_le_bytes());
    out[16..20].copy_from_slice(&(file_size as u32).to_le_bytes());
    if let Some((first_type, _, _)) = chunks.first() {
        out[20..22].copy_from_slice(&first_type.to_le_bytes());
    }
    let crc = crc32(&out[..40]);
    out[40..44].copy_from_slice(&crc.to_le_bytes());

    let mut payload_cursor = payloads_start;
    for (i, (chunk_type, flags, payload)) in chunks.iter().enumerate() {
        let entry_off = chunk_table_offset + i * CHUNK_TABLE_ENTRY_LEN;
        out[entry_off..entry_off + 2].copy_from_slice(&chunk_type.to_le_bytes());
        out[entry_off + 2..entry_off + 4].copy_from_slice(&flags.to_le_bytes());
        out[entry_off + 4..entry_off + 8].copy_from_slice(&(payload_cursor as u32).to_le_bytes());
        out[entry_off + 8..entry_off + 12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        out[payload_cursor..payload_cursor + payload.len()].copy_from_slice(payload);
        payload_cursor += payload.len();
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// 验证单分块 RGB565 图像可往返解析，并保留头信息与像素数据。
    #[test]
    fn chunk_round_trip_rgb565() {
        let pixels = vec![0u8; 32]; // 4x4 RGB565 = 步长 8，4 行
        let input = ImageChunkInput {
            width: 4,
            height: 4,
            format: ColorFormat::RGB565,
            stride: 8,
            main: &pixels,
            extra: None,
        };
        let encoded = encode_chunk_image(&input);
        let parsed = parse_chunk(&encoded).unwrap();
        assert_eq!(parsed.header.chunk_count, 1);
        assert_eq!(parsed.header.primary_chunk_type, chunk_type::IMAGE);
        assert_eq!(
            parsed.header.primary_sample_layout,
            crate::image::SampleLayout::RGB565.raw()
        );
        assert_eq!(parsed.header.primary_width, 4);
        assert_eq!(parsed.header.primary_height, 4);
        assert_eq!(parsed.header.primary_stride, 8);

        let img = parsed.primary_image.unwrap();
        assert_eq!(img.width, 4);
        assert_eq!(img.height, 4);
        assert_eq!(img.format, ColorFormat::RGB565);
        assert_eq!(img.stride, 8);
        assert_eq!(img.data, pixels.as_slice());
        assert!(img.extra.is_none());
    }

    /// 验证 RGB565A8 图像的主像素流与 alpha 平面可往返保留。
    #[test]
    fn chunk_round_trip_rgb565a8() {
        let main = vec![0xAAu8; 32]; // 4x4 RGB565
        let alpha = vec![0x80u8; 16]; // 4x4 A8
        let input = ImageChunkInput {
            width: 4,
            height: 4,
            format: ColorFormat::RGB565A8,
            stride: 8,
            main: &main,
            extra: Some(&alpha),
        };
        let encoded = encode_chunk_image(&input);
        let parsed = parse_chunk(&encoded).unwrap();
        let img = parsed.primary_image.unwrap();
        assert_eq!(img.data, main.as_slice());
        assert_eq!(img.extra, Some(alpha.as_slice()));
    }

    /// 验证解析结果借用输入缓冲区，像素数据不发生复制。
    #[test]
    fn chunk_zero_copy_data_borrow() {
        let pixels = vec![0u8; 8];
        let input = ImageChunkInput {
            width: 2,
            height: 2,
            format: ColorFormat::RGB565,
            stride: 4,
            main: &pixels,
            extra: None,
        };
        let encoded = encode_chunk_image(&input);
        let parsed = parse_chunk(&encoded).unwrap();
        let img = parsed.primary_image.unwrap();
        let img_ptr = img.data.as_ptr();
        let buf_start = encoded.as_ptr();
        let offset = img_ptr as usize - buf_start as usize;
        let payload_offset = parsed.entries[0].chunk_offset as usize;
        let payload = &encoded[payload_offset..];
        assert_eq!(
            offset,
            payload_offset + crate::image::test_support::data_offset(payload)
        );
    }

    /// 验证截断的容器缓冲区会被拒绝。
    #[test]
    fn chunk_truncated_buffer_is_rejected() {
        let pixels = vec![0u8; 8];
        let input = ImageChunkInput {
            width: 2,
            height: 2,
            format: ColorFormat::RGB565,
            stride: 4,
            main: &pixels,
            extra: None,
        };
        let encoded = encode_chunk_image(&input);
        let truncated = &encoded[..encoded.len() - 1];
        assert!(matches!(parse_chunk(truncated), Err(ParseError::Truncated)));
    }

    /// 验证文件头 CRC 不匹配时解析失败。
    #[test]
    fn chunk_header_crc_mismatch_is_rejected() {
        let pixels = vec![0u8; 8];
        let input = ImageChunkInput {
            width: 2,
            height: 2,
            format: ColorFormat::RGB565,
            stride: 4,
            main: &pixels,
            extra: None,
        };
        let mut encoded = encode_chunk_image(&input);
        encoded[24] ^= 0xFF; // 在 CRC 字段之前篡改 primary_width 提示值
        assert!(matches!(
            parse_chunk(&encoded),
            Err(ParseError::HeaderCrcMismatch { .. })
        ));
    }

    /// 验证 RAW IMAGE 访问会拒绝带编码区段的负载。
    #[test]
    fn raw_chunk_access_rejects_coded_sections() {
        let pixels = vec![0u8; 8];
        let input = ImageChunkInput {
            width: 2,
            height: 2,
            format: ColorFormat::RGB565,
            stride: 4,
            main: &pixels,
            extra: None,
        };
        let mut encoded = encode_chunk_image(&input);
        encoded[60 + crate::media::MEDIA_HEADER_LEN] =
            crate::media::MediaSectionKind::CODINGS.raw() as u8;
        crate::image::test_support::refresh_crc(&mut encoded[60..]);
        assert!(matches!(
            parse_chunk(&encoded),
            Err(ParseError::InvalidImage(crate::ImagePayloadError::Media(
                crate::image::RawImageViewError::UnexpectedSection(
                    crate::media::MediaSectionKind::CODINGS
                )
            )))
        ));
    }

    /// 验证分块解析会拒绝越界的 IMAGE 内部区段范围。
    #[test]
    fn chunk_rejects_out_of_bounds_image_sections() {
        let mut encoded = encode_chunk_image(&ImageChunkInput {
            width: 2,
            height: 2,
            format: ColorFormat::RGB565,
            stride: 4,
            main: &[0; 8],
            extra: None,
        });
        // DATA 是第二个目录条目。即使攻击者重新计算校验和，其字节范围也必须
        // 保持在负载内部。
        let data_size = 60 + crate::media::MEDIA_HEADER_LEN + crate::media::MEDIA_SECTION_LEN + 8;
        encoded[data_size..data_size + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        crate::image::test_support::refresh_crc(&mut encoded[60..]);
        assert!(matches!(
            parse_chunk(&encoded),
            Err(ParseError::InvalidImage(crate::ImagePayloadError::Media(
                crate::image::RawImageViewError::Media(_)
            )))
        ));
    }

    /// 验证通用 FONT 分块负载可往返并保留关键标志。
    #[test]
    fn generic_chunk_round_trips_font_payload() {
        let payload: Vec<u8> = (0u8..32).collect();
        let encoded = encode_chunk_generic(chunk_type::FONT, ChunkEntry::FLAG_CRITICAL, &payload);
        let parsed = parse_chunk(&encoded).unwrap();
        assert_eq!(parsed.entries.len(), 1);
        let entry = parsed.entries[0];
        assert_eq!(entry.chunk_type, chunk_type::FONT);
        assert!(entry.is_critical());
        assert!(parsed.primary_image.is_none());
        let slice = parsed.chunk_payload(&encoded, chunk_type::FONT).unwrap();
        assert_eq!(slice, payload.as_slice());
    }

    /// 验证多分块编码可按表顺序返回多个 FONT 负载，并保留首个匹配行为。
    #[test]
    fn encode_chunks_round_trips_multiple_font_chunks() {
        let a: Vec<u8> = (0u8..16).collect();
        let b: Vec<u8> = (100u8..140).collect();
        let c: Vec<u8> = vec![0xEE; 8];
        let encoded = encode_chunks(&[
            (chunk_type::FONT, ChunkEntry::FLAG_CRITICAL, &a),
            (chunk_type::FONT, ChunkEntry::FLAG_CRITICAL, &b),
            (chunk_type::META, 0, &c),
        ]);
        let parsed = parse_chunk(&encoded).unwrap();
        assert_eq!(parsed.entries.len(), 3);

        // 两个 FONT 字面按表顺序返回。
        let fonts: Vec<&[u8]> = parsed.chunk_payloads(&encoded, chunk_type::FONT).collect();
        assert_eq!(fonts.len(), 2);
        assert_eq!(fonts[0], a.as_slice());
        assert_eq!(fonts[1], b.as_slice());

        // chunk_payload 仍返回首个匹配项。
        assert_eq!(
            parsed.chunk_payload(&encoded, chunk_type::FONT).unwrap(),
            a.as_slice()
        );
        assert_eq!(
            parsed.chunk_payload(&encoded, chunk_type::META).unwrap(),
            c.as_slice()
        );
    }

    /// 验证空分块列表会生成合法的空容器文件头。
    #[test]
    fn encode_chunks_empty_is_valid_header() {
        let encoded = encode_chunks(&[]);
        let parsed = parse_chunk(&encoded).unwrap();
        assert_eq!(parsed.entries.len(), 0);
    }

    /// 验证关键 VECTOR 分块会被接受并可读取负载。
    #[test]
    fn critical_vector_chunk_is_accepted() {
        let payload: Vec<u8> = (0u8..24).collect();
        let encoded = encode_chunk_generic(chunk_type::VECTOR, ChunkEntry::FLAG_CRITICAL, &payload);
        let parsed = parse_chunk(&encoded).unwrap();
        let entry = parsed.entries[0];
        assert_eq!(entry.chunk_type, chunk_type::VECTOR);
        assert!(entry.is_critical());
        let slice = parsed.chunk_payload(&encoded, chunk_type::VECTOR).unwrap();
        assert_eq!(slice, payload.as_slice());
    }
}
