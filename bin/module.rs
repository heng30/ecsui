//! `module` 子命令：MRVM 字节码负载 → MIRX MODULE。

use std::path::Path;

use crate::output;

/// 校验模块头并把原始 MRVM 负载包进 `.mirx` 分块。
pub fn run(input: &Path, out: &Path) -> Result<(), String> {
    let bytes = std::fs::read(input).map_err(|error| format!("{}: {error}", input.display()))?;
    let mut document = output::new_document();
    let id = document
        .push_module_with_flags(bytes, output::FLAGS)
        .map_err(|error| format!("push module: {error:?}"))?;
    document
        .set_primary(id)
        .map_err(|error| format!("set primary: {error:?}"))?;
    let written = output::write_document(&document, out)?;
    println!("module → {} ({written} bytes)", out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_valid_mrvm_payload() {
        let dir = std::env::temp_dir();
        let src = dir.join(format!("ecsui-tool-mod-{}.mrvm", std::process::id()));
        let out = dir.join(format!("ecsui-tool-mod-{}.mirx", std::process::id()));
        let mut module = Vec::new();
        module.extend_from_slice(b"MRVM");
        module.extend_from_slice(&1u16.to_le_bytes());
        module.extend_from_slice(&0u16.to_le_bytes());
        module.extend_from_slice(&0x1234_u64.to_le_bytes());
        module.extend_from_slice(b"body");
        std::fs::write(&src, &module).unwrap();
        run(&src, &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&out);
        let document = ecsx::Document::open(&bytes).unwrap();
        let chunk = document.chunks().next().unwrap();
        assert_eq!(chunk.module().unwrap().unwrap().bytes(), module.as_slice());
    }

    #[test]
    fn rejects_bad_magic() {
        let dir = std::env::temp_dir();
        let src = dir.join(format!("ecsui-tool-badmod-{}.mrvm", std::process::id()));
        let out = dir.join(format!("ecsui-tool-badmod-{}.mirx", std::process::id()));
        std::fs::write(&src, b"not a module").unwrap();
        assert!(run(&src, &out).is_err());
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&out);
    }
}
