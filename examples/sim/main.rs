//! ecsui 宿主模拟器：把 framebuffer 显示到 egui 窗口，并把鼠标/键盘注入应用。
//!
//! 开窗口：
//!
//! ```text
//! cargo run --example sim --features sim
//! ```
//!
//! 无头截图（不开窗口，按固定节拍推进后存 PNG）：
//!
//! ```text
//! cargo run --example sim --features sim -- --snapshot out.png --steps 40 --demo carousel
//! ```
//!
//! `--demo` 可取 `menu`（默认）、`iris`、`carousel`，无头模式会点入口按钮进入对应页面。
//! 窗口里按 `S` 存一张 `sim-<n>.png`，按 `Esc` 返回入口；鼠标点按/拖拽、方向键、回车、
//! 退格、Home/End、滚轮都会注入到界面。

mod cards;
mod demo;
mod iris;
mod surface;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eframe::egui;

use ecsui::app::App;
use ecsui::core::time::set_clock;
use ecsui::input::event::input::{
    InputEvent, KEY_BACKSPACE, KEY_DELETE, KEY_END, KEY_ESCAPE, KEY_HOME, KEY_LEFT, KEY_RETURN,
    KEY_RIGHT, KeyModifiers, PointerKind,
};
use ecsui::surface::FramebufferAccess;
use ecsui::types::Fixed;

use surface::SimSurface;

/// 渲染倍率：每个逻辑像素渲染成 `RENDER_SCALE × RENDER_SCALE` 个物理像素，
/// 抗锯齿在这个分辨率上完成。窗口实际物理像素再乘以显示缩放，帧缓冲跟着变，
/// 保证 egui 采样时是 1:1。
const RENDER_SCALE: usize = 2;
/// 一帧的节拍（毫秒），无头模式按它推进时钟。
const FRAME_MS: u64 = 16;
/// 无头模式默认推进的拍数。
const DEFAULT_STEPS: u32 = 40;
/// 让 egui 保持刷新的间隔（毫秒）。
const REPAINT_MS: u64 = 5;

/// 模拟时钟（纳秒）：窗口模式每帧写真实时间，无头模式定长推进。
static NOW_NS: AtomicU64 = AtomicU64::new(0);

fn clock() -> u64 {
    NOW_NS.load(Ordering::Relaxed)
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let mut snapshot: Option<PathBuf> = None;
    let mut steps = DEFAULT_STEPS;
    let mut scene = demo::Scene::Menu;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--snapshot" => {
                snapshot = Some(PathBuf::from(args.next().ok_or("--snapshot needs a path")?));
            }
            "--steps" => steps = args.next().ok_or("--steps needs a count")?.parse()?,
            "--demo" => {
                scene = match args.next().ok_or("--demo needs a name")?.as_str() {
                    "menu" => demo::Scene::Menu,
                    "iris" => demo::Scene::Iris,
                    "carousel" => demo::Scene::Carousel,
                    other => return Err(format!("unknown demo: {other}").into()),
                };
            }
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }

    set_clock(clock);
    match snapshot {
        Some(path) => run_headless(steps, &path, scene),
        None => run_window(),
    }
}

fn build_app(scale: Fixed) -> App<SimSurface> {
    let backend = SimSurface::new(physical_size(scale), scale);
    let mut app = App::new(backend);
    app.with_default_widgets().with_default_systems();
    app.with_offscreen_pool_budget(16 * 1024 * 1024);
    demo::build(&mut app);
    app
}

// ---------------------------------------------------------------- 无头模式

fn run_headless(steps: u32, path: &Path, scene: demo::Scene) -> Result<(), Box<dyn Error>> {
    let mut app = build_app(Fixed::from_int(RENDER_SCALE as i32));
    for step in 0..steps {
        NOW_NS.store(
            u64::from(step + 1) * FRAME_MS * 1_000_000,
            Ordering::Relaxed,
        );
        autoplay(&mut app, step, scene);
        if app.step() {
            break;
        }
    }
    save_png(&mut app, path)?;
    std::println!("snapshot written: {}", path.display());
    Ok(())
}

