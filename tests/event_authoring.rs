#[path = "support/tracking_allocator.rs"]
mod tracking_allocator;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use ecsui::app::App;
use ecsui::ecs::{Component, Entity, World};
use ecsui::input::event::BubbleControl;
use ecsui::input::event::contract::Event;
use ecsui::input::event::focus::{FocusChanged, Focusable};
use ecsui::input::event::gesture::{GestureEvent, Tap};
use ecsui::input::event::hover::HoverChanged;
use ecsui::input::event::press::{PressCancelled, Pressed, Released};
use ecsui::types::Fixed;
use ecsui::ui::element::{column, switch, text_input, view};
use ecsui::ui::widgets::switch::{Switch, Toggled};
use ecsui::{compose, event, model};
use tracking_allocator::tracked_allocations;

type TestApp =
    App<ecsui::surface::framebuf::FramebufSurface<fn(&[u8], ecsui::types::PhysicalRect)>>;

#[event]
fn count_submission(counter: model!(EventCounter)) {
    counter.increment();
}

#[compose]
fn text_notifications(
    block: model!(EventCounter),
    closure: model!(EventCounter),
    function: model!(EventCounter),
) {
    use ecsui::input::event::input::Key;
    use ecsui::ui::widgets::text_editing::{SelectionChanged, Submitted};
    let block_submitted = block.clone();
    let block_selected = block;
    let closure_submitted = closure.clone();
    let closure_selected = closure;
    cx.mount(
        column()
            .child(
                text_input()
                    .named("text_block")
                    .on(Submitted::EVENT, "on Submitted", move |_| {
                        block_submitted.increment()
                    })
                    .on(SelectionChanged::EVENT, "on SelectionChanged", move |_| {
                        block_selected.increment()
                    }),
            )
            .child(
                text_input()
                    .named("text_closure")
                    .on(Submitted::EVENT, "on Submitted", move |_: &Submitted| {
                        closure_submitted.increment()
                    })
                    .on(
                        SelectionChanged::EVENT,
                        "on SelectionChanged",
                        move |_: &SelectionChanged| closure_selected.increment(),
                    ),
            )
            .child(
                text_input()
                    .named("text_function")
                    .on_callback(
                        Submitted::EVENT,
                        count_submission::callback(function.clone()),
                    )
                    .on_callback(
                        SelectionChanged::EVENT,
                        count_submission::callback(function.clone()),
                    ),
            )
            .child(
                text_input()
                    .named("text_intercepted")
                    .on(Key::EVENT, "on Key", move |_: &Key| true)
                    .on_callback(Submitted::EVENT, count_submission::callback(function)),
            ),
    );
}

#[test]
fn text_notifications_share_authoring_forms_and_respect_key_consumption() {
    use ecsui::input::event::focus::FocusState;
    use ecsui::input::event::input::{InputEvent, KEY_RETURN};
    let mut app = App::headless(32, 32);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let counters =
        core::array::from_fn::<_, 3, _>(|_| app.add_model(EventCounter { value: 0 }).finish());
    app.compose(
        root,
        text_notifications(
            counters[0].clone(),
            counters[1].clone(),
            counters[2].clone(),
        ),
    );
    for (index, id) in [
        "text_block",
        "text_closure",
        "text_function",
        "text_intercepted",
    ]
    .into_iter()
    .enumerate()
    {
        let node = app.world.find_by_id(id).unwrap();
        app.world.insert_resource(FocusState {
            focused: Some(node),
        });
        for input in [
            InputEvent::TextCommitted(ecsui::input::event::input::TextCommitted::new("界")),
            InputEvent::Key {
                physical: None,
                code: KEY_RETURN,
                pressed: true,
                modifiers: Some(Default::default()),
                repeat: Some(false),
            },
        ] {
            ecsui::input::event::dispatch_input(&mut app.world, Some(root), &input, 0, 32, 32);
            app.tick();
        }
        if index < 3 {
            assert_eq!(counters[index].value(), 2);
        }
    }
    assert_eq!(counters[2].value(), 2);
}

