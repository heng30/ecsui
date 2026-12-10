use ecsui::input::event::gesture::GestureEvent;
use ecsui::prelude::*;
use ecsui::ui::element::El;
use ecsui::ui::widgets::{Button, Text};
use std::cell::Cell;
use std::rc::Rc;

#[component]
struct Marker {
    value: u32,
}

struct Seen(Rc<Cell<u32>>);

#[event]
fn read_markers(input: event!(Tap), markers: query!(Marker), seen: res!(Seen)) {
    let marker = markers
        .get(input.target)
        .expect("target marker should exist");
    assert_eq!(markers.get(input.target).map(|item| item.value), Some(11));
    seen.0.set(marker.value);
}

#[compose]
fn marker_panel(source: Entity) {
    assert_eq!(
        cx.component::<Marker>(source).map(|item| item.value),
        Some(7)
    );
    assert_eq!(com!(source, Marker).map(|item| item.value), Some(7));

    cx.mount(
        El::new((Button::build(), Text::label("READ")))
            .on_callback(ecsui::ui::Widget::Tap, read_markers::callback()),
    );
}

#[test]
fn compose_and_event_component_reads_share_the_same_world() {
    let mut app = App::headless(120, 48);
    let root = app.spawn_root().id();
    let target = app.world.spawn_empty();
    app.world.insert(target, Marker { value: 7 });
    let seen = Rc::new(Cell::new(0));
    app.add_resource(Seen(seen.clone()));

    app.compose(root, marker_panel(target));

    let button = app.world.query::<Button>().iter().next().expect("button").0;
    app.world.insert(button, Marker { value: 11 });
    let event = GestureEvent::Tap {
        x: Fixed::ZERO,
        y: Fixed::ZERO,
        target: button,
    };
    assert!({
        let decision =
            ecsui::__macro_support::dispatch_entity_gesture(&mut app.world, &event, 0).unwrap();
        ecsui::__macro_support::flush_entity_events(&mut app.world).unwrap();
        decision == ecsui::input::event::BubbleControl::Prevent
    });
    assert_eq!(seen.get(), 11);
}
