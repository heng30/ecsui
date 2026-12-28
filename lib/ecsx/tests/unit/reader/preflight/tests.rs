use alloc::vec::Vec;

use super::*;
use crate::font::FontMetadataError;
use crate::frames::{FrameSequence, FramesEncoder};
use crate::header::{CHUNK_FILE_HEADER_LEN, CHUNK_TABLE_ENTRY_LEN, chunk_type};
use crate::image::{ColorDescription, SampleLayout, SurfaceDescriptor};
use crate::meta::MetaValueRef;
use crate::scene::SceneOp;
use crate::{
    ChunkFlags, ColorFormat, FlatImageInput, ImageChunkInput, ReadOptions, TrailingBytesPolicy,
    crc32, encode_chunk_image, encode_chunks, encode_flat,
};

/// 构造一份合法的 `IMAGE` 区段载荷字节，供关键载荷预检用例使用。
fn valid_image_payload() -> Vec<u8> {
    let pixels = [1, 2, 3, 4];
    let file = encode_chunk_image(&ImageChunkInput {
        width: 2,
        height: 2,
        format: ColorFormat::A8,
        stride: 2,
        main: &pixels,
        extra: None,
    });
    let start = u32::from_le_bytes(
        file[CHUNK_FILE_HEADER_LEN + 4..CHUNK_FILE_HEADER_LEN + 8]
            .try_into()
            .unwrap(),
    ) as usize;
    let size = u32::from_le_bytes(
        file[CHUNK_FILE_HEADER_LEN + 8..CHUNK_FILE_HEADER_LEN + 12]
            .try_into()
            .unwrap(),
    ) as usize;
    file[start..start + size].to_vec()
}

/// 用给定区段标志把合法图像载荷封装为单区段文件。
///
/// # 参数
/// - `flags`: 写入区段目录的标志位。
///
/// # 返回值
/// 编码后的完整文件字节。
fn image_file(flags: u16) -> Vec<u8> {
    let payload = valid_image_payload();
    encode_chunks(&[(chunk_type::IMAGE, flags, &payload)])
}

/// 构造一份合法的 `FONT` 区段载荷字节（含字形表、cmap、步进与覆盖率资源）。
fn valid_font_payload() -> Vec<u8> {
    use crate::font::{
        CmapEntry, FontAdvanceSource, FontAsset, FontFace, FontRepresentation, GlyphId, GlyphMap,
        GlyphSurfaceAsset, RasterMetrics, RawGlyphs, RepresentationAsset,
    };
    use crate::image::SampleLayout;
    let map = GlyphMap::cells(2, 2, 2).unwrap();
    let raw = RawGlyphs::builder(map, SampleLayout::A8)
        .build(&[0; 8])
        .unwrap();
    let surfaces = [GlyphSurfaceAsset::raw(raw)];
    let representations = [RepresentationAsset::new(
        FontRepresentation::coverage(8, 12, 8).unwrap(),
        0,
    )];
    let face = FontFace::new(
        1_000,
        GlyphId::NOTDEF,
        2,
        crate::types::Fixed::ONE,
        crate::types::Fixed::ZERO,
        crate::types::Fixed::ZERO,
    )
    .unwrap();
    let cmap = [
        CmapEntry::new('A', GlyphId::new(0)),
        CmapEntry::new('B', GlyphId::new(1)),
    ];
    let advances = [crate::types::Fixed::ONE; 2];
    let raster_metrics = [RasterMetrics::default(); 2];
    FontAsset::new(face, &cmap, FontAdvanceSource::Advances(&advances))
        .with_rasters(&representations, &raster_metrics, &surfaces)
        .encode()
        .unwrap()
}

/// 用给定区段标志把合法字体载荷封装为单区段文件。
///
/// # 参数
/// - `flags`: 写入区段目录的标志位。
///
/// # 返回值
/// 编码后的完整文件字节。
fn font_file(flags: u16) -> Vec<u8> {
    let payload = valid_font_payload();
    encode_chunks(&[(chunk_type::FONT, flags, &payload)])
}

/// 用给定区段标志把场景编码结果封装为单区段 `VECTOR` 文件。
///
/// # 参数
/// - `flags`: 写入区段目录的标志位。
/// - `scene`: 待编码的场景。
///
/// # 返回值
/// 编码后的完整文件字节。
///
/// # Panic
/// 场景编码失败时 `unwrap` 会 panic。
fn vector_file(flags: u16, scene: &Scene) -> Vec<u8> {
    let payload = scene.encode().unwrap();
    encode_chunks(&[(chunk_type::VECTOR, flags, &payload)])
}