#[derive(Debug, PartialEq, Eq)]
struct Marker(u32);

impl Component for Marker {}

struct Parent(Entity);

impl Component for Parent {}

#[model]
struct EventCounter {
    value: u32,
}

#[model]
impl EventCounter {
    fn increment(&mut self) {
        self.value += 1;
    }

    fn value(&self) -> u32 {
        self.value
    }
}

#[compose]
fn model_event(counter: model!(EventCounter)) {
    let action = counter.clone();
    cx.mount(view().named("counter_event").on_with_commands(
        Tap::EVENT,
        "on Tap",
        move |event, mut commands| {
            action.increment();
            commands.insert(event.target, Marker(action.value()));
        },
    ));
}

#[event]
fn count_focus(event: event!(FocusChanged), counter: model!(EventCounter)) {
    if event.focused {
        counter.increment();
    }
}

#[compose]
fn focus_panel(
    block: model!(EventCounter),
    closure: model!(EventCounter),
    function: model!(EventCounter),
) {
    let block_handler = block;
    let closure_handler = closure;
    let function_handler = function;
    cx.mount(
        column()
            .child(view().named("focus_block").attach(Focusable).on(
                FocusChanged::EVENT,
                "on FocusChanged",
                move |event| {
                    if event.focused {
                        block_handler.increment();
                    }
                },
            ))
            .child(view().named("focus_closure").attach(Focusable).on(
                FocusChanged::EVENT,
                "on FocusChanged",
                move |event: &FocusChanged| {
                    if event.focused {
                        closure_handler.increment();
                    }
                },
            ))
            .child(
                view()
                    .named("focus_function")
                    .attach(Focusable)
                    .on_callback(FocusChanged::EVENT, count_focus::callback(function_handler)),
            ),
    );
}

#[test]
fn focus_notifications_use_all_three_authoring_forms_without_pointer_feedback() {
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    let counters =
        core::array::from_fn::<_, 3, _>(|_| app.add_model(EventCounter { value: 0 }).finish());
    app.compose(
        root,
        focus_panel(
            counters[0].clone(),
            counters[1].clone(),
            counters[2].clone(),
        ),
    );
    for (index, id) in ["focus_block", "focus_closure", "focus_function"]
        .into_iter()
        .enumerate()
    {
        let node = app.world.find_by_id(id).unwrap();
        assert!(!app.world.has::<ecsui::ui::HitTarget>(node));
        dispatch(&mut app.world, &tap(node), index as u32);
        assert_eq!(counters[index].value(), 1);
    }
    assert!(counters.iter().all(|counter| counter.value() == 1));
}

#[event]
fn count_hover(event: event!(HoverChanged), counter: model!(EventCounter)) {
    if event.hovered {
        counter.increment();
    }
}

#[compose]
fn hover_panel(
    block: model!(EventCounter),
    closure: model!(EventCounter),
    function: model!(EventCounter),
) {
    let block_handler = block;
    let closure_handler = closure;
    let function_handler = function;
    cx.mount(
        column()
            .width(32)
            .height(32)
            .named("hover_block")
            .on(HoverChanged::EVENT, "on HoverChanged", move |event| {
                if event.hovered {
                    block_handler.increment();
                }
            })
            .child(
                column()
                    .width(32)
                    .height(32)
                    .named("hover_closure")
                    .on(
                        HoverChanged::EVENT,
                        "on HoverChanged",
                        move |event: &HoverChanged| {
                            if event.hovered {
                                closure_handler.increment();
                            }
                        },
                    )
                    .child(
                        view()
                            .width(32)
                            .height(32)
                            .named("hover_function")
                            .on_callback(
                                HoverChanged::EVENT,
                                count_hover::callback(function_handler),
                            )
                            .on(Tap::EVENT, "on Tap", |_| {}),
                    ),
            ),
    );
}

