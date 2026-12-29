//! ecsui 资源工具：把各类源资产转换为 `.mirx`。
//!
//! 每个 MIRX 负载类型对应一个子命令：
//!
//! ```text
//! ecsui-tool font    <字体.ttf> [扫描路径...] --out <out.mirx> --ppem 16
//! ecsui-tool image   <图片.png> --out <out.mirx> [--format rgba8888] [--flat]
//! ecsui-tool vector  <场景.svg> --out <out.mirx>
//! ecsui-tool meta    <清单.txt> --out <out.mirx>
//! ecsui-tool palette <颜色.txt> --out <out.mirx>
//! ecsui-tool frames  <帧1.png> [帧2.png ...] --out <out.mirx> --duration-ms 40
//! ecsui-tool module  <模块.mrvm> --out <out.mirx>
//! ```
//!
//! `font` 的字符集默认包含可打印 ASCII（0x20..=0x7E），其余字符从目录里的 `.rs` 文件
//! （字符串与字符字面量，注释不算）、`--text` 文本文件和 `--chars` 命令行补齐。
//! 源字体缺字会列出来但不入表。

mod encode;
mod frames;
mod image;
mod meta;
mod module;
mod output;
mod palette;
mod parse;
mod raster;
mod scan;
mod vector;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// 缺字报告最多列几个。
const LOST_PREVIEW: usize = 40;

#[derive(Parser)]
#[command(about = "ecsui resources: convert source assets into .mirx files")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Convert a TTF/OTF font into a `.mirx` FONT asset
    Font {
        /// Source font: .ttf / .otf / .ttc
        font: PathBuf,
        /// Directories or .rs files to scan for characters (optional)
        paths: Vec<PathBuf>,
        /// Output file
        #[arg(short, long)]
        out: PathBuf,
        /// Design size in pixels per em (ppem)
        #[arg(long, default_value_t = 16)]
        ppem: u16,
        /// Face index for .ttc collections
        #[arg(long, default_value_t = 0)]
        face_index: u32,
        /// Additional characters to include
        #[arg(long)]
        chars: Vec<String>,
        /// Plain-text files whose characters are all included
        #[arg(long)]
        text: Vec<PathBuf>,
    },
    /// Convert a PNG image into a `.mirx` IMAGE asset
    Image {
        /// Source PNG file
        input: PathBuf,
        /// Output file
        #[arg(short, long)]
        out: PathBuf,
        /// Output pixel format
        #[arg(long, value_enum, default_value = "rgba8888")]
        format: image::ImageFormat,
        /// Write a FLAT single-image layout instead of CHUNK
        #[arg(long)]
        flat: bool,
    },
    /// Convert an SVG scene into a `.mirx` VECTOR asset
    Vector {
        /// Source SVG file
        input: PathBuf,
        /// Output file
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Convert a `key = value` manifest into a `.mirx` META asset
    Meta {
        /// Source manifest file
        input: PathBuf,
        /// Output file
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Convert a hex color list or GIMP palette into a `.mirx` PALETTE asset
    Palette {
        /// Source color list file
        input: PathBuf,
        /// Output file
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Convert a PNG sequence into a `.mirx` FRAMES asset
    Frames {
        /// PNG frames in playback order
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Output file
        #[arg(short, long)]
        out: PathBuf,
        /// Default duration per frame in milliseconds
        #[arg(long, default_value_t = 40)]
        duration_ms: u32,
        /// Maximum consecutive delta frames
        #[arg(long, default_value_t = 0)]
        max_delta_frames: u16,
    },
    /// Wrap an MRVM bytecode module into a `.mirx` MODULE asset
    Module {
        /// Source MRVM module payload
        input: PathBuf,
        /// Output file
        #[arg(short, long)]
        out: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match &cli.command {
        Command::Font {
            font,
            paths,
            out,
            ppem,
            face_index,
            chars,
            text,
        } => run_font(font, paths, out, *ppem, *face_index, chars, text),
        Command::Image {
            input,
            out,
            format,
            flat,
        } => image::run(input, out, *format, *flat),
        Command::Vector { input, out } => vector::run(input, out),
        Command::Meta { input, out } => meta::run(input, out),
        Command::Palette { input, out } => palette::run(input, out),
        Command::Frames {
            inputs,
            out,
            duration_ms,
            max_delta_frames,
        } => frames::run(inputs, out, *duration_ms, *max_delta_frames),
        Command::Module { input, out } => module::run(input, out),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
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
