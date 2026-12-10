use ecsui::input::event::contract::*;
use ecsui::ui::widgets::{Checkbox, Switch};

fn checkbox<E: Event>(_: EventKey<E>)
where
    E::Route: EntityRoute,
    E::Source: EntitySourceFor<Checkbox>,
{
}

fn main() {
    checkbox(Switch::Toggled);
}
