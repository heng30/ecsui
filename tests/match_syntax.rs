#[cfg(test)]
mod tests {
    use ecsui::ui::element::text;
    use ecsui::ui::widgets::Text;

    enum LoadState {
        Loading,
        Ready(&'static str),
        Error,
    }

    #[test]
    fn match_picks_one_arm() {
        let mut app = ecsui::app::App::headless(64, 64);
        let root = app.spawn_root().id();

        let state = LoadState::Ready("hello");

        app.compose(root, |cx| match state {
            LoadState::Loading => {
                cx.mount(text("loading..."));
            }
            LoadState::Ready(s) => {
                cx.mount(text(s));
            }
            LoadState::Error => {
                cx.mount(text("error"));
            }
        });
        let world = &app.world;

        let texts = world.query::<Text>().collect();
        assert_eq!(texts.len(), 1);
        let text = world.get::<Text>(texts[0]).unwrap();
        assert_eq!(text.resolve(world.resource()), "hello");
    }

    #[test]
    fn match_with_no_match_emits_nothing() {
        let mut app = ecsui::app::App::headless(64, 64);
        let root = app.spawn_root().id();

        let state = LoadState::Loading;

        app.compose(root, |cx| {
            if let LoadState::Ready(_) = state {
                cx.mount(text("ready"));
            }
        });
        let world = &app.world;

        let texts = world.query::<Text>().collect();
        assert!(texts.is_empty());
    }

    #[test]
    fn match_picks_error_arm() {
        let mut app = ecsui::app::App::headless(64, 64);
        let root = app.spawn_root().id();

        let state = LoadState::Error;

        app.compose(root, |cx| match state {
            LoadState::Loading => {
                cx.mount(text("loading..."));
            }
            LoadState::Ready(s) => {
                cx.mount(text(s));
            }
            LoadState::Error => {
                cx.mount(text("error"));
            }
        });
        let world = &app.world;

        let texts = world.query::<Text>().collect();
        assert_eq!(texts.len(), 1);
        let text = world.get::<Text>(texts[0]).unwrap();
        assert_eq!(text.resolve(world.resource()), "error");
    }
}
