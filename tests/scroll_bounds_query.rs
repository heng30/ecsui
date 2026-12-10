use ecsui::input::event::scroll::{ScrollBounds, ScrollConfig, ScrollOffset};
use ecsui::prelude::*;
use ecsui::render::DrawCommand;
use ecsui::ui::Widget;
use ecsui::ui::element::{lazy_list, view};
use ecsui::ui::property::prop;
use ecsui::ui::widgets::LazyList;
use std::cell::Cell;
use std::rc::Rc;

#[component]
struct Readout;

struct Observed(Rc<Cell<Option<ScrollBounds>>>);

#[view(component = Readout)]
fn readout(
    entity: entity!(),
    bounds: query!(ScrollBounds),
    observed: res!(Observed),
    paint: paint!(),
) {
    let bounds = bounds.get(entity).copied();
    observed.0.set(bounds);
    if let Some(bounds) = bounds {
        paint.draw(&DrawCommand::Fill {
            area: paint.rect(),
            transform: paint.transform(),
            quad: paint.quad(),
            color: Color::rgb(bounds.max_y.to_int() as u8, 0, 0),
            radius: Fixed::ZERO,
            opa: 255,
        });
    }
}

#[event]
fn read_on_tap(entity: entity!(), bounds: query!(ScrollBounds), observed: res!(Observed)) {
    observed.0.set(bounds.get(entity).copied());
}

#[compose]
fn panel() -> Entity {
    cx.mount(
        view()
            .width(40)
            .height(40)
            .attach(Readout)
            .attach(ScrollOffset::default())
            .attach(ScrollConfig {
                content_height: 80.into(),
                ..ScrollConfig::default()
            })
            .on_callback(Widget::Tap, read_on_tap::callback()),
    )
}

#[test]
fn published_geometry_is_readable_from_view_and_event_queries() {
    let mut app = App::headless(80, 80);
    app.with_default_widgets().with_widget(readout::view());
    let observed = Rc::new(Cell::new(None));
    app.add_resource(Observed(observed.clone()));
    let root = app.spawn_root().id();
    let node = app.compose(root, panel());
    app.render().unwrap();
    assert_eq!(observed.get().unwrap().max_y, 40);
    observed.set(None);
    app.world
        .get_mut::<ScrollConfig>(node)
        .unwrap()
        .content_height = 120.into();
    app.render_dirty().unwrap();
    assert_eq!(observed.get().unwrap().max_y, 80);
    observed.set(None);
    ecsui::__macro_support::dispatch_entity_gesture(
        &mut app.world,
        &ecsui::input::event::gesture::GestureEvent::Tap {
            target: node,
            x: 5.into(),
            y: 5.into(),
        },
        0,
    )
    .unwrap();
    assert_eq!(observed.get().unwrap().max_y, 80);
}

#[event]
fn create_cell(event: event!(ecsui::ui::widgets::lazy_list::CreateCell)) -> Entity {
    let item = event.item.clone();
    cx.mount(
        view()
            .height(20)
            .bind_property::<prop::BackgroundColor>(move || {
                if item.index().is_multiple_of(2) {
                    Color::rgb(0, 0, 255)
                } else {
                    Color::rgb(0, 255, 0)
                }
                .into()
            }),
    )
}

#[compose]
fn list() -> Entity {
    cx.mount(
        lazy_list(100_u32, 20)
            .width(80)
            .height(80)
            .on_callback(LazyList::CreateCell, create_cell::callback()),
    )
}

#[test]
fn lazy_list_bounds_cover_logical_items_instead_of_retained_cells() {
    let mut app = App::headless(80, 80);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let list = app.compose(root, list());
    app.render().unwrap();
    assert_eq!(
        app.world.get::<ScrollBounds>(list).unwrap().content_height,
        2000
    );
    app.world.get_mut::<LazyList>(list).unwrap().items = 3_u32.into();
    app.render_dirty().unwrap();
    assert_eq!(
        app.world.get::<ScrollBounds>(list).unwrap().max_y,
        Fixed::ZERO
    );
}
