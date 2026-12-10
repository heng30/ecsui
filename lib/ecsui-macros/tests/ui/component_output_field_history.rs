use ecsui::prelude::*;

#[component]
struct Consumer {
    #[retain_previous(ecsui::ui::WidgetTexture)]
    source: Entity,
}

fn main() {}
