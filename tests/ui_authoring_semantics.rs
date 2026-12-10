use std::cell::RefCell;

use ecsui::compose;
use ecsui::ecs::Entity;
use ecsui::ui::element::{El, column, compose, each, row, switch, text, view, walk};
use ecsui::ui::widgets::{Switch, Text};
use ecsui::ui::{Children, Parent, Style};

#[ecsui::component]
struct MountSeed(u8);

mod encapsulated {
    #[ecsui::component]
    pub struct PrivateState {
        pub value: u16,
        state: u16,
    }
    impl Default for PrivateState {
        fn default() -> Self {
            Self {
                value: 0,
                state: 42,
            }
        }
    }
    impl PrivateState {
        pub fn state(&self) -> u16 {
            self.state
        }
    }
}

#[test]
fn component_properties_preserve_private_default_state() {
    use encapsulated::PrivateState;
    let mut app = ecsui::app::App::headless(8, 8);
    let root = app.spawn_root().id();
    let entity = app.compose(root, |cx| {
        let mut component = PrivateState::default();
        component.value = 7;
        cx.mount(El::new(component))
    });
    let value = app.world.get::<PrivateState>(entity).unwrap();
    assert_eq!(value.value, 7);
    assert_eq!(value.state(), 42);
}

#[ecsui::model]
struct AttachmentModel {
    #[observe]
    value: u16,
}

#[ecsui::model]
impl AttachmentModel {
    fn set(&mut self, value: u16) {
        self.value = value;
    }
}

#[ecsui::component]
struct ModelAttachment {
    game: model!(AttachmentModel),
}

#[compose]
fn moved_model_attachment(game: model!(AttachmentModel)) {
    let width = game.clone();
    cx.mount(
        view()
            .bind_property::<ecsui::ui::property::prop::Width>(move || {
                ecsui::types::Dimension::px(i32::from(width.value()))
            })
            .attach(ModelAttachment { game }),
    );
}

#[test]
fn attachment_model_move_preserves_binding_capture_and_updates() {
    let mut app = ecsui::app::App::headless(32, 32);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let game = app.add_model(AttachmentModel { value: 7 }).finish();
    app.compose(root, moved_model_attachment(game.clone()));
    let entity = app
        .world
        .query::<ModelAttachment>()
        .iter()
        .next()
        .unwrap()
        .0;
    assert_eq!(
        app.world
            .get::<ModelAttachment>(entity)
            .unwrap()
            .game
            .value(),
        7
    );
    assert_eq!(
        app.world.get::<Style>(entity).unwrap().layout.width,
        ecsui::types::Dimension::px(7)
    );
    game.set(11);
    ecsui::core::reactive::flush_signal_dirty(&mut app.world);
    assert_eq!(
        app.world.get::<Style>(entity).unwrap().layout.width,
        ecsui::types::Dimension::px(11)
    );
}

#[derive(Default)]
struct MountProbe {
    entries: [Option<MountEntry>; 2],
    count: usize,
}

#[derive(Clone, Copy)]
struct MountEntry {
    seed: u8,
    on: Option<bool>,
    entity: Entity,
    parent: Option<Entity>,
    registered: bool,
}

#[compose]
fn static_label_with_consuming_capture(label: String) {
    let width = label.len() as i32;
    cx.mount(
        text(Text::new(label).with_capacity(32).expect("text capacity"))
            .bind_property::<ecsui::ui::property::prop::Width>(move || {
            ecsui::types::Dimension::px(width)
        }),
    );
}

#[test]
fn static_bounded_value_precedes_consuming_binding_capture() {
    let mut app = ecsui::app::App::headless(32, 32);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    app.compose(
        root,
        static_label_with_consuming_capture("label".to_owned()),
    );
    let entity = app.world.query::<Text>().iter().next().unwrap().0;
    assert_eq!(
        app.world
            .get::<Text>(entity)
            .unwrap()
            .resolve(app.world.resource()),
        "label"
    );
    assert_eq!(
        app.world.get::<Style>(entity).unwrap().layout.width,
        ecsui::types::Dimension::px(5)
    );
}

