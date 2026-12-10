use ecsui::app::App;
use ecsui::core::model::SharedValue;
use ecsui::core::reactive::flush_signal_dirty;
use ecsui::ecs::{Entity, World};
use ecsui::input::event::contract::Event;
use ecsui::input::event::dispatch_input;
use ecsui::input::event::gesture::{GestureEvent, GestureSystem, Tap};
use ecsui::input::event::hit_test::hit_test;
use ecsui::input::event::input::InputEvent;
use ecsui::model;
use ecsui::render::{DrawCommand, DrawRequest, RenderError, RenderRoute, Renderer};
use ecsui::surface::FramebufferAccess;
use ecsui::text::{TextLayoutCapacity, WorkspaceCapacity};
use ecsui::types::{Color, Dimension, Fixed, Viewport};
use ecsui::ui::element::{column, fragment, pick, text, view};
use ecsui::ui::render_system;
use ecsui::ui::widgets::Text;
use ecsui::ui::{ComputedRect, branch};

#[path = "support/tracking_allocator.rs"]
mod tracking_allocator;
use tracking_allocator::tracked_allocations;

const FIRST_COLOR: Color = Color::rgb(241, 31, 42);
const SECOND_COLOR: Color = Color::rgb(27, 88, 239);

struct DeepLabel(u8);

impl core::fmt::Display for DeepLabel {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "DEEP {:03}", self.0)
    }
}

struct SecondLabel(u8);

impl core::fmt::Display for SecondLabel {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "SECOND {:03}", self.0)
    }
}

#[model]
struct Mode {
    #[observe]
    selected: u8,
}

#[model]
impl Mode {
    fn select(&mut self, selected: u8) {
        self.selected = selected;
    }
}

#[model]
struct BranchState {
    #[observe]
    selected: bool,
    #[observe]
    label: u8,
    first_taps: u32,
    second_taps: u32,
}

#[model]
impl BranchState {
    fn select(&mut self, selected: bool) {
        self.selected = selected;
    }

    fn set_label(&mut self, label: u8) {
        self.label = label;
    }

    fn tap_first(&mut self) {
        self.first_taps += 1;
    }

    fn tap_second(&mut self) {
        self.second_taps += 1;
    }

    fn tap_counts(&self) -> (u32, u32) {
        (self.first_taps, self.second_taps)
    }
}

