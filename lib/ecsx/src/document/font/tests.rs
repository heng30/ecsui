use super::*;
use crate::document::{EncodeOptions, PayloadOrigin, RawChunkPolicy};
use crate::font::{
    CmapEntry, FontAdvanceSource, FontAsset, FontFace, FontMetadataError, FontRepresentation,
    GlyphId, GlyphMap, GlyphSurfaceAsset, RasterMetrics, RawGlyphs, RepresentationAsset,
};
use crate::image::SampleLayout;
use crate::{ColorFormat, ImageAsset, PayloadLimits, encode_chunks, types::Fixed};
use alloc::{borrow::Cow, vec::Vec};

/// 构造一份带两个字形的最小 FONT 夹具，供编码与编辑测试使用。
fn font() -> Font {
    let map = GlyphMap::cells(2, 2, 2).unwrap();
    let raw = RawGlyphs::builder(map, SampleLayout::A8)
        .build(&[0x11; 8])
        .unwrap();
    let surfaces = [GlyphSurfaceAsset::raw(raw)];
    let cmap = [
        CmapEntry::new('A', GlyphId::new(0)),
        CmapEntry::new('B', GlyphId::new(1)),
    ];
    let advances = [Fixed::ONE, Fixed::from_ratio(5, 4)];
    let face = FontFace::new(
        1_000,
        GlyphId::NOTDEF,
        2,
        Fixed::from_int(2),
        Fixed::from_ratio(-1, 2),
        Fixed::ZERO,
    )
    .unwrap();
    let representations = [RepresentationAsset::new(
        FontRepresentation::coverage(8, 12, 8).unwrap(),
        0,
    )];
    let raster_metrics = [RasterMetrics::new(Fixed::ZERO, Fixed::ONE); 2];
    Font::from_asset(
        FontAsset::new(face, &cmap, FontAdvanceSource::Advances(&advances)).with_rasters(
            &representations,
            &raster_metrics,
            &surfaces,
        ),
        &PayloadLimits::HOST,
    )
    .unwrap()
}

/// 将指定字体按给定标志编码为单块 FONT 文件字节。
///
/// # 参数
/// - `font`: 待编码的字体。
/// - `flags`: 写入分块头的分块标志。
///
/// # 返回值
/// 返回包含一个 FONT 分块的编码后文件字节。
fn file(font: &Font, flags: ChunkFlags) -> Vec<u8> {
    let payload = font.encode().unwrap();
    encode_chunks(&[(ChunkType::FONT.raw(), flags.bits(), payload.as_slice())])
}

/// 验证拥有的字体经文档推送、重新编码与文件重开后往返一致。
#[test]
fn owned_font_round_trips_through_document_and_file() {
    let expected = font();
    let mut document = Document::new();
    let id = document
        .push_font_with_flags(&expected, ChunkFlags::CRITICAL)
        .unwrap();
    assert_eq!(document.get(id).unwrap().decode_font().unwrap(), expected);
    assert_eq!(
        document.get(id).unwrap().payload_origin(),
        PayloadOrigin::OWNED
    );

    let bytes = document.encode(&EncodeOptions::new()).unwrap();
    let reopened = Document::open(&bytes).unwrap();
    let id = reopened.chunks().next().unwrap().id();
    assert_eq!(reopened.get(id).unwrap().decode_font().unwrap(), expected);
}

/// 验证文档保留的负载上限同时拦截类型化读取与新文档写入。
#[test]
fn retained_limits_gate_typed_reads_and_writes() {
    let expected = font();
    let source = file(&expected, ChunkFlags::NONE);
    let low = PayloadLimits::HOST.with_max_font_glyphs(1);
    let options = crate::document::OpenOptions::new().with_payload_limits(low);
    let document = Document::open_with(&source, &options).unwrap();
    let id = document.chunks().next().unwrap().id();
    assert!(matches!(
        document.decode_font_at(id),
        Err(FontAccessError::InvalidPayload(FontError::Metadata(
            FontMetadataError::TooManyGlyphs { .. }
        )))
    ));
    let mut authored = Document::new_with_limits(low);
    assert!(matches!(
        authored.push_font(&expected),
        Err(EditError::InvalidFont(FontError::TooManyGlyphs { .. }))
    ));
    assert_eq!(authored.chunks().len(), 0);
}

