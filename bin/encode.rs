//! 把栅格化结果组装成 `.mirx` 字体文件。

use ecsx::ChunkFlags;
use ecsx::document::{Document, EncodeOptions};
use ecsx::font::{
    CmapEntry, Font, FontAdvanceSource, FontAsset, FontFace, FontRepresentation, GlyphId, GlyphMap,
    GlyphSurfaceAsset, RasterMetrics, RawGlyphs, RepresentationAsset,
};
use ecsx::image::SampleLayout;
use ecsx::reader::PayloadLimits;
use ecsx::types::Fixed;
use ttf_parser::Face as TtfFace;

use crate::raster::{Rasterized, rasterize};

/// 一个待写入字体的字符。
pub struct Glyph {
    pub ch: char,
    pub raster: Rasterized,
}

/// 字体度量，取自源字体并按工具有效性换算。
pub struct Metrics {
    pub units_per_em: u16,
    pub ascender: i16,
    pub descender: i16,
    pub line_gap: i16,
}

impl Metrics {
    pub fn of(face: &TtfFace<'_>) -> Self {
        Self {
            units_per_em: face.units_per_em(),
            ascender: face.ascender(),
            descender: face.descender(),
            line_gap: face.line_gap(),
        }
    }
}

/// 按码点顺序栅格化 `chars`：返回字形、源字体缺字、有字形但取不到轮廓的字。
pub fn rasterize_all(
    face: &TtfFace<'_>,
    chars: &[char],
    ppem: u16,
) -> (Vec<Glyph>, Vec<char>, Vec<char>) {
    let mut glyphs = Vec::with_capacity(chars.len());
    let mut missing = Vec::new();
    let mut blank = Vec::new();
    for &ch in chars {
        let Some(id) = face.glyph_index(ch) else {
            missing.push(ch);
            continue;
        };
        let advance = face.glyph_hor_advance(id).unwrap_or(0);
        let raster = match rasterize(face, id, ppem) {
            Some(raster) => raster,
            None => {
                if !ch.is_whitespace() {
                    blank.push(ch);
                }
                crate::raster::empty(advance)
            }
        };
        glyphs.push(Glyph { ch, raster });
    }
    (glyphs, missing, blank)
}

/// 源字体的轮廓取不到时（CFF2 可变字体），生成出来的字体只有步进没有像素。
pub fn has_outlines(glyphs: &[Glyph]) -> bool {
    glyphs.iter().any(|glyph| glyph.raster.width > 0)
}