#[ecsui::event]
fn inspect_static_attachment(
    entity: entity!(),
    mounted: query!(MountSeed, optional Switch, optional Parent, optional ecsui::ui::NamedId),
    ids: res!(ecsui::ui::IdMap),
    probe: res!(mut MountProbe),
) {
    let (seed, switch, parent, name) = mounted.get(entity).unwrap();
    let seed = seed.0;
    let on = switch.map(|switch| switch.on);
    let parent = parent.map(|parent| parent.0);
    let registered = name.is_some_and(|id| ids.get(id.as_str()) == Some(entity));
    let index = probe.count;
    probe.entries[index] = Some(MountEntry {
        seed,
        on,
        entity,
        parent,
        registered,
    });
    probe.count += 1;
}

#[ecsui::view(component = MountSeed, name = "MountSeed", attach = inspect_static_attachment::callback())]
fn mount_seed_view() {}

#[compose]
fn static_attachment_tree(flag: ecsui::core::reactive::Signal<bool>) {
    cx.mount(
        column()
            .child(
                switch()
                    .named("mounted-switch")
                    .attach(MountSeed(7))
                    .bind_property::<ecsui::ui::property::prop::SwitchOn>(move || flag.get()),
            )
            .child(view().named("mounted-container").attach(MountSeed(9)))
            .child(row()),
    );
}

#[test]
fn static_attachments_initialize_once_before_reactive_values() {
    let mut app = ecsui::app::App::headless(32, 32);
    app.with_default_widgets()
        .with_widget(mount_seed_view::view());
    app.add_resource(MountProbe::default());
    let root = app.spawn_root().id();
    let flag = ecsui::core::reactive::Signal::new(true);
    app.compose(root, static_attachment_tree(flag));

    let probe = app.world.resource::<MountProbe>().unwrap();
    assert_eq!(probe.count, 2);
    let first = probe.entries[0].unwrap();
    assert_eq!((first.seed, first.on), (7, Some(false)));
    let switch = first.entity;
    assert!(
        app.world
            .get::<ecsui::ui::widgets::Switch>(switch)
            .unwrap()
            .on
    );
    let second = probe.entries[1].unwrap();
    assert_eq!((second.seed, second.on), (9, None));
    let container = second.entity;
    assert!(!app.world.has::<ecsui::ui::HitTarget>(container));
    assert!(!app.world.has::<ecsui::ui::InteractionFeedback>(container));
    let parent = app.world.get::<Parent>(switch).unwrap().0;
    assert_eq!(first.parent, Some(parent));
    assert_eq!(second.parent, Some(parent));
    assert!(first.registered && second.registered);
    assert_eq!(app.world.get::<Parent>(parent).unwrap().0, root);
    assert_eq!(
        app.world
            .get::<Children>(parent)
            .unwrap()
            .0
            .iter()
            .filter(|child| **child == switch)
            .count(),
        1
    );
}

#[derive(Debug, PartialEq, Eq)]
struct OrderedAttachment(u8);

impl ecsui::ecs::Component for OrderedAttachment {}

fn ordered_attachment(order: &RefCell<Vec<u8>>, value: u8) -> OrderedAttachment {
    order.borrow_mut().push(value);
    OrderedAttachment(value)
}

#[test]
fn attachment_expressions_keep_source_order_and_same_type_last_wins() {
    let mut app = ecsui::app::App::headless(64, 64);
    let root = app.spawn_root().id();
    let order = RefCell::new(Vec::new());

    app.compose(root, |cx| {
        cx.mount(
            view()
                .attach(ordered_attachment(&order, 1))
                .attach(ordered_attachment(&order, 2)),
        )
    });
    let world = &app.world;

    assert_eq!(&*order.borrow(), &[1, 2]);
    let entities: Vec<_> = world.query::<OrderedAttachment>().collect();
    assert_eq!(entities.len(), 1);
    assert_eq!(
        world.get::<OrderedAttachment>(entities[0]),
        Some(&OrderedAttachment(2))
    );
}

