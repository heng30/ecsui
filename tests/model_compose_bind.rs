#![deny(unused_variables)]

use ecsui::core::reactive::flush_signal_dirty;
use ecsui::input::event::gesture::GestureEvent;
use ecsui::prelude::*;
use ecsui::types::Fixed;
use ecsui::ui::element::{button, column, row, text};
use ecsui::ui::property::prop;
use ecsui::ui::widgets::Button;
use ecsui::ui::widgets::Text;
use std::cell::Cell;
use std::format as fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};

#[path = "support/tracking_allocator.rs"]
mod tracking_allocator;

use tracking_allocator::tracked_allocations;

#[model]
struct Counter {
    #[observe]
    count: u32,
}

struct MoveOnly(u8);

struct CounterField {
    counter: u8,
}

type CounterAlias = Counter;

#[model]
impl Counter {
    fn increment(&mut self) {
        self.count += 1;
    }
}

impl core::fmt::Display for CounterHandle {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.count())
    }
}

#[compose]
fn increment_panel(counter: model!(Counter), unbound: u32) {
    for _ in 0..unbound {
        counter.increment();
    }
}

#[compose]
fn optional_panel(counter: model!(optional Counter)) {
    if let Some(counter) = counter {
        counter.increment();
    }
}

#[compose]
fn alias_panel(
    counter: model!(CounterAlias),
    optional: model!(optional Option<crate::Counter>),
    raw: Counter,
) {
    assert_eq!(raw.count, 17);
    counter.increment();
    if let Some(Some(optional)) = optional {
        optional.increment();
    }
}

#[compose]
fn two_button_panel(counter: model!(Counter)) {
    let first = counter.clone();
    let second = counter.clone();
    let label = counter.clone();
    cx.mount(
        row()
            .child(button("FIRST").on(Widget::Tap, "on Tap", move |_| first.increment()))
            .child(button("SECOND").on(Widget::Tap, "on Tap", move |_| second.increment()))
            .child(text("").bind_property::<prop::TextContent>(move || label.count().to_string())),
    );
}

#[compose]
fn mixed_capture_panel(counter: model!(Counter)) {
    cx.mount(
        row()
            .child(button("STATIC").on(Widget::Tap, "on Tap", move |_| {
                let _ = 1;
            }))
            .child(button("UPDATE").on(Widget::Tap, "on Tap", move |_| counter.increment())),
    );
}

#[compose]
fn scoped_capture_panel(counter: model!(Counter)) {
    assert_eq!(counter.count(), 13);
    let initializer = counter.clone();
    let free = counter.clone();
    let free_again = counter.clone();
    cx.mount(
        row()
            .child(button("SHADOW").on(Widget::Tap, "on Tap", move |_| {
                let counter = 7u8;
                let _ = counter;
            }))
            .child(button("FIELD").on(Widget::Tap, "on Tap", move |_| {
                let value = CounterField { counter: 9 };
                let _ = value.counter;
            }))
            .child(button("INITIALIZER").on(Widget::Tap, "on Tap", move |_| {
                let counter = initializer.count();
                let _ = counter;
            }))
            .child(button("CLOSURE").on(Widget::Tap, "on Tap", move |_| {
                let read = |counter: u8| counter + 1;
                let _ = read(4);
            }))
            .child(button("IF LET").on(Widget::Tap, "on Tap", move |_| {
                if let Some(counter) = Some(5u8) {
                    let _ = counter;
                }
            }))
            .child(
                button("MATCH").on(Widget::Tap, "on Tap", move |_| match Some(6u8) {
                    Some(counter) => {
                        let _ = counter;
                    }
                    None => {
                        panic!("missing value");
                    }
                }),
            )
            .child(button("MATCHES").on(Widget::Tap, "on Tap", move |_| {
                let _ = matches!(7u8, counter if counter == 7);
            }))
            .child(button("FREE").on(Widget::Tap, "on Tap", move |_| {
                let _ = format!("{}", free.count());
                let _ = format_args!("{}", free.count()).to_string();
            }))
            .child(button("FREE AGAIN").on(Widget::Tap, "on Tap", move |_| {
                let _ = format!("{}", free_again.count());
            })),
    );
}

