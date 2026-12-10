#[cfg(test)]
mod tests {
    use ecsui::ui::element::{row, view};

    #[test]
    fn id_attr_registers_in_idmap() {
        let mut app = ecsui::app::App::headless(64, 64);

        let root = app.spawn_root().id();

        app.compose(root, |cx| cx.mount(view().named("src")));
        let world = &app.world;

        let found = world.find_by_id("src").expect("id 'src' must register");
        assert_ne!(found, root);
    }

    #[test]
    fn id_attr_attaches_named_id_marker() {
        use ecsui::ui::NamedId;

        let mut app = ecsui::app::App::headless(64, 64);

        let root = app.spawn_root().id();

        app.compose(root, |cx| cx.mount(view().named("hero")));
        let world = &app.world;

        let entity = world.find_by_id("hero").expect("registered");
        let marker = world.get::<NamedId>(entity).expect("NamedId attached");
        assert_eq!(marker.0, "hero");
    }

    #[test]
    fn id_lookup_supports_bare_ident() {
        struct LinkTo(ecsui::ecs::Entity);
        impl ecsui::ecs::Component for LinkTo {}

        let mut app = ecsui::app::App::headless(64, 64);
        let root = app.spawn_root().id();

        app.compose(root, |cx| {
            cx.mount(
                row()
                    .child(view().named("anchor"))
                    .child(view().attach_lazy(|cx| LinkTo(cx.find("anchor").expect("anchor")))),
            )
        });
        let world = &app.world;

        let anchor = world.find_by_id("anchor").expect("anchor registered");
        let entities = world.query::<LinkTo>().collect();
        let consumer = entities.first().copied().expect("consumer with LinkTo");
        assert_eq!(world.get::<LinkTo>(consumer).unwrap().0, anchor);
    }

    #[test]
    fn id_lookup_in_enchant_resolves_to_entity() {
        struct LinkTo(ecsui::ecs::Entity);
        impl ecsui::ecs::Component for LinkTo {}

        let mut app = ecsui::app::App::headless(64, 64);
        let root = app.spawn_root().id();

        app.compose(root, |cx| {
            cx.mount(
                row()
                    .child(view().named("anchor"))
                    .child(view().attach_lazy(|cx| LinkTo(cx.find("anchor").expect("anchor")))),
            )
        });
        let world = &app.world;

        let anchor = world.find_by_id("anchor").expect("anchor registered");

        let entities = world.query::<LinkTo>().collect();
        let consumer = entities
            .first()
            .copied()
            .expect("at least one consumer with LinkTo");
        let link = world.get::<LinkTo>(consumer).unwrap();
        assert_eq!(link.0, anchor);
    }

    #[derive(Default)]
    struct Attachments(Vec<ecsui::ecs::Entity>);

    #[ecsui::event]
    fn record_attachment(
        entity: entity!(),
        nodes: query!(ecsui::ui::Parent, optional ecsui::ui::NamedId),
        ids: res!(ecsui::ui::IdMap),
        attachments: res!(mut Attachments),
    ) {
        let (_, name) = nodes.get(entity).unwrap();
        if let Some(name) = name {
            assert_eq!(ids.get(name.as_str()), Some(entity));
        }
        attachments.0.push(entity);
    }

    #[ecsui::view(component = ecsui::ui::Widget, attach = record_attachment::callback())]
    fn attachment_probe() {}

    #[test]
    fn forward_identity_preserves_expression_child_and_attachment_order() {
        use ecsui::ui::{Children, NamedId};
        struct LinkTo(ecsui::ecs::Entity);
        impl ecsui::ecs::Component for LinkTo {}

        let mut app = ecsui::app::App::headless(64, 64);
        let root = app.spawn_root().id();
        app.add_resource(Attachments::default());
        app.with_widget(attachment_probe::view());
        let mut evaluated = Vec::new();
        let parent = app.compose(root, |cx| {
            cx.mount(
                view()
                    .child(
                        view()
                            .named("consumer")
                            .width({
                                evaluated.push(1);
                                12
                            })
                            .attach_lazy(|cx| LinkTo(cx.find("anchor").expect("anchor"))),
                    )
                    .child(view().named("anchor").width({
                        evaluated.push(2);
                        24
                    })),
            )
        });
        let world = &app.world;
        let consumer = world.find_by_id("consumer").unwrap();
        let anchor = world.find_by_id("anchor").unwrap();
        assert_ne!(consumer, anchor);
        assert_eq!(world.get::<LinkTo>(consumer).unwrap().0, anchor);
        assert_eq!(world.query::<NamedId>().iter().count(), 2);
        assert_eq!(world.get::<Children>(parent).unwrap().0, [consumer, anchor]);
        assert_eq!(evaluated, [1, 2]);
        assert_eq!(
            world.resource::<Attachments>().unwrap().0,
            [parent, consumer, anchor]
        );
    }

    #[test]
    fn forward_identity_is_reserved_inside_the_executed_branch() {
        struct LinkTo(ecsui::ecs::Entity);
        impl ecsui::ecs::Component for LinkTo {}
        let mut app = ecsui::app::App::headless(64, 64);
        let root = app.spawn_root().id();
        let enabled = false;
        app.compose(root, |cx| {
            let branch = if enabled {
                row()
                    .child(view().attach_lazy(|cx| LinkTo(cx.find("missing").expect("missing"))))
                    .child(view().named("missing"))
            } else {
                row()
                    .child(
                        row().child(
                            view().attach_lazy(|cx| LinkTo(cx.find("anchor").expect("anchor"))),
                        ),
                    )
                    .child(view().named("anchor"))
            };
            cx.mount(view().child(branch))
        });
        let world = &app.world;
        assert!(world.find_by_id("missing").is_none());
        let anchor = world.find_by_id("anchor").unwrap();
        let target = world.query::<LinkTo>().iter().next().unwrap().1.0;
        assert_eq!(target, anchor);
    }

    #[test]
    #[should_panic(expected = "widget id `shared` is already bound to another entity")]
    fn forward_identity_does_not_reuse_an_existing_named_entity() {
        struct LinkTo;
        impl ecsui::ecs::Component for LinkTo {}
        impl LinkTo {
            fn new(_: ecsui::ecs::Entity) -> Self {
                Self
            }
        }
        let mut app = ecsui::app::App::headless(64, 64);
        let root = app.spawn_root().id();
        app.compose(root, |cx| cx.mount(view().named("shared")));
        app.compose(root, |cx| {
            cx.mount(
                view()
                    .child(view().attach_lazy(|cx| LinkTo::new(cx.find("shared").expect("shared"))))
                    .child(view().named("shared")),
            )
        });
    }

    #[test]
    #[should_panic(expected = "widget id `shared` is already bound to another entity")]
    fn duplicate_id_attributes_are_rejected() {
        let mut app = ecsui::app::App::headless(64, 64);

        let root = app.spawn_root().id();

        app.compose(root, |cx| {
            cx.mount(
                row()
                    .child(view().named("shared"))
                    .child(view().named("shared")),
            )
        });
    }
}