/// 验证空提交与未提交即丢弃的编辑不会重分配源负载存储。
#[test]
fn no_op_and_discarded_edits_preserve_source_storage() {
    let expected = font();
    let source = file(&expected, ChunkFlags::NONE);
    let mut document = Document::open(&source).unwrap();
    let id = document.chunks().next().unwrap().id();
    let original = document.get(id).unwrap().payload_bytes().unwrap().as_ptr();
    document
        .get_mut(id)
        .unwrap()
        .edit_font()
        .unwrap()
        .commit()
        .unwrap();
    assert!(!document.is_dirty());
    assert_eq!(
        document.get(id).unwrap().payload_bytes().unwrap().as_ptr(),
        original
    );

    let mut edit = document.get_mut(id).unwrap().edit_font().unwrap();
    edit.set_cmap_entry(1, CmapEntry::new('中', GlyphId::new(1)))
        .unwrap();
    drop(edit);
    assert!(!document.is_dirty());
    assert_eq!(
        document.get(id).unwrap().payload_bytes().unwrap().as_ptr(),
        original
    );
}

/// 验证成功提交元数据编辑会将负载重写为拥有型规范形式并标记脏状态。
#[test]
fn successful_metadata_edit_reauthors_canonical_payload() {
    let expected = font();
    let source = file(&expected, ChunkFlags::NONE);
    let mut document = Document::open(&source).unwrap();
    let id = document.chunks().next().unwrap().id();
    let mut edit = document.get_mut(id).unwrap().edit_font().unwrap();
    edit.set_cmap_entry(1, CmapEntry::new('中', GlyphId::new(1)))
        .unwrap();
    edit.commit().unwrap();
    assert!(document.is_dirty());
    assert_eq!(
        document
            .decode_font_at(id)
            .unwrap()
            .cmap()
            .iter()
            .map(|entry| entry.scalar())
            .collect::<Vec<_>>(),
        ['A', '中']
    );
    assert_eq!(
        document.get(id).unwrap().payload_origin(),
        PayloadOrigin::OWNED
    );
}

/// 验证布局不匹配与分块类型错误会在创建工作值之前返回。
#[test]
fn layout_and_type_errors_precede_working_value_creation() {
    let main = [1, 2, 3, 4];
    let mut flat = Document::new_flat(ImageAsset::new(
        2,
        2,
        ColorFormat::A8,
        2,
        Cow::Borrowed(&main),
    ))
    .unwrap();
    assert!(flat.get_mut(ChunkId::new(0)).is_none());

    let mut document = Document::new();
    let meta = document
        .push_raw(crate::document::RawChunkInput {
            chunk_type: ChunkType::META,
            flags: ChunkFlags::NONE,
            payload: crate::document::PayloadInput::Borrowed(b"meta"),
            policy: RawChunkPolicy::infer()
                .with_relocation(crate::document::RelocationAssumption::AssumeRelocatable)
                .with_critical_semantics(
                    crate::document::CriticalAssumption::AssumeCriticalUnderstood,
                ),
        })
        .unwrap();
    assert!(matches!(
        document.get_mut(meta).unwrap().edit_font(),
        Err(EditError::InvalidChunkType)
    ));
}

/// 验证已有字体负载畸形时拒绝编辑但允许整体替换。
#[test]
fn malformed_existing_font_rejects_edit_but_accepts_replacement() {
    let source = encode_chunks(&[(ChunkType::FONT.raw(), 0, b"bad")]);
    let mut document = Document::open(&source).unwrap();
    let id = document.chunks().next().unwrap().id();
    assert!(matches!(
        document.get_mut(id).unwrap().edit_font(),
        Err(EditError::InvalidFont(_))
    ));
    document.replace_font(id, &font()).unwrap();
    assert_eq!(
        document
            .decode_font_at(id)
            .unwrap()
            .cmap()
            .iter()
            .map(|entry| entry.scalar())
            .collect::<Vec<_>>(),
        ['A', 'B']
    );
}
