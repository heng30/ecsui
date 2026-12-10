#![deny(warnings)]

use ecsui::__macro_support::{
    EntityContext, EventListeners, ListenerSelector, NodeContext, NotificationCapacity,
    flush_notifications, prepare_notifications,
};
use ecsui::ecs::{CommandCapacity, Component};
use ecsui::input::event::contract::*;
use ecsui::input::event::gesture::Tap;

struct Pad;
impl Component for Pad {}

struct Hit {
    strength: u8,
}

impl Event for Hit {
    type Route = EntityNotification;
    type Source = WidgetSource<Pad>;
    type Options = ();
}

impl Pad {
    const HIT: EventKey<Hit> = Hit::EVENT;
}

struct Key;
impl Event for Key {
    type Route = InputFallback;
    type Source = InputSource;
    type Options = ();
}

struct Hits(u8);

#[ecsui::event]
fn hit_event(hit: event!(Hit), hits: res!(mut Hits)) {
    hits.0 += hit.strength;
}

#[ecsui::event]
fn emit_hit(node: entity!(), commands: commands!()) {
    commands.emit_always(node, Hit { strength: 7 });
}

fn entity<W: Component, E: Event>(_: EventKey<E>)
where
    E::Route: EntityRoute,
    E::Source: EntitySourceFor<W>,
{
}

fn app<E: Event>(_: EventKey<E>)
where
    E::Route: AppRoute,
    E::Source: AppEventSource,
{
}

fn notify<E: Event, R: EventResult<E::Route>>(_: EventKey<E>, result: R) {
    let _ = result.into_decision();
}

fn main() {
    entity::<Pad, Hit>(Pad::HIT);
    entity::<Pad, Key>(Key::EVENT);
    app(Key::EVENT);
    notify(Pad::HIT, ());
    let hit = Hit { strength: 7 };
    assert_eq!(hit.strength, 7);

    let mut world = ecsui::ecs::World::new();
    let node = world.spawn_empty();
    world.insert(node, Pad);
    world.insert_resource(Hits(0));
    let listeners = EventListeners::new(&mut world);
    listeners
        .reserve(ecsui::__macro_support::ListenerCapacity {
            listeners: 2,
            snapshot_steps: 2,
        })
        .unwrap();
    listeners
        .install_entity(
            &mut world,
            node,
            ListenerSelector::new(Pad::HIT, |(), _| true),
            hit_event::callback::<EntityContext<Pad>>(),
            CommandCapacity::default(),
        )
        .unwrap();
    listeners
        .install_entity(
            &mut world,
            node,
            ListenerSelector::new(Pad::HIT, |(), _| true),
            hit_event::callback::<NodeContext>(),
            CommandCapacity::default(),
        )
        .unwrap();
    prepare_notifications(
        &mut world,
        NotificationCapacity {
            records: 1,
            payload_bytes: 1,
            payload_alignment: 1,
        },
    )
    .unwrap();
    let sender = emit_hit::callback::<Tap, NodeContext>()
        .prepare(&mut world, CommandCapacity::new().emit::<Hit>(1))
        .unwrap();
    let input = Tap {
        x: ecsui::types::Fixed::ZERO,
        y: ecsui::types::Fixed::ZERO,
        target: node,
    };
    sender.invoke(&mut world, &input, node).unwrap();
    flush_notifications(&mut world, &listeners, 1)
        .unwrap()
        .unwrap();
    assert_eq!(world.resource::<Hits>().unwrap().0, 14);
}
