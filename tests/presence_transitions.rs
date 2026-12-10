use ecsui::anim::{
    EntityPresence, INTERACTIVE, Presence, PresencePhase, PropertyAnimationPool, SNAPPY,
    TransformState, Transition, ease, is_exiting,
};
use ecsui::core::model::{ModelItemId, ModelList};
use ecsui::core::reactive::{Signal, flush_signal_dirty};
use ecsui::ecs::{Entity, World};
use ecsui::prelude::*;
use ecsui::surface::framebuf::FramebufSurface;
use ecsui::types::{Dimension, PhysicalRect};
use ecsui::ui::element::{column, each, pick, rebuild, row, view, walk, when};
use ecsui::ui::layout::Position;
use ecsui::ui::property::prop;
use ecsui::ui::{Children, ComputedRect, Hidden, OffscreenRender, Style, branch};

#[path = "support/tracking_allocator.rs"]
mod tracking_allocator;
use tracking_allocator::tracked_allocations;

const TWEEN: Transition = Transition::tween(80, &ease::LINEAR);
const ENTER: Presence = TWEEN.slide_px(0, 12);
const EXIT: Presence = TWEEN.slide_px(20, 0);
const CARD: StylePreset = style! {
    enter: SNAPPY.slide_px(0, 12).scale(Fixed::from_ratio(7, 8)).fade(),
    exit: INTERACTIVE.fade(),
};
const SLIDE: StylePreset = style! { enter: ENTER, exit: EXIT };

type TestApp = App<FramebufSurface<fn(&[u8], PhysicalRect)>>;

fn find(app: &TestApp, name: &str) -> Entity {
    app.world.find_by_id(name).unwrap()
}

fn pose(world: &World, entity: Entity) -> TransformState {
    world
        .get::<TransformState>(entity)
        .copied()
        .unwrap_or_default()
}

fn finish(world: &mut World) {
    for _ in 0..36 {
        PropertyAnimationPool::advance(world);
    }
}

#[test]
fn const_presets_tuple_classes_and_direct_declarations_cascade_by_phase() {
    assert_eq!(
        tracked_allocations(|| {
            std::hint::black_box(CARD);
        }),
        0
    );
    let mut app = App::headless(96, 96);
    app.with_default_widgets().add_plugin(
        StyleSheetPlugin::new().class("slide", style!().with_enter(ENTER).with_exit(EXIT)),
    );
    let root = app.spawn_root().id();
    let styled = Signal::new(true);
    let read = styled.clone();
    app.compose(root, move |cx| {
        cx.mount(
            column()
                .child(
                    view()
                        .named("inline")
                        .bind_style(move || if read.get() { CARD } else { style!() }),
                )
                .child(
                    view()
                        .named("tuple")
                        .class("slide")
                        .style((CARD, style!(enter: EXIT))),
                )
                .child(
                    view()
                        .named("direct")
                        .class("slide")
                        .style(CARD)
                        .presence(Some(ENTER), None),
                )
                .child(view().named("class").class("slide")),
        )
    });
    app.render().unwrap();

    let get = |name, phase| {
        app.world
            .get::<EntityPresence>(find(&app, name))
            .unwrap()
            .get(phase)
    };
    assert_eq!(get("tuple", PresencePhase::Enter), Some(EXIT));
    assert_eq!(get("tuple", PresencePhase::Exit), Some(INTERACTIVE.fade()));
    assert_eq!(get("direct", PresencePhase::Enter), Some(ENTER));
    assert_eq!(get("direct", PresencePhase::Exit), Some(INTERACTIVE.fade()));
    assert_eq!(get("class", PresencePhase::Exit), Some(EXIT));
    assert_eq!(
        get("inline", PresencePhase::Enter).unwrap().scale_x(),
        Some(Fixed::from_ratio(7, 8))
    );

    styled.set(false);
    app.world
        .resource_mut::<StyleSheet>()
        .unwrap()
        .remove("slide");
    app.render().unwrap();
    for name in ["inline", "class"] {
        assert!(!app.world.has::<EntityPresence>(find(&app, name)));
    }
}

