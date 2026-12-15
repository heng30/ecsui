//! 摄像头镜头光圈演示：左侧虹膜光圈随 Aperture 滑块开合，右侧是曝光/对焦面板。
//! 所有控件用绝对定位，保证无头截图里的点击坐标固定。

use std::rc::Rc;

use ecsui::app::App;
use ecsui::core::reactive::Signal;
use ecsui::ecs::{DeltaTimeMs, Entity};
use ecsui::input::event::gesture::GestureSelectors;
use ecsui::render::path::{Path, PathCmd};
use ecsui::types::{Color, Fixed, Point};
use ecsui::ui::UiScope;
use ecsui::ui::element::{image, slider, text, view};
use ecsui::ui::layout::Position;
use ecsui::ui::property::prop;
use ecsui::ui::widgets::{Image, Slider, image::ImageSource};

use crate::demo::{HEIGHT, Scene, WIDTH};
use crate::surface::SimSurface;

/// Aperture 滑块矩形：`(left, top, width, height)`，无头模式按它拖拽。
pub const APERTURE: (i32, i32, i32, i32) = (218, 78, 126, 10);
/// Focus 滑块矩形，无头模式按它拖拽。
pub const FOCUS: (i32, i32, i32, i32) = (218, 171, 126, 8);
/// 快门键矩形，无头模式按它点击。
pub const SHUTTER: (i32, i32, i32, i32) = (306, 190, 34, 34);
/// Video 标签矩形，无头模式按它切换模式。
pub const VIDEO_TAB: (i32, i32, i32, i32) = (262, 196, 38, 10);

// ------------------------------------------------------------------ 配色

const BG: Color = Color::rgb(20, 23, 28);
const CARD: Color = Color::rgb(30, 34, 41);
const CARD_EDGE: Color = Color::rgb(44, 49, 58);
const LABEL: Color = Color::rgb(139, 149, 165);
const DIM: Color = Color::rgb(125, 135, 149);
const TEXT: Color = Color::rgb(232, 235, 242);
const ACCENT: Color = Color::rgb(232, 84, 63);
const TRACK: Color = Color::rgb(51, 57, 68);

// ------------------------------------------------------------------ 镜头几何

const LENS_CX: f32 = 108.0;
const LENS_CY: f32 = 135.0;
/// 齿轮外圈半径。
const GEAR_R: f32 = 88.0;
/// 光圈叶片外缘半径。
const BLADE_R: f32 = 62.0;
const BLADES: usize = 7;

/// 由光圈开合比（0 = 全开，1 = 收到最小）算出孔径半径与叶片旋角。
fn aperture_shape(ratio: f32) -> (f32, f32) {
    let iris = 24.0 - 18.0 * ratio;
    let twist = 6.0 + 44.0 * ratio;
    (iris, twist)
}

/// 极坐标转直角坐标（角度制，屏幕 y 向下）。
fn polar(radius: f32, degrees: f32) -> Point {
    let angle = degrees.to_radians();
    Point {
        x: Fixed::from(LENS_CX + radius * angle.cos()),
        y: Fixed::from(LENS_CY + radius * angle.sin()),
    }
}

fn circle_into(cmds: &mut Vec<PathCmd>, radius: f32, steps: usize) {
    for step in 0..steps {
        let degrees = 360.0 * step as f32 / steps as f32;
        let point = polar(radius, degrees);
        if step == 0 {
            cmds.push(PathCmd::MoveTo(point));
        } else {
            cmds.push(PathCmd::LineTo(point));
        }
    }
    cmds.push(PathCmd::Close);
}

fn circle_path(radius: f32) -> Path {
    let mut cmds = Vec::with_capacity(50);
    circle_into(&mut cmds, radius, 48);
    Path::from_owned(cmds)
}

/// 同心圆环：外圆 + 内圆，靠 even-odd 填充规则挖空。
fn ring_path(outer: f32, inner: f32) -> Path {
    let mut cmds = Vec::with_capacity(2 * 48 + 2);
    circle_into(&mut cmds, outer, 48);
    circle_into(&mut cmds, inner, 48);
    Path::from_owned(cmds)
}