/// 用给定区段标志构造一份合法的 `META` 单区段文件，载荷含一个文本条目。
///
/// # 参数
/// - `flags`: 写入区段目录的标志位。
///
/// # 返回值
/// 编码后的完整文件字节。
fn meta_file(flags: u16) -> Vec<u8> {
    const PAYLOAD: [u8; 18] = [
        0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x6b, 0x76, 0x20,
        0x0a, 0xe0, 0xcc,
    ];
    encode_chunks(&[(chunk_type::META, flags, &PAYLOAD)])
}

/// 用给定区段标志构造一份含 3 个 `RGBA8888` 颜色项的 `PALETTE` 单区段文件。
///
/// # 参数
/// - `flags`: 写入区段目录的标志位。
///
/// # 返回值
/// 编码后的完整文件字节。
fn palette_file(flags: u16) -> Vec<u8> {
    let colors = [
        0x10, 0x20, 0x30, 0x40, 0xaa, 0xbb, 0xcc, 0xdd, 0x10, 0x20, 0x30, 0x40,
    ];
    let mut payload = alloc::vec![1, ColorFormat::RGBA8888.to_u8(), 0, 0, 3, 0, 0, 0,];
    payload.extend_from_slice(&colors);
    let checksum = crc32(&payload);
    payload.extend_from_slice(&checksum.to_le_bytes());
    encode_chunks(&[(chunk_type::PALETTE, flags, &payload)])
}

/// 用给定区段标志构造一份含单帧 2x1 `A8` 表面的 `FRAMES` 单区段文件。
///
/// # 参数
/// - `flags`: 写入区段目录的标志位。
///
/// # 返回值
/// 编码后的完整文件字节。
fn frames_file(flags: u16) -> Vec<u8> {
    let sequence = FrameSequence::new(1, 1_000, 40).unwrap();
    let surface = SurfaceDescriptor::new(2, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
    let mut encoder = FramesEncoder::new(sequence, surface).unwrap();
    encoder.push(&[0x10, 0x20]).unwrap();
    let encoded = encoder.finish().unwrap();
    encode_chunks(&[(chunk_type::FRAMES, flags, encoded.payload())])
}

/// 返回文件中第 `index` 个区段目录项的载荷偏移量。
///
/// # 参数
/// - `bytes`: 完整文件字节切片。
/// - `index`: 区段目录序号，从 0 开始。
///
/// # 返回值
/// 该区段载荷在文件中的偏移量。
///
/// # Panic
/// 目录项越界或字段不足 4 字节时 panic。
fn payload_offset(bytes: &[u8], index: usize) -> u32 {
    let entry = CHUNK_FILE_HEADER_LEN + index * CHUNK_TABLE_ENTRY_LEN;
    u32::from_le_bytes(bytes[entry + 4..entry + 8].try_into().unwrap())
}

/// 返回文件中第 `index` 个区段目录项的载荷起始位置。
///
/// # 参数
/// - `bytes`: 完整文件字节切片。
/// - `index`: 区段目录序号，从 0 开始。
///
/// # 返回值
/// 该区段载荷在文件中的起始位置。
///
/// # Panic
/// 目录项越界或字段不足 4 字节时 panic。
fn payload_start(bytes: &[u8], index: usize) -> usize {
    payload_offset(bytes, index) as usize
}

/// 将文件第一个区段载荷中指定相对偏移的字节改为给定值。
///
/// # 参数
/// - `bytes`: 目标文件字节切片。
/// - `relative`: 区段载荷内的相对偏移。
/// - `value`: 要写入的字节值。
///
/// # Panic
/// 相对偏移越界或文件结构不完整时 panic。
fn set_payload_byte(bytes: &mut [u8], relative: usize, value: u8) {
    let start = payload_start(bytes, 0);
    bytes[start + relative] = value;
}

/// 以小端序写入文件第一个区段载荷中指定相对偏移处的 `u32`。
///
/// # 参数
/// - `bytes`: 目标文件字节切片。
/// - `relative`: 区段载荷内的相对偏移。
/// - `value`: 要写入的 `u32` 值。
///
/// # Panic
/// 相对偏移越界、剩余不足 4 字节或文件结构不完整时 panic。
fn set_payload_u32(bytes: &mut [u8], relative: usize, value: u32) {
    let start = payload_start(bytes, 0);
    bytes[start + relative..start + relative + 4].copy_from_slice(&value.to_le_bytes());
}

/// 对文件第一个区段载荷执行给定修改回调，然后刷新载荷内部校验和。
///
/// # 参数
/// - `bytes`: 目标文件字节切片。
/// - `mutate`: 接收可变载荷切片的修改回调。
///
/// # Panic
/// 文件头长度字段不合法或载荷范围越界时 panic。
fn mutate_font_payload(bytes: &mut [u8], mutate: impl FnOnce(&mut [u8])) {
    let start = payload_start(bytes, 0);
    let size = u32::from_le_bytes(
        bytes[CHUNK_FILE_HEADER_LEN + 8..CHUNK_FILE_HEADER_LEN + 12]
            .try_into()
            .unwrap(),
    ) as usize;
    let payload = &mut bytes[start..start + size];
    mutate(payload);
    crate::media::refresh_checksums(payload);
}

/// 把文件中第一个区段表项的标志改写为 `CRITICAL`。
///
/// # 参数
/// - `bytes`: 目标文件字节切片。
///
/// # Panic
/// 文件过短、缺少区段表项时 panic。
fn mark_first_chunk_critical(bytes: &mut [u8]) {
    bytes[CHUNK_FILE_HEADER_LEN + 2..CHUNK_FILE_HEADER_LEN + 4]
        .copy_from_slice(&ChunkFlags::CRITICAL.bits().to_le_bytes());
}

/// 断言打开文件时返回携带指定图像错误的关键载荷错误。
///
/// # 参数
/// - `bytes`: 文件字节切片。
/// - `expected`: 期望的底层 `ImageReadError`。
fn assert_critical_image_failure(bytes: &[u8], expected: ImageReadError) {
    let offset = payload_offset(bytes, 0);
    assert_eq!(
        Reader::open(bytes),
        Err(ReadError::CriticalPayload(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::IMAGE,
                payload_offset: offset,
            },
            failure: PayloadValidationFailure::Image(expected),
        }))
    );
}

