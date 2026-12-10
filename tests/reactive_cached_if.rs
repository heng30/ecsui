mod support {
    include!("support/tracking_allocator.rs");
}

use std::cell::Cell;
use std::rc::Rc;

use ecsui::core::model::SharedValue;
use ecsui::core::reactive::{Signal, flush_signal_dirty};
use ecsui::ecs::{Entity, World};
use ecsui::input::event::gesture::GestureSelectors;
use ecsui::model;
use ecsui::render::{DrawCommand, DrawRequest, RenderError, RenderRoute, Renderer};
use ecsui::style;
use ecsui::types::{Color, Dimension, Fixed, Viewport};
use ecsui::ui::Widget;
use ecsui::ui::element::{column, compose, text, view, when};
use ecsui::ui::property::prop;
use ecsui::ui::render_system;
use ecsui::ui::{Children, Hidden, InteractionState, Style};
use ecsui::{input::event::hit_test::hit_test, ui};

use support::tracked_allocations;

struct BranchState(u32);

#[model]
struct VisibilityModel {
    #[observe]
    enabled: bool,
}

#[model]
impl VisibilityModel {
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
}

#[derive(Default)]
struct FillColors(Vec<Color>);

impl Renderer for FillColors {
    type TargetState = ();

    fn route(&self, _: &DrawRequest<'_, '_>) -> Result<RenderRoute, RenderError> {
        Ok(RenderRoute::Native)
    }

