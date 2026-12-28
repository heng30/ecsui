/// 从源码中提取所有 `pub mod` 与 `pub use` 声明，并把每条定义归一化为单行字符串。
///
/// # 参数
/// - `source`: 待解析的 Rust 源文本，仅处理以 `pub ` 开头的行。
///
/// # 返回值
/// 按出现顺序返回归一化后的公开声明列表。
///
/// # Panic
/// 若 `pub` 声明既不是 `mod` 也不是 `use`，或存在未以分号结束的声明，将触发断言 panic。
fn public_root_declarations(source: &str) -> Vec<String> {
    let mut declarations = Vec::new();
    let mut current = None::<String>;

    for line in source.lines() {
        if let Some(statement) = &mut current {
            statement.push(' ');
            statement.push_str(line.trim());
            if line.contains(';') {
                declarations.push(statement.split_whitespace().collect::<Vec<_>>().join(" "));
                current = None;
            }
            continue;
        }

        if !line.starts_with("pub ") {
            continue;
        }
        assert!(line.starts_with("pub mod ") || line.starts_with("pub use "));
        if line.contains(';') {
            declarations.push(line.split_whitespace().collect::<Vec<_>>().join(" "));
        } else {
            current = Some(line.trim().to_owned());
        }
    }

    assert!(current.is_none());
    declarations
}

/// 验证根模块的公开导出列表与约定的标准 API 表面完全一致。
#[test]
fn root_exports_match_the_canonical_surface() {
    assert_eq!(
        public_root_declarations(include_str!("../src/lib.rs")),
        [
            "pub mod coding;",
            "pub mod document;",
            "pub mod extension;",
            "pub mod font;",
            "pub mod frames;",
            "pub mod image;",
            "pub mod meta;",
            "pub mod module;",
            "pub mod palette;",
            "pub mod reader;",
            "pub mod scene;",
            "pub mod types;",
            "pub use document::{Document, DocumentChunkMut, DocumentChunkRef};",
            "pub use header::Layout;",
            "pub use model::{ChunkFlags, ChunkId, ChunkType, InvalidChunkType, PrimaryHints};",
            "pub use reader::{ChunkRef, Reader};",
        ]
    );
}
