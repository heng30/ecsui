//! `meta` 子命令：`key = value` 清单 → MIRX META。

use std::path::Path;

use ecsx::meta::{Meta, MetaEntry};

use crate::{output, parse};

/// 解析清单并生成 `.mirx` 元数据分块。
///
/// 每行 `key = value`；`value` 以 `hex:` 开头表示字节，
/// 以 `ext:<kind>:<flags>:` 开头表示扩展条目，其余为文本。
pub fn run(input: &Path, out: &Path) -> Result<(), String> {
    let text =
        std::fs::read_to_string(input).map_err(|error| format!("{}: {error}", input.display()))?;
    let entries = parse_manifest(&text).map_err(|error| format!("{}: {error}", input.display()))?;
    let meta = Meta::from_entries(entries);
    let mut document = output::new_document();
    let id = document
        .push_meta_with_flags(&meta, output::FLAGS)
        .map_err(|error| format!("push meta: {error:?}"))?;
    document
        .set_primary(id)
        .map_err(|error| format!("set primary: {error:?}"))?;
    let bytes = output::write_document(&document, out)?;
    println!(
        "{} meta entries → {} ({bytes} bytes)",
        meta.entries.len(),
        out.display()
    );
    Ok(())
}

fn parse_manifest(text: &str) -> Result<Vec<MetaEntry>, String> {
    let mut entries = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| format!("line {}: expected `key = value`", index + 1))?;
        let key = key.trim();
        if key.is_empty() {
            return Err(format!("line {}: empty key", index + 1));
        }
        let value = value.trim();
        let entry = if let Some(rest) = value.strip_prefix("hex:") {
            MetaEntry::bytes(key, parse::parse_hex_bytes(rest)?)
        } else if let Some(rest) = value.strip_prefix("ext:") {
            let mut parts = rest.splitn(3, ':');
            let kind = parts
                .next()
                .ok_or_else(|| format!("line {}: missing extension kind", index + 1))?;
            let flags = parts
                .next()
                .ok_or_else(|| format!("line {}: missing extension flags", index + 1))?;
            let bytes = parts
                .next()
                .ok_or_else(|| format!("line {}: missing extension bytes", index + 1))?;
            MetaEntry::extension(
                key,
                parse::parse_u8(kind)?,
                parse::parse_u8(flags)?,
                parse::parse_hex_bytes(bytes)?,
            )
        } else {
            MetaEntry::text(key, value)
        };
        entries.push(entry);
    }
    if entries.is_empty() {
        return Err("meta manifest contains no entries".into());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_bytes_extension_entries() {
        let entries =
            parse_manifest("# comment\nname = demo\nblob = hex: 00 11 ff\next = ext:2:3: de ad\n")
                .unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0], MetaEntry::text("name", "demo"));
        assert_eq!(entries[1], MetaEntry::bytes("blob", vec![0, 0x11, 0xff]));
        assert_eq!(
            entries[2],
            MetaEntry::extension("ext", 2, 3, vec![0xde, 0xad])
        );
    }

    #[test]
    fn writes_meta_chunk() {
        let dir = std::env::temp_dir();
        let src = dir.join(format!("ecsui-tool-meta-{}.txt", std::process::id()));
        let out = dir.join(format!("ecsui-tool-meta-{}.mirx", std::process::id()));
        std::fs::write(&src, "title = hello\n").unwrap();
        run(&src, &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&out);
        let document = ecsx::Document::open(&bytes).unwrap();
        let meta = document.chunks().next().unwrap().meta().unwrap();
        assert_eq!(meta.len(), 1);
    }
}
