//! 从 Rust 源码里收集字符串与字符字面量用到的字符。

use std::collections::BTreeSet;
use std::path::Path;

use syn::visit::{self, Visit};

/// 收集 `path` 里所有字符串/字符字面量出现的字符；注释不算。
pub fn collect(path: &Path, chars: &mut BTreeSet<char>) -> Result<(), String> {
    let source =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let file = syn::parse_file(&source).map_err(|error| format!("{}: {error}", path.display()))?;
    Literals { chars }.visit_file(&file);
    Ok(())
}

struct Literals<'a> {
    chars: &'a mut BTreeSet<char>,
}

impl Visit<'_> for Literals<'_> {
    fn visit_lit_str(&mut self, literal: &syn::LitStr) {
        self.chars.extend(literal.value().chars());
    }

    fn visit_lit_char(&mut self, literal: &syn::LitChar) {
        self.chars.insert(literal.value());
    }

    fn visit_attribute(&mut self, attribute: &syn::Attribute) {
        // `/// 文档` 会被解析成 `#[doc = "..."]`，那是注释而不是界面文案。
        if attribute.path().is_ident("doc") {
            return;
        }
        visit::visit_attribute(self, attribute);
    }

    fn visit_macro(&mut self, node: &syn::Macro) {
        // 宏体是 TokenStream 而不是表达式，`ui!{}` 之类的内容要靠原文扫。
        self.chars.extend(node.tokens.to_string().chars());
        visit::visit_macro(self, node);
    }
}

/// 递归扫目录，只读 `.rs`。
pub fn collect_dir(dir: &Path, chars: &mut BTreeSet<char>) -> Result<(), String> {
    const SKIP: [&str; 3] = ["target", ".git", "node_modules"];
    let entries = std::fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if SKIP.iter().any(|skip| entry.file_name() == *skip) {
                continue;
            }
            collect_dir(&path, chars)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            collect(&path, chars)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn collect_source(source: &str) -> BTreeSet<char> {
        let path = std::env::temp_dir().join(format!(
            "ecsui-tool-scan-{}-{:?}.rs",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::write(&path, source).unwrap();
        let mut chars = BTreeSet::new();
        collect(&path, &mut chars).unwrap();
        let _ = std::fs::remove_file(&path);
        chars
    }

    #[test]
    fn string_and_char_literals_are_collected() {
        let chars = collect_source(
            r#"
const A: &str = "字符串裡的字";
const B: char = '字';
"#,
        );
        for ch in "字符串裡的字".chars() {
            assert!(chars.contains(&ch), "missing {ch}");
        }
    }

    #[test]
    fn comments_contribute_nothing() {
        let chars = collect_source(
            r#"
// 註解裡的壞字
/// 文档註解壞字
fn keep() {}
"#,
        );
        assert!(!chars.contains(&'註'), "line comment leaked into the set");
        assert!(!chars.contains(&'壞'), "comment text leaked into the set");
    }

    #[test]
    fn macro_bodies_are_collected() {
        let chars = collect_source(
            r#"
macro_rules! m { () => { "宏體裡的" } }
"#,
        );
        for ch in "宏體裡的".chars() {
            assert!(chars.contains(&ch), "missing {ch}");
        }
    }

    #[test]
    fn directory_scan_reads_rust_files_and_skips_the_rest() {
        let root = std::env::temp_dir().join(format!("ecsui-tool-dir-{}", std::process::id()));
        let nested = root.join("target");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(root.join("a.rs"), r#"const A: &str = "收";"#).unwrap();
        std::fs::write(root.join("b.txt"), "不收").unwrap();
        std::fs::write(nested.join("c.rs"), r#"const C: &str = "跳";"#).unwrap();

        let mut chars = BTreeSet::new();
        collect_dir(&root, &mut chars).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert!(chars.contains(&'收'));
        assert!(!chars.contains(&'不'));
        assert!(!chars.contains(&'跳'));
    }
}
