use crate::app::App;
use crate::core::reactive::{Signal, flush_signal_dirty};
use crate::ui::element::{button, column, each, pick, row, text, view, walk, when};
use crate::ui::layout::{FlexDirection, LayoutStyle, Position};
use crate::ui::widgets::{Button, Text};
use crate::ui::{Children, Style};

#[test]
fn mounts_children_under_their_parent_in_source_order() {
    let mut app = App::headless(128, 128);
    let root = app.spawn_root().id();

    let node = app.compose(root, |cx| {
        cx.mount(
            column()
                .child(text("hello"))
                .child(row().child(button("OK"))),
        )
    });

    let world = &app.world;
    let outer = world.get::<Children>(node).expect("outer children");
    assert_eq!(outer.0.len(), 2, "column owns both direct children");

    let inner = world.get::<Children>(outer.0[1]).expect("row children");
    assert_eq!(inner.0.len(), 1);

    let row_style = world.get::<Style>(outer.0[1]).expect("row style");
    assert_eq!(row_style.layout.direction, FlexDirection::Row);

    assert_eq!(world.query::<Text>().collect().len(), 2);
    assert_eq!(world.query::<Button>().collect().len(), 1);
}

#[test]
fn layout_patch_keeps_the_container_direction() {
    let mut app = App::headless(128, 128);
    let root = app.spawn_root().id();

    let node = app.compose(root, |cx| {
        cx.mount(column().layout(LayoutStyle {
            position: Position::Absolute,
            ..LayoutStyle::default()
        }))
    });

    let style = app.world.get::<Style>(node).expect("style");
    assert_eq!(style.layout.direction, FlexDirection::Column);
    assert_eq!(style.layout.position, Position::Absolute);
}

#[test]
fn when_switches_visibility_without_rebuilding() {
    let mut app = App::headless(80, 80);
    let root = app.spawn_root().id();
    let show = Signal::new(false);
    let read = show.clone();

    let column = app.compose(root, |cx| {
        cx.mount(
            column().child(
                when(move || read.get(), view().width(20).height(20))
                    .otherwise(view().width(10).height(10)),
            ),
        )
    });

    let world = &mut app.world;
    let arms = world.get::<Children>(column).unwrap().0.clone();
    assert_eq!(arms.len(), 2, "both arms are built once");
    assert!(crate::ui::branch::is_effectively_hidden(world, arms[0]));
    assert!(!crate::ui::branch::is_effectively_hidden(world, arms[1]));

    show.set(true);
    flush_signal_dirty(world);

    assert!(!crate::ui::branch::is_effectively_hidden(world, arms[0]));
    assert!(crate::ui::branch::is_effectively_hidden(world, arms[1]));
    assert!(world.is_alive(arms[0]) && world.is_alive(arms[1]));
}

#[test]
fn named_and_attach_reach_the_spawned_node() {
    use crate::ui::HitTarget;

    let mut app = App::headless(64, 64);
    let root = app.spawn_root().id();

    let node = app.compose(root, |cx| cx.mount(view().named("probe").attach(HitTarget)));

    let world = &app.world;
    assert_eq!(world.find_by_id("probe"), Some(node));
    assert!(world.has::<HitTarget>(node));
}

#[test]
fn each_grows_and_retires_rows_in_place() {
    let mut app = App::headless(80, 80);
    let root = app.spawn_root().id();
    let count = Signal::new(1usize);
    let read = count.clone();

    let column = app.compose(root, |cx| {
        cx.mount(column().child(each(
            move || read.get(),
            |index| view().named(format!("row{index}")),
        )))
    });

    let world = &mut app.world;
    let rows = |world: &crate::ecs::World| world.get::<Children>(column).unwrap().0.clone();

    assert_eq!(rows(world).len(), 1);
    assert_eq!(world.find_by_id("row0"), Some(rows(world)[0]));

    let first = rows(world)[0];
    count.set(3);
    flush_signal_dirty(world);
    let grown = rows(world);
    assert_eq!(grown.len(), 3, "only the new indices are mounted");
    assert_eq!(grown[0], first, "an existing row is not rebuilt");
    assert_eq!(world.find_by_id("row2"), Some(grown[2]));

    count.set(1);
    flush_signal_dirty(world);
    let shrunk = rows(world);
    assert_eq!(shrunk[0], first, "the surviving row is kept");
    assert_eq!(shrunk.len(), 1, "extra rows leave the parent");
}

#[test]
fn pick_switches_arms_without_rebuilding() {
    let mut app = App::headless(80, 80);
    let root = app.spawn_root().id();
    let selection = Signal::new(Some(0usize));
    let read = selection.clone();

    let column = app.compose(root, |cx| {
        cx.mount(
            column().child(
                pick(move || Some(usize::from(read.get().is_none())))
                    .arm(view().width(20).height(20).named("hit"))
                    .arm(view().width(10).height(10).named("miss")),
            ),
        )
    });

    let world = &mut app.world;
    let arms = world.get::<Children>(column).unwrap().0.clone();
    assert_eq!(arms.len(), 2, "both arms are built once");
    assert!(!crate::ui::branch::is_effectively_hidden(world, arms[0]));
    assert!(crate::ui::branch::is_effectively_hidden(world, arms[1]));

    selection.set(None);
    flush_signal_dirty(world);

    assert!(crate::ui::branch::is_effectively_hidden(world, arms[0]));
    assert!(!crate::ui::branch::is_effectively_hidden(world, arms[1]));
    assert!(world.is_alive(arms[0]) && world.is_alive(arms[1]));
}

#[test]
fn walk_reuses_rows_by_key() {
    let mut app = App::headless(80, 80);
    let root = app.spawn_root().id();
    let keys = Signal::new(vec![1u32, 2, 3]);
    let read = keys.clone();

    let column = app.compose(root, |cx| {
        cx.mount(column().child(walk(
            move |buffer: &mut Vec<u32>| buffer.extend(read.get()),
            |key: &u32| *key,
            |key: &u32, _index| view().named(format!("row{key}")),
        )))
    });

    let world = &mut app.world;
    let rows = |world: &crate::ecs::World| world.get::<Children>(column).unwrap().0.clone();
    let by_name = |world: &crate::ecs::World, name: &str| world.find_by_id(name).unwrap();

    let first = rows(world);
    assert_eq!(first.len(), 3);
    assert_eq!(first[0], by_name(world, "row1"));

    keys.set(vec![3, 1, 4]);
    flush_signal_dirty(world);

    let next = rows(world);
    assert_eq!(next.len(), 3, "one row retires and one is added");
    assert_eq!(next[0], by_name(world, "row3"));
    assert_eq!(next[0], first[2], "an existing key keeps its entity");
    assert_eq!(next[1], first[0], "rows follow the new order");
    assert!(world.find_by_id("row2").is_none() || next.iter().all(|e| *e != first[1]));
    assert_eq!(app.world.find_by_id("row4"), Some(next[2]));
}
