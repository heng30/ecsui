use ecsui::input::event::gesture::Tap;
use ecsui::input::event::lifecycle::Started;
use ecsui::types::Fixed;

#[ecsui::event]
fn forge(node: entity!(), commands: commands!()) {
    commands.emit(
        node,
        Tap {
            x: Fixed::ZERO,
            y: Fixed::ZERO,
            target: node,
        },
    );
    commands.emit(node, Started);
}

fn main() {}
