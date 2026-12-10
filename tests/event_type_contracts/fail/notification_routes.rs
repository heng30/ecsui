use ecsui::__macro_support::NotificationQueue;
use ecsui::ecs::Entity;
use ecsui::input::event::gesture::Tap;
use ecsui::input::event::lifecycle::Started;
use ecsui::types::Fixed;
use ecsui::ui::widgets::slider;

fn main() {
    let queue = NotificationQueue::default();
    let entity = Entity {
        id: 1,
        generation: 0,
    };
    let _ = queue.push_app(slider::ValueChanged {
        new: Fixed::ONE,
        old: Fixed::ZERO,
    });
    let _ = queue.push_entity(entity, Started);
    let _ = queue.push_entity(
        entity,
        Tap {
            x: Fixed::ZERO,
            y: Fixed::ZERO,
            target: entity,
        },
    );
}
