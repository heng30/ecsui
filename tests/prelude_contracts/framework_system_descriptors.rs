#![deny(warnings)]

use ecsui::ecs::{System, SystemScheduler};

fn main() {
    let descriptors: [System; 10] = [
        ecsui::core::timer::timer_system::system(),
        ecsui::ui::state::hover_system::system(),
        ecsui::ui::state::press_system::system(),
        ecsui::ui::widgets::lazy_list::lazy_list_system::system(),
        ecsui::ui::widgets::tab_pages::tab_pages_system::system(),
        ecsui::input::event::sim::sim_input_system::system(),
        ecsui::input::event::sim::sim_timeline_system::system(),
        ecsui::input::event::scroll::system::scroll_inertia_system::system(),
        ecsui::input::feedback::cursor::cursor_feedback_system::system(),
        ecsui::input::event::scroll::scroll_inertia_system::system(),
    ];
    let mut scheduler = SystemScheduler::new();
    for descriptor in descriptors {
        scheduler.add(descriptor);
    }
    assert_eq!(scheduler.iter().count(), 10);
}
