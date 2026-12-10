#![deny(warnings)]

use ecsui::ecs::World;
use ecsui::prelude::*;
use ecsui::ui::element::{column, view};

#[compose]
fn panel() {
    cx.mount(
        column().child(view().on(ecsui::ui::Widget::Tap, "on Tap", |input| input.x > Fixed::ZERO)),
    );
}

fn main() {
    let mut world = World::new();
    let _ = world.spawn(Style::default());
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    app.compose(root, panel());
}