/// 断言打开文件时返回携带指定字体错误的关键载荷错误。
///
/// # 参数
/// - `bytes`: 文件字节切片。
/// - `expected`: 期望的底层 `FontError`。
fn assert_critical_font_failure(bytes: &[u8], expected: FontError) {
    let offset = payload_offset(bytes, 0);
    assert_eq!(
        Reader::open(bytes),
        Err(ReadError::CriticalPayload(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::FONT,
                payload_offset: offset,
            },
            failure: PayloadValidationFailure::Font(expected),
        }))
    );
}

/// 断言打开文件时返回携带指定元数据错误的关键载荷错误。
///
/// # 参数
/// - `bytes`: 文件字节切片。
/// - `expected`: 期望的底层 `MetaDecodeError`。
fn assert_critical_meta_failure(bytes: &[u8], expected: MetaDecodeError) {
    let offset = payload_offset(bytes, 0);
    assert_eq!(
        Reader::open(bytes),
        Err(ReadError::CriticalPayload(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::META,
                payload_offset: offset,
            },
            failure: PayloadValidationFailure::Meta(expected),
        }))
    );
}

/// 断言打开文件时返回携带指定调色板错误的关键载荷错误。
///
/// # 参数
/// - `bytes`: 文件字节切片。
/// - `expected`: 期望的底层 `PaletteDecodeError`。
fn assert_critical_palette_failure(bytes: &[u8], expected: PaletteDecodeError) {
    let offset = payload_offset(bytes, 0);
    assert_eq!(
        Reader::open(bytes),
        Err(ReadError::CriticalPayload(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::PALETTE,
                payload_offset: offset,
            },
            failure: PayloadValidationFailure::Palette(expected),
        }))
    );
}

/// 断言打开文件时返回携带指定帧序列错误的关键载荷错误。
///
/// # 参数
/// - `bytes`: 文件字节切片。
/// - `expected`: 期望的底层 `FramesError`。
fn assert_critical_frames_failure(bytes: &[u8], expected: FramesError) {
    let offset = payload_offset(bytes, 0);
    assert_eq!(
        Reader::open(bytes),
        Err(ReadError::CriticalPayload(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::FRAMES,
                payload_offset: offset,
            },
            failure: PayloadValidationFailure::Frames(expected),
        }))
    );
}