#[test]
fn initially_empty_cached_if_enters_and_can_reverse_an_exit() {
    let mut app = App::headless(80, 80);
    let root = app.spawn_root().id();
    let open = Signal::new(false);
    let read = open.clone();
    app.compose(root, move |cx| {
        cx.mount(when(
            move || read.get(),
            view()
                .named("card")
                .frame(20, 20)
                .presence(Some(ENTER), Some(EXIT)),
        ))
    });
    app.render().unwrap();
    let card = find(&app, "card");
    assert!(branch::is_effectively_hidden(&app.world, card));
    assert_eq!(pose(&app.world, card), TransformState::default());

    open.set(true);
    app.render().unwrap();
    assert_eq!(pose(&app.world, card).ty, Fixed::from_int(12));
    finish(&mut app.world);
    app.render().unwrap();

    open.set(false);
    flush_signal_dirty(&mut app.world);
    assert!(is_exiting(&app.world, card));
    PropertyAnimationPool::advance(&mut app.world);
    let mid = pose(&app.world, card);
    assert!(mid.tx > Fixed::ZERO && mid.tx < Fixed::from_int(20));

    open.set(true);
    flush_signal_dirty(&mut app.world);
    assert!(!is_exiting(&app.world, card));
    assert_eq!(pose(&app.world, card), mid);
    finish(&mut app.world);
    assert_eq!(pose(&app.world, card), TransformState::default());
    assert!(!branch::is_effectively_hidden(&app.world, card));
}

#[test]
fn cached_if_else_and_match_pin_the_exiting_arm_and_restore_its_layout() {
    let mut app = App::headless(96, 96);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let selected = Signal::new(false);
    let (read_if, read_match) = (selected.clone(), selected.clone());
    app.compose(root, move |cx| {
        cx.mount(
            column()
                .child(
                    row().child(
                        when(
                            move || read_if.get(),
                            view()
                                .named("if-next")
                                .frame(20, 20)
                                .bg_color(Color::rgb(0, 0, 255))
                                .presence(None, Some(EXIT)),
                        )
                        .otherwise(
                            view()
                                .named("if-old")
                                .frame(20, 20)
                                .bg_color(Color::rgb(255, 0, 0))
                                .presence(None, Some(EXIT)),
                        ),
                    ),
                )
                .child(
                    column().child(
                        pick(move || Some(usize::from(read_match.get())))
                            .arm(
                                view()
                                    .named("match-old")
                                    .frame(20, 20)
                                    .bg_color(Color::rgb(255, 0, 0))
                                    .presence(None, Some(EXIT)),
                            )
                            .arm(
                                view()
                                    .named("match-next")
                                    .frame(20, 20)
                                    .bg_color(Color::rgb(0, 0, 255))
                                    .presence(None, Some(EXIT)),
                            ),
                    ),
                ),
        )
    });
    app.render().unwrap();
    let pairs = [("if-old", "if-next"), ("match-old", "match-next")];
    let original = pairs.map(|(old, _)| app.world.get::<ComputedRect>(find(&app, old)).unwrap().0);

    selected.set(true);
    let frame = app.snapshot().unwrap().unwrap();
    let pixels = frame.read_pixels().unwrap();
    for ((old, next), rect) in pairs.into_iter().zip(original) {
        let old = find(&app, old);
        let next = find(&app, next);
        assert!(is_exiting(&app.world, old));
        assert_eq!(
            app.world.get::<Style>(old).unwrap().layout.position,
            Position::Absolute
        );
        assert_eq!(app.world.get::<ComputedRect>(old).unwrap().0, rect);
        assert_eq!(app.world.get::<ComputedRect>(next).unwrap().0, rect);
        assert_eq!(
            pixels.get_pixel(rect.x.to_int() + 1, rect.y.to_int() + 1),
            Color::rgb(255, 0, 0),
        );
    }
    finish(&mut app.world);
    for (old, _) in pairs {
        let old = find(&app, old);
        assert!(branch::is_effectively_hidden(&app.world, old));
        assert_eq!(
            app.world.get::<Style>(old).unwrap().layout.position,
            Position::Flex
        );
    }
}

