use ecsui::input::event::contract::*;
use ecsui::prelude::{Rotary, Wheel};

#[ecsui::component]
struct Node;

fn entity<E: Event>(_: EventKey<E>)
where
    E::Route: EntityRoute,
    E::Source: EntitySourceFor<Node>,
{
}

fn main() {
    entity(Wheel::EVENT);
    entity(Rotary::EVENT);
}