/// 断言合法关键 `IMAGE` 区段通过打开与显式预检，
/// 且零分配预算不会拒绝只借用平面的图像。
#[test]
fn valid_critical_image_passes_open_and_explicit_preflight() {
    let bytes = image_file(ChunkFlags::CRITICAL.bits());
    let reader = Reader::open(&bytes).unwrap();
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Ok(())
    );

    let options = ReadOptions::new().with_payload_limits(PayloadLimits::HOST);
    assert_eq!(options.payload_limits(), PayloadLimits::HOST);
    assert!(Reader::open_with(&bytes, &options).is_ok());

    // 图像校验只借用其平面数据，因此解码预算为零不会拒绝该载荷。
    let zero_allocation = PayloadLimits::EMBEDDED.with_max_decoded_bytes(0);
    assert_eq!(reader.validate_known_payloads(&zero_allocation), Ok(()));
    assert!(
        Reader::open_with(
            &bytes,
            &ReadOptions::new().with_payload_limits(zero_allocation),
        )
        .is_ok()
    );
}

/// 断言关键 `IMAGE` 区段接受内联调色板与 alpha 平面并可通过打开。
#[test]
fn critical_image_accepts_inline_palette_and_alpha_planes() {
    let indexed_main = [0; 4];
    let palette = [0; 64];
    let mut indexed = encode_chunk_image(&ImageChunkInput {
        width: 3,
        height: 2,
        format: ColorFormat::I4,
        stride: 2,
        main: &indexed_main,
        extra: Some(&palette),
    });
    mark_first_chunk_critical(&mut indexed);
    assert!(Reader::open(&indexed).is_ok());

    let rgb = [0; 16];
    let alpha = [0; 6];
    let mut rgb565a8 = encode_chunk_image(&ImageChunkInput {
        width: 3,
        height: 2,
        format: ColorFormat::RGB565A8,
        stride: 8,
        main: &rgb,
        extra: Some(&alpha),
    });
    mark_first_chunk_critical(&mut rgb565a8);
    assert!(Reader::open(&rgb565a8).is_ok());
}

/// 断言合法关键 `FONT` 区段通过打开与受限显式预检，并验证字形上限错误。
#[test]
fn valid_critical_font_passes_open_and_bounded_explicit_preflight() {
    let bytes = font_file(ChunkFlags::CRITICAL.bits());
    let reader = Reader::open(&bytes).unwrap();
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Ok(())
    );

    let exact = PayloadLimits::HOST
        .with_max_font_glyphs(2)
        .with_max_decoded_bytes(32);
    assert_eq!(reader.validate_known_payloads(&exact), Ok(()));
    assert!(Reader::open_with(&bytes, &ReadOptions::new().with_payload_limits(exact)).is_ok());

    let glyph_limited = exact.with_max_font_glyphs(1);
    assert_eq!(
        Reader::open_with(
            &bytes,
            &ReadOptions::new().with_payload_limits(glyph_limited),
        ),
        Err(ReadError::CriticalPayload(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::FONT,
                payload_offset: payload_offset(&bytes, 0),
            },
            failure: PayloadValidationFailure::Font(FontError::Metadata(
                FontMetadataError::TooManyGlyphs {
                    actual: 2,
                    limit: 1,
                },
            )),
        }))
    );
}

/// 断言畸形字体仅在关键标志或显式扫描时严格报错，非关键区段可正常打开。
#[test]
fn malformed_font_is_strict_only_when_critical_or_explicitly_scanned() {
    let mut critical = font_file(ChunkFlags::CRITICAL.bits());
    mutate_font_payload(&mut critical, |payload| payload[0] = 2);
    assert_critical_font_failure(
        &critical,
        FontError::Media(crate::media::MediaPayloadError::UnsupportedVersion(2)),
    );

    let mut noncritical = font_file(0);
    mutate_font_payload(&mut noncritical, |payload| {
        let media = crate::media::MediaPayload::open(payload).unwrap();
        let offset = media
            .section(crate::media::MediaSectionKind::CMAP_INDEX)
            .unwrap()
            .descriptor()
            .offset() as usize;
        payload[offset + 6..offset + 10].copy_from_slice(&('A' as u32).to_le_bytes());
    });
    let reader = Reader::open(&noncritical).unwrap();
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Err(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::FONT,
                payload_offset: payload_offset(&noncritical, 0),
            },
            failure: PayloadValidationFailure::Font(FontError::Metadata(
                crate::font::FontMetadataError::Cmap(crate::font::CmapIndexError::NotSorted {
                    index: 1,
                    previous: 'A',
                    current: 'A',
                }),
            )),
        })
    );
}