#[test]
fn hover_notifications_use_all_authoring_forms_and_preserve_container_hit_semantics() {
    use ecsui::input::event::input::{InputEvent, PointerKind};
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    let counters =
        core::array::from_fn::<_, 3, _>(|_| app.add_model(EventCounter { value: 0 }).finish());
    app.compose(
        root,
        hover_panel(
            counters[0].clone(),
            counters[1].clone(),
            counters[2].clone(),
        ),
    );
    app.render().unwrap();
    for id in ["hover_block", "hover_closure"] {
        let node = app.world.find_by_id(id).unwrap();
        assert!(!app.world.has::<ecsui::ui::HitTarget>(node));
    }
    ecsui::input::event::dispatch_input(
        &mut app.world,
        Some(root),
        &InputEvent::PointerMove {
            kind: PointerKind::Mouse,
            id: 0,
            x: 10.into(),
            y: 10.into(),
        },
        0,
        32,
        32,
    );
    ecsui::__macro_support::flush_entity_events(&mut app.world).unwrap();
    assert!(counters.iter().all(|counter| counter.value() == 1));
}

struct DropMarker(Rc<Cell<u32>>);

#[event]
fn count_cancel(event: event!(PressCancelled), counter: model!(EventCounter)) {
    assert_eq!(
        event.reason,
        ecsui::input::event::press::PressCancelReason::Gesture
    );
    counter.increment();
}

#[compose]
fn press_panel(
    down: model!(EventCounter),
    up: model!(EventCounter),
    cancel: model!(EventCounter),
) -> Entity {
    let up_handler = up;
    cx.mount(
        view()
            .width(32)
            .height(32)
            .named("press_panel")
            .on(Tap::EVENT, "on Tap", |_| {})
            .on(Pressed::EVENT, "on Pressed", move |_| down.increment())
            .on(Released::EVENT, "on Released", move |_: &Released| {
                up_handler.increment();
            })
            .on_callback(PressCancelled::EVENT, count_cancel::callback(cancel)),
    )
}

#[test]
fn press_notifications_support_inline_closure_and_typed_callbacks() {
    use ecsui::input::event::input::{InputEvent, PointerKind};
    let mut app = App::headless(32, 32);
    let root = app.spawn_root().id();
    let counters =
        core::array::from_fn::<_, 3, _>(|_| app.add_model(EventCounter { value: 0 }).finish());
    app.compose(
        root,
        press_panel(
            counters[0].clone(),
            counters[1].clone(),
            counters[2].clone(),
        ),
    );
    app.render().unwrap();
    for (now, input) in [
        (
            0,
            InputEvent::PointerDown {
                kind: PointerKind::Mouse,
                id: 0,
                x: 10.into(),
                y: 10.into(),
            },
        ),
        (
            10,
            InputEvent::PointerUp {
                kind: PointerKind::Mouse,
                id: 0,
                x: 10.into(),
                y: 10.into(),
            },
        ),
        (
            20,
            InputEvent::PointerDown {
                kind: PointerKind::Mouse,
                id: 0,
                x: 10.into(),
                y: 10.into(),
            },
        ),
        (
            30,
            InputEvent::PointerMove {
                kind: PointerKind::Mouse,
                id: 0,
                x: 30.into(),
                y: 10.into(),
            },
        ),
        (
            40,
            InputEvent::PointerUp {
                kind: PointerKind::Mouse,
                id: 0,
                x: 30.into(),
                y: 10.into(),
            },
        ),
    ] {
        ecsui::input::event::dispatch_input(&mut app.world, Some(root), &input, now, 32, 32);
        ecsui::__macro_support::flush_entity_events(&mut app.world).unwrap();
    }
    assert_eq!(
        counters.each_ref().map(|counter| counter.value()),
        [2, 1, 1]
    );
}

impl Component for DropMarker {}

