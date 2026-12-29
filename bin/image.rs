//! `image` 子命令：PNG → MIRX IMAGE。

use std::borrow::Cow;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use clap::ValueEnum;
use ecsx::document::Document;
use ecsx::image::{ColorFormat, ImageAsset};
use ecsx::reader::PayloadLimits;

use crate::output;

/// 输出像素格式。
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ImageFormat {
    Rgba8888,
    Rgb888,
    Rgb565,
    A8,
    L8,
}

impl ImageFormat {
    fn color_format(self) -> ColorFormat {
        match self {
            Self::Rgba8888 => ColorFormat::RGBA8888,
            Self::Rgb888 => ColorFormat::RGB888,
            Self::Rgb565 => ColorFormat::RGB565,
            Self::A8 => ColorFormat::A8,
            Self::L8 => ColorFormat::L8,
        }
    }
}

/// 解码后的 RGBA8888 图像。
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// 读取 PNG 并统一展开为 8 位 RGBA。
pub fn decode_png(path: &Path) -> Result<RgbaImage, String> {
    let file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| format!("{}: image is too large", path.display()))?;
    let mut buffer = vec![0u8; size];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if info.bit_depth != png::BitDepth::Eight {
        return Err(format!(
            "{}: unsupported PNG bit depth {:?} after normalization",
            path.display(),
            info.bit_depth
        ));
    }
    let width = info.width;
    let height = info.height;
    let channels = info.color_type.samples();
    let line_size = info.line_size;
    let data = &buffer[..info.buffer_size()];
    let mut pixels = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for row in 0..height as usize {
        let start = row * line_size;
        let row_bytes = &data[start..start + width as usize * channels];
        for pixel in row_bytes.chunks_exact(channels) {
            let (r, g, b, a) = match info.color_type {
                png::ColorType::Grayscale => (pixel[0], pixel[0], pixel[0], 255),
                png::ColorType::GrayscaleAlpha => (pixel[0], pixel[0], pixel[0], pixel[1]),
                png::ColorType::Rgb => (pixel[0], pixel[1], pixel[2], 255),
                png::ColorType::Rgba => (pixel[0], pixel[1], pixel[2], pixel[3]),
                png::ColorType::Indexed => {
                    return Err(format!(
                        "{}: palette PNG was not expanded to RGB",
                        path.display()
                    ));
                }
            };
            pixels.extend_from_slice(&[r, g, b, a]);
        }
    }
    Ok(RgbaImage {
        width,
        height,
        pixels,
    })
}

fn convert_pixels(
    image: RgbaImage,
    format: ImageFormat,
) -> Result<(ColorFormat, u32, Vec<u8>), String> {
    let color_format = format.color_format();
    let stride = color_format
        .minimum_stride(image.width)
        .ok_or_else(|| "image stride overflow".to_string())?;
    let data = match format {
        ImageFormat::Rgba8888 => image.pixels,
        ImageFormat::Rgb888 => {
            let mut out = Vec::with_capacity(image.width as usize * image.height as usize * 3);
            for px in image.pixels.as_chunks::<4>().0 {
                out.extend_from_slice(&px[..3]);
            }
            out
        }
        ImageFormat::Rgb565 => {
            let mut out = Vec::with_capacity(image.width as usize * image.height as usize * 2);
            for px in image.pixels.as_chunks::<4>().0 {
                let r = (px[0] as u16 >> 3) << 11;
                let g = (px[1] as u16 >> 2) << 5;
                let b = px[2] as u16 >> 3;
                out.extend_from_slice(&(r | g | b).to_le_bytes());
            }
            out
        }
        ImageFormat::A8 => image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| px[3])
            .collect(),
        ImageFormat::L8 => image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| {
                ((u32::from(px[0]) * 2126
                    + u32::from(px[1]) * 7152
                    + u32::from(px[2]) * 722
                    + 5000)
                    / 10000) as u8
            })
            .collect(),
    };
    Ok((color_format, stride, data))
}

/// 把 PNG 转成 `.mirx` 文件，返回写入字节数。
pub fn run(input: &Path, out: &Path, format: ImageFormat, flat: bool) -> Result<(), String> {
    let image = decode_png(input)?;
    let (width, height) = (image.width, image.height);
    let (color_format, stride, data) = convert_pixels(image, format)?;
    let asset = ImageAsset::new(width, height, color_format, stride, Cow::Owned(data));
    let bytes = if flat {
        let document = Document::new_flat_with_limits(asset, PayloadLimits::HOST)
            .map_err(|error| format!("build flat document: {error:?}"))?;
        output::write_document(&document, out)?
    } else {
        let mut document = output::new_document();
        let id = document
            .push_image_with_flags(&asset, output::FLAGS)
            .map_err(|error| format!("push image: {error:?}"))?;
        document
            .set_primary(id)
            .map_err(|error| format!("set primary: {error:?}"))?;
        output::write_document(&document, out)?
    };
    println!(
        "{width}×{height} {:?} image → {} ({bytes} bytes)",
        format,
        out.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_png(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(pixels).unwrap();
        }
        out
    }

    fn temp_path(tag: &str, ext: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "ecsui-tool-{tag}-{}-{:?}.{ext}",
            std::process::id(),
            std::thread::current().id()
        ))
    }

    #[test]
    fn png_round_trips_as_rgba_image_in_mirx() {
        let src = temp_path("image-src", "png");
        let out = temp_path("image-out", "mirx");
        let pixels = [
            255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 255, 10, 20, 30, 0,
        ];
        std::fs::write(&src, encode_png(&pixels, 2, 2)).unwrap();
        run(&src, &out, ImageFormat::Rgba8888, false).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&out);

        let document = Document::open(&bytes).unwrap();
        let chunk = document.chunks().next().unwrap();
        let image = chunk.image().unwrap();
        let raw = image.raw().unwrap();
        assert_eq!(raw.surface().width(), 2);
        assert_eq!(raw.surface().height(), 2);
        assert_eq!(raw.plane(0).unwrap().bytes(), &pixels);
    }

    #[test]
    fn rgb565_and_flat_layout_are_supported() {
        let src = temp_path("image-565-src", "png");
        let out = temp_path("image-565-out", "mirx");
        let pixels = [255, 0, 0, 255, 0, 255, 0, 255];
        std::fs::write(&src, encode_png(&pixels, 2, 1)).unwrap();
        run(&src, &out, ImageFormat::Rgb565, true).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&out);
        let reader = ecsx::Reader::open(&bytes).unwrap();
        assert_eq!(reader.layout(), ecsx::Layout::Flat);
    }
}
