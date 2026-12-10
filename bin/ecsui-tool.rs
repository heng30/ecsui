//! ecsui 资源工具：把 TTF/OTF 子集化成 `.mirx` 字体。
//!
//! ```text
//! # 扫 src/ 里的字符串字面量，加上手动补的字，生成 16ppem 的 A8 字体
//! ecsui-tool font assets/NotoSansSC.ttf src --out assets/ui.mirx --ppem 16
//! # 只收指定字符（ASCII 之外的字靠 --chars / --text 喂）
//! ecsui-tool font font.ttf --chars "中文测试" --text chars.txt --out out.mirx
//! ```
//!
//! 字符集默认包含可打印 ASCII（0x20..=0x7E），其余字符从目录里的 `.rs` 文件
//! （字符串与字符字面量，注释不算）、`--text` 文本文件和 `--chars` 命令行补齐。
//! 源字体缺字会列出来但不入表。

mod encode;
mod raster;
mod scan;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// 缺字报告最多列几个。
const LOST_PREVIEW: usize = 40;

#[derive(Parser)]
#[command(about = "ecsui resources: subset a TTF/OTF into a .mirx font")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 从 TTF/OTF 生成 `.mirx` 字体
    Font {
        /// 源字体：.ttf / .otf / .ttc
        font: PathBuf,
        /// 扫描字符的目录或 .rs 文件（可省略）
        paths: Vec<PathBuf>,
        /// 输出文件
        #[arg(short, long)]
        out: PathBuf,
        /// 设计字号（ppem）
        #[arg(long, default_value_t = 16)]
        ppem: u16,
        /// 集合字体的 face 序号（.ttc）
        #[arg(long, default_value_t = 0)]
        face_index: u32,
        /// 显式补充的字符
        #[arg(long)]
        chars: Vec<String>,
        /// 按纯文本取出全部字符的文件
        #[arg(long)]
        text: Vec<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match &cli.command {
        Command::Font {
            font,
            paths,
            out,
            ppem,
            face_index,
            chars,
            text,
        } => match run_font(font, paths, out, *ppem, *face_index, chars, text) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::FAILURE
            }
        },
    }
}

fn run_font(
    font: &PathBuf,
    paths: &[PathBuf],
    out: &Path,
    ppem: u16,
    face_index: u32,
    extra: &[String],
    text_files: &[PathBuf],
) -> Result<(), String> {
    if ppem == 0 {
        return Err("--ppem must be > 0".into());
    }
    let bytes = std::fs::read(font).map_err(|error| format!("{}: {error}", font.display()))?;
    let face = ttf_parser::Face::parse(&bytes, face_index)
        .map_err(|error| format!("{}: {error}", font.display()))?;

    let chars = collect_chars(paths, extra, text_files)?;
    let (glyphs, missing, blank) = encode::rasterize_all(&face, &chars, ppem);
    if glyphs.is_empty() {
        return Err("source font covers none of the requested characters".into());
    }
    if !encode::has_outlines(&glyphs) {
        return Err(
            "source font exposes no outline data for the requested glyphs; CFF2 variable fonts \
             are not supported — instantiate a static face first"
                .into(),
        );
    }

    let metrics = encode::Metrics::of(&face);
    let written = encode::write_font(&glyphs, &metrics, ppem, out)?;
    println!(
        "{} glyphs at {ppem}ppem from {} → {} ({} KiB)",
        glyphs.len(),
        font.display(),
        out.display(),
        written / 1024
    );
    if !blank.is_empty() {
        let preview: Vec<_> = blank.iter().take(LOST_PREVIEW).map(show).collect();
        println!(
            "{} glyphs had no outline and were kept empty: {}",
            blank.len(),
            preview.join(" ")
        );
    }
    if !missing.is_empty() {
        let preview: Vec<_> = missing.iter().take(LOST_PREVIEW).map(show).collect();
        let tail = if missing.len() > LOST_PREVIEW {
            ", ..."
        } else {
            ""
        };
        println!(
            "{} chars missing from the source font: {}{tail}",
            missing.len(),
            preview.join(" ")
        );
    }
    Ok(())
}

/// 收集字符：可打印 ASCII + 源码字面量 + `--text` + `--chars`。
fn collect_chars(
    paths: &[PathBuf],
    extra: &[String],
    text_files: &[PathBuf],
) -> Result<Vec<char>, String> {
    let mut chars: BTreeSet<char> = (0x20..=0x7E).filter_map(char::from_u32).collect();
    for path in paths {
        if path.is_dir() {
            scan::collect_dir(path, &mut chars)?;
        } else if path.is_file() {
            if path.extension().is_some_and(|ext| ext == "rs") {
                scan::collect(path, &mut chars)?;
            } else {
                let text = std::fs::read_to_string(path)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                chars.extend(text.chars());
            }
        } else {
            return Err(format!("{}: no such file or directory", path.display()));
        }
    }
    for text in text_files {
        let content = std::fs::read_to_string(text)
            .map_err(|error| format!("{}: {error}", text.display()))?;
        chars.extend(content.chars());
    }
    for arg in extra {
        chars.extend(arg.chars());
    }
    Ok(chars.into_iter().filter(|ch| !ch.is_control()).collect())
}

/// 打印用：给不可见字符加引号。
fn show(ch: &char) -> String {
    if ch.is_whitespace() {
        format!("{ch:?}")
    } else {
        ch.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_to_end_generates_a_loadable_font() {
        let Some(path) = std::env::var_os("ECSUI_TOOL_TEST_FONT") else {
            std::println!("skipped: set ECSUI_TOOL_TEST_FONT to a .ttf/.otf to run this test");
            return;
        };
        let font = PathBuf::from(path);
        let out = std::env::temp_dir().join(format!("ecsui-tool-e2e-{}.mirx", std::process::id()));
        run_font(&font, &[], &out, 16, 0, &["Ag1".to_string()], &[]).expect("generate font");
        let bytes = std::fs::read(&out).expect("output written");
        let _ = std::fs::remove_file(&out);

        let face = ecsui::render::font::Font::from_ecsx_owned(
            "e2e",
            16,
            bytes,
            &ecsx::reader::PayloadLimits::HOST,
        )
        .expect("generated font loads");
        let glyph = face.provider.map_char('1').expect("digit mapped");
        let raster = face.provider.raster(glyph, 16, 16).expect("glyph raster");
        assert!(
            raster.surface.samples().iter().any(|sample| *sample != 0),
            "generated glyph carries ink"
        );
    }

    #[test]
    fn printable_ascii_is_always_requested() {
        let chars = collect_chars(&[], &["中文".to_string()], &[]).unwrap();
        assert!(chars.contains(&'A'));
        assert!(chars.contains(&'~'));
        assert!(chars.contains(&'中'));
        assert!(!chars.iter().any(|ch| ch.is_control()));
    }

    #[test]
    fn missing_font_path_is_an_error() {
        let out = std::env::temp_dir().join("ecsui-tool-missing.mirx");
        let err = run_font(
            &PathBuf::from("/nonexistent/font.ttf"),
            &[],
            &out,
            16,
            0,
            &[],
            &[],
        )
        .unwrap_err();
        assert!(err.contains("nonexistent"), "error names the path: {err}");
        assert!(!out.exists());
    }
}