#[test]
fn dynamic_match_and_indexed_walk_mount_then_retire_behind_new_live_roots() {
    let mut app = App::headless(128, 128);
    app.with_default_widgets()
        .add_plugin(StyleSheetPlugin::new().class("slide", SLIDE));
    let root = app.spawn_root().id();
    let selected = Signal::new(Some(16));
    let count = Signal::new(2usize);
    let (read, rows) = (selected.clone(), count.clone());
    app.compose(root, move |cx| {
        cx.mount(
            column()
                .child(
                    column()
                        .named("arms")
                        .child(rebuild(
                            move || read.get(),
                            |cx, value: &Option<i32>| {
                                if let Some(width) = *value {
                                    cx.mount(view().width(width).height(16).class("slide"));
                                }
                            },
                        ))
                        .child(view().named("arm-sibling").frame(16, 16)),
                )
                .child(column().named("rows").child(each(
                    move || rows.get(),
                    move |index| view().frame(16 + index as i32, 16).class("slide"),
                ))),
        )
    });
    app.render().unwrap();
    let arms = find(&app, "arms");
    let rows = find(&app, "rows");
    let first_arm = app.world.get::<Children>(arms).unwrap().0[0];
    let first_row = app.world.get::<Children>(rows).unwrap().0[0];
    let last_row = app.world.get::<Children>(rows).unwrap().0[1];
    for entity in [first_arm, first_row, last_row] {
        assert_eq!(pose(&app.world, entity), TransformState::default());
    }

    selected.set(Some(24));
    count.set(1);
    app.render().unwrap();
    let arm_children = &app.world.get::<Children>(arms).unwrap().0;
    let next_arm = arm_children[0];
    assert_eq!(
        arm_children.as_slice(),
        [next_arm, find(&app, "arm-sibling"), first_arm]
    );
    assert!(is_exiting(&app.world, first_arm));
    assert_eq!(pose(&app.world, next_arm).ty, Fixed::from_int(12));
    assert!(is_exiting(&app.world, last_row));

    count.set(2);
    app.render().unwrap();
    let row_children = &app.world.get::<Children>(rows).unwrap().0;
    let next_row = row_children[1];
    assert_ne!(next_row, last_row);
    assert_eq!(row_children.as_slice(), [first_row, next_row, last_row]);
    assert_eq!(pose(&app.world, next_row).ty, Fixed::from_int(12));
    finish(&mut app.world);
    assert!(!app.world.is_alive(first_arm));
    assert!(!app.world.is_alive(last_row));

    ecsui::anim::without_animation(|| count.set(3));
    app.render().unwrap();
    let snapped_row = app.world.get::<Children>(rows).unwrap().0[2];
    assert_eq!(pose(&app.world, snapped_row), TransformState::default());
}

#[model]
struct Item {
    #[observe]
    width: i32,
}

#[model]
impl Item {}

