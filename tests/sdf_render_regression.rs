//! Pixel-buffer regression gates for bitmap and SDF text rendering.

use ecsui::prelude::*;
use ecsui::render::font::{Font, FontManager, FontToken};
use ecsui::render::sw::SwRenderer;
use ecsui::render::texture::ColorFormat;
use ecsui::surface::FramebufferAccess;
use ecsui::surface::framebuf::FramebufSurface;
use ecsui::types::Viewport;
use ecsui::ui::render_system;

const UI_FONT_BYTES: &[u8] = include_bytes!("../assets/misans_ui.mirx");

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn render_text(text: &str, font_token: FontToken, size: Option<u16>) -> Vec<u8> {
    let text: String = text.into();
    let width: u16 = 240;
    let height = size.map_or(48, |value| value.saturating_mul(2).max(48));
    let backend = FramebufSurface::with_format(width, height, ColorFormat::RGBA8888, |_, _| {});
    let mut app = App::new(backend);
    app.with_default_widgets().with_default_systems();

    if let Some(size) = size {
        let font = Font::from_ecsx(
            "MiSans-Regular",
            size,
            UI_FONT_BYTES,
            &ecsx::reader::PayloadLimits::HOST,
        )
        .expect("parse font");
        app.world
            .resource::<FontManager>()
            .expect("FontManager")
            .add_static(FontToken::Heading, font);
    }

    let root = app
        .spawn_root()
        .bg_color(Color::rgb(20, 20, 30))
        .layout(LayoutStyle {
            direction: FlexDirection::Column,
            width: Dimension::px(width as i32),
            height: Dimension::px(height as i32),
            padding: Padding::all(Dimension::px(8)),
            justify: JustifyContent::Center,
            ..Default::default()
        })
        .id();

    app.compose(root, |cx| {
        cx.mount(
            ecsui::ui::element::text(text)
                .font(font_token.clone())
                .text_color(Color::rgb(255, 220, 140)),
        );
    });

    let viewport = Viewport::new(width, height, Fixed::ONE);
    render_system::try_update_layout(&mut app.world, root, &viewport).unwrap();
    {
        let tex = app.backend.framebuffer();
        let mut renderer = SwRenderer::new(tex);
        renderer.viewport = viewport;
        render_system::render(&app.world, root, &viewport, &mut renderer).unwrap();
    }

    let tex = app.backend.framebuffer();
    tex.read_pixels().expect("read pixels").bytes().to_vec()
}

#[test]
fn embedded_font_hello_byte_hash_is_stable() {
    let pixels = render_text("Hello ecsui!", FontToken::Default, None);
    let hash = fnv1a64(&pixels);
    assert_eq!(pixels.len(), 240 * 48 * 4);
    assert_eq!(hash, 0xf818_b4f3_49f1_65a5, "Embedded font pixels changed",);
}

#[test]
fn real_font_size_matrix_byte_hashes_are_stable() {
    let hashes = [10, 12, 14, 18, 24, 36, 48, 96].map(|size| {
        let pixels = render_text("Ag", FontToken::Heading, Some(size));
        assert_eq!(
            pixels.len(),
            240 * usize::from(size.saturating_mul(2).max(48)) * 4
        );
        fnv1a64(&pixels)
    });
    assert_eq!(
        hashes,
        [
            0x7d5e_bbf6_60e0_eb8e,
            0xf995_7c1e_d1ed_7556,
            0xb5b6_74e6_a854_c85c,
            0x7bd1_6301_73d1_7677,
            0xf409_9bb3_6484_9342,
            0x427f_a81b_d214_9c8e,
            0x27bc_b921_cc3e_8f5c,
            0xbdda_e610_7b73_2143,
        ],
        "production UI font pixels drifted; inspect the size matrix before updating",
    );
}
