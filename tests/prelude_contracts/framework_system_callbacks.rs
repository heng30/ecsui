use ecsui::ecs::World;

fn main() {
    let mut world = World::new();
    let _ = ecsui::core::timer::timer_system(&mut world);
    let _ = ecsui::ui::state::hover_system(&mut world);
    let _ = ecsui::ui::state::press_system(&mut world);
    let _ = ecsui::ui::widgets::lazy_list::lazy_list_system(&mut world);
    let _ = ecsui::ui::widgets::tab_pages::tab_pages_system(&mut world);
    let _ = ecsui::input::event::sim::sim_input_system(&mut world);
    let _ = ecsui::input::event::sim::sim_timeline_system(&mut world);
    let _ = ecsui::input::event::scroll::system::scroll_inertia_system(&mut world);
    let _ = ecsui::input::feedback::cursor::cursor_feedback_system(&mut world);
    let _ = ecsui::input::event::scroll::scroll_inertia_system(&mut world);
}
