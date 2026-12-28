use std::borrow::Cow;

use ecsx::image::ColorFormat;
use ecsx::{
    ChunkType, Document, Layout, Reader,
    document::OpenOptions,
    extension::{Critical, Policy, Relocation, ReservedFlags, SourcePolicy},
};

/// 把十六进制文本按空白分隔解析为字节序列。
///
/// # 参数
/// - `source`: 以空白分隔的两位十六进制字符串（来自 `.hex` 夹具）。
///
/// # 返回值
/// 返回解析得到的字节向量，顺序与文本一致。
fn decode_hex(source: &str) -> Vec<u8> {
    source
        .split_ascii_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

/// 构造测试用的扩展区段策略：假定可重定位、按推断解释关键语义、拒绝保留标志位。
const fn relocatable_policy() -> Policy {
    Policy {
        relocation: Relocation::AssumeRelocatable,
        critical_semantics: Critical::Infer,
        reserved_flag_bits: ReservedFlags::Reject,
    }
}

/// 验证 FLAT 夹具既能通过 `Reader` 解析出图像数据，也能通过 `Document` 路径零拷贝完成。
#[test]
fn flat_golden_opens_through_reader_and_document_paths() {
    let bytes = decode_hex(include_str!("fixtures/flat-a8-v1.hex"));
    assert_eq!(bytes.len(), 32);

    let reader = Reader::open(&bytes).unwrap();
    assert_eq!(reader.layout(), Layout::Flat);
    let image = reader.flat_image().unwrap();
    assert_eq!((image.width(), image.height(), image.stride()), (2, 2, 2));
    assert_eq!(image.format(), ColorFormat::A8);
    assert_eq!(image.main(), [0x00, 0x40, 0x80, 0xff]);
    assert!(image.extra().is_none());

    let finished = Document::open(&bytes).unwrap().finish().unwrap();
    assert!(matches!(finished, Cow::Borrowed(_)));
    assert_eq!(finished.as_ref(), bytes);
}

/// 验证 CHUNK 夹具保留各 chunk 的负载顺序，并支持在受检重写后调整 chunk 顺序。
#[test]
fn chunk_golden_preserves_entries_and_supports_checked_rewrite() {
    let bytes = decode_hex(include_str!("fixtures/chunk-custom-v1.hex"));
    assert_eq!(bytes.len(), 87);
    let first_type = ChunkType::new(0xbeef).unwrap();
    let second_type = ChunkType::new(0xcafe).unwrap();

    let reader = Reader::open(&bytes).unwrap();
    assert_eq!(reader.chunks().len(), 2);
    assert_eq!(
        reader
            .chunks()
            .find(|chunk| chunk.chunk_type() == first_type)
            .map(|chunk| chunk.payload()),
        Some(b"abc".as_slice())
    );
    assert_eq!(
        reader
            .chunks()
            .find(|chunk| chunk.chunk_type() == second_type)
            .map(|chunk| chunk.payload()),
        Some(b"WXYZ".as_slice())
    );
    assert_eq!(
        reader
            .chunks()
            .map(|chunk| chunk.payload())
            .collect::<Vec<_>>(),
        [b"abc".as_slice(), b"WXYZ".as_slice()]
    );
    let finished = Document::open(&bytes).unwrap().finish().unwrap();
    assert!(matches!(finished, Cow::Borrowed(_)));
    assert_eq!(finished.as_ref(), bytes);

    let policies = [
        SourcePolicy {
            chunk_type: first_type,
            policy: relocatable_policy(),
        },
        SourcePolicy {
            chunk_type: second_type,
            policy: relocatable_policy(),
        },
    ];
    let mut document = Document::open_with(
        &bytes,
        &OpenOptions::host_tools().with_source_policies(&policies),
    )
    .unwrap();
    let mut chunks = document.chunks();
    let first = chunks.next().unwrap().id();
    let second = chunks.next().unwrap().id();
    document.move_before(second, first).unwrap();
    let rewritten = document.finish().unwrap();

    assert_eq!(
        Reader::open(&rewritten)
            .unwrap()
            .chunks()
            .map(|chunk| chunk.payload())
            .collect::<Vec<_>>(),
        [b"WXYZ".as_slice(), b"abc".as_slice()]
    );
    let rewritten = Reader::open(&rewritten).unwrap();
    assert_eq!(
        rewritten
            .chunks()
            .find(|chunk| chunk.chunk_type() == first_type)
            .map(|chunk| chunk.payload()),
        Some(b"abc".as_slice())
    );
    assert_eq!(
        rewritten
            .chunks()
            .find(|chunk| chunk.chunk_type() == second_type)
            .map(|chunk| chunk.payload()),
        Some(b"WXYZ".as_slice())
    );
}
