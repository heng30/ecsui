use ecsui::__macro_support::NodeContext;
use ecsui::input::event::input::Wheel;
use ecsui::input::event::lifecycle::Started;

#[ecsui::event]
fn wheel(input: event!(Wheel)) {
    let _ = input;
}

#[ecsui::event]
fn started(input: event!(Started)) {
    let _ = input;
}

fn main() {
    let _ = wheel::callback::<NodeContext>();
    let _ = started::callback::<NodeContext>();
}