    fn submit(&mut self, draw: &::ecsui::render::PreparedDraw<'_>) -> Result<(), RenderError> {
        let request = &draw.request();
        if let DrawCommand::Fill { color, .. } = request.command {
            self.0.push(*color);
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), ::ecsui::render::RenderError> {
        Ok(())
    }
}

fn visible_children(world: &World, parent: Entity) -> Vec<Entity> {
    world
        .get::<Children>(parent)
        .unwrap()
        .0
        .iter()
        .copied()
        .filter(|&entity| !ui::branch::is_effectively_hidden(world, entity))
        .collect()
}

#[test]
fn cached_bindings_defer_display_but_keep_visibility_and_nested_selection_live() {
    let mut app = ecsui::app::App::headless(80, 80);
    let root = app.spawn_root().id();
    let outer = Signal::new(false);
    let inner = Signal::new(false);
    let value = Signal::new(10_u16);
    let visible = Signal::new(true);
    let (outer_read, inner_read, value_read, visible_read) =
        (outer.clone(), inner.clone(), value.clone(), visible.clone());
    let calls = Rc::new(Cell::new(0));
    let counted_width = calls.clone();
    app.compose(root, |cx| {
        cx.mount(when(
            move || outer_read.get(),
            column()
                .named("cached-root")
                .child(
                    view()
                        .named("display")
                        .bind_style(move || {
                            counted_width.set(counted_width.get() + 1);
                            style!(width: Dimension::from(value_read.get()))
                        })
                        .bind_visible(move || visible_read.get()),
                )
                .child(
                    when(
                        move || inner_read.get(),
                        view().named("nested-yes").width(10).height(10),
                    )
                    .otherwise(view().named("nested-no").width(10).height(10)),
                ),
        ));
    });
    assert_eq!(calls.get(), 1);
    let display = app.world.find_by_id("display").unwrap();
    let yes = app.world.find_by_id("nested-yes").unwrap();
    assert_eq!(calls.get(), 1);
    for width in [20, 30, 40] {
        value.set(width);
        flush_signal_dirty(&mut app.world);
    }
    assert_eq!(calls.get(), 1);
    inner.set(true);
    visible.set(false);
    flush_signal_dirty(&mut app.world);
    assert!(app.world.has::<Hidden>(display));
    assert!(!ui::branch::is_effectively_hidden(&app.world, yes));
    outer.set(true);
    flush_signal_dirty(&mut app.world);
    assert_eq!(calls.get(), 2);
    assert_eq!(
        app.world.get::<Style>(display).unwrap().layout.width,
        Dimension::from(40)
    );
    assert!(app.world.has::<Hidden>(display));
}

#[test]
fn reactive_if_keeps_all_roots_and_state_at_a_stable_position() {
    let mut app = ecsui::app::App::headless(80, 80);
    let root = app.spawn_root().id();
    let selected = Signal::new(false);
    let condition = selected.clone();
    let built_true = Rc::new(Cell::new(0));
    let built_false = Rc::new(Cell::new(0));
    let true_counter = Rc::clone(&built_true);
    let false_counter = Rc::clone(&built_false);

    app.compose(root, |cx| {
        let true_counter = Rc::clone(&true_counter);
        let false_counter = Rc::clone(&false_counter);
        cx.mount(
            column()
                .child(text("before").named("before"))
                .child(
                    when(
                        move || condition.get(),
                        compose(move |cx| {
                            true_counter.set(true_counter.get() + 1);
                            cx.mount(view().named("true-a").width(30).height(10));
                            cx.mount(view().named("true-b").width(30).height(10))
                        }),
                    )
                    .otherwise(compose(move |cx| {
                        false_counter.set(false_counter.get() + 1);
                        cx.mount(view().named("false-a").width(30).height(10));
                        cx.mount(view().named("false-b").width(30).height(10))
                    })),
                )
                .child(text("after").named("after")),
        );
    });

    let world = &mut app.world;
    let column = world.get::<Children>(root).unwrap().0[0];
    let all_children = world.get::<Children>(column).unwrap().0.clone();
    let lookup = |id| world.find_by_id(id).unwrap();
    let before = lookup("before");
    let true_a = lookup("true-a");
    let true_b = lookup("true-b");
    let false_a = lookup("false-a");
    let false_b = lookup("false-b");
    let after = lookup("after");
    assert_eq!(
        all_children,
        [before, true_a, true_b, false_a, false_b, after]
    );
    assert_eq!(built_true.get(), 1);
    assert_eq!(built_false.get(), 1);
    assert_eq!(
        visible_children(world, column),
        [before, false_a, false_b, after]
    );

    world.insert(true_a, BranchState(73));
    let first_switch_allocations = tracked_allocations(|| {
        selected.set(true);
        flush_signal_dirty(world);
    });
    assert_eq!(first_switch_allocations, 0);
    assert_eq!(
        visible_children(world, column),
        [before, true_a, true_b, after]
    );
    assert_eq!(world.get::<BranchState>(true_a).unwrap().0, 73);

    let repeated_switch_allocations = tracked_allocations(|| {
        selected.set(false);
        flush_signal_dirty(world);
        selected.set(true);
        flush_signal_dirty(world);
    });
    assert_eq!(repeated_switch_allocations, 0);
    assert_eq!(world.get::<Children>(column).unwrap().0, all_children);
    assert_eq!(world.get::<BranchState>(true_a).unwrap().0, 73);
    assert_eq!(built_true.get(), 1);
    assert_eq!(built_false.get(), 1);
}

#[test]
fn hidden_if_branches_leave_layout_and_hit_testing() {
    let mut app = ecsui::app::App::headless(80, 80);
    app.with_default_widgets();
    let app_root = app.spawn_root().id();
    let root = app.compose(app_root, |tree| tree.spawn(Style::default()));
    let selected = Signal::new(false);
    let condition = selected.clone();

    app.compose(root, |cx| {
        cx.mount(
            column()
                .width(Dimension::px(80))
                .height(Dimension::px(80))
                .child(
                    when(
                        move || condition.get(),
                        view()
                            .named("enabled")
                            .width(40)
                            .height(30)
                            .bg_color(Color::rgb(255, 0, 0))
                            .on(Widget::Tap, "on Tap", move |_| {}),
                    )
                    .otherwise(
                        view()
                            .named("disabled")
                            .width(40)
                            .height(30)
                            .bg_color(Color::rgb(0, 0, 255))
                            .on(Widget::Tap, "on Tap", move |_| {}),
                    ),
                ),
        );
    });

    let world = &mut app.world;
    let enabled = world.find_by_id("enabled").unwrap();
    let disabled = world.find_by_id("disabled").unwrap();
    let viewport = Viewport::new(80, 80, Fixed::ONE);
    render_system::try_update_layout(world, root, &viewport).unwrap();
    assert_eq!(
        hit_test(world, root, 10.into(), 10.into(), 80, 80),
        Some(disabled)
    );
    let mut paints = FillColors::default();
    render_system::render(world, root, &viewport, &mut paints).unwrap();
    assert_eq!(paints.0, [Color::rgb(0, 0, 255)]);
    world.insert(disabled, InteractionState::Hovered);

    let switch_allocations = tracked_allocations(|| {
        selected.set(true);
        flush_signal_dirty(world);
    });
    assert_eq!(switch_allocations, 0);
    assert!(world.get::<InteractionState>(disabled).is_none());
    assert_eq!(hit_test(world, root, 10.into(), 10.into(), 80, 80), None);
    render_system::try_update_layout(world, root, &viewport).unwrap();
    assert_eq!(
        hit_test(world, root, 10.into(), 10.into(), 80, 80),
        Some(enabled)
    );
    paints.0.clear();
    render_system::render(world, root, &viewport, &mut paints).unwrap();
    assert_eq!(paints.0, [Color::rgb(255, 0, 0)]);
    assert!(ui::branch::is_effectively_hidden(world, disabled));
    assert!(!ui::branch::is_effectively_hidden(world, enabled));
}

#[test]
fn reactive_if_without_else_can_hide_every_arm() {
    let mut app = ecsui::app::App::headless(80, 80);
    let root = app.spawn_root().id();
    let mode = Signal::new(0u8);
    let condition = mode.clone();

    app.compose(root, |cx| {
        let first = condition.clone();
        cx.mount(
            column().child(
                when(
                    move || first.get() == 1,
                    view().named("one").width(20).height(20),
                )
                .or_when(
                    move || condition.get() == 2,
                    view().named("two").width(20).height(20),
                ),
            ),
        );
    });

    let world = &mut app.world;
    let column = world.get::<Children>(root).unwrap().0[0];
    let one = world.find_by_id("one").unwrap();
    let two = world.find_by_id("two").unwrap();
    assert!(visible_children(world, column).is_empty());

    let allocations = tracked_allocations(|| {
        mode.set(1);
        flush_signal_dirty(world);
        mode.set(2);
        flush_signal_dirty(world);
        mode.set(0);
        flush_signal_dirty(world);
    });
    assert_eq!(allocations, 0);
    assert!(visible_children(world, column).is_empty());
    assert!(world.is_alive(one));
    assert!(world.is_alive(two));
}

#[test]
fn branch_visibility_does_not_override_a_roots_own_visible_binding() {
    let mut app = ecsui::app::App::headless(80, 80);
    let root = app.spawn_root().id();
    let selected = Signal::new(false);
    let own_visible = Signal::new(false);
    let condition = selected.clone();
    let own_binding = own_visible.clone();

    app.compose(root, |cx| {
        cx.mount(
            column().child(
                when(
                    move || condition.get(),
                    view()
                        .named("gated")
                        .bind_property::<prop::Visible>(move || own_binding.get())
                        .width(20)
                        .height(20),
                )
                .otherwise(view().named("fallback").width(20).height(20)),
            ),
        );
    });

    let world = &mut app.world;
    let gated = world.find_by_id("gated").unwrap();
    let fallback = world.find_by_id("fallback").unwrap();
    assert!(world.has::<Hidden>(gated));
    assert!(!world.has::<Hidden>(fallback));

    let first_select_allocations = tracked_allocations(|| {
        selected.set(true);
        flush_signal_dirty(world);
    });
    assert_eq!(first_select_allocations, 0);
    assert!(world.has::<Hidden>(gated));
    assert!(ui::branch::is_effectively_hidden(world, fallback));

    let own_visibility_allocations = tracked_allocations(|| {
        own_visible.set(true);
        flush_signal_dirty(world);
    });
    assert_eq!(own_visibility_allocations, 0);
    assert!(!world.has::<Hidden>(gated));

    selected.set(false);
    flush_signal_dirty(world);
    assert!(ui::branch::is_effectively_hidden(world, gated));
    own_visible.set(false);
    flush_signal_dirty(world);
    own_visible.set(true);
    flush_signal_dirty(world);
    assert!(!world.has::<Hidden>(gated));
    assert!(ui::branch::is_effectively_hidden(world, gated));
    assert!(!ui::branch::is_effectively_hidden(world, fallback));

    selected.set(true);
    flush_signal_dirty(world);
    assert!(!world.has::<Hidden>(gated));
}

#[test]
fn model_observation_switches_a_cached_branch_without_allocating() {
    let mut app = ecsui::app::App::headless(64, 64);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let model = app.add_model(VisibilityModel { enabled: false }).finish();
    let condition = model.share();

    app.compose(root, |cx| {
        let read = condition.clone();
        cx.mount(
            column().child(
                when(
                    move || read.enabled(),
                    view().named("enabled").width(20).height(20),
                )
                .otherwise(view().named("disabled").width(20).height(20)),
            ),
        );
    });

    let enabled = app.world.find_by_id("enabled").unwrap();
    let disabled = app.world.find_by_id("disabled").unwrap();
    assert!(ui::branch::is_effectively_hidden(&app.world, enabled));
    assert!(!ui::branch::is_effectively_hidden(&app.world, disabled));

    assert_eq!(
        tracked_allocations(|| {
            model.set_enabled(true);
            flush_signal_dirty(&mut app.world);
        }),
        0,
    );
    assert!(!ui::branch::is_effectively_hidden(&app.world, enabled));
    assert!(ui::branch::is_effectively_hidden(&app.world, disabled));

    assert_eq!(
        tracked_allocations(|| {
            model.set_enabled(false);
            flush_signal_dirty(&mut app.world);
        }),
        0,
    );
    assert!(ui::branch::is_effectively_hidden(&app.world, enabled));
    assert!(!ui::branch::is_effectively_hidden(&app.world, disabled));
}