/// 脚本化输入：从菜单点进目标演示，再驱动该页面。
fn autoplay(app: &mut App<SimSurface>, step: u32, scene: demo::Scene) {
    let menu_iris = center(demo::MENU_IRIS, 1, 2);
    let menu_carousel = center(demo::MENU_CAROUSEL, 1, 2);
    match scene {
        demo::Scene::Menu => {}
        demo::Scene::Iris => {
            let aperture = center(demo::APERTURE, 5, 8);
            let focus = center(demo::FOCUS, 9, 10);
            let shutter = center(demo::SHUTTER, 1, 2);
            let video = center(demo::VIDEO_TAB, 1, 2);
            match step {
                2 => pointer(app, true, menu_iris),
                3 => pointer(app, false, menu_iris),
                6 => pointer(app, true, aperture),
                7 => pointer(app, false, aperture),
                8 => pointer(app, true, focus),
                9 => pointer(app, false, focus),
                10 => pointer(app, true, shutter),
                11 => pointer(app, false, shutter),
                12 => pointer(app, true, video),
                13 => pointer(app, false, video),
                _ => {}
            }
        }
        demo::Scene::Carousel => {
            let next = center(demo::NEXT_ARROW, 1, 2);
            match step {
                2 => pointer(app, true, menu_carousel),
                3 => pointer(app, false, menu_carousel),
                6 => pointer(app, true, (140, 129)),
                8 => pointer_move(app, (260, 129)),
                10 => pointer(app, false, (260, 129)),
                28 => pointer(app, true, next),
                29 => pointer(app, false, next),
                _ => {}
            }
        }
    }
}

/// 矩形内按比例取点：`(left, top, width, height)` → `(x, y)`。
fn center((left, top, width, height): (i32, i32, i32, i32), nx: i32, dx: i32) -> (i32, i32) {
    (left + width * nx / dx, top + height / 2)
}

fn pointer(app: &mut App<SimSurface>, down: bool, (x, y): (i32, i32)) {
    let x = Fixed::from_int(x);
    let y = Fixed::from_int(y);
    let kind = PointerKind::Mouse;
    app.backend.push(if down {
        InputEvent::PointerDown { kind, id: 0, x, y }
    } else {
        InputEvent::PointerUp { kind, id: 0, x, y }
    });
}

fn pointer_move(app: &mut App<SimSurface>, (x, y): (i32, i32)) {
    app.backend.push(InputEvent::PointerMove {
        kind: PointerKind::Mouse,
        id: 0,
        x: Fixed::from_int(x),
        y: Fixed::from_int(y),
    });
}

/// 帧缓冲物理尺寸取窗口的物理像素数，这样 egui 采样时不会把整幅图缩成非整数倍。
/// 四舍五入到整数像素，反推出的 scale 才跟窗口严格一致。
fn render_scale(pixels_per_point: f32) -> Fixed {
    let physical = (f32::from(demo::WIDTH) * RENDER_SCALE as f32 * pixels_per_point).round();
    Fixed::from(physical / f32::from(demo::WIDTH))
}

fn physical_size(scale: Fixed) -> (u16, u16) {
    let width = (Fixed::from_int(i32::from(demo::WIDTH)) * scale).to_int();
    let height = (Fixed::from_int(i32::from(demo::HEIGHT)) * scale).to_int();
    (width.max(1) as u16, height.max(1) as u16)
}

/// 画布在窗口里占的逻辑点数。
fn canvas_size(scale: Fixed, pixels_per_point: f32) -> egui::Vec2 {
    let (width, height) = physical_size(scale);
    egui::vec2(
        f32::from(width) / pixels_per_point,
        f32::from(height) / pixels_per_point,
    )
}

fn save_png(app: &mut App<SimSurface>, path: &Path) -> Result<(), Box<dyn Error>> {
    let (width, height, rgb) = {
        let texture = app.backend.framebuffer();
        let pixels = texture
            .read_pixels()
            .map_err(|error| format!("framebuffer not readable: {error:?}"))?;
        let (width, height) = (pixels.width() as usize, pixels.height() as usize);
        let bpp = pixels
            .direct_format()
            .map_or(4, |format| format.bytes_per_pixel());
        let mut rgb = Vec::with_capacity(width * height * 3);
        for pixel in pixels.bytes().chunks_exact(bpp) {
            rgb.extend_from_slice(&pixel[..3]);
        }
        (width, height, rgb)
    };

    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&rgb)?;
    Ok(())
}

// ---------------------------------------------------------------- 窗口模式

fn run_window() -> Result<(), Box<dyn Error>> {
    let size = egui::vec2(
        f32::from(demo::WIDTH) * RENDER_SCALE as f32,
        f32::from(demo::HEIGHT) * RENDER_SCALE as f32,
    );
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(size)
            .with_resizable(false),
        ..Default::default()
    };
    eframe::run_native(
        "ecsui simulator",
        options,
        Box::new(|cc| Ok(Box::new(Sim::new(cc.egui_ctx.pixels_per_point())))),
    )?;
    Ok(())
}

