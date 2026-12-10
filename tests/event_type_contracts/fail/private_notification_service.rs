use ecsui::__macro_support::PendingNotifications;

fn main() {
    let mut world = ecsui::ecs::World::new();
    let _ = world.remove_resource::<std::rc::Rc<PendingNotifications>>();
}
