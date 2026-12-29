//! `palette` 子命令：颜色列表 → MIRX PALETTE。

use std::path::Path;

use ecsx::palette::Palette;
use ecsx::types::Color;

use crate::{output, parse};

/// 读取十六进制颜色列表或 GIMP `.gpl`，生成 `.mirx` 调色板。
pub fn run(input: &Path, out: &Path) -> Result<(), String> {
    let text =
        std::fs::read_to_string(input).map_err(|error| format!("{}: {error}", input.display()))?;
    let colors = parse_palette(&text).map_err(|error| format!("{}: {error}", input.display()))?;
    let palette = Palette::from_colors(colors);
    let mut document = output::new_document();
    let id = document
        .push_palette_with_flags(&palette, output::FLAGS)
        .map_err(|error| format!("push palette: {error:?}"))?;
    document
        .set_primary(id)
        .map_err(|error| format!("set primary: {error:?}"))?;
    let bytes = output::write_document(&document, out)?;
    println!(
        "{} colors → {} ({bytes} bytes)",
        palette.colors.len(),
        out.display()
    );
    Ok(())
}

fn parse_palette(text: &str) -> Result<Vec<Color>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let first = lines
        .iter()
        .map(|line| line.trim())
        .find(|line| !line.is_empty());
    if first == Some("GIMP Palette") {
        return parse_gpl(&lines);
    }
    parse_hex_list(&lines)
}

fn parse_gpl(lines: &[&str]) -> Result<Vec<Color>, String> {
    let mut colors = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "GIMP Palette" || line.starts_with("Name:") || line.starts_with("Columns:") {
            continue;
        }
        let mut parts = line.split_whitespace();
        let r = parts
            .next()
            .ok_or_else(|| format!("line {}: missing red", index + 1))?;
        let g = parts
            .next()
            .ok_or_else(|| format!("line {}: missing green", index + 1))?;
        let b = parts
            .next()
            .ok_or_else(|| format!("line {}: missing blue", index + 1))?;
        let channel = |value: &str| -> Result<u8, String> {
            value
                .parse::<u8>()
                .map_err(|_| format!("line {}: invalid channel `{value}`", index + 1))
        };
        colors.push(Color::rgb(channel(r)?, channel(g)?, channel(b)?));
    }
    if colors.is_empty() {
        return Err("palette contains no colors".into());
    }
    Ok(colors)
}

fn parse_hex_list(lines: &[&str]) -> Result<Vec<Color>, String> {
    let mut colors = Vec::new();
    for (index, raw) in lines.iter().enumerate() {
        let line = raw.split("//").next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('#') {
            match parse::parse_color(line) {
                Ok(color) => {
                    colors.push(color);
                    continue;
                }
                Err(_) => {
                    // 以 `#` 开头但不是合法颜色的行按注释处理。
                    continue;
                }
            }
        }
        let color =
            parse::parse_color(line).map_err(|error| format!("line {}: {error}", index + 1))?;
        colors.push(color);
    }
    if colors.is_empty() {
        return Err("palette contains no colors".into());
    }
    Ok(colors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_gpl_palettes() {
        let hex = parse_palette("#ff0000\n#00ff0080\n; comment\n// tail\n").unwrap();
        assert_eq!(
            hex,
            [Color::rgba(255, 0, 0, 255), Color::rgba(0, 255, 0, 128)]
        );

        let gpl = parse_palette(
            "GIMP Palette\nName: test\nColumns: 2\n# comment\n255 0 0\n0 0 255 blue\n",
        )
        .unwrap();
        assert_eq!(gpl, [Color::rgb(255, 0, 0), Color::rgb(0, 0, 255)]);
    }

    #[test]
    fn writes_palette_chunk() {
        let dir = std::env::temp_dir();
        let src = dir.join(format!("ecsui-tool-pal-{}.txt", std::process::id()));
        let out = dir.join(format!("ecsui-tool-pal-{}.mirx", std::process::id()));
        std::fs::write(&src, "#112233\n#445566cc\n").unwrap();
        run(&src, &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&out);
        let document = ecsx::Document::open(&bytes).unwrap();
        let palette = document.chunks().next().unwrap().palette().unwrap();
        assert_eq!(palette.len(), 2);
    }
}