#[compose]
fn implicit_format_capture_panel(counter: model!(Counter)) {
    let implicit = counter.clone();
    let specifier = counter.clone();
    let args = counter.clone();
    let absolute = counter.clone();
    let alias = counter.clone();
    let named_value = counter.clone();
    let label = counter.clone();
    cx.mount(
        row()
            .child(button("IMPLICIT").on(Widget::Tap, "on Tap", move |_| {
                let _ = format!("{implicit}");
            }))
            .child(button("SPECIFIER").on(Widget::Tap, "on Tap", move |_| {
                let _ = format!("{specifier:>4}");
            }))
            .child(button("ARGS").on(Widget::Tap, "on Tap", move |_| {
                let _ = format_args!("{args}").to_string();
            }))
            .child(button("ABSOLUTE").on(Widget::Tap, "on Tap", move |_| {
                let _ = ::std::format!("{absolute}");
            }))
            .child(button("ALIAS").on(Widget::Tap, "on Tap", move |_| {
                let _ = fmt!("{}", alias.count());
            }))
            .child(button("ESCAPED").on(Widget::Tap, "on Tap", move |_| {
                let _ = format!("{{counter}} {value}", value = 1);
            }))
            .child(button("NAMED").on(Widget::Tap, "on Tap", move |_| {
                let _ = format!("{counter}", counter = 7);
            }))
            .child(button("NAMED VALUE").on(Widget::Tap, "on Tap", move |_| {
                let _ = format!("{counter}", counter = named_value.count());
            }))
            .child(button("LOCAL").on(Widget::Tap, "on Tap", move |_| {
                let counter = 8;
                let _ = format!("{counter}");
            }))
            .child(text("").bind_property::<prop::TextContent>(move || format!("{label}"))),
    );
}

#[compose]
fn child_counter_button(counter: model!(Counter)) -> ecsui::ecs::Entity {
    cx.mount(button("CHILD").on(Widget::Tap, "on Tap", move |_| counter.increment()))
}

#[compose]
fn consume_plain_child(value: MoveOnly) {
    assert_eq!(value.0, 7);
}

#[compose]
fn parent_with_bound_children(counter: model!(Counter), plain: MoveOnly) {
    let consume = consume_plain_child(plain);
    consume(cx);
    let child = child_counter_button(counter.clone());
    child(cx);
    let child = child_counter_button(counter.clone());
    child(cx);
    cx.mount(button("PARENT").on(Widget::Tap, "on Tap", move |_| counter.increment()));
}

#[compose]
fn qualified_ui_panel(counter: model!(Counter)) {
    let first = counter.clone();
    let second = counter.clone();
    cx.mount(button("ECSUI").on(Widget::Tap, "on Tap", move |_| first.increment()));
    cx.mount(button("CRATE").on(Widget::Tap, "on Tap", move |_| second.increment()));
    let child = child_counter_button(counter.clone());
    child(cx);
    let child = child_counter_button(counter.clone());
    child(cx);
}

#[compose]
fn tree_with_bound_children(counter: model!(Counter)) -> ecsui::ecs::Entity {
    cx.mount(
        column()
            .child(ecsui::ui::element::compose(child_counter_button(
                counter.clone(),
            )))
            .child(ecsui::ui::element::compose(child_counter_button(
                counter.clone(),
            )))
            .child(button("PARENT").on(Widget::Tap, "on Tap", move |_| counter.increment())),
    )
}

#[compose]
fn optional_counter_button(counter: model!(optional Counter)) -> ecsui::ecs::Entity {
    cx.mount(button("OPTIONAL").on(Widget::Tap, "on Tap", move |_| {
        if let Some(counter) = counter.as_ref() {
            counter.increment();
        }
    }))
}

#[compose]
fn tree_with_optional_children(counter: model!(optional Counter)) -> ecsui::ecs::Entity {
    cx.mount(
        column()
            .child(ecsui::ui::element::compose(optional_counter_button(
                counter.clone(),
            )))
            .child(ecsui::ui::element::compose(optional_counter_button(
                counter,
            ))),
    )
}

#[compose]
fn checked_panel<T: ecsui::core::model::BindType>(counter: model!(T), entered: &Cell<bool>) {
    entered.set(true);
}

#[compose]
fn checked_counter_panel(counter: model!(Counter), entered: &Cell<bool>) {
    entered.set(true);
}

#[compose]
fn checked_optional_panel(
    first: model!(CounterAlias),
    second: model!(optional Option<Counter>),
    entered: &Cell<bool>,
) {
    first.increment();
    if let Some(Some(second)) = second {
        second.increment();
    }
    entered.set(true);
}

