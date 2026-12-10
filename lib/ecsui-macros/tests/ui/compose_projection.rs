use ecsui::compose;

#[compose]
fn panel(game: model!(component.game)) {
    let _ = game;
}

fn main() {}
