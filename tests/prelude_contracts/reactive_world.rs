use ecsui::prelude::*;

#[compose]
fn panel() {
    let _ = ecsui::core::reactive::with_world(|world| world.spawn_empty());
}

fn main() {
    let _ = ecsui::core::reactive::with_world(|world| world.spawn_empty());
}
