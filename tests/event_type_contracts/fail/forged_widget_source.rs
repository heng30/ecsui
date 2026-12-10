use ecsui::ecs::Component;
use ecsui::input::event::contract::{EntitySourceFor, WidgetSource};

struct Pad;
struct Dial;
impl Component for Pad {}
impl Component for Dial {}

impl EntitySourceFor<Dial> for WidgetSource<Pad> {}

fn main() {}