/// 断言合法关键 `VECTOR` 区段通过打开与受限预检，并验证场景操作上限错误。
#[test]
fn valid_critical_vector_passes_open_and_bounded_explicit_preflight() {
    let scene = Scene::from_ops(alloc::vec![SceneOp::PopClip]);
    let bytes = vector_file(ChunkFlags::CRITICAL.bits(), &scene);
    let reader = Reader::open(&bytes).unwrap();
    assert_eq!(
        reader
            .chunks()
            .next()
            .unwrap()
            .decode_vector(&PayloadLimits::EMBEDDED),
        Ok(Some(scene.clone()))
    );
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Ok(())
    );

    let decoded_bytes = core::mem::size_of::<SceneOp>();
    let exact = PayloadLimits::HOST
        .with_max_scene_ops(1)
        .with_max_decoded_bytes(decoded_bytes);
    assert_eq!(reader.validate_known_payloads(&exact), Ok(()));
    assert!(Reader::open_with(&bytes, &ReadOptions::new().with_payload_limits(exact)).is_ok());

    let limited = exact.with_max_scene_ops(0);
    assert_eq!(
        Reader::open_with(&bytes, &ReadOptions::new().with_payload_limits(limited),),
        Err(ReadError::CriticalPayload(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::VECTOR,
                payload_offset: payload_offset(&bytes, 0),
            },
            failure: PayloadValidationFailure::Vector(VectorReadError::TooManySceneOps {
                count: 1,
                limit: 0
            },),
        }))
    );
}

/// 断言畸形矢量仅在关键标志或显式扫描时报错，非关键区段可正常打开。
#[test]
fn malformed_vector_is_strict_only_when_critical_or_explicitly_scanned() {
    let mut critical = vector_file(ChunkFlags::CRITICAL.bits(), &Scene::default());
    set_payload_byte(&mut critical, 1, 2);
    assert_eq!(
        Reader::open(&critical),
        Err(ReadError::CriticalPayload(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::VECTOR,
                payload_offset: payload_offset(&critical, 0),
            },
            failure: PayloadValidationFailure::Vector(VectorReadError::Codec(
                crate::scene::CodecError::UnknownVersion(2),
            )),
        }))
    );

    let mut noncritical = vector_file(0, &Scene::default());
    set_payload_byte(&mut noncritical, 1, 2);
    let reader = Reader::open(&noncritical).unwrap();
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Err(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::VECTOR,
                payload_offset: payload_offset(&noncritical, 0),
            },
            failure: PayloadValidationFailure::Vector(VectorReadError::Codec(
                crate::scene::CodecError::UnknownVersion(2),
            )),
        })
    );
}

/// 断言合法关键 `META` 区段通过打开、显式预检与类型化访问，并接受未知扩展条目。
#[test]
fn valid_critical_meta_passes_open_explicit_preflight_and_typed_access() {
    let bytes = meta_file(ChunkFlags::CRITICAL.bits());
    let limits = PayloadLimits::HOST
        .with_max_meta_entries(1)
        .with_max_meta_bytes(2)
        .with_max_decoded_bytes(0);
    let reader =
        Reader::open_with(&bytes, &ReadOptions::new().with_payload_limits(limits)).unwrap();
    assert_eq!(reader.validate_known_payloads(&limits), Ok(()));

    let chunk = reader.chunks().next().unwrap();
    let meta = chunk.meta(&limits).unwrap().unwrap();
    assert_eq!(meta.get_first("k").unwrap().value, MetaValueRef::Text("v"));

    const EXTENSION: [u8; 21] = [
        0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0x80, 0xa5, 0x04, 0x00, 0x00, 0x00, 0x78, 0xde, 0xad,
        0xbe, 0xef, 0xdd, 0x4a, 0x22, 0xdb,
    ];
    let extension = encode_chunks(&[(chunk_type::META, ChunkFlags::CRITICAL.bits(), &EXTENSION)]);
    assert!(Reader::open(&extension).is_ok());
}