/// 齿轮外圈：每个齿由外圆与内圆交替的折线拼成。
fn gear_path(outer: f32, inner: f32, teeth: usize) -> Path {
    let mut cmds = Vec::with_capacity(teeth * 8 + 2);
    for tooth in 0..teeth {
        let base = 360.0 * tooth as f32 / teeth as f32;
        let step = 360.0 / teeth as f32;
        let points = [
            (outer, base),
            (outer, base + step * 0.45),
            (inner, base + step * 0.55),
            (inner, base + step * 0.95),
        ];
        for (index, (radius, degrees)) in points.into_iter().enumerate() {
            let point = polar(radius, degrees);
            if tooth == 0 && index == 0 {
                cmds.push(PathCmd::MoveTo(point));
            } else {
                cmds.push(PathCmd::LineTo(point));
            }
        }
    }
    cmds.push(PathCmd::Close);
    Path::from_owned(cmds)
}

/// 叶片之间留出的缝宽（角度）。
const BLADE_GAP: f32 = 1.2;

/// 7 片叶片：每片是从外缘切到孔径圆的四边形，外缘相对内缘旋开一点。
fn blade_path(ratio: f32) -> Path {
    let (iris, twist) = aperture_shape(ratio);
    let step = 360.0 / BLADES as f32;
    let mut cmds = Vec::with_capacity(BLADES * 5);
    for blade in 0..BLADES {
        let start = step * blade as f32 + BLADE_GAP;
        let end = start + step - BLADE_GAP * 2.0;
        let corners = [
            polar(BLADE_R, start),
            polar(BLADE_R, end),
            polar(iris, end + twist),
            polar(iris, start + twist),
        ];
        for (index, point) in corners.into_iter().enumerate() {
            if index == 0 {
                cmds.push(PathCmd::MoveTo(point));
            } else {
                cmds.push(PathCmd::LineTo(point));
            }
        }
        cmds.push(PathCmd::Close);
    }
    Path::from_owned(cmds)
}

/// 孔径多边形：叶片内缘围出来的正多边形。
fn iris_opening_path(ratio: f32) -> Path {
    let (iris, twist) = aperture_shape(ratio);
    let step = 360.0 / BLADES as f32;
    let mut cmds = Vec::with_capacity(BLADES + 1);
    for blade in 0..BLADES {
        let point = polar(iris, step * blade as f32 + twist);
        if blade == 0 {
            cmds.push(PathCmd::MoveTo(point));
        } else {
            cmds.push(PathCmd::LineTo(point));
        }
    }
    cmds.push(PathCmd::Close);
    Path::from_owned(cmds)
}

/// 顶部孔径指针：朝下的红色三角。
fn marker_path() -> Path {
    let top = LENS_CY - GEAR_R - 14.0;
    Path::from_owned(vec![
        PathCmd::MoveTo(Point {
            x: Fixed::from(LENS_CX),
            y: Fixed::from(top),
        }),
        PathCmd::LineTo(Point {
            x: Fixed::from(LENS_CX - 5.0),
            y: Fixed::from(top + 8.0),
        }),
        PathCmd::LineTo(Point {
            x: Fixed::from(LENS_CX + 5.0),
            y: Fixed::from(top + 8.0),
        }),
        PathCmd::Close,
    ])
}

/// 滑块值（f 数）映射到 0..1 的开合比。
fn aperture_ratio(value: Fixed) -> f32 {
    let ratio = (value - Fixed::from(1.4)) / (Fixed::from(16.0) - Fixed::from(1.4));
    ratio.clamp(Fixed::ZERO, Fixed::ONE).to_f32()
}

/// 焦点距离映射到 0..1 的锐度（越近越散）。
fn focus_sharpness(value: Fixed) -> f32 {
    let ratio = (value - Fixed::from(0.5)) / (Fixed::from(5.0) - Fixed::from(0.5));
    ratio.clamp(Fixed::ZERO, Fixed::ONE).to_f32()
}

/// 对焦读数：滑块右端表示手动无穷远。
fn focus_label(value: Fixed) -> String {
    let metres = value.to_f32();
    if metres >= 4.5 {
        String::from("mf")
    } else {
        format!("{metres:.1} m")
    }
}

