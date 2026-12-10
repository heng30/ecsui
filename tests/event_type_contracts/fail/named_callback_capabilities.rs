use ecsui::__macro_support::{AppContext, EntityContext};
use ecsui::ecs::{CommandCapacity, World};
use ecsui::input::event::input::Key;
use ecsui::input::event::lifecycle::Started;
use ecsui::ui::widgets::{Checkbox, Slider};
use ecsui::ui::widgets::slider;
use ecsui::event;

#[event]
fn requires_entity(node: entity!()) {
    let _ = node;
}

#[event]
fn started() -> bool {
    true
}

#[event]
fn slider_changed(input: event!(slider::ValueChanged)) {
    let _ = input;
}

#[event]
fn needs_key(input: event!(Key)) {
    let _ = input;
}

fn main() {
    let mut world = World::new();
    let _ = requires_entity::callback::<Key, AppContext>();
    let _ = started::callback::<Started, AppContext>();
    let _ = slider_changed::callback::<EntityContext<Checkbox>>();
    let needs_key = needs_key::callback::<AppContext>()
        .prepare(&mut world, CommandCapacity::default()).unwrap();
    let _ = needs_key.invoke(&mut world, &Started, ());
    let _ = slider_changed::callback::<EntityContext<Slider>>();
}
