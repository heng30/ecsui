//! 模拟器入口：可点击按钮进入 Iris 镜头或 Carousel 卡片演示，Esc 返回。

use std::rc::Rc;

use ecsui::app::App;
use ecsui::core::reactive::Signal;
use ecsui::ecs::{Entity, World};
use ecsui::input::event::contract::Event;
use ecsui::input::event::gesture::Tap;
use ecsui::types::{Color, Dimension};
use ecsui::ui::element::{Element, column, text, view};
use ecsui::ui::layout::{AlignItems, FlexDirection, JustifyContent, LayoutStyle, Position};
use ecsui::ui::widgets::TextAlign;

use crate::surface::SimSurface;

pub use crate::cards::NEXT_ARROW;
pub use crate::iris::{APERTURE, FOCUS, SHUTTER, VIDEO_TAB};

/// 逻辑画布宽度（像素）。
pub const WIDTH: u16 = 360;
/// 逻辑画布高度（像素）。
pub const HEIGHT: u16 = 258;

/// 菜单里 Iris 演示按钮矩形 `(left, top, width, height)`。
pub const MENU_IRIS: (i32, i32, i32, i32) = (24, 96, 150, 86);
/// 菜单里 Carousel 演示按钮矩形。
pub const MENU_CAROUSEL: (i32, i32, i32, i32) = (186, 96, 150, 86);
/// 演示页左上角的返回按钮矩形。
pub const BACK: (i32, i32, i32, i32) = (8, 6, 42, 16);

const BG: Color = Color::rgb(24, 27, 34);
const PANEL: Color = Color::rgb(42, 47, 58);
const PANEL_EDGE: Color = Color::rgb(64, 71, 86);
const TEXT: Color = Color::rgb(232, 235, 242);
const LABEL: Color = Color::rgb(139, 149, 165);
const ACCENT: Color = Color::rgb(232, 84, 63);
const PURPLE: Color = Color::rgb(134, 60, 198);

/// 当前显示的页面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Menu,
    Iris,
    Carousel,
}

struct Screen(Rc<Signal<Scene>>);

/// 返回入口菜单。
pub fn back(world: &mut World) {
    if let Some(screen) = world.resource::<Screen>() {
        screen.0.set(Scene::Menu);
    }
}

/// 演示页的返回按钮，点击回到入口菜单。
pub fn back_button(screen: Rc<Signal<Scene>>) -> impl Element {
    column()
        .position(Position::Absolute)
        .left(BACK.0)
        .top(BACK.1)
        .width(BACK.2)
        .height(BACK.3)
        .bg_color(PANEL)
        .border_color(PANEL_EDGE)
        .border_width(1)
        .border_radius(8)
        .justify(JustifyContent::Center)
        .align(AlignItems::Center)
        .child(text("Back").font_size(7).text_color(TEXT))
        .on(Tap::EVENT, "back to menu", move |_| {
            screen.set(Scene::Menu);
        })
}

fn menu_button(
    label: &'static str,
    hint: &'static str,
    action: Scene,
    screen: Rc<Signal<Scene>>,
    rect: (i32, i32, i32, i32),
    accent: Color,
) -> impl Element {
    column()
        .position(Position::Absolute)
        .left(rect.0)
        .top(rect.1)
        .width(rect.2)
        .height(rect.3)
        .bg_color(PANEL)
        .border_color(PANEL_EDGE)
        .border_width(1)
        .border_radius(10)
        .justify(JustifyContent::Center)
        .align(AlignItems::Center)
        .gap(Dimension::px(4))
        .child(text(label).font_size(12).text_color(accent).paragraph(
            ecsui::ui::widgets::ParagraphStyle {
                align: TextAlign::Center,
                ..Default::default()
            },
        ))
        .child(text(hint).font_size(6).text_color(LABEL).paragraph(
            ecsui::ui::widgets::ParagraphStyle {
                align: TextAlign::Center,
                ..Default::default()
            },
        ))
        .on(Tap::EVENT, "open demo", move |_| {
            screen.set(action);
        })
}

/// 组装入口菜单与两个演示页面，返回根实体。
pub fn build(app: &mut App<SimSurface>) -> Entity {
    let root = app
        .spawn_root()
        .bg_color(BG)
        .layout(LayoutStyle {
            direction: FlexDirection::Column,
            width: Dimension::px(i32::from(WIDTH)),
            height: Dimension::px(i32::from(HEIGHT)),
            ..Default::default()
        })
        .id();
    let screen = Rc::new(Signal::new(Scene::Menu));
    app.world.insert_resource(Screen(screen.clone()));

    {
        let screen = screen.clone();
        app.compose(root, move |cx| {
            let menu_screen = screen.clone();
            let iris_screen = screen.clone();
            let carousel_screen = screen.clone();
            cx.mount(
                view()
                    .position(Position::Absolute)
                    .left(0)
                    .top(0)
                    .width(WIDTH)
                    .height(HEIGHT)
                    .bg_color(BG)
                    .bind_visible(move || menu_screen.get() == Scene::Menu)
                    .child(
                        text("ecsui sim")
                            .position(Position::Absolute)
                            .left(24)
                            .top(28)
                            .font_size(18)
                            .text_color(TEXT),
                    )
                    .child(
                        text("choose a demo, or press Esc to come back")
                            .position(Position::Absolute)
                            .left(24)
                            .top(56)
                            .font_size(6)
                            .text_color(LABEL),
                    )
                    .child(menu_button(
                        "Iris Lens",
                        "camera aperture",
                        Scene::Iris,
                        iris_screen,
                        MENU_IRIS,
                        ACCENT,
                    ))
                    .child(menu_button(
                        "Carousel",
                        "swipe cards",
                        Scene::Carousel,
                        carousel_screen,
                        MENU_CAROUSEL,
                        PURPLE,
                    )),
            );
        });
    }
    crate::iris::build(app, root, screen.clone(), Scene::Iris);
    crate::cards::build(app, root, screen, Scene::Carousel);
    root
}
