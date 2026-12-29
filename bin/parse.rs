//! 文本输入解析辅助：颜色、定点数与十六进制字节。

use ecsx::types::{Color, Fixed};

/// 解析十进制/十六进制 `u8`（允许 `0x` 前缀）。
pub fn parse_u8(text: &str) -> Result<u8, String> {
    let text = text.trim();
    let value = if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        u16::from_str_radix(hex, 16).map_err(|_| format!("invalid integer `{text}`"))?
    } else {
        text.parse::<u16>()
            .map_err(|_| format!("invalid integer `{text}`"))?
    };
    if value > u16::from(u8::MAX) {
        return Err(format!("integer out of range: `{text}`"));
    }
    Ok(value as u8)
}

/// 解析浮点数。
pub fn parse_f64(text: &str) -> Result<f64, String> {
    let value = text
        .trim()
        .parse::<f64>()
        .map_err(|_| format!("invalid number `{}`", text.trim()))?;
    if !value.is_finite() {
        return Err(format!("non-finite number `{}`", text.trim()));
    }
    Ok(value)
}

/// 解析可带 `px` 后缀的长度。
pub fn parse_length(text: &str) -> Result<f64, String> {
    let trimmed = text.trim();
    parse_f64(trimmed.strip_suffix("px").unwrap_or(trimmed))
}

/// 把浮点像素坐标转成 Q24.8 定点数。
pub fn fixed_from_f64(value: f64) -> Result<Fixed, String> {
    let raw = (value * 256.0).round();
    if !raw.is_finite() || raw < i32::MIN as f64 || raw > i32::MAX as f64 {
        return Err(format!("fixed-point value out of range: {value}"));
    }
    Ok(Fixed::from_ratio(raw as i32, 256))
}

/// 解析十六进制字节：按空白/逗号分隔，支持每段的 `0x` 前缀。
pub fn parse_hex_bytes(text: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    for token in text.split(|c: char| c.is_whitespace() || c == ',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let token = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
            .unwrap_or(token);
        if token.is_empty() || token.len() % 2 != 0 {
            return Err(format!("invalid hex byte sequence `{token}`"));
        }
        let digits = token.as_bytes();
        for pair in digits.as_chunks::<2>().0 {
            let pair =
                core::str::from_utf8(pair).map_err(|_| "invalid hex byte sequence".to_string())?;
            let byte =
                u8::from_str_radix(pair, 16).map_err(|_| format!("invalid hex byte `{pair}`"))?;
            bytes.push(byte);
        }
    }
    Ok(bytes)
}

/// 解析 `#RGB`、`#RGBA`、`#RRGGBB`、`#RRGGBBAA`、`rgb()`、`rgba()` 与常见颜色名。
pub fn parse_color(text: &str) -> Result<Color, String> {
    let trimmed = text.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        return parse_hex_color(hex);
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("rgba(")
        .and_then(|v| v.strip_suffix(')'))
    {
        let parts: Vec<&str> = rest
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() != 4 {
            return Err(format!("invalid rgba() color `{trimmed}`"));
        }
        let r = parse_channel(parts[0])?;
        let g = parse_channel(parts[1])?;
        let b = parse_channel(parts[2])?;
        let a = parse_alpha(parts[3])?;
        return Ok(Color::rgba(r, g, b, a));
    }
    if let Some(rest) = lower.strip_prefix("rgb(").and_then(|v| v.strip_suffix(')')) {
        let parts: Vec<&str> = rest
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() != 3 {
            return Err(format!("invalid rgb() color `{trimmed}`"));
        }
        return Ok(Color::rgb(
            parse_channel(parts[0])?,
            parse_channel(parts[1])?,
            parse_channel(parts[2])?,
        ));
    }
    named_color(&lower).ok_or_else(|| format!("unknown color `{trimmed}`"))
}

fn parse_hex_color(hex: &str) -> Result<Color, String> {
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("invalid hex color `#{hex}`"));
    }
    let nibble = |b: u8| -> u8 { (b as char).to_digit(16).unwrap() as u8 };
    let bytes = hex.as_bytes();
    match bytes.len() {
        3 => Ok(Color::rgb(
            nibble(bytes[0]) * 17,
            nibble(bytes[1]) * 17,
            nibble(bytes[2]) * 17,
        )),
        4 => Ok(Color::rgba(
            nibble(bytes[0]) * 17,
            nibble(bytes[1]) * 17,
            nibble(bytes[2]) * 17,
            nibble(bytes[3]) * 17,
        )),
        6 | 8 => {
            let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
            let a = if bytes.len() == 8 { channel(6) } else { 255 };
            Ok(Color::rgba(channel(0), channel(2), channel(4), a))
        }
        _ => Err(format!("invalid hex color `#{hex}`")),
    }
}

fn parse_channel(text: &str) -> Result<u8, String> {
    let value = parse_f64(text)?;
    Ok(value.round().clamp(0.0, 255.0) as u8)
}

fn parse_alpha(text: &str) -> Result<u8, String> {
    let value = parse_f64(text)?;
    let scaled = if value <= 1.0 { value * 255.0 } else { value };
    Ok(scaled.round().clamp(0.0, 255.0) as u8)
}

fn named_color(name: &str) -> Option<Color> {
    Some(match name {
        "black" => Color::rgb(0, 0, 0),
        "white" => Color::rgb(255, 255, 255),
        "red" => Color::rgb(255, 0, 0),
        "green" => Color::rgb(0, 128, 0),
        "lime" => Color::rgb(0, 255, 0),
        "blue" => Color::rgb(0, 0, 255),
        "yellow" => Color::rgb(255, 255, 0),
        "cyan" | "aqua" => Color::rgb(0, 255, 255),
        "magenta" | "fuchsia" => Color::rgb(255, 0, 255),
        "gray" | "grey" => Color::rgb(128, 128, 128),
        "silver" => Color::rgb(192, 192, 192),
        "maroon" => Color::rgb(128, 0, 0),
        "olive" => Color::rgb(128, 128, 0),
        "purple" => Color::rgb(128, 0, 128),
        "teal" => Color::rgb(0, 128, 128),
        "navy" => Color::rgb(0, 0, 128),
        "orange" => Color::rgb(255, 165, 0),
        "transparent" => Color::rgba(0, 0, 0, 0),
        _ => return None,
    })
}