struct Sim {
    app: App<SimSurface>,
    started: Instant,
    texture: Option<egui::TextureHandle>,
    /// 画布在窗口里占的逻辑尺寸。
    size: egui::Vec2,
    /// 上一帧画布在窗口里的位置，用来把鼠标坐标换成逻辑坐标。
    canvas: egui::Rect,
    pointer_down: bool,
    snapshots: u32,
}

impl Sim {
    fn new(pixels_per_point: f32) -> Self {
        let scale = render_scale(pixels_per_point);
        Self {
            app: build_app(scale),
            started: Instant::now(),
            texture: None,
            size: canvas_size(scale, pixels_per_point),
            canvas: egui::Rect::NOTHING,
            pointer_down: false,
            snapshots: 0,
        }
    }

    fn snapshot(&mut self) {
        self.snapshots += 1;
        let path = PathBuf::from(format!("sim-{}.png", self.snapshots));
        match save_png(&mut self.app, &path) {
            Ok(()) => std::println!("snapshot written: {}", path.display()),
            Err(error) => std::eprintln!("snapshot failed: {error}"),
        }
    }

    /// 窗口里的鼠标、滚轮、按键翻译成 ecsui 的输入事件。
    fn inject(&mut self, ctx: &egui::Context) {
        let (down, pos) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.interact_pos()));
        if let Some(pos) = pos
            && (self.canvas.contains(pos) || self.pointer_down)
        {
            let to_logical = f32::from(demo::WIDTH) / self.canvas.width();
            let x = Fixed::from(((pos.x - self.canvas.min.x) * to_logical).max(0.0));
            let y = Fixed::from(((pos.y - self.canvas.min.y) * to_logical).max(0.0));
            let kind = PointerKind::Mouse;
            let event = match (down, self.pointer_down) {
                (true, false) => Some(InputEvent::PointerDown { kind, id: 0, x, y }),
                (true, true) => Some(InputEvent::PointerMove { kind, id: 0, x, y }),
                (false, true) => Some(InputEvent::PointerUp { kind, id: 0, x, y }),
                (false, false) => None,
            };
            if let Some(event) = event {
                self.app.backend.push(event);
            }
        }
        self.pointer_down = down;

        let mut keys = Vec::new();
        let mut scroll = egui::Vec2::ZERO;
        ctx.input(|i| {
            for (key, code) in KEY_MAP {
                if i.key_pressed(key) {
                    keys.push((code, true));
                }
                if i.key_released(key) {
                    keys.push((code, false));
                }
            }
            scroll = i.smooth_scroll_delta;
        });
        for (code, pressed) in keys {
            self.app.backend.push(InputEvent::Key {
                code,
                physical: None,
                pressed,
                modifiers: Some(KeyModifiers::default()),
                repeat: None,
            });
        }

        if scroll != egui::Vec2::ZERO {
            let (x, y) = (Fixed::from_int(0), Fixed::from_int(0));
            self.app.backend.push(InputEvent::Wheel {
                dx: Fixed::from(scroll.x),
                dy: Fixed::from(-scroll.y),
                x,
                y,
            });
        }

        if ctx.input(|i| i.key_pressed(egui::Key::S)) {
            self.snapshot();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            demo::back(&mut self.app.world);
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let image = {
            let texture = self.app.backend.framebuffer();
            let pixels = texture.read_pixels().expect("framebuffer readable");
            let (width, height) = (pixels.width() as usize, pixels.height() as usize);
            egui::ColorImage::from_rgba_unmultiplied([width, height], pixels.bytes())
        };
        let options = egui::TextureOptions::NEAREST;
        match &mut self.texture {
            Some(texture) => texture.set(image, options),
            texture => *texture = Some(ui.ctx().load_texture("ecsui-canvas", image, options)),
        }

        let size = self.size;
        let rect = egui::Rect::from_center_size(ui.available_rect_before_wrap().center(), size);
        self.canvas = rect;
        if let Some(texture) = &self.texture {
            ui.put(rect, egui::Image::new(texture).fit_to_exact_size(size));
        }
    }
}

const KEY_MAP: [(egui::Key, u32); 8] = [
    (egui::Key::ArrowLeft, KEY_LEFT),
    (egui::Key::ArrowRight, KEY_RIGHT),
    (egui::Key::Enter, KEY_RETURN),
    (egui::Key::Backspace, KEY_BACKSPACE),
    (egui::Key::Delete, KEY_DELETE),
    (egui::Key::Home, KEY_HOME),
    (egui::Key::End, KEY_END),
    (egui::Key::Escape, KEY_ESCAPE),
];

impl eframe::App for Sim {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        NOW_NS.store(self.started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        self.inject(ui.ctx());
        if self.app.step() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.draw(ui);
        ui.ctx()
            .request_repaint_after(Duration::from_millis(REPAINT_MS));
    }
}