/// 断言畸形元数据仅在关键标志或显式扫描时报错，非关键区段可正常打开。
#[test]
fn malformed_meta_is_strict_only_when_critical_or_explicitly_scanned() {
    let mut critical = meta_file(ChunkFlags::CRITICAL.bits());
    set_payload_byte(&mut critical, 1, 0x80);
    assert_critical_meta_failure(&critical, MetaDecodeError::UnknownFlags(0x80));

    let mut unsupported = meta_file(ChunkFlags::CRITICAL.bits());
    set_payload_byte(&mut unsupported, 0, 2);
    assert_critical_meta_failure(&unsupported, MetaDecodeError::UnsupportedVersion(2));

    let mut noncritical = meta_file(0);
    set_payload_byte(&mut noncritical, 13, 0xff);
    let reader = Reader::open(&noncritical).unwrap();
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::HOST),
        Err(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::META,
                payload_offset: payload_offset(&noncritical, 0),
            },
            failure: PayloadValidationFailure::Meta(MetaDecodeError::InvalidTextUtf8 { index: 0 }),
        })
    );
}

/// 断言合法关键 `PALETTE` 区段通过受限预检并可类型化访问颜色列表。
#[test]
fn valid_critical_palette_passes_bounded_preflight_and_typed_access() {
    let bytes = palette_file(ChunkFlags::CRITICAL.bits());
    let limits = PayloadLimits::EMBEDDED
        .with_max_palette_colors(3)
        .with_max_decoded_bytes(0);
    let reader =
        Reader::open_with(&bytes, &ReadOptions::new().with_payload_limits(limits)).unwrap();
    assert_eq!(reader.validate_known_payloads(&limits), Ok(()));

    let palette = reader
        .chunks()
        .next()
        .unwrap()
        .palette(&limits)
        .unwrap()
        .unwrap();
    assert_eq!(palette.len(), 3);
    assert_eq!(palette.colors().get(0), palette.colors().get(2));
}

/// 断言畸形调色板仅在关键标志或显式扫描时报错，非关键区段可正常打开。
#[test]
fn malformed_palette_is_strict_only_when_critical_or_explicitly_scanned() {
    let mut critical = palette_file(ChunkFlags::CRITICAL.bits());
    set_payload_byte(&mut critical, 1, ColorFormat::BGRA8888.to_u8());
    assert_critical_palette_failure(
        &critical,
        PaletteDecodeError::UnsupportedColorFormat(ColorFormat::BGRA8888.to_u8()),
    );

    let mut limited = palette_file(ChunkFlags::CRITICAL.bits());
    set_payload_u32(&mut limited, 4, 4);
    assert_critical_palette_failure(
        &limited,
        PaletteDecodeError::PayloadLengthMismatch {
            expected: 28,
            actual: 24,
        },
    );
    assert!(matches!(
        Reader::open_with(
            &palette_file(ChunkFlags::CRITICAL.bits()),
            &ReadOptions::new()
                .with_payload_limits(PayloadLimits::EMBEDDED.with_max_palette_colors(2),),
        ),
        Err(ReadError::CriticalPayload(PayloadValidationError {
            failure: PayloadValidationFailure::Palette(PaletteDecodeError::TooManyColors {
                count: 3,
                limit: 2
            },),
            ..
        }))
    ));

    let mut noncritical = palette_file(0);
    set_payload_byte(&mut noncritical, 0, 2);
    let reader = Reader::open(&noncritical).unwrap();
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Err(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::PALETTE,
                payload_offset: payload_offset(&noncritical, 0),
            },
            failure: PayloadValidationFailure::Palette(PaletteDecodeError::UnsupportedVersion(2),),
        })
    );
}

/// 断言关键 `FRAMES` 区段通过受限预检、暴露类型化访问，并验证帧数上限错误。
#[test]
fn frames_preflight_is_bounded_and_exposes_typed_access() {
    let bytes = frames_file(ChunkFlags::CRITICAL.bits());
    let limits = PayloadLimits::EMBEDDED
        .with_max_frame_records(1)
        .with_max_decoded_bytes(0);
    let reader =
        Reader::open_with(&bytes, &ReadOptions::new().with_payload_limits(limits)).unwrap();
    assert_eq!(reader.validate_known_payloads(&limits), Ok(()));

    let frames = reader
        .chunks()
        .next()
        .unwrap()
        .frames(&limits)
        .unwrap()
        .unwrap();
    assert_eq!(frames.sequence().frame_count(), 1);
    assert_eq!(frames.surface().width(), 2);

    let limited = PayloadLimits::EMBEDDED.with_max_frame_records(0);
    assert!(matches!(
        Reader::open_with(&bytes, &ReadOptions::new().with_payload_limits(limited),),
        Err(ReadError::CriticalPayload(PayloadValidationError {
            failure: PayloadValidationFailure::Frames(FramesError::TooManyFrames {
                count: 1,
                limit: 0,
            }),
            ..
        }))
    ));
}