impl Drop for DropMarker {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

fn event_capacity() -> ecsui::app::EventCapacity {
    ecsui::app::EventCapacity::new()
        .commands(
            ecsui::ecs::CommandCapacity::new()
                .insert::<Marker>(2)
                .insert::<DropMarker>(1)
                .set::<ecsui::ui::property::prop::SwitchOn>(1)
                .emit::<Toggled>(1),
        )
        .notifications::<Toggled>(1)
        .flush_limit(1)
}

fn fresh_app() -> (TestApp, Entity) {
    let mut app = App::headless(32, 32);
    app.with_default_widgets()
        .with_event_capacity(event_capacity());
    let root = app.spawn_root().id();
    (app, root)
}

fn tap(target: Entity) -> GestureEvent {
    GestureEvent::Tap {
        x: Fixed::ZERO,
        y: Fixed::ZERO,
        target,
    }
}

fn dispatch(world: &mut World, event: &GestureEvent, now_ms: u32) -> BubbleControl {
    let decision = ecsui::__macro_support::dispatch_entity_gesture(world, event, now_ms).unwrap();
    ecsui::__macro_support::flush_entity_events(world).unwrap();
    decision
}

#[event]
fn registered_model_commands(
    counter: model!(EventCounter),
    input: event!(Tap),
    node: entity!(),
    commands: commands!(),
) {
    assert_eq!(input.target, node);
    counter.increment();
    commands.insert(node, Marker(counter.value()));
}

fn propagate_tap(input: &Tap) -> bool {
    input.x < Fixed::ZERO
}

#[event]
fn aliased_resources(writes: res!(mut CaptureWrites), snapshot: res!(CaptureWrites)) {
    writes.0 += snapshot.0 + 1;
}

#[test]
fn callback_values_accept_functions_and_preserve_descriptor_requirements() {
    let mut first = App::headless(32, 32);
    let foreign = first.add_model(EventCounter { value: 0 }).finish();
    let mut app = App::headless(32, 32);
    app.with_event_capacity(event_capacity());
    app.add_resource(CaptureWrites::default());
    let local = app.add_model(EventCounter { value: 0 }).finish();
    let root = app.spawn_root().id();
    app.compose(root, |cx| {
        cx.mount(
            column()
                .child(
                    view()
                        .named("function")
                        .on(Tap::EVENT, "on Tap", propagate_tap),
                )
                .child(view().named("local").on_callback(
                    Tap::EVENT,
                    registered_model_commands::callback(local.clone()),
                ))
                .child(view().named("foreign").on_callback(
                    Tap::EVENT,
                    registered_model_commands::callback(foreign.clone()),
                ))
                .child(
                    view()
                        .named("alias")
                        .on_callback(Tap::EVENT, aliased_resources::callback()),
                ),
        );
    });
    let function = app.world.find_by_id("function").unwrap();
    let local_target = app.world.find_by_id("local").unwrap();
    let foreign_target = app.world.find_by_id("foreign").unwrap();
    let alias_target = app.world.find_by_id("alias").unwrap();
    assert!(app.world.has::<ecsui::ui::HitTarget>(function));
    assert!(app.world.has::<ecsui::ui::HitTarget>(local_target));
    assert!(!app.world.has::<ecsui::ui::HitTarget>(foreign_target));
    assert!(!app.world.has::<ecsui::ui::HitTarget>(alias_target));
    assert_eq!(
        dispatch(&mut app.world, &tap(function), 100),
        BubbleControl::Allow
    );
    assert_eq!(
        dispatch(&mut app.world, &tap(local_target), 200),
        BubbleControl::Prevent
    );
    assert_eq!(app.world.get::<Marker>(local_target), Some(&Marker(1)));
    assert_eq!(local.value(), 1);
    assert_eq!(foreign.value(), 0);
    assert_eq!(app.world.resource::<CaptureWrites>().unwrap().0, 0);
    let allocations = tracked_allocations(|| {
        dispatch(&mut app.world, &tap(function), 300);
    });
    assert_eq!(allocations, 0);

    let mut default_budget = App::headless(32, 32);
    let default_model = default_budget.add_model(EventCounter { value: 0 }).finish();
    let root = default_budget.spawn_root().id();
    default_budget.compose(root, |cx| {
        cx.mount(view().named("commands").on_callback(
            Tap::EVENT,
            registered_model_commands::callback(default_model.clone()),
        ));
    });
    let target = default_budget.world.find_by_id("commands").unwrap();
    assert_eq!(
        dispatch(&mut default_budget.world, &tap(target), 100),
        BubbleControl::Prevent
    );
    assert_eq!(default_budget.world.get::<Marker>(target), Some(&Marker(1)));
    assert_eq!(default_model.value(), 1);

    let mut no_budget = App::headless(32, 32);
    no_budget.with_event_capacity(ecsui::app::EventCapacity::new());
    let model = no_budget.add_model(EventCounter { value: 0 }).finish();
    let root = no_budget.spawn_root().id();
    no_budget.compose(root, |cx| {
        cx.mount(view().named("commands").on_callback(
            Tap::EVENT,
            registered_model_commands::callback(model.clone()),
        ));
    });
    let target = no_budget.world.find_by_id("commands").unwrap();
    assert!(!no_budget.world.has::<ecsui::ui::HitTarget>(target));
    assert_eq!(model.value(), 0);
}

#[event]
fn toggled_commands(
    input: event!(Toggled),
    recipient: Entity,
    markers: query!(Marker),
    commands: commands!(),
) {
    assert!(input.now);
    assert_eq!(markers.get(recipient), Some(&Marker(0)));
    commands.insert(recipient, Marker(1));
    assert_eq!(markers.get(recipient), Some(&Marker(0)));
}

#[event]
fn read_then_write(
    input: event!(Tap),
    parents: query!(Parent),
    markers: query!(Marker),
    commands: commands!(),
) {
    let target = input.target;
    let parent = parents.get(target).unwrap().0;
    assert_eq!(markers.get(parent).map(|marker| marker.0), Some(0));
    commands.insert(target, Marker(1));
    commands.insert(target, Marker(2));
    assert_eq!(markers.get(target).map(|marker| marker.0), Some(0));
}

#[test]
fn event_commands_apply_in_source_order_after_component_reads_end() {
    let (mut app, root) = fresh_app();
    let target = app.compose(root, |cx| {
        cx.mount(
            view()
                .attach(Marker(0))
                .on_callback(Tap::EVENT, read_then_write::callback()),
        )
    });
    let world = &mut app.world;
    world.insert(target, Parent(target));

    dispatch(world, &tap(target), 100);

    assert_eq!(world.get::<Marker>(target), Some(&Marker(2)));
}

#[test]
fn panicking_event_discards_commands_and_reuses_its_queue() {
    let (mut app, root) = fresh_app();
    let drops = Rc::new(Cell::new(0));
    let payload_drops = Rc::clone(&drops);
    let should_panic = Rc::new(Cell::new(true));
    let fail_once = Rc::clone(&should_panic);
    let target = app.compose(root, |cx| {
        cx.mount(view().attach(Marker(0)).on_with_commands(
            Tap::EVENT,
            "on Tap",
            move |event, mut commands| {
                if fail_once.replace(false) {
                    commands.insert(event.target, DropMarker(Rc::clone(&payload_drops)));
                    commands.insert(event.target, Marker(1));
                    panic!("event failed");
                }
                commands.insert(event.target, Marker(2));
            },
        ))
    });
    let world = &mut app.world;

    let result = catch_unwind(AssertUnwindSafe(|| {
        dispatch(world, &tap(target), 100);
    }));
    assert!(result.is_err());
    assert_eq!(drops.get(), 1);
    assert!(world.get::<DropMarker>(target).is_none());
    assert_eq!(world.get::<Marker>(target), Some(&Marker(0)));

    dispatch(world, &tap(target), 200);
    assert_eq!(world.get::<Marker>(target), Some(&Marker(2)));
}

#[test]
fn warmed_event_commands_do_not_allocate() {
    let (mut app, root) = fresh_app();
    let target = app.compose(root, |cx| {
        cx.mount(view().attach(Marker(0)).on_with_commands(
            Tap::EVENT,
            "on Tap",
            move |event, mut commands| {
                commands.insert(event.target, Marker(7));
            },
        ))
    });
    let world = &mut app.world;

    dispatch(world, &tap(target), 100);
    let allocations = tracked_allocations(|| {
        dispatch(world, &tap(target), 200);
    });

    assert_eq!(allocations, 0);
    assert_eq!(world.get::<Marker>(target), Some(&Marker(7)));
}

#[test]
fn foreign_registered_model_binding_is_skipped_without_blocking_local_bindings() {
    let mut first = App::headless(32, 32);
    let foreign = first.add_model(EventCounter { value: 0 }).finish();
    let mut second = App::headless(32, 32);
    second.with_event_capacity(event_capacity());
    let local = second.add_model(EventCounter { value: 0 }).finish();
    let target = second.spawn_root().id();
    second.world.insert(target, Marker(0));

    ecsui::__macro_support::install_entity_event(
        &mut second.world,
        target,
        Tap::EVENT,
        registered_model_commands::callback::<ecsui::__macro_support::NodeContext>(foreign.clone()),
    );
    assert!(!second.world.has::<ecsui::ui::HitTarget>(target));
    assert_eq!(
        dispatch(&mut second.world, &tap(target), 100),
        BubbleControl::Allow
    );
    assert_eq!(second.world.get::<Marker>(target), Some(&Marker(0)));
    assert_eq!(foreign.value(), 0);

    ecsui::__macro_support::install_entity_event(
        &mut second.world,
        target,
        Tap::EVENT,
        registered_model_commands::callback::<ecsui::__macro_support::NodeContext>(local.clone()),
    );
    assert_eq!(
        dispatch(&mut second.world, &tap(target), 200),
        BubbleControl::Prevent
    );
    assert_eq!(local.value(), 1);
    assert_eq!(foreign.value(), 0);
    assert_eq!(second.world.get::<Marker>(target), Some(&Marker(1)));
}

#[derive(Default)]
struct CaptureWrites(u32);

struct CaptureConfig<G> {
    game: G,
}

#[event]
fn capture_foreign_model(
    writes: res!(mut CaptureWrites),
    config: &'static CaptureConfig<EventCounterHandle>,
) {
    writes.0 += 1;
    config.game.increment();
}

#[test]
fn ordinary_captures_preserve_value_semantics_and_model_access_guards() {
    let mut first = App::headless(32, 32);
    let foreign = first.add_model(EventCounter { value: 0 }).finish();
    let config: &'static CaptureConfig<EventCounterHandle> = Box::leak(Box::new(CaptureConfig {
        game: foreign.clone(),
    }));
    let mut second = App::headless(32, 32);
    second.add_resource(CaptureWrites::default());
    let root = second.spawn_root().id();
    second.compose(root, |cx| {
        cx.mount(
            view()
                .named("foreign_capture")
                .on_callback(Tap::EVENT, capture_foreign_model::callback(config)),
        );
    });
    let target = second.world.find_by_id("foreign_capture").unwrap();
    assert!(second.world.has::<ecsui::ui::HitTarget>(target));
    let result = catch_unwind(AssertUnwindSafe(|| {
        dispatch(&mut second.world, &tap(target), 100);
    }));
    assert!(result.is_err());
    assert_eq!(second.world.resource::<CaptureWrites>().unwrap().0, 1);
    assert_eq!(foreign.value(), 0);
}