#[ecsui::component]
struct RowTag(u8);

#[compose]
fn indexed_rows(items: ecsui::core::reactive::Signal<Vec<u8>>) -> Entity {
    let cells = items.clone();
    cx.mount(column().child(each(
        move || items.get().len(),
        move |index| view().attach(RowTag(cells.get()[index])).child(view()),
    )))
}

#[compose]
fn keyed_rows(items: ecsui::core::reactive::Signal<Vec<u8>>) -> Entity {
    cx.mount(column().child(walk(
        move |buffer: &mut Vec<u8>| {
            buffer.clear();
            buffer.extend(items.get());
        },
        |item: &u8| *item,
        |item: &u8, _index| compose(lowercase_row(*item)),
    )))
}

#[compose]
fn lowercase_row(value: u8) -> Entity {
    cx.mount(view().attach(RowTag(value)).child(view()))
}

#[test]
fn reactive_row_roots_connect_once_and_keep_nested_children() {
    for keyed in [false, true] {
        let mut app = ecsui::app::App::headless(32, 32);
        let root = app.spawn_root().id();
        let items = ecsui::core::reactive::Signal::new(vec![1_u8, 2]);
        let list = if keyed {
            app.compose(root, keyed_rows(items.clone()))
        } else {
            app.compose(root, indexed_rows(items.clone()))
        };
        let original = app.world.get::<Children>(list).unwrap().0.clone();
        assert_eq!(original.len(), 2);
        items.set(if keyed { vec![2, 1, 3] } else { vec![1, 2, 3] });
        ecsui::core::reactive::flush_signal_dirty(&mut app.world);
        let rows = app.world.get::<Children>(list).unwrap().0.clone();
        assert_eq!(rows.len(), 3);
        let expected = if keyed {
            [original[1], original[0]]
        } else {
            [original[0], original[1]]
        };
        assert_eq!(&rows[..2], &expected);
        for (index, entity) in rows.iter().enumerate() {
            assert!(!rows[..index].contains(entity));
            assert_eq!(app.world.get::<Parent>(*entity).unwrap().0, list);
            let nested = &app.world.get::<Children>(*entity).unwrap().0;
            assert_eq!(nested.len(), 1);
            assert_eq!(app.world.get::<Parent>(nested[0]).unwrap().0, *entity);
        }
        assert_eq!(app.world.get::<RowTag>(rows[2]).unwrap().0, 3);
        let removed = rows[2];
        items.set(vec![1, 2]);
        ecsui::core::reactive::flush_signal_dirty(&mut app.world);
        assert_eq!(app.world.get::<Children>(list).unwrap().0, original);
        assert!(!app.world.is_alive(removed));
    }
}

#[compose]
fn lowercase_child(label: &'static str) -> Entity {
    cx.mount(text(label))
}

#[compose]
fn parent_with_lowercase_children() -> Entity {
    cx.mount(
        column()
            .child(compose(lowercase_child("first")))
            .child(compose(lowercase_child("second"))),
    )
}

#[test]
fn lowercase_compose_calls_remain_bare_tree_children() {
    let mut app = ecsui::app::App::headless(64, 64);
    let root = app.spawn_root().id();

    let column = app.compose(root, parent_with_lowercase_children());
    let world = &app.world;

    let children = &world
        .get::<Children>(column)
        .expect("Column has children")
        .0;
    assert_eq!(children.len(), 2);
    assert_eq!(world.get::<Parent>(children[0]).unwrap().0, column);
    assert_eq!(world.get::<Parent>(children[1]).unwrap().0, column);
    assert_eq!(
        world
            .get::<Text>(children[0])
            .unwrap()
            .resolve(world.resource()),
        "first"
    );
    assert_eq!(
        world
            .get::<Text>(children[1])
            .unwrap()
            .resolve(world.resource()),
        "second"
    );
}