/// 断言畸形帧序列仅在关键标志或显式扫描时报错，非关键区段可正常打开。
#[test]
fn malformed_frames_is_strict_only_when_critical_or_explicitly_scanned() {
    let mut critical = frames_file(ChunkFlags::CRITICAL.bits());
    set_payload_byte(&mut critical, 0, 2);
    assert_critical_frames_failure(
        &critical,
        FramesError::Media(crate::media::MediaPayloadError::UnsupportedVersion(2)),
    );

    let mut noncritical = frames_file(0);
    set_payload_byte(&mut noncritical, 0, 2);
    let reader = Reader::open(&noncritical).unwrap();
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Err(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::FRAMES,
                payload_offset: payload_offset(&noncritical, 0),
            },
            failure: PayloadValidationFailure::Frames(FramesError::Media(
                crate::media::MediaPayloadError::UnsupportedVersion(2),
            )),
        })
    );
}

/// 断言 `FLAT` 文件打开后无需额外检查即可通过已知载荷预检。
#[test]
fn flat_is_already_validated() {
    let pixel = [0];
    let current = encode_flat(&FlatImageInput {
        width: 1,
        height: 1,
        stride: 1,
        format: ColorFormat::A8,
        main: &pixel,
        extra: None,
    });
    assert_eq!(
        Reader::open(&current)
            .unwrap()
            .validate_known_payloads(&PayloadLimits::EMBEDDED),
        Ok(())
    );
}

/// 断言关键 `IMAGE` 预检走区段化校验契约，
/// 对头部校验和、不支持的区段、区段边界、表面元数据与像素完整性一致报错。
#[test]
fn critical_image_preflight_uses_the_sectioned_contract() {
    use crate::image::EncodedImageError;
    use crate::media::{MEDIA_CRC_LEN, MEDIA_HEADER_LEN, MediaPayloadError};
    let short = encode_chunks(&[(
        chunk_type::IMAGE,
        ChunkFlags::CRITICAL.bits(),
        &[1, 0, 0, 0, 0],
    )]);
    assert_critical_image_failure(
        &short,
        ImageReadError::Media(MediaPayloadError::Truncated {
            needed: MEDIA_HEADER_LEN + MEDIA_CRC_LEN,
            available: 5,
        }),
    );
    // 头部校验和、不支持的区段、区段边界、表面元数据和像素完整性都经过同一个校验器。
    for (offset, value) in [
        (7, 1),
        (MEDIA_HEADER_LEN, 3),
        (MEDIA_HEADER_LEN + 4, 0xff),
        (32, 0xff),
        (64, 0xff),
    ] {
        let mut payload = valid_image_payload();
        payload[offset] = value;
        if offset != 7 && offset != 64 {
            crate::image::test_support::refresh_crc(&mut payload);
        }
        let error = ImageRef::open_at(&payload, 60).unwrap_err();
        if offset == MEDIA_HEADER_LEN {
            assert_eq!(
                error,
                ImageReadError::Encoded(EncodedImageError::MissingSection(
                    crate::media::MediaSectionKind::SURFACE
                ))
            );
        }
        let file = encode_chunks(&[(chunk_type::IMAGE, ChunkFlags::CRITICAL.bits(), &payload)]);
        assert_critical_image_failure(&file, error);
    }
}

/// 断言关键 `IMAGE` 预检校验精确载荷边界（截断与尾随字节）以及 CRC。
#[test]
fn critical_image_checks_exact_payload_boundary_and_crc() {
    let valid = valid_image_payload();
    for mut payload in [
        valid[..valid.len() - 1].to_vec(),
        valid.clone(),
        valid.clone(),
    ] {
        if payload.len() == valid.len() {
            payload.push(0);
        }
        let expected = ImageRef::open_at(&payload, 60).unwrap_err();
        let bytes = encode_chunks(&[(chunk_type::IMAGE, ChunkFlags::CRITICAL.bits(), &payload)]);
        assert_critical_image_failure(&bytes, expected);
    }
    let mut corrupt = valid;
    let last = corrupt.len() - 1;
    corrupt[last] ^= 1;
    let error = ImageRef::open_at(&corrupt, 60).unwrap_err();
    let bytes = encode_chunks(&[(chunk_type::IMAGE, ChunkFlags::CRITICAL.bits(), &corrupt)]);
    assert_critical_image_failure(&bytes, error);
}

