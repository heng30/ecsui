//! 轮播卡片演示：5 张自绘卡片由 Carousel 负责缩放、淡化、循环切换与左右滑动。

use std::rc::Rc;

use ecsui::app::App;
use ecsui::ecs::Entity;
use ecsui::types::{Color, Dimension, Fixed};
use ecsui::ui::element::{Element, carousel, column, text};
use ecsui::ui::layout::{Padding, Position};
use ecsui::ui::widgets::{ParagraphStyle, TextAlign};

use ecsui::core::reactive::Signal;

use crate::demo::{HEIGHT, Scene, WIDTH};
use crate::surface::SimSurface;

/// 轮播容器矩形 `(left, top, width, height)`。
pub const CAROUSEL: (i32, i32, i32, i32) = (30, 10, 300, 238);
/// 右箭头点击热区。
pub const NEXT_ARROW: (i32, i32, i32, i32) = (290, 10, 40, 238);

const CARD_LEFT: i32 = 60;
const CARD_TOP: i32 = 12;
const CARD_WIDTH: i32 = 180;
const CARD_HEIGHT: i32 = 214;

const BG: Color = Color::rgb(134, 60, 198);
const CARD_BG: Color = Color::rgb(248, 249, 252);
const TITLE: Color = Color::rgb(31, 34, 43);
const BODY: Color = Color::rgb(126, 130, 141);
const ARROW: Color = Color::rgb(250, 250, 252);

const CARDS: [(&str, &str); 5] = [
    (
        "Card 1",
        "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation.",
    ),
    (
        "Card 2",
        "Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur. Excepteur sint occaecat cupidatat non proident.",
    ),
    (
        "Card 3",
        "Sed ut perspiciatis unde omnis iste natus error sit voluptatem accusantium doloremque laudantium, totam rem aperiam, eaque ipsa quae ab illo inventore.",
    ),
    (
        "Card 4",
        "Nemo enim ipsam voluptatem quia voluptas sit aspernatur aut odit aut fugit, sed quia consequuntur magni dolores eos qui ratione voluptatem sequi nesciunt.",
    ),
    (
        "Card 5",
        "At vero eos et accusamus et iusto odio dignissimos ducimus qui blanditiis praesentium voluptatum deleniti atque corrupti quos dolores et quas molestias.",
    ),
];

fn card(title: &'static str, body: &'static str) -> impl Element {
    column()
        .position(Position::Absolute)
        .left(CARD_LEFT)
        .top(CARD_TOP)
        .width(CARD_WIDTH)
        .height(CARD_HEIGHT)
        .padding(Padding::all(Dimension::px(16)))
        .gap(Dimension::px(10))
        .bg_color(CARD_BG)
        .border_radius(14)
        .child(
            text(title)
                .width(Dimension::percent(100))
                .font_size(15)
                .text_color(TITLE)
                .paragraph(ParagraphStyle {
                    align: TextAlign::Center,
                    ..ParagraphStyle::default()
                }),
        )
        .child(
            text(body)
                .width(Dimension::percent(100))
                .font_size(9)
                .text_color(BODY)
                .paragraph(ParagraphStyle {
                    align: TextAlign::Center,
                    ..ParagraphStyle::default()
                }),
        )
}

/// 组装 Carousel 演示页面，返回页面节点。
pub fn build(
    app: &mut App<SimSurface>,
    root: Entity,
    screen: Rc<Signal<Scene>>,
    scene: Scene,
) -> Entity {
    let back = screen.clone();
    let page = app.compose(root, move |cx| {
        let screen = screen.clone();
        cx.mount(
            ecsui::ui::element::view()
                .position(Position::Absolute)
                .left(0)
                .top(0)
                .width(WIDTH)
                .height(HEIGHT)
                .bg_color(BG)
                .bind_visible(move || screen.get() == scene),
        )
    });
    app.compose(page, |cx| {
        let mut slots = CARDS.iter();
        let mut carousel_el = carousel()
            .position(Position::Absolute)
            .left(CAROUSEL.0)
            .top(CAROUSEL.1)
            .width(CAROUSEL.2)
            .height(CAROUSEL.3)
            .recipe(|c| {
                c.with_arrows(true)
                    .with_arrow_color(ARROW)
                    .with_duration_ms(180)
                    .with_side_scale(Fixed::from_ratio(4, 5))
                    .with_spacing(Fixed::from_ratio(3, 10))
                    .with_side_opacity(120)
            });
        for _ in 0..CARDS.len() {
            let (title, body) = slots.next().expect("card content");
            carousel_el = carousel_el.child(card(title, body));
        }
        cx.mount(carousel_el);
        cx.mount(crate::demo::back_button(back));
    });
    page
}
