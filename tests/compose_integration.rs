use ecsui::app::App;
use ecsui::compose;
use ecsui::ecs::Entity;
use ecsui::ui::Parent;
use ecsui::ui::element::{column, row, text};
use ecsui::ui::widgets::Text;

#[compose]
fn hello_only() {
    cx.mount(text("scoped hello"));
}

#[test]
fn composition_spawns_widgets_under_app_parent() {
    let mut app = App::headless(64, 64);
    let root = app.spawn_root().id();

    app.compose(root, hello_only());
    let world = &app.world;

    let texts: Vec<Entity> = world.query::<Text>().collect();
    assert_eq!(texts.len(), 1);
    assert_eq!(world.get::<Parent>(texts[0]).unwrap().0, root);
}

#[compose]
fn call_helper() {
    hello_only()(cx);
    hello_only()(cx);
}

#[compose]
fn titled_row(title: &'static str) -> Entity {
    cx.mount(row().child(text(title)))
}

#[compose]
fn nested_helpers() -> Entity {
    cx.mount(
        column()
            .child(ecsui::ui::element::compose(titled_row("alpha")))
            .child(text("middle"))
            .child(ecsui::ui::element::compose(titled_row("beta"))),
    )
}

#[test]
fn ui_call_executes_compositions_in_the_current_scope() {
    let mut app = App::headless(64, 64);
    let root = app.spawn_root().id();

    app.compose(root, call_helper());
    let world = &app.world;

    let texts: Vec<Entity> = world.query::<Text>().collect();
    assert_eq!(
        texts.len(),
        2,
        "each ui!(hello_only()) invocation spawned one Text"
    );
    for &t in &texts {
        assert_eq!(world.get::<Parent>(t).unwrap().0, root);
    }
}

#[test]
fn compose_functions_are_tree_nodes() {
    let mut app = App::headless(64, 64);
    let root = app.spawn_root().id();

    let column = app.compose(root, nested_helpers());
    let world = &app.world;

    assert_eq!(world.get::<Parent>(column).unwrap().0, root);
    let children = &world.get::<ecsui::ui::Children>(column).unwrap().0;
    assert_eq!(children.len(), 3);
    for &child in children {
        assert_eq!(world.get::<Parent>(child).unwrap().0, column);
    }
    let first = world.get::<ecsui::ui::Children>(children[0]).unwrap().0[0];
    let last = world.get::<ecsui::ui::Children>(children[2]).unwrap().0[0];
    assert_eq!(
        world.get::<Text>(first).unwrap().resolve(world.resource()),
        "alpha"
    );
    assert_eq!(
        world
            .get::<Text>(children[1])
            .unwrap()
            .resolve(world.resource()),
        "middle"
    );
    assert_eq!(
        world.get::<Text>(last).unwrap().resolve(world.resource()),
        "beta"
    );
}