/// 断言非关键畸形图像仍可打开，显式扫描时报告带精确位置的载荷错误。
#[test]
fn noncritical_malformed_image_opens_but_explicit_scan_reports_location() {
    use crate::media::{MEDIA_HEADER_LEN, MediaSectionKind};
    let mut payload = valid_image_payload();
    payload[MEDIA_HEADER_LEN..MEDIA_HEADER_LEN + 2]
        .copy_from_slice(&MediaSectionKind::CODINGS.raw().to_le_bytes());
    crate::image::test_support::refresh_crc(&mut payload);
    let bytes = encode_chunks(&[(chunk_type::IMAGE, 0, &payload)]);
    let reader = Reader::open(&bytes).unwrap();
    assert_eq!(reader.chunks().next().unwrap().payload(), payload);
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Err(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::IMAGE,
                payload_offset: payload_offset(&bytes, 0),
            },
            failure: PayloadValidationFailure::Image(ImageReadError::Encoded(
                crate::image::EncodedImageError::MissingSection(MediaSectionKind::SURFACE)
            )),
        })
    );
}

/// 断言自定义区段类型在非关键时被跳过，带关键标志时报告未知关键区段。
#[test]
fn custom_types_are_skipped_unless_critical() {
    let custom = encode_chunks(&[(0xbeef, 0, b"opaque")]);
    assert_eq!(
        Reader::open(&custom)
            .unwrap()
            .validate_known_payloads(&PayloadLimits::EMBEDDED),
        Ok(())
    );

    let critical_custom = encode_chunks(&[(0xbeef, 0xa501, b"opaque")]);
    assert_eq!(
        Reader::open(&critical_custom),
        Err(ReadError::UnknownCriticalChunk {
            index: 0,
            chunk_type: ChunkType::new(0xbeef).unwrap(),
            payload_offset: payload_offset(&critical_custom, 0),
        })
    );
}

/// 断言打开时只扫描关键区段，而显式扫描按区段表顺序报告首个错误。
#[test]
fn open_scans_only_critical_entries_but_explicit_scan_uses_table_order() {
    let image = valid_image_payload();
    let bytes = encode_chunks(&[
        (chunk_type::FONT, 0, b"font"),
        (chunk_type::IMAGE, ChunkFlags::CRITICAL.bits(), &image),
    ]);
    let reader = Reader::open(&bytes).unwrap();
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::HOST),
        Err(PayloadValidationError {
            location: PayloadLocation::Chunk {
                index: 0,
                chunk_type: ChunkType::FONT,
                payload_offset: payload_offset(&bytes, 0),
            },
            failure: PayloadValidationFailure::Font(FontError::Media(
                crate::media::MediaPayloadError::UnsupportedVersion(b'f')
            )),
        })
    );
}

/// 断言保留的尾随字节不属于关键载荷预检范围，不会导致预检失败。
#[test]
fn preserved_trailing_bytes_are_not_part_of_critical_payload_preflight() {
    let mut bytes = image_file(ChunkFlags::CRITICAL.bits());
    bytes.extend_from_slice(b"tail");
    assert!(matches!(
        Reader::open(&bytes),
        Err(ReadError::TrailingBytes { .. })
    ));

    let options = ReadOptions::new().with_trailing_bytes(TrailingBytesPolicy::Preserve);
    let reader = Reader::open_with(&bytes, &options).unwrap();
    assert_eq!(reader.trailing_bytes(), b"tail");
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Ok(())
    );

    let mut font = font_file(ChunkFlags::CRITICAL.bits());
    font.extend_from_slice(b"tail");
    let reader = Reader::open_with(&font, &options).unwrap();
    assert_eq!(reader.trailing_bytes(), b"tail");
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Ok(())
    );

    let mut vector = vector_file(ChunkFlags::CRITICAL.bits(), &Scene::default());
    vector.extend_from_slice(b"tail");
    let reader = Reader::open_with(&vector, &options).unwrap();
    assert_eq!(reader.trailing_bytes(), b"tail");
    assert_eq!(
        reader.validate_known_payloads(&PayloadLimits::EMBEDDED),
        Ok(())
    );
}