/// 直方图柱：双峰分布，随曝光与对焦改变重心、宽度与高度。
fn histogram_path(exposure: f32, sharpness: f32) -> Path {
    const BARS: usize = 24;
    const LEFT: f32 = 218.0;
    const BOTTOM: f32 = 151.0;
    const WIDTH: f32 = 126.0;
    const HEIGHT: f32 = 36.0;
    let bar_w = WIDTH / BARS as f32;
    let mut cmds = Vec::with_capacity(BARS * 5);
    // 收光孔 → 整体变暗偏左；对焦模糊 → 峰变宽变平。
    let sigma = 0.006 + 0.030 * (1.0 - sharpness);
    let level = 1.0 - 0.35 * exposure;
    let shift = 0.06 - 0.16 * exposure;
    for bar in 0..BARS {
        let t = bar as f32 / (BARS - 1) as f32;
        let left_peak = (-(t - (0.28 + shift)).powi(2) / sigma).exp();
        let right_peak = (-(t - (0.72 + shift)).powi(2) / (sigma * 0.85)).exp() * 0.85;
        let height = (left_peak.max(right_peak) + 0.1).min(1.0) * HEIGHT * level;
        let x0 = LEFT + bar as f32 * bar_w;
        let x1 = x0 + bar_w * 0.66;
        let y0 = BOTTOM - height;
        for (index, (px, py)) in [(x0, BOTTOM), (x0, y0), (x1, y0), (x1, BOTTOM)]
            .into_iter()
            .enumerate()
        {
            let point = Point {
                x: Fixed::from(px),
                y: Fixed::from(py),
            };
            cmds.push(if index == 0 {
                PathCmd::MoveTo(point)
            } else {
                PathCmd::LineTo(point)
            });
        }
        cmds.push(PathCmd::Close);
    }
    Path::from_owned(cmds)
}

// ------------------------------------------------------------------ 界面

/// 挂一枚铺满画布的绝对定位矢量图层，返回该节点。
fn lens_image(cx: &mut UiScope<'_>, src: ImageSource, color: Color) -> Entity {
    let node = cx.mount(
        image(src.clone())
            .position(Position::Absolute)
            .left(0)
            .top(0)
            .width(WIDTH)
            .height(WIDTH),
    );
    cx.attach(node, Image::new(src).with_viewbox(WIDTH).with_color(color));
    node
}

/// 拍照闪光的剩余强度，由系统逐帧衰减。
struct ShutterFlash(Rc<Signal<u8>>);

#[ecsui::system]
fn decay_flash(flash: res!(ShutterFlash), dt: res!(optional DeltaTimeMs)) {
    let level = flash.0.get();
    if level == 0 {
        return;
    }
    let step = (dt.as_ref().map_or(16, |dt| dt.0) * 255 / 180).max(1) as u8;
    flash.0.set(level.saturating_sub(step));
}

