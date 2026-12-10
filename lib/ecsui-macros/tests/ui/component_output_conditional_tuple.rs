use ecsui::prelude::*;

#[component]
struct Consumer(
    #[cfg(any())] u8,
    #[depends_on(ecsui::ui::WidgetTexture)] Entity,
);

fn main() {}