#[test]
fn warmed_model_event_and_commands_do_not_allocate() {
    let mut app = App::headless(32, 32);
    app.with_default_widgets()
        .with_event_capacity(event_capacity());
    let root = app.spawn_root().id();
    let counter = app.add_model(EventCounter { value: 0 }).finish();
    app.compose(root, model_event(counter.clone()));
    let target = app.world.find_by_id("counter_event").unwrap();
    let event = tap(target);

    assert_eq!(
        dispatch(&mut app.world, &event, 100),
        BubbleControl::Prevent
    );
    let allocations = tracked_allocations(|| {
        assert_eq!(
            dispatch(&mut app.world, &event, 200),
            BubbleControl::Prevent
        );
    });

    assert_eq!(allocations, 0);
    assert_eq!(counter.value(), 2);
    assert_eq!(app.world.get::<Marker>(target), Some(&Marker(2)));
}

#[test]
fn business_events_preserve_fields_and_deferred_commands() {
    let (mut app, root) = fresh_app();
    let recipient = app.compose(root, |tree| tree.spawn(Marker(0)));
    let switch = app.compose(root, |cx| {
        cx.mount(switch().on_callback(Toggled::EVENT, toggled_commands::callback(recipient)))
    });
    let world = &mut app.world;
    assert_eq!(
        ecsui::__macro_support::dispatch_entity_gesture(world, &tap(switch), 100).unwrap(),
        BubbleControl::Prevent
    );
    assert!(world.get::<Switch>(switch).unwrap().on);
    assert_eq!(world.get::<Marker>(recipient), Some(&Marker(0)));
    assert_eq!(
        ecsui::__macro_support::flush_entity_events(world).unwrap(),
        1
    );
    assert_eq!(world.get::<Marker>(recipient), Some(&Marker(1)));
}