/// 组装 Iris 演示页面，返回页面节点。
pub fn build(
    app: &mut App<SimSurface>,
    root: Entity,
    screen: Rc<Signal<Scene>>,
    scene: Scene,
) -> Entity {
    let back = screen.clone();
    let page = app.compose(root, move |cx| {
        cx.mount(
            view()
                .position(Position::Absolute)
                .left(0)
                .top(0)
                .width(WIDTH)
                .height(HEIGHT)
                .bg_color(BG)
                .bind_visible(move || screen.get() == scene),
        )
    });

    let aperture = Rc::new(Signal::new(Fixed::from(4.0)));
    let reads = aperture.clone();
    let writes = aperture.clone();
    let focus = Rc::new(Signal::new(Fixed::from(1.2)));
    let focus_reads = focus.clone();
    let focus_writes = focus.clone();
    let video = Rc::new(Signal::new(false));
    let video_reads = video.clone();
    let video_writes = video.clone();
    let flash = Rc::new(Signal::new(0_u8));
    let flash_reads = flash.clone();
    let flash_writes = flash.clone();
    let shots = Rc::new(Signal::new(1284_i32));
    let shots_reads = shots.clone();
    let shots_writes = shots.clone();

    app.world.insert_resource(ShutterFlash(flash));
    app.add_system(decay_flash::system());

    app.compose(page, move |cx| {
        // 状态行。
        cx.mount(crate::demo::back_button(back));
        cx.mount(
            text("Iris")
                .position(Position::Absolute)
                .left(58)
                .top(8)
                .font_size(9)
                .text_color(TEXT),
        );
        cx.mount(
            text("3lens")
                .position(Position::Absolute)
                .left(96)
                .top(9)
                .font_size(6)
                .text_color(DIM),
        );
        cx.mount(
            text("1/4")
                .position(Position::Absolute)
                .left(130)
                .top(9)
                .font_size(6)
                .text_color(DIM),
        );
        cx.mount(
            text("Connected")
                .position(Position::Absolute)
                .left(262)
                .top(9)
                .font_size(6)
                .text_color(TEXT),
        );
        cx.mount(
            text("RAW")
                .position(Position::Absolute)
                .left(322)
                .top(9)
                .font_size(6)
                .text_color(DIM),
        );

        // 左侧镜头卡片。
        cx.mount(
            view()
                .position(Position::Absolute)
                .left(10)
                .top(20)
                .width(196)
                .height(230)
                .bg_color(CARD)
                .border_color(CARD_EDGE)
                .border_width(1)
                .border_radius(6),
        );

        lens_image(
            cx,
            ImageSource::Vector(ring_path(GEAR_R, GEAR_R - 5.0)),
            Color::rgb(38, 42, 50),
        );
        lens_image(
            cx,
            ImageSource::Vector(gear_path(GEAR_R, GEAR_R - 8.0, 56)),
            Color::rgb(54, 59, 68),
        );
        lens_image(
            cx,
            ImageSource::Vector(ring_path(GEAR_R - 8.0, GEAR_R - 14.0)),
            Color::rgb(25, 28, 34),
        );
        lens_image(
            cx,
            ImageSource::Vector(ring_path(GEAR_R - 14.0, GEAR_R - 22.0)),
            Color::rgb(46, 51, 60),
        );
        lens_image(
            cx,
            ImageSource::Vector(circle_path(GEAR_R - 22.0)),
            Color::rgb(27, 31, 37),
        );
        lens_image(
            cx,
            ImageSource::Vector(ring_path(BLADE_R, BLADE_R - 3.0)),
            Color::rgb(22, 25, 30),
        );
        lens_image(cx, ImageSource::Vector(marker_path()), ACCENT);

        // 光圈叶片随滑块开合：src 绑定到 Aperture 信号，滑块一动就重算路径。
        let blades = lens_image(cx, ImageSource::default(), Color::rgb(62, 68, 79));
        let opening = lens_image(cx, ImageSource::default(), ACCENT);
        let blade_signal = reads.clone();
        let opening_signal = reads.clone();
        cx.bind_property::<prop::ImageSource>(blades, move || {
            ImageSource::Vector(blade_path(aperture_ratio(blade_signal.get())))
        });
        cx.bind_property::<prop::ImageSource>(opening, move || {
            ImageSource::Vector(iris_opening_path(aperture_ratio(opening_signal.get())))
        });

        // 右侧面板。
        cx.mount(
            view()
                .position(Position::Absolute)
                .left(210)
                .top(20)
                .width(140)
                .height(230)
                .bg_color(CARD)
                .border_color(CARD_EDGE)
                .border_width(1)
                .border_radius(6),
        );

        cx.mount(
            text("Exposure")
                .position(Position::Absolute)
                .left(218)
                .top(30)
                .font_size(7)
                .text_color(LABEL),
        );
        for (index, (label, value)) in [("Aperture", "f/4"), ("Shutter", "1/250"), ("ISO", "100")]
            .into_iter()
            .enumerate()
        {
            let column = 218 + 46 * index as i32;
            cx.mount(
                text(label)
                    .position(Position::Absolute)
                    .left(column)
                    .top(42)
                    .font_size(5)
                    .text_color(DIM),
            );
            cx.mount(
                text(value)
                    .position(Position::Absolute)
                    .left(column)
                    .top(48)
                    .font_size(8)
                    .text_color(TEXT),
            );
        }

        cx.mount(
            text("Aperture")
                .position(Position::Absolute)
                .left(218)
                .top(66)
                .font_size(8)
                .text_color(LABEL),
        );
        cx.mount(
            slider(Fixed::from(1.4), Fixed::from(16.0))
                .named("aperture")
                .position(Position::Absolute)
                .left(218)
                .top(78)
                .width(126)
                .height(10)
                .recipe(|b| b.track_color(TRACK).fill_color(ACCENT).thumb_color(TEXT))
                .bind_property::<prop::SliderValue>(|| Fixed::from(4.0))
                .on(Slider::ValueChanged, "on ValueChanged", move |event| {
                    writes.set(event.new);
                }),
        );
        for (index, label) in ["1.4", "2.8", "5.6", "8", "16"].into_iter().enumerate() {
            cx.mount(
                text(label)
                    .position(Position::Absolute)
                    .left(218 + 28 * index as i32)
                    .top(92)
                    .font_size(5)
                    .text_color(DIM),
            );
        }

        cx.mount(
            text("Histogram")
                .position(Position::Absolute)
                .left(218)
                .top(104)
                .font_size(7)
                .text_color(LABEL),
        );
        cx.mount(
            text("Luminance")
                .position(Position::Absolute)
                .left(302)
                .top(106)
                .font_size(4)
                .text_color(DIM),
        );
        let histogram = lens_image(cx, ImageSource::default(), Color::rgb(148, 155, 168));
        let (histogram_aperture, histogram_focus) = (reads.clone(), focus_reads.clone());
        cx.bind_property::<prop::ImageSource>(histogram, move || {
            ImageSource::Vector(histogram_path(
                aperture_ratio(histogram_aperture.get()),
                focus_sharpness(histogram_focus.get()),
            ))
        });

        cx.mount(
            text("Focus")
                .position(Position::Absolute)
                .left(218)
                .top(159)
                .font_size(7)
                .text_color(LABEL),
        );
        let focus_readout = cx.mount(
            text("0.6 m")
                .position(Position::Absolute)
                .left(310)
                .top(159)
                .font_size(6)
                .text_color(LABEL),
        );
        let focus_text = focus_reads.clone();
        cx.bind_property::<prop::TextContent>(focus_readout, move || focus_label(focus_text.get()));
        cx.mount(
            slider(Fixed::from(0.5), Fixed::from(5.0))
                .named("focus")
                .position(Position::Absolute)
                .left(218)
                .top(171)
                .width(126)
                .height(8)
                .recipe(|b| b.track_color(TRACK).fill_color(TEXT).thumb_color(TEXT))
                .bind_property::<prop::SliderValue>(|| Fixed::from(1.2))
                .on(Slider::ValueChanged, "on ValueChanged", move |event| {
                    focus_writes.set(event.new);
                }),
        );
        for (index, label) in ["0.5", "1", "2", "5", "mf"].into_iter().enumerate() {
            cx.mount(
                text(label)
                    .position(Position::Absolute)
                    .left(218 + 28 * index as i32)
                    .top(182)
                    .font_size(5)
                    .text_color(DIM),
            );
        }

        // 底部：模式标签 + 快门键 + 余量提示。
        let photo_label = cx.mount(
            text("Photo")
                .position(Position::Absolute)
                .left(218)
                .top(196)
                .font_size(7)
                .text_color(TEXT),
        );
        let video_label = cx.mount(
            text("Video")
                .position(Position::Absolute)
                .left(262)
                .top(196)
                .font_size(7)
                .text_color(DIM),
        );
        let photo_bind = video_writes.clone();
        let video_bind = video_writes.clone();
        let photo_color = video_reads.clone();
        let video_color = video_reads.clone();
        cx.bind_property::<prop::TextColor>(photo_label, move || {
            (if photo_color.get() { DIM } else { TEXT }).into()
        });
        cx.bind_property::<prop::TextColor>(video_label, move || {
            (if video_color.get() { TEXT } else { DIM }).into()
        });
        cx.mount(
            view()
                .position(Position::Absolute)
                .left(218)
                .top(194)
                .width(40)
                .height(12)
                .on(ecsui::ui::Widget::Tap, "on Tap", move |_| {
                    photo_bind.set(false);
                }),
        );
        cx.mount(
            view()
                .position(Position::Absolute)
                .left(262)
                .top(194)
                .width(40)
                .height(12)
                .on(ecsui::ui::Widget::Tap, "on Tap", move |_| {
                    video_bind.set(true);
                }),
        );
        cx.mount(
            view()
                .position(Position::Absolute)
                .left(306)
                .top(190)
                .width(34)
                .height(34)
                .bg_color(ACCENT)
                .border_color(Color::rgb(240, 240, 244))
                .border_width(2)
                .border_radius(17)
                .on(ecsui::ui::Widget::Tap, "on Tap", move |_| {
                    flash_writes.set(255);
                    shots_writes.set(shots_writes.get() - 1);
                }),
        );
        let remaining = cx.mount(
            text("1284")
                .position(Position::Absolute)
                .left(218)
                .top(214)
                .font_size(8)
                .text_color(TEXT),
        );
        let remaining_bind = shots_reads.clone();
        cx.bind_property::<prop::TextContent>(remaining, move || remaining_bind.get().to_string());
        cx.mount(
            text("photos left")
                .position(Position::Absolute)
                .left(218)
                .top(224)
                .font_size(5)
                .text_color(DIM),
        );

        // 闪光层：拍照后整屏马白一下，由 decay_flash 逐帧淡出。
        let flash_layer = cx.mount(
            view()
                .position(Position::Absolute)
                .left(0)
                .top(0)
                .width(WIDTH)
                .height(HEIGHT)
                .bg_color(Color::rgba(255, 255, 255, 0)),
        );
        let flash_bind = flash_reads.clone();
        cx.bind_property::<prop::BackgroundColor>(flash_layer, move || {
            Color::rgba(255, 255, 255, flash_bind.get()).into()
        });
    });

    page
}
