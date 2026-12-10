use ecsui::system;

#[system]
fn escape_world() {
    let _: &mut ecsui::ecs::World = __ecsui_world;
}

fn main() {}