mod third_party_notifications {
    use super::tracking_allocator::tracked_allocations;
    use ecsui::input::event::contract::{EntityNotification, Event, EventKey, WidgetSource};
    use ecsui::prelude::*;
    use ecsui::render::DrawCommand;
    use ecsui::surface::framebuf::FramebufSurface;
    use ecsui::ui::element::view;
    use std::cell::Cell;
    use std::rc::Rc;

    #[component]
    struct Pad {
        strength: u8,
    }

    struct PadHit {
        old: u8,
        new: u8,
    }

    impl Event for PadHit {
        type Route = EntityNotification;
        type Source = WidgetSource<Pad>;
        type Options = ();
    }

    impl Pad {
        #[allow(non_upper_case_globals, dead_code)]
        const Hit: EventKey<PadHit> = PadHit::EVENT;
    }

    #[model]
    struct Receipts {
        entries: [(u8, u8, u8); 9],
        len: usize,
    }

    #[model]
    impl Receipts {
        fn record(&mut self, entrance: u8, old: u8, new: u8) {
            self.entries[self.len] = (entrance, old, new);
            self.len += 1;
        }

        fn snapshot(&self) -> ([(u8, u8, u8); 9], usize) {
            (self.entries, self.len)
        }
    }

    #[model]
    struct Drive {
        pending: Option<(Entity, u8)>,
    }