fn dispatch_tap(world: &mut World, root: Entity, x: Fixed, y: Fixed, now_ms: u32) -> Entity {
    let target = hit_test(world, root, x, y, 128, 96).unwrap();
    dispatch_input(
        world,
        Some(root),
        &InputEvent::PointerDown {
            kind: ecsui::input::event::input::PointerKind::Mouse,
            id: 0,
            x,
            y,
        },
        now_ms,
        128,
        96,
    );
    dispatch_input(
        world,
        Some(root),
        &InputEvent::PointerUp {
            kind: ecsui::input::event::input::PointerKind::Mouse,
            id: 0,
            x,
            y,
        },
        now_ms + 50,
        128,
        96,
    );
    let event = world
        .resource_mut::<GestureSystem>()
        .unwrap()
        .events
        .buffer
        .pop()
        .unwrap();
    assert!(matches!(event, GestureEvent::Tap { target: tapped, .. } if tapped == target));
    {
        ecsui::__macro_support::dispatch_entity_gesture(world, &event, now_ms + 50).unwrap();
        ecsui::__macro_support::flush_entity_events(world).unwrap();
    };
    target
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

fn rendered_fills_and_hit(world: &mut World, root: Entity) -> (Vec<Color>, Option<Entity>) {
    let viewport = Viewport::new(64, 64, Fixed::ONE);
    render_system::try_update_layout(world, root, &viewport).unwrap();
    let hit = hit_test(world, root, 8.into(), 8.into(), 64, 64);
    let mut fills = FillColors::default();
    render_system::render(world, root, &viewport, &mut fills).unwrap();
    (fills.0, hit)
}

#[test]
fn observed_model_switches_cached_match_paint_and_hit_target_in_both_directions() {
    let mut app = App::headless(64, 64);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let mode = app.add_model(Mode { selected: 0 }).finish();
    let selection = mode.share();

    app.compose(root, |cx| {
        cx.mount(
            column()
                .width(Dimension::px(64))
                .height(Dimension::px(64))
                .child(
                    pick(move || Some(usize::from(selection.selected() != 0)))
                        .arm(
                            view()
                                .named("first")
                                .width(32)
                                .height(32)
                                .bg_color(FIRST_COLOR)
                                .on(Tap::EVENT, "on Tap", |_| {}),
                        )
                        .arm(fragment([
                            view()
                                .named("second")
                                .width(32)
                                .height(32)
                                .bg_color(SECOND_COLOR)
                                .on(Tap::EVENT, "on Tap", |_| {}),
                            view()
                                .named("second_extra")
                                .width(32)
                                .height(32)
                                .bg_color(SECOND_COLOR)
                                .on(Tap::EVENT, "on Tap", |_| {}),
                        ])),
                ),
        )
    });

    let first = app.world.find_by_id("first").unwrap();
    let second = app.world.find_by_id("second").unwrap();

    let (fills, hit) = rendered_fills_and_hit(&mut app.world, root);
    assert!(fills.contains(&FIRST_COLOR));
    assert!(!fills.contains(&SECOND_COLOR));
    assert_eq!(hit, Some(first));

    let model_allocations = tracked_allocations(|| mode.select(1));
    let flush_allocations = tracked_allocations(|| flush_signal_dirty(&mut app.world));
    let layout_allocations = tracked_allocations(|| {
        render_system::try_update_layout(&mut app.world, root, &Viewport::new(64, 64, Fixed::ONE))
            .unwrap();
    });
    let hit_allocations = tracked_allocations(|| {
        assert_eq!(
            hit_test(&app.world, root, 8.into(), 8.into(), 64, 64),
            Some(second)
        );
    });
    assert_eq!(
        (
            model_allocations,
            flush_allocations,
            layout_allocations,
            hit_allocations
        ),
        (0, 0, 0, 0),
        "first retained branch switch allocated"
    );
    let (fills, hit) = rendered_fills_and_hit(&mut app.world, root);
    assert!(!fills.contains(&FIRST_COLOR));
    assert!(fills.contains(&SECOND_COLOR));
    assert_eq!(hit, Some(second));
    assert!(branch::is_effectively_hidden(&app.world, first));

    let switch_back_allocations = tracked_allocations(|| {
        mode.select(0);
        flush_signal_dirty(&mut app.world);
        render_system::try_update_layout(&mut app.world, root, &Viewport::new(64, 64, Fixed::ONE))
            .unwrap();
        assert_eq!(
            hit_test(&app.world, root, 8.into(), 8.into(), 64, 64),
            Some(first)
        );
    });
    assert_eq!(
        switch_back_allocations, 0,
        "retained branch return allocated"
    );
    let (fills, hit) = rendered_fills_and_hit(&mut app.world, root);
    assert!(fills.contains(&FIRST_COLOR));
    assert!(!fills.contains(&SECOND_COLOR));
    assert_eq!(hit, Some(first));
    assert!(branch::is_effectively_hidden(&app.world, second));
    assert_eq!(app.world.find_by_id("first"), Some(first));
    assert_eq!(app.world.find_by_id("second"), Some(second));
    assert!(app.world.is_alive(first));
    assert!(app.world.is_alive(second));
}

#[test]
fn first_nested_bounded_text_branch_switch_reuses_full_frame_storage() {
    let mut app = App::headless(128, 96);
    app.with_default_widgets();
    app.with_text_layout_capacity(TextLayoutCapacity {
        layout_slots: 6,
        measurements: 6,
        lines: 24,
        runs: 40,
        glyphs: 64,
        carets: 96,
        workspace: WorkspaceCapacity {
            runs: 16,
            glyphs: 32,
            scratch_glyphs: 32,
            lines: 16,
        },
    })
    .unwrap();
    let root = app.spawn_root().id();
    let mode = app.add_model(Mode { selected: 0 }).finish();
    let selection = mode.share();
    let deep_label = mode.share();

    app.compose(root, |cx| {
        cx.mount(
            column()
                .width(128)
                .height(96)
                .child(
                    pick(move || Some(usize::from(selection.selected() != 0)))
                        .arm(
                            text(
                                Text::new("SHALLOW")
                                    .with_capacity(8)
                                    .expect("Text capacity"),
                            )
                            .named("shallow_text")
                            .width(128)
                            .height(16)
                            .font_size(8)
                            .bg_color(FIRST_COLOR)
                            .on(Tap::EVENT, "on Tap", |_| {}),
                        )
                        .arm(
                            column().width(128).height(32).child(
                                column()
                                    .width(128)
                                    .height(32)
                                    .child(
                                        text(Text::new_bounded(8).expect("Text capacity"))
                                            .named("deep_text")
                                            .width(128)
                                            .height(16)
                                            .font_size(8)
                                            .bg_color(SECOND_COLOR)
                                            .bind_text::<8, _>(move || {
                                                DeepLabel(deep_label.selected())
                                            })
                                            .on(Tap::EVENT, "on Tap", |_| {}),
                                    )
                                    .child(
                                        text(
                                            Text::new("SECOND")
                                                .with_capacity(8)
                                                .expect("Text capacity"),
                                        )
                                        .width(128)
                                        .height(16)
                                        .font_size(8),
                                    ),
                            ),
                        ),
                )
                .child(
                    text("TAIL")
                        .named("tail_text")
                        .width(128)
                        .height(16)
                        .font_size(8),
                ),
        )
    });

    let shallow = app.world.find_by_id("shallow_text").unwrap();
    let deep = app.world.find_by_id("deep_text").unwrap();
    let tail = app.world.find_by_id("tail_text").unwrap();
    app.render().unwrap();
    let shallow_frame = app
        .backend
        .framebuffer()
        .read_pixels()
        .expect("read pixels")
        .bytes()
        .to_vec();
    assert_eq!(
        app.world.get::<ComputedRect>(tail).unwrap().0.y,
        Fixed::from_int(16)
    );
    assert_eq!(
        hit_test(&app.world, root, 8.into(), 8.into(), 128, 96),
        Some(shallow)
    );

    let action_allocations = tracked_allocations(|| mode.select(1));
    let notify_allocations = tracked_allocations(|| flush_signal_dirty(&mut app.world));
    let render_allocations = tracked_allocations(|| app.render_dirty().unwrap());
    let hit_allocations = tracked_allocations(|| {
        assert_eq!(
            hit_test(&app.world, root, 8.into(), 8.into(), 128, 96),
            Some(deep)
        );
    });
    assert_eq!(
        (
            action_allocations,
            notify_allocations,
            render_allocations,
            hit_allocations
        ),
        (0, 0, 0, 0),
        "first nested bounded text branch switch allocated"
    );
    let deep_frame = app
        .backend
        .framebuffer()
        .read_pixels()
        .expect("read pixels")
        .bytes()
        .to_vec();
    assert_ne!(deep_frame, shallow_frame);
    let text = app.world.get::<Text>(deep).unwrap();
    assert_eq!(text.capacity(), Some(8));
    assert_eq!(text.resolve(app.world.resource()), "DEEP 001");
    assert_eq!(
        app.world.get::<ComputedRect>(tail).unwrap().0.y,
        Fixed::from_int(32)
    );
    assert!(app.world.is_alive(shallow));
    assert!(app.world.is_alive(deep));

    let action_allocations = tracked_allocations(|| mode.select(0));
    let notify_allocations = tracked_allocations(|| flush_signal_dirty(&mut app.world));
    let render_allocations = tracked_allocations(|| app.render_dirty().unwrap());
    let hit_allocations = tracked_allocations(|| {
        assert_eq!(
            hit_test(&app.world, root, 8.into(), 8.into(), 128, 96),
            Some(shallow)
        );
    });
    assert_eq!(
        (
            action_allocations,
            notify_allocations,
            render_allocations,
            hit_allocations
        ),
        (0, 0, 0, 0),
        "nested bounded text branch return allocated"
    );
    assert_eq!(
        app.backend
            .framebuffer()
            .read_pixels()
            .expect("read pixels")
            .bytes(),
        shallow_frame
    );
    assert_eq!(
        app.world.get::<ComputedRect>(tail).unwrap().0.y,
        Fixed::from_int(16)
    );
    assert_eq!(app.world.find_by_id("shallow_text"), Some(shallow));
    assert_eq!(app.world.find_by_id("deep_text"), Some(deep));
}

#[test]
fn cached_branch_routes_taps_and_reveals_hidden_state_without_rebuilding() {
    let mut app = App::headless(128, 96);
    app.with_default_widgets();
    app.with_text_layout_capacity(TextLayoutCapacity {
        layout_slots: 4,
        measurements: 4,
        lines: 16,
        runs: 24,
        glyphs: 48,
        carets: 64,
        workspace: WorkspaceCapacity {
            runs: 12,
            glyphs: 24,
            scratch_glyphs: 24,
            lines: 12,
        },
    })
    .unwrap();
    let root = app.spawn_root().id();
    let state = app
        .add_model(BranchState {
            selected: false,
            label: 1,
            first_taps: 0,
            second_taps: 0,
        })
        .finish();
    let selection = state.share();
    let label = state.share();
    let first_action = state.share();
    let second_action = state.share();

    app.compose(root, |cx| {
        cx.mount(
            column().width(128).height(96).child(
                pick(move || Some(usize::from(selection.selected())))
                    .arm(
                        text(Text::new("FIRST").with_capacity(10).expect("Text capacity"))
                            .named("branch_first")
                            .width(128)
                            .height(16)
                            .font_size(8)
                            .bg_color(FIRST_COLOR)
                            .on(Tap::EVENT, "on Tap", move |_| {
                                first_action.tap_first();
                            }),
                    )
                    .arm(
                        text(Text::new_bounded(10).expect("Text capacity"))
                            .named("branch_second")
                            .width(128)
                            .height(16)
                            .font_size(8)
                            .bg_color(SECOND_COLOR)
                            .bind_text::<10, _>(move || SecondLabel(label.label()))
                            .on(Tap::EVENT, "on Tap", move |_| {
                                second_action.tap_second();
                            }),
                    ),
            ),
        )
    });

    let first = app.world.find_by_id("branch_first").unwrap();
    let second = app.world.find_by_id("branch_second").unwrap();
    app.render().unwrap();
    assert!(branch::is_effectively_hidden(&app.world, second));
    assert_eq!(
        dispatch_tap(&mut app.world, root, 8.into(), 8.into(), 0),
        first
    );
    assert_eq!(state.tap_counts(), (1, 0));

    state.set_label(7);
    flush_signal_dirty(&mut app.world);
    app.render_dirty().unwrap();
    assert_eq!(state.tap_counts(), (1, 0));
    assert_eq!(
        hit_test(&app.world, root, 8.into(), 8.into(), 128, 96),
        Some(first)
    );

    let action_allocations = tracked_allocations(|| state.select(true));
    let notify_allocations = tracked_allocations(|| flush_signal_dirty(&mut app.world));
    let render_allocations = tracked_allocations(|| app.render_dirty().unwrap());
    assert_eq!(
        (action_allocations, notify_allocations, render_allocations),
        (0, 0, 0),
        "first cached branch reveal allocated"
    );
    assert!(branch::is_effectively_hidden(&app.world, first));
    assert_eq!(
        app.world
            .get::<Text>(second)
            .unwrap()
            .resolve(app.world.resource()),
        "SECOND 007"
    );
    assert_eq!(
        dispatch_tap(&mut app.world, root, 8.into(), 8.into(), 1_000),
        second
    );
    assert_eq!(state.tap_counts(), (1, 1));

    state.select(false);
    flush_signal_dirty(&mut app.world);
    app.render_dirty().unwrap();
    assert_eq!(
        dispatch_tap(&mut app.world, root, 8.into(), 8.into(), 2_000),
        first
    );
    assert_eq!(state.tap_counts(), (2, 1));
    dispatch_input(
        &mut app.world,
        Some(root),
        &InputEvent::PointerDown {
            kind: ecsui::input::event::input::PointerKind::Mouse,
            id: 0,
            x: 8.into(),
            y: 8.into(),
        },
        3_000,
        128,
        96,
    );
    state.select(true);
    flush_signal_dirty(&mut app.world);
    state.select(false);
    flush_signal_dirty(&mut app.world);
    dispatch_input(
        &mut app.world,
        Some(root),
        &InputEvent::PointerUp {
            kind: ecsui::input::event::input::PointerKind::Mouse,
            id: 0,
            x: 8.into(),
            y: 8.into(),
        },
        3_050,
        128,
        96,
    );
    assert!(
        !app.world
            .resource::<GestureSystem>()
            .unwrap()
            .events
            .buffer
            .iter()
            .any(|event| matches!(event, GestureEvent::Tap { .. })),
        "a press cannot survive hiding and revealing its cached branch"
    );
    assert_eq!(app.world.find_by_id("branch_first"), Some(first));
    assert_eq!(app.world.find_by_id("branch_second"), Some(second));
}