#[test]
fn keyed_rows_paint_after_reflowed_siblings_and_isolate_deleted_model_reads() {
    let mut app = App::headless(96, 96);
    app.with_default_widgets()
        .add_plugin(StyleSheetPlugin::new().class("slide", SLIDE));
    let root = app.spawn_root().id();
    let items = app
        .add_model(ModelList::from([Item { width: 12 }, Item { width: 20 }]))
        .finish();
    let read = items.clone();
    let generation = Signal::new(0);
    let read_generation = generation.clone();
    app.compose(root, move |cx| {
        cx.mount(
            column()
                .named("list")
                .child(view().named("sibling").frame(16, 16))
                .child(walk(
                    move |buffer: &mut Vec<(ModelItemId, ItemHandle)>| {
                        buffer.clear();
                        buffer.extend(read.entries());
                    },
                    |entry: &(ModelItemId, ItemHandle)| entry.0,
                    move |entry: &(ModelItemId, ItemHandle), _index| {
                        let item = entry.1.clone();
                        let generation = read_generation.clone();
                        view().class("slide").height(16).child(
                            view()
                                .bind_property::<prop::Width>(move || {
                                    Dimension::px(item.width() + generation.get())
                                })
                                .height(16),
                        )
                    },
                )),
        )
    });
    app.render().unwrap();
    let list = find(&app, "list");
    let sibling = find(&app, "sibling");
    let outgoing = app.world.get::<Children>(list).unwrap().0[1];
    let survivor = app.world.get::<Children>(list).unwrap().0[2];
    assert_eq!(pose(&app.world, outgoing), TransformState::default());
    let removed = items.entries().next().unwrap().0;
    items.remove(removed).unwrap();
    items.try_push(Item { width: 24 }).ok().unwrap();
    generation.set(1);
    app.render().unwrap();

    let children = &app.world.get::<Children>(list).unwrap().0;
    let incoming = children[2];
    assert_eq!(children.as_slice(), [sibling, survivor, incoming, outgoing]);
    assert!(is_exiting(&app.world, outgoing));
    assert_eq!(pose(&app.world, incoming).ty, Fixed::from_int(12));
    generation.set(2);
    flush_signal_dirty(&mut app.world);
    finish(&mut app.world);
    assert_eq!(
        app.world.get::<Children>(list).unwrap().0,
        [sibling, survivor, incoming]
    );
}

#[test]
fn cached_and_visible_class_presence_cycles_reuse_allocations_and_fade_offscreen() {
    let mut app = App::headless(96, 96);
    app.with_default_widgets().add_plugin(
        StyleSheetPlugin::new().class("motion", style!(enter: ENTER.fade(), exit: EXIT.fade())),
    );
    let root = app.spawn_root().id();
    let open = Signal::new(true);
    let (cached, visible) = (open.clone(), open.clone());
    app.compose(root, move |cx| {
        cx.mount(
            column()
                .child(when(
                    move || cached.get(),
                    view().named("cached").class("motion").frame(20, 20),
                ))
                .child(
                    view()
                        .named("visible")
                        .class("motion")
                        .frame(20, 20)
                        .bind_property::<prop::Visible>(move || visible.get())
                        .attach(OffscreenRender::new()),
                ),
        )
    });
    app.render().unwrap();
    let cached = find(&app, "cached");
    let visible = find(&app, "visible");
    let cycle = |app: &mut TestApp| {
        open.set(false);
        flush_signal_dirty(&mut app.world);
        assert!(is_exiting(&app.world, cached));
        assert!(is_exiting(&app.world, visible));
        PropertyAnimationPool::advance(&mut app.world);
        let opacity = app.world.get::<OffscreenRender>(visible).unwrap().opacity;
        assert!(opacity > 0 && opacity < 255);
        finish(&mut app.world);
        assert!(app.world.has::<Hidden>(visible));
        assert!(branch::is_effectively_hidden(&app.world, cached));
        open.set(true);
        flush_signal_dirty(&mut app.world);
        assert_eq!(
            app.world.get::<OffscreenRender>(visible).unwrap().opacity,
            0
        );
        assert_eq!(pose(&app.world, cached).ty, Fixed::from_int(12));
        finish(&mut app.world);
        assert_eq!(
            app.world.get::<OffscreenRender>(visible).unwrap().opacity,
            255
        );
    };
    for _ in 0..3 {
        cycle(&mut app);
    }
    assert_eq!(
        tracked_allocations(|| {
            for _ in 0..16 {
                cycle(&mut app);
            }
        }),
        0
    );
}
