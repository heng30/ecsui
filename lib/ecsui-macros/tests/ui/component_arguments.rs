use ecsui::prelude::*;

struct Game;

#[component(unexpected)]
struct Board {
    game: model!(Game),
}

fn main() {}