    #[model]
    impl Drive {
        fn request(&mut self, node: Entity, strength: u8) {
            assert!(self.pending.is_none());
            self.pending = Some((node, strength));
        }

        fn pending(&self) -> Option<(Entity, u8)> {
            self.pending
        }

        fn clear_request(&mut self) {
            self.pending = None;
        }
    }

    #[event]
    fn record_hit(
        receipts: model!(Receipts),
        input: event!(PadHit),
        node: entity!(),
        pads: query!(Pad),
    ) {
        assert_eq!(
            pads.get(node).expect("notification source").strength,
            input.new
        );
        receipts.record(2, input.old, input.new);
    }

    #[event]
    fn record_closure_hit(
        receipts: model!(Receipts),
        input: event!(PadHit),
        node: entity!(),
        pads: query!(Pad),
    ) {
        assert_eq!(
            pads.get(node).expect("notification source").strength,
            input.new
        );
        receipts.record(1, input.old, input.new);
    }

    #[system]
    fn update_pad(drive: model!(Drive), pads: query!(mut Pad), commands: commands!()) {
        let Some((node, new)) = drive.pending() else {
            return;
        };
        drive.clear_request();
        let hit = {
            let pad = pads.get(node).expect("requested Pad");
            let old = pad.strength;
            pad.strength = new;
            PadHit { old, new }
        };
        commands.emit(node, hit);
    }

    struct PaintProbe(Rc<Cell<usize>>);