#[test]
fn declared_models_are_all_validated_before_composition_side_effects() {
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    let first = app.add_model(Counter { count: 0 }).finish();
    let mut other = App::headless(32, 32);
    let foreign = other.add_model(Counter { count: 0 }).finish();
    let entered = Cell::new(false);
    let composition = checked_optional_panel(first.clone(), Some(Some(foreign.clone())), &entered);
    assert!(!entered.get());
    let result = catch_unwind(AssertUnwindSafe(|| {
        app.compose(root, composition);
    }));
    assert!(result.is_err());
    assert!(!entered.get());
    assert_eq!(first.count(), 0);
    assert_eq!(foreign.count(), 0);
}

#[test]
fn ended_registration_is_rejected_even_when_the_model_is_unused() {
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    let ended = {
        let mut other = App::headless(32, 32);
        other.add_model(Counter { count: 0 }).finish()
    };
    let entered = Cell::new(false);
    let result = catch_unwind(AssertUnwindSafe(|| {
        app.compose(root, checked_counter_panel(ended, &entered));
    }));
    assert!(result.is_err());
    assert!(!entered.get());
}

#[test]
fn optional_model_validation_preserves_absent_values_and_instance_identity() {
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    let first = app.add_model(Counter { count: 0 }).finish();
    let second = app.add_model(Counter { count: 10 }).finish();
    let entered = Cell::new(false);
    app.compose(root, |cx| {
        checked_optional_panel(first.clone(), None, &entered)(cx);
        checked_optional_panel(first.clone(), Some(None), &entered)(cx);
        checked_optional_panel(first.clone(), Some(Some(second.clone())), &entered)(cx);
    });
    assert!(entered.get());
    assert_eq!(first.count(), 3);
    assert_eq!(second.count(), 11);
}

#[test]
fn model_validation_uses_the_supplied_scope_and_restores_nested_owner() {
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    let first = app.add_model(Counter { count: 0 }).finish();
    let mut other = App::headless(32, 32);
    let other_root = other.spawn_root().id();
    let second = other.add_model(Counter { count: 10 }).finish();
    let entered = Cell::new(false);
    app.compose(root, |scope| {
        other.compose(other_root, |_| {
            checked_counter_panel(first, &entered)(scope);
            assert!(entered.get());
            second.increment();
            let result = catch_unwind(AssertUnwindSafe(|| {
                checked_counter_panel(second.clone(), &entered)(scope);
            }));
            assert!(result.is_err());
            second.increment();
            assert_eq!(second.count(), 12);
        });
    });
}

#[test]
fn shared_reactive_values_keep_their_own_access_rules() {
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    let mut other = App::headless(32, 32);
    let other_root = other.spawn_root().id();
    let signal = Signal::new(5_u32);
    let computed = other.compose(other_root, |_| Computed::new(|| 7_u32));
    let entered = Cell::new(false);
    app.compose(root, |cx| {
        checked_panel::<Signal<u32>>(signal, &entered)(cx);
        checked_panel::<Computed<u32>>(computed, &entered)(cx);
    });
    assert!(entered.get());
}

#[test]
fn declared_model_validation_does_not_allocate() {
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    let counter = app.add_model(Counter { count: 0 }).finish();
    let entered = Cell::new(false);
    let count = app.compose(root, |scope| {
        tracked_allocations(|| {
            for _ in 0..8 {
                checked_counter_panel(counter.clone(), &entered)(scope);
            }
        })
    });
    assert_eq!(count, 0);
    assert!(entered.get());
}

#[test]
fn unrelated_callbacks_do_not_capture_a_bound_model() {
    let mut app = App::headless(160, 48);
    let root = app.spawn_root().id();
    let counter = app.add_model(Counter { count: 0 }).finish();
    app.compose(root, mixed_capture_panel(counter.clone()));
    let buttons: Vec<_> = app.world.query::<Button>().collect();
    assert_eq!(buttons.len(), 2);
    for button in buttons {
        let event = GestureEvent::Tap {
            x: Fixed::ZERO,
            y: Fixed::ZERO,
            target: button,
        };
        {
            let decision =
                ecsui::__macro_support::dispatch_entity_gesture(&mut app.world, &event, 0).unwrap();
            ecsui::__macro_support::flush_entity_events(&mut app.world).unwrap();
            assert_eq!(decision, ecsui::input::event::BubbleControl::Prevent);
        };
    }
    assert_eq!(counter.count(), 1);
}

#[test]
fn generated_callbacks_share_only_free_model_references() {
    let mut app = App::headless(160, 48);
    let root = app.spawn_root().id();
    let counter = app.add_model(Counter { count: 13 }).finish();
    app.compose(root, scoped_capture_panel(counter.clone()));
    let buttons: Vec<_> = app.world.query::<Button>().collect();
    assert_eq!(buttons.len(), 9);
    for button in buttons {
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
    }
    assert_eq!(counter.count(), 13);
}

