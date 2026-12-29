//! `frames` 子命令：PNG 序列 → MIRX FRAMES。

use std::path::{Path, PathBuf};

use ecsx::frames::{FrameSequence, FramesEncoder};
use ecsx::image::{ColorDescription, SampleLayout, SurfaceDescriptor};

use crate::{image, output};

/// 把等尺寸 PNG 序列编码成一个 FRAMES 分块。
pub fn run(
    inputs: &[PathBuf],
    out: &Path,
    duration_ms: u32,
    max_delta_frames: u16,
) -> Result<(), String> {
    if inputs.is_empty() {
        return Err("frames requires at least one PNG input".into());
    }
    if duration_ms == 0 {
        return Err("--duration-ms must be > 0".into());
    }
    let frames = inputs
        .iter()
        .map(|path| image::decode_png(path))
        .collect::<Result<Vec<_>, _>>()?;
    let width = frames[0].width;
    let height = frames[0].height;
    for frame in &frames {
        if frame.width != width || frame.height != height {
            return Err(format!(
                "all frames must share dimensions ({}×{}, got {}×{})",
                width, height, frame.width, frame.height
            ));
        }
    }
    if u32::try_from(frames.len()).is_err() {
        return Err("too many frames".into());
    }
    let surface = SurfaceDescriptor::new(
        width,
        height,
        SampleLayout::RGBA8888,
        ColorDescription::SRGB,
    )
    .map_err(|error| format!("surface descriptor: {error:?}"))?;
    let mut sequence = FrameSequence::new(frames.len() as u32, 1_000, duration_ms)
        .map_err(|error| format!("frame sequence: {error:?}"))?;
    if max_delta_frames > 0 {
        sequence = sequence
            .with_max_delta_frames(max_delta_frames)
            .map_err(|error| format!("max delta frames: {error:?}"))?;
    }
    let mut encoder = FramesEncoder::new(sequence, surface)
        .map_err(|error| format!("frames encoder: {error:?}"))?;
    for (index, frame) in frames.iter().enumerate() {
        encoder
            .push(&frame.pixels)
            .map_err(|error| format!("frame {index}: {error:?}"))?;
    }
    let encoded = encoder
        .finish()
        .map_err(|error| format!("finish frames: {error:?}"))?;
    let mut document = output::new_document();
    let id = document
        .push_frames_with_flags(encoded, output::FLAGS)
        .map_err(|error| format!("push frames: {error:?}"))?;
    document
        .set_primary(id)
        .map_err(|error| format!("set primary: {error:?}"))?;
    let written = output::write_document(&document, out)?;
    println!(
        "{} frames {}×{} → {} ({written} bytes)",
        frames.len(),
        width,
        height,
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

    #[test]
    fn encodes_two_frames() {
        let dir = std::env::temp_dir();
        let first = dir.join(format!("ecsui-tool-f0-{}.png", std::process::id()));
        let second = dir.join(format!("ecsui-tool-f1-{}.png", std::process::id()));
        let out = dir.join(format!("ecsui-tool-frames-{}.mirx", std::process::id()));
        std::fs::write(&first, encode_png(&[255, 0, 0, 255, 0, 0, 0, 255], 2, 1)).unwrap();
        std::fs::write(&second, encode_png(&[0, 255, 0, 255, 0, 0, 0, 255], 2, 1)).unwrap();
        run(&[first.clone(), second.clone()], &out, 40, 0).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
        let _ = std::fs::remove_file(&out);
        let document = ecsx::Document::open(&bytes).unwrap();
        let chunk = document.chunks().next().unwrap();
        let frames = chunk.frames().unwrap();
        assert_eq!(frames.sequence().frame_count(), 2);
    }
}
