//! MIRX 文档编码与写盘辅助。

use std::path::Path;

use ecsx::ChunkFlags;
use ecsx::document::{Document, EncodeOptions};
use ecsx::reader::PayloadLimits;

/// 资产分块的默认标志位。
pub const FLAGS: ChunkFlags = ChunkFlags::CRITICAL;

/// 创建使用宿主资源上限的 CHUNK 文档。
pub fn new_document() -> Document<'static> {
    Document::new_with_limits(PayloadLimits::HOST)
}

/// 把文档编码并写到 `out`，返回写入字节数。
pub fn write_document(document: &Document<'_>, out: &Path) -> Result<usize, String> {
    let bytes = document
        .encode(&EncodeOptions::new())
        .map_err(|error| format!("encode document: {error:?}"))?;
    write_bytes(out, &bytes)
}

/// 把字节写到 `out`，自动创建父目录并返回写入字节数。
pub fn write_bytes(out: &Path, bytes: &[u8]) -> Result<usize, String> {
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    std::fs::write(out, bytes).map_err(|error| format!("{}: {error}", out.display()))?;
    Ok(bytes.len())
}