#[test]
fn generated_callbacks_share_implicit_format_captures() {
    let mut app = App::headless(160, 48);
    let root = app.spawn_root().id();
    let counter = app.add_model(Counter { count: 13 }).finish();
    app.compose(root, implicit_format_capture_panel(counter.clone()));
    let buttons: Vec<_> = app.world.query::<Button>().collect();
    assert_eq!(buttons.len(), 9);
    for button in buttons {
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
    }
    assert_eq!(counter.count(), 13);
    counter.increment();
    flush_signal_dirty(&mut app.world);
    let labels: Vec<_> = app.world.query::<Text>().collect();
    assert!(labels.iter().any(|&entity| {
        app.world
            .get::<Text>(entity)
            .unwrap()
            .resolve(app.world.resource())
            == "14"
    }));
}

#[test]
fn compose_maps_bound_model_parameters_to_handles() {
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    let counter = app.add_model(Counter { count: 0 }).finish();
    app.compose(root, increment_panel(counter.clone(), 3));
    app.compose(root, optional_panel(Some(counter.clone())));
    app.compose(
        root,
        alias_panel(
            counter.clone(),
            Some(Some(counter.clone())),
            Counter { count: 17 },
        ),
    );
    assert_eq!(counter.count(), 6);
}

#[test]
fn bound_model_is_shared_across_generated_callbacks() {
    let mut app = App::headless(320, 120);
    let root = app.spawn_root().id();
    let counter = app.add_model(Counter { count: 0 }).finish();
    app.compose(root, two_button_panel(counter.clone()));
    let labels: Vec<_> = app.world.query::<Text>().collect();
    let label = *labels
        .iter()
        .find(|entity| {
            app.world
                .get::<Text>(**entity)
                .unwrap()
                .resolve(app.world.resource())
                == "0"
        })
        .expect("counter label");
    assert_eq!(
        app.world
            .get::<Text>(label)
            .unwrap()
            .resolve(app.world.resource()),
        "0"
    );
    let buttons: Vec<_> = app.world.query::<Button>().collect();
    assert_eq!(buttons.len(), 2);
    for button in buttons {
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
    }
    flush_signal_dirty(&mut app.world);
    assert_eq!(counter.count(), 2);
    assert_eq!(
        app.world
            .get::<Text>(label)
            .unwrap()
            .resolve(app.world.resource()),
        "2"
    );
}

#[test]
fn bound_model_is_shared_across_child_compose_calls() {
    let mut app = App::headless(320, 120);
    let root = app.spawn_root().id();
    let counter = app.add_model(Counter { count: 0 }).finish();
    app.compose(
        root,
        parent_with_bound_children(counter.clone(), MoveOnly(7)),
    );

    let buttons: Vec<_> = app.world.query::<Button>().collect();
    assert_eq!(buttons.len(), 3);
    for button in buttons {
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
    }
    assert_eq!(counter.count(), 3);
}

#[test]
fn bound_model_is_shared_across_tree_child_compose_calls() {
    let mut app = App::headless(320, 120);
    let root = app.spawn_root().id();
    let counter = app.add_model(Counter { count: 0 }).finish();
    app.compose(root, tree_with_bound_children(counter.clone()));

    let buttons: Vec<_> = app.world.query::<Button>().collect();
    assert_eq!(buttons.len(), 3);
    for button in buttons {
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
    }
    assert_eq!(counter.count(), 3);
}

#[test]
fn bound_optional_model_is_shared_across_tree_children() {
    let mut app = App::headless(320, 120);
    let root = app.spawn_root().id();
    let counter = app.add_model(Counter { count: 0 }).finish();
    app.compose(root, tree_with_optional_children(Some(counter.clone())));

    let buttons: Vec<_> = app.world.query::<Button>().collect();
    assert_eq!(buttons.len(), 2);
    for button in buttons {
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
    }
    assert_eq!(counter.count(), 2);
}

#[test]
fn qualified_ui_paths_share_bound_models_in_trees_and_children() {
    let mut app = App::headless(320, 120);
    let root = app.spawn_root().id();
    let counter = app.add_model(Counter { count: 0 }).finish();
    app.compose(root, qualified_ui_panel(counter.clone()));

    let buttons: Vec<_> = app.world.query::<Button>().collect();
    assert_eq!(buttons.len(), 4);
    for button in buttons {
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
    }
    assert_eq!(counter.count(), 4);
}
