use ecsui::ecs::{Entity, World};
use ecsui::ui::view::{PaintCtx, View};

fn paint(_: &World, _: Entity, _: &mut PaintCtx<'_>) {}

fn main() {
    let _ = View::new("raw", 64, paint);
    let _ = View::systems_only("raw", &[]);
}
