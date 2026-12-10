use ecsui_macros::timer;

#[timer(every = 10)]
fn tick(world: &mut ecsui::ecs::World) {
    let _ = world;
}

fn main() {}