/// 写出 `.mirx` 字体文件，返回文件字节数。
pub fn write_font(
    glyphs: &[Glyph],
    metrics: &Metrics,
    ppem: u16,
    out: &std::path::Path,
) -> Result<usize, String> {
    if glyphs.is_empty() {
        return Err("no glyphs to write".into());
    }
    // GlyphMajor 布局要求所有字形共用同一格；取最大尺寸，窄字形右侧留空。
    let cell_w = glyphs
        .iter()
        .map(|g| g.raster.width)
        .max()
        .unwrap_or(1)
        .max(1);
    let cell_h = glyphs
        .iter()
        .map(|g| g.raster.height)
        .max()
        .unwrap_or(1)
        .max(1);
    let count = glyphs.len();

    let mut data = vec![0u8; (cell_w * cell_h) as usize * count];
    for (index, glyph) in glyphs.iter().enumerate() {
        let raster = &glyph.raster;
        for row in 0..raster.height {
            let src = (row * raster.width) as usize;
            let dst = (index as u32 * cell_h + row) * cell_w;
            data[dst as usize..dst as usize + raster.width as usize]
                .copy_from_slice(&raster.samples[src..src + raster.width as usize]);
        }
    }

    let map =
        GlyphMap::cells(cell_w, cell_h, count).map_err(|error| format!("glyph map: {error:?}"))?;
    let raw = RawGlyphs::builder(map, SampleLayout::A8)
        .build(&data)
        .map_err(|error| format!("glyph storage: {error:?}"))?;
    let surfaces = [GlyphSurfaceAsset::raw(raw)];

    let cmap: Vec<CmapEntry> = glyphs
        .iter()
        .enumerate()
        .map(|(index, glyph)| CmapEntry::new(glyph.ch, GlyphId::new(index as u16)))
        .collect();
    let advances: Vec<Fixed> = glyphs
        .iter()
        .map(|glyph| Fixed::from_int(i32::from(glyph.raster.advance)))
        .collect();

    let face = FontFace::new(
        metrics.units_per_em,
        GlyphId::NOTDEF,
        count as u16,
        Fixed::from_int(i32::from(metrics.ascender)),
        Fixed::from_int(i32::from(metrics.descender)),
        Fixed::from_int(i32::from(metrics.line_gap)),
    )
    .map_err(|error| format!("face header: {error:?}"))?;

    let decoded = (cell_w * cell_h) * count as u32;
    let coverage = FontRepresentation::coverage(8, ppem, decoded)
        .map_err(|error| format!("representation: {error:?}"))?;
    let representations = [RepresentationAsset::new(coverage, 0)];
    let raster_metrics: Vec<RasterMetrics> = glyphs
        .iter()
        .map(|glyph| {
            RasterMetrics::new(
                Fixed::from_int(glyph.raster.left),
                Fixed::from_int(glyph.raster.top),
            )
        })
        .collect();

    let asset = FontAsset::new(face, &cmap, FontAdvanceSource::Advances(&advances)).with_rasters(
        &representations,
        &raster_metrics,
        &surfaces,
    );
    let font = Font::from_asset(asset, &PayloadLimits::HOST)
        .map_err(|error| format!("assemble font: {error:?}"))?;

    let mut document = Document::new();
    document
        .push_font_with_flags(&font, ChunkFlags::CRITICAL)
        .map_err(|error| format!("push chunk: {error:?}"))?;
    let bytes = document
        .encode(&EncodeOptions::new())
        .map_err(|error| format!("encode document: {error:?}"))?;

    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    std::fs::write(out, &bytes).map_err(|error| format!("{}: {error}", out.display()))?;
    Ok(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecsui::render::font::FontProvider;
    use ecsui::render::font::ecsx::EcsxFontProvider;

    const METRICS: Metrics = Metrics {
        units_per_em: 1000,
        ascender: 750,
        descender: -250,
        line_gap: 0,
    };

    fn glyph(
        ch: char,
        samples: Vec<u8>,
        width: u32,
        height: u32,
        left: i32,
        top: i32,
        advance: u16,
    ) -> Glyph {
        Glyph {
            ch,
            raster: Rasterized {
                advance,
                width,
                height,
                left,
                top,
                samples,
            },
        }
    }

    fn temp_path(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "ecsui-tool-{tag}-{}-{:?}.mirx",
            std::process::id(),
            std::thread::current().id()
        ))
    }

    #[test]
    fn written_font_round_trips_glyphs_and_placement() {
        let glyphs = [
            glyph('A', vec![255, 128, 64, 255], 2, 2, 1, 3, 600),
            glyph('B', Vec::new(), 0, 0, 0, 0, 500),
        ];
        let path = temp_path("roundtrip");
        write_font(&glyphs, &METRICS, 16, &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        let face =
            EcsxFontProvider::from_ecsx(Box::leak(bytes.into_boxed_slice()), &PayloadLimits::HOST)
                .expect("generated font must parse");
        let a = face.map_char('A').expect("A mapped");
        assert!(
            face.map_char('B').is_some(),
            "empty glyph keeps its identity"
        );

        let raster = face.raster(a, 16, 16).expect("A raster");
        assert_eq!((raster.surface.width(), raster.surface.height()), (2, 2));
        assert_eq!(&raster.surface.samples()[..4], &[255, 128, 64, 255]);
        assert_eq!(
            raster.offset_x,
            ecsui::types::Fixed::from(Fixed::from_int(1))
        );
        assert_eq!(
            raster.offset_y,
            ecsui::types::Fixed::from(Fixed::from_int(3))
        );
        assert!(face.glyph_advance(a, 16).is_some());
    }

    #[test]
    fn empty_glyph_set_is_rejected() {
        let path = temp_path("empty");
        assert!(write_font(&[], &METRICS, 16, &path).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn has_outlines_flags_fonts_without_pixels() {
        let blank = [glyph('A', Vec::new(), 0, 0, 0, 0, 500)];
        assert!(!has_outlines(&blank));
        let inked = [glyph('A', vec![7], 1, 1, 0, 0, 500)];
        assert!(has_outlines(&inked));
    }

    #[test]
    fn zero_ppem_is_rejected() {
        let glyphs = [glyph('A', vec![1], 1, 1, 0, 0, 500)];
        let path = temp_path("zero-ppem");
        assert!(write_font(&glyphs, &METRICS, 0, &path).is_err());
        assert!(!path.exists());
    }
}
