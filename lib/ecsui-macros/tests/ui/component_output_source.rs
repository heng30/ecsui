use ecsui::prelude::*;
use ecsui::ui::WidgetTexture;

#[component]
struct Consumer {
    #[depends_on(WidgetTexture)]
    source: u32,
}

fn main() {}
