use ecsui::ecs::World;

fn main() {
    let mut world = World::new();
    ecsui::core::reactive::with_world_scope(&mut world, || {});
}