    #[view(component = Pad)]
    fn paint_pad(pad: component!(), probe: res!(PaintProbe), paint: paint!()) {
        probe.0.set(probe.0.get() + 1);
        paint.draw(&DrawCommand::Fill {
            area: paint.rect(),
            transform: paint.transform(),
            quad: paint.quad(),
            color: Color::rgb(pad.strength, 0, 0),
            radius: Fixed::ZERO,
            opa: 255,
        });
        paint.set_background_handled(true);
    }

    #[test]
    fn third_party_notifications_repaint_through_app_and_all_on_forms() {
        let pixel = Rc::new(Cell::new([0_u8; 4]));
        let paints = Rc::new(Cell::new(0_usize));
        let flushes = Rc::new(Cell::new(0_usize));
        let pixel_on_flush = pixel.clone();
        let flushes_on_flush = flushes.clone();
        let backend = FramebufSurface::new(8, 8, move |pixels, _| {
            let offset = (4 * 8 + 4) * 4;
            pixel_on_flush.set([
                pixels[offset],
                pixels[offset + 1],
                pixels[offset + 2],
                pixels[offset + 3],
            ]);
            flushes_on_flush.set(flushes_on_flush.get() + 1);
        });
        let mut app = App::new(backend);
        app.with_event_capacity(
            EventCapacity::new()
                .notifications::<PadHit>(1)
                .flush_limit(1),
        );
        app.with_default_widgets().with_widget(paint_pad::view());
        app.add_resource(PaintProbe(paints.clone()));
        let receipts = app
            .add_model(Receipts {
                entries: [(0, 0, 0); 9],
                len: 0,
            })
            .finish();
        let drive = app.add_model(Drive { pending: None }).finish();
        let block_receipts = receipts.clone();
        let root = app.spawn_root().id();
        let node = app.compose(root, |cx| {
            cx.mount(
                view()
                    .width(8)
                    .height(8)
                    .attach(Pad { strength: 1 })
                    .on(PadHit::EVENT, "on PadHit", move |event| {
                        block_receipts.record(0, event.old, event.new)
                    })
                    .on_callback(
                        PadHit::EVENT,
                        record_closure_hit::callback(receipts.clone()),
                    )
                    .on_callback(PadHit::EVENT, record_hit::callback(receipts.clone())),
            )
        });
        app.add_system(update_pad::system(drive.clone()));

        assert!(!app.tick());
        assert_eq!(pixel.get(), [1, 0, 0, 255]);
        assert_eq!(receipts.snapshot(), ([(0, 0, 0); 9], 0));
        assert_eq!((paints.get(), flushes.get()), (1, 1));

        assert!(!app.tick());
        assert_eq!(receipts.snapshot(), ([(0, 0, 0); 9], 0));
        assert_eq!((paints.get(), flushes.get()), (1, 1));

        drive.request(node, 7);
        assert!(!app.tick());
        let mut expected = [(0, 0, 0); 9];
        expected[..3].copy_from_slice(&[(0, 1, 7), (1, 1, 7), (2, 1, 7)]);
        assert_eq!(receipts.snapshot(), (expected, 3));
        assert_eq!(pixel.get(), [7, 0, 0, 255]);
        assert_eq!((paints.get(), flushes.get()), (2, 2));

        for (round, (old, new)) in [(7, 11), (11, 19)].into_iter().enumerate() {
            let allocations = tracked_allocations(|| {
                drive.request(node, new);
                assert!(!app.tick());
            });
            assert_eq!(allocations, 0);
            let offset = (round + 1) * 3;
            expected[offset..offset + 3].copy_from_slice(&[
                (0, old, new),
                (1, old, new),
                (2, old, new),
            ]);
            assert_eq!(receipts.snapshot(), (expected, offset + 3));
            assert_eq!(pixel.get(), [new, 0, 0, 255]);
            assert_eq!((paints.get(), flushes.get()), (round + 3, round + 3));
        }

        assert!(!app.tick());
        assert_eq!(receipts.snapshot(), (expected, 9));
        assert_eq!(pixel.get(), [19, 0, 0, 255]);
        assert_eq!((paints.get(), flushes.get()), (4, 4));
    }
}
