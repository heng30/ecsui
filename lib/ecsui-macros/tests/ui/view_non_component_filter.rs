use ecsui::view;

#[view(component = u8)]
fn paint() {}

fn main() {
    let _ = paint::view();
}
