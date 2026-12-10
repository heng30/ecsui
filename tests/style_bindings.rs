use ecsui::core::reactive::Signal;
use ecsui::prelude::*;
use ecsui::ui::element::{El, column, compose, row, scroll, spacer, stack, text, view};
use ecsui::ui::layout::Padding;
use ecsui::ui::property::prop;
use ecsui::ui::widgets::{Button, Text};
use ecsui::ui::{FontSize, Style};

#[compose]
fn class_button(names: prop!(ClassList), inline: prop!(StylePreset)) -> Entity {
    let class_names = names.clone();
    cx.mount(
        El::new((
            Button::build()
                .style(style!(width: 60))
                .bind_class(move || class_names.get())
                .bind_style(move || inline.get()),
            Text::label("Go"),
        ))
        .named("go"),
    )
}

#[compose]
fn class_page(selected: Signal<bool>, inline: Signal<bool>) {
    let class_selected = selected.clone();
    let class_inline = inline.clone();
    cx.mount(
        column()
            .font_size(12)
            .child(compose(class_button(
                Prop::new(move || {
                    ClassList::from(("base", class_selected.get().then_some("selected")))
                }),
                Prop::new(move || {
                    if class_inline.get() {
                        style!(height: 44, min_height: 24)
                    } else {
                        style!()
                    }
                }),
            )))
            .child(text("Late").class("late").named("late-member")),
    );
}

#[compose]
fn register_late_rule() {
    res!(mut StyleSheet).with(|mut styles| {
        styles.set("late", style!(font_size: 16));
    });
}

#[test]
fn inline_withdrawal_uses_the_final_class_rule_and_final_membership() {
    use std::{cell::Cell, rc::Rc};

    let mut app = App::headless(100, 100);
    let selected = Signal::new(false);
    let inline = Signal::new(true);
    let height = Signal::new(27);
    let reads = Rc::new(Cell::new(0));
    let watched = height.clone();
    let count = reads.clone();
    app.with_default_widgets().add_plugin(
        StyleSheetPlugin::new()
            .class("base", style!(width: 28, height: 34, min_height: 19))
            .bind_class("selected", move || {
                count.set(count.get() + 1);
                style!(height: watched.get(), min_height: 20)
            }),
    );
    let root = app.spawn_root().id();
    app.compose(root, class_page(selected.clone(), inline.clone()));

    app.render().unwrap();
    let button = app.world.find_by_id("go").unwrap();
    let late = app.world.find_by_id("late-member").unwrap();
    let style = app.world.get::<Style>(button).unwrap();
    assert_eq!(style.layout.width, Dimension::px(60));
    assert_eq!(style.layout.height, Dimension::px(44));
    assert_eq!(style.layout.min_height, Dimension::px(24));
    assert_eq!(reads.get(), 1);
    assert_eq!(
        app.world.get::<Style>(late).unwrap().font_size,
        FontSize::Inherit
    );

    selected.set(true);
    inline.set(false);
    height.set(35);
    app.compose(root, register_late_rule());
    app.render().unwrap();
    let style = app.world.get::<Style>(button).unwrap();
    assert_eq!(style.layout.height, Dimension::px(35));
    assert_eq!(style.layout.min_height, Dimension::px(20));
    assert_eq!(reads.get(), 2);
    assert_eq!(
        app.world.get::<Style>(late).unwrap().font_size,
        FontSize::Pixels(16)
    );

    height.set(39);
    let styles = app.world.resource_mut::<StyleSheet>().unwrap();
    styles.set("selected", style!(font_size: 10));
    app.render().unwrap();
    let style = app.world.get::<Style>(button).unwrap();
    assert_eq!(style.layout.height, Dimension::px(34));
    assert_eq!(style.font_size, FontSize::Pixels(10));
    assert_eq!(reads.get(), 2);

    assert!(
        app.world
            .resource_mut::<StyleSheet>()
            .unwrap()
            .remove("selected")
    );
    app.render().unwrap();
    assert_eq!(
        app.world.get::<Style>(button).unwrap().font_size,
        FontSize::Inherit
    );
    assert_eq!(app.world.find_by_id("go"), Some(button));
}

#[test]
fn class_builders_and_class_property_share_the_existing_entity() {
    let mut app = App::headless(100, 100);
    app.with_default_widgets().add_plugin(
        StyleSheetPlugin::new()
            .class("label", style!(font_size: 16))
            .class(
                "button",
                style!(height: 20, normal_color: ColorToken::Primary),
            ),
    );
    let root = app.spawn_root().id();
    let button = app.compose(root, |scope| {
        scope.spawn(
            Button::build()
                .class("button")
                .text_color(ColorToken::OnSurface),
        )
    });
    let label = app.compose(root, |scope| {
        scope.spawn(Text::build("Text").bind_class(|| ("label", Some("button"))))
    });
    app.render().unwrap();
    assert_eq!(
        app.world.get::<Style>(button).unwrap().layout.height,
        Dimension::px(20)
    );
    assert_eq!(
        app.world.get::<Style>(label).unwrap().layout.height,
        Dimension::Auto
    );
    assert_eq!(
        app.world.get::<Style>(label).unwrap().font_size,
        FontSize::Pixels(16)
    );

    app.world
        .widget_mut(button)
        .unwrap()
        .set::<prop::Class>(ClassList::default());
    app.render().unwrap();
    let style = app.world.get::<Style>(button).unwrap();
    assert_eq!(style.layout.height, Dimension::Auto);
    assert_eq!(style.layout.min_height, Dimension::px(28));
    assert_eq!(
        app.world.get::<Button>(button).unwrap().normal_color,
        ColorToken::SurfaceVariant.into()
    );
}

#[compose]
fn step(preset: prop!(StylePreset)) -> Entity {
    let fixed_preset = preset.clone();
    cx.mount(
        row()
            .child(
                El::new((
                    Button::build().bind_style(move || preset.get()),
                    Text::label("+"),
                ))
                .named("step"),
            )
            .child(
                El::new((
                    Button::build()
                        .style(style!(height: 48))
                        .bind_style(move || fixed_preset.get()),
                    Text::label("-"),
                ))
                .named("fixed-step"),
            ),
    )
}

#[compose]
fn controls(compact: Signal<bool>) {
    let compact_preset = compact.clone();
    cx.mount(
        column()
            .font_size(14)
            .child(compose(step(Prop::new(move || {
                if compact_preset.get() {
                    style!(height: 18, font_size: 9)
                } else {
                    style!()
                }
            })))),
    );
}

#[test]
fn reactive_styles_forward_and_withdraw_on_the_same_entity() {
    let mut app = App::headless(100, 100);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let compact = Signal::new(true);
    app.compose(root, controls(compact.clone()));
    app.render().unwrap();
    let step = app.world.find_by_id("step").unwrap();
    let fixed = app.world.find_by_id("fixed-step").unwrap();
    let style = app.world.get::<Style>(step).unwrap();
    assert_eq!(style.layout.height, Dimension::px(18));
    assert_eq!(style.layout.min_height, Dimension::Auto);
    assert_eq!(style.font_size, FontSize::Pixels(9));

    compact.set(false);
    app.render().unwrap();
    assert_eq!(app.world.find_by_id("step"), Some(step));
    let style = app.world.get::<Style>(step).unwrap();
    assert_eq!(style.layout.height, Dimension::Auto);
    assert_eq!(style.layout.min_height, Dimension::px(28));
    assert_eq!(style.font_size, FontSize::Inherit);
    assert_eq!(
        app.world.get::<Style>(fixed).unwrap().layout.height,
        Dimension::px(48)
    );
}

#[test]
fn reactive_builder_respects_direct_bindings_and_explicit_defaults() {
    let mut app = App::headless(100, 100);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let selected = Signal::new(true);
    let state = selected.clone();
    let button = app.compose(root, |scope| {
        scope.spawn(
            Button::build()
                .bind_property::<prop::Height>(|| Dimension::px(42))
                .bind_style(move || {
                    if state.get() {
                        style!(height: 18, font_size: 9, normal_color: ColorToken::Primary)
                    } else {
                        StylePreset::<Button>::default()
                    }
                })
                .normal_color(ColorToken::Secondary),
        )
    });
    let state = selected.clone();
    let label = app.compose(root, |scope| {
        scope.spawn(
            Text::build("Label")
                .bind_style(move || {
                    if state.get() {
                        style!(font_size: 12)
                    } else {
                        style!()
                    }
                })
                .font_size(FontSize::Native),
        )
    });
    for enabled in [true, false] {
        selected.set(enabled);
        app.render().unwrap();
        let style = app.world.get::<Style>(button).unwrap();
        assert_eq!(style.layout.height, Dimension::px(42));
        assert_eq!(
            style.font_size,
            if enabled {
                FontSize::Pixels(9)
            } else {
                FontSize::Inherit
            }
        );
        assert_eq!(
            app.world.get::<Button>(button).unwrap().normal_color,
            ColorToken::Secondary.into()
        );
        assert_eq!(
            app.world.get::<Style>(label).unwrap().font_size,
            FontSize::Native
        );
    }
}

#[test]
fn stack_spacer_frame_and_integer_flex_factors_work_in_ui_macro() {
    use ecsui::ui::{ComputedRect, IgnoreHitTest};
    use std::cell::Cell;

    const TILE_PRESET: StylePreset = style!(frame: (80, 28), grow: 1, shrink: 0);

    #[compose]
    fn layout_page(frame_evals: &Cell<i32>) {
        let square = || {
            frame_evals.set(frame_evals.get() + 1);
            24
        };
        let side = square();
        cx.mount(
            column()
                .bind_style(|| StylePreset::EXPAND)
                .padding(Padding::hv(10, 5))
                .row_gap(6)
                .child(
                    row()
                        .width(Dimension::FULL)
                        .height(24)
                        .named("toolbar")
                        .child(view().width(side).height(side).named("leading"))
                        .child(spacer().named("gap"))
                        .child(
                            view()
                                .bind_style(|| TILE_PRESET)
                                .bind_property::<ecsui::ui::property::prop::Width>(|| {
                                    Dimension::px(40)
                                })
                                .named("trailing"),
                        ),
                )
                .child(
                    stack()
                        .bind_style(|| (StylePreset::EXPAND, StylePreset::CENTER))
                        .named("stage")
                        .child(view().named("layer_fill"))
                        .child(view().width(50).height(20).named("layer_center")),
                ),
        );
    }

    let frame_evals = Cell::new(0i32);
    let mut app = App::headless(200, 120);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    app.compose(root, layout_page(&frame_evals));
    app.render().unwrap();

    assert_eq!(
        frame_evals.get(),
        1,
        "single-value frame must evaluate once"
    );

    let leading = app.world.find_by_id("leading").unwrap();
    let gap = app.world.find_by_id("gap").unwrap();
    let trailing = app.world.find_by_id("trailing").unwrap();
    let layer_fill = app.world.find_by_id("layer_fill").unwrap();
    let layer_center = app.world.find_by_id("layer_center").unwrap();

    assert!(app.world.has::<IgnoreHitTest>(gap));
    assert_eq!(
        app.world.get::<ComputedRect>(leading).unwrap().0,
        Rect::new(10, 5, 24, 24)
    );
    // Toolbar inner width is 180; trailing has explicit width: 40 (overriding TILE_PRESET width: 80)
    // and height: 28 (from TILE_PRESET), while Spacer grows into the middle 116px.
    assert_eq!(
        app.world.get::<ComputedRect>(gap).unwrap().0,
        Rect::new(34, 5, 116, 24)
    );
    assert_eq!(
        app.world.get::<ComputedRect>(trailing).unwrap().0,
        Rect::new(150, 5, 40, 28)
    );
    // Stage is below toolbar (y = 5 + 24 + 6 = 35, h = 120 - 10 - 30 = 80, w = 180)
    assert_eq!(
        app.world.get::<ComputedRect>(layer_fill).unwrap().0,
        Rect::new(10, 35, 180, 80)
    );
    assert_eq!(
        app.world.get::<ComputedRect>(layer_center).unwrap().0,
        Rect::new(75, 65, 50, 20)
    );
}

#[test]
fn style_preset_tuples_arrays_and_with_compose_without_allocating() {
    use ecsui::ui::widgets::{ParagraphStyle, TextAlign};

    #[compose]
    fn preset_page(
        flag: Signal<bool>,
        label_preset: StylePreset<Text>,
        merged_button: StylePreset<Button>,
    ) {
        let title_preset = label_preset.clone();
        let active_preset = merged_button.clone();
        cx.mount(
            column()
                .bind_style(|| [StylePreset::EXPAND, StylePreset::CENTER])
                .child(
                    text("Title")
                        .recipe(move |b| b.style((StylePreset::FILL_W, title_preset.clone())))
                        .named("title"),
                )
                .child(
                    El::new((
                        Button::build().bind_style(move || {
                            if flag.get() {
                                (StylePreset::FILL_W, active_preset.clone())
                            } else {
                                (StylePreset::FILL_W, StylePreset::<Button>::default())
                            }
                        }),
                        Text::label("Action"),
                    ))
                    .named("action"),
                )
                .child(
                    view()
                        .bind_style(|| StylePreset::OVERLAY)
                        .bind_property::<ecsui::ui::property::prop::Height>(|| Dimension::px(12))
                        .named("overlay_box"),
                ),
        );
    }

    let active = Signal::new(true);
    let label_preset = style!(
        font_size: 14,
        paragraph: ParagraphStyle::label().with_align(TextAlign::End)
    );
    let merged_button = StylePreset::FIXED.with(style!(
        frame: (90, 30),
        normal_color: ColorToken::Primary
    ));

    let mut app = App::headless(160, 100);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    app.compose(
        root,
        preset_page(active.clone(), label_preset, merged_button),
    );
    app.render().unwrap();

    let title = app.world.find_by_id("title").unwrap();
    let title_style = app.world.get::<Style>(title).unwrap();
    assert_eq!(title_style.layout.width, Dimension::FULL);
    assert_eq!(title_style.font_size, FontSize::Pixels(14));
    assert_eq!(
        app.world.get::<Text>(title).unwrap().paragraph().align,
        TextAlign::End
    );

    let action = app.world.find_by_id("action").unwrap();
    assert_eq!(
        app.world.get::<Style>(action).unwrap().layout.width,
        Dimension::px(90)
    );
    assert_eq!(
        app.world.get::<Button>(action).unwrap().normal_color,
        ColorToken::Primary.into()
    );

    // Dynamic tuple update restores overridden button color and width back to FILL_W.
    active.set(false);
    app.render().unwrap();
    assert_eq!(
        app.world.get::<Style>(action).unwrap().layout.width,
        Dimension::FULL
    );
    assert_eq!(
        app.world.get::<Button>(action).unwrap().normal_color,
        Button::default().normal_color
    );

    // Inline height overrides OVERLAY height while preserving position/left/top/width.
    let overlay = app.world.find_by_id("overlay_box").unwrap();
    let overlay_layout = app.world.get::<Style>(overlay).unwrap().layout;
    assert_eq!(overlay_layout.position, Position::Absolute);
    assert_eq!(overlay_layout.left, Dimension::ZERO);
    assert_eq!(overlay_layout.top, Dimension::ZERO);
    assert_eq!(overlay_layout.width, Dimension::FULL);
    assert_eq!(overlay_layout.height, Dimension::px(12));
}

#[test]
fn zero_grow_page_fills_viewport_and_propagates_scroll_flexibility() {
    use ecsui::ui::ComputedRect;

    #[compose]
    fn zero_grow_page() {
        cx.mount(
            column()
                .padding(Padding::all(10))
                .row_gap(6)
                .named("page")
                .child(
                    row()
                        .align(AlignItems::Center)
                        .named("header")
                        .child(view().width(40).height(20).named("title"))
                        .child(spacer())
                        .child(view().width(30).height(20).named("action")),
                )
                .child(
                    column()
                        .named("wrapper")
                        .child(scroll().named("body").child(view().height(200))),
                )
                .child(row().named("footer").child(view().width(50).height(16))),
        );
    }

    let mut app = App::headless(200, 140);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    app.compose(root, zero_grow_page());
    app.render().unwrap();

    let rect = |id| {
        app.world
            .get::<ComputedRect>(app.world.find_by_id(id).unwrap())
            .unwrap()
            .0
    };
    // Root Stack+Stretch fills viewport for top-level Column without grow: 1
    assert_eq!(rect("page"), Rect::new(0, 0, 200, 140));
    // Header hugs 20px height and Spacer pushes action to right edge (10 + 180 - 30 = 160)
    assert_eq!(rect("header"), Rect::new(10, 10, 180, 20));
    assert_eq!(rect("action"), Rect::new(160, 10, 30, 20));
    // Scroll's flexibility propagates through wrapper Column without grow: 1:
    // remaining height = 140 - 20 (pad) - 20 (header) - 16 (footer) - 12 (2 gaps) = 72
    assert_eq!(rect("wrapper"), Rect::new(10, 36, 180, 72));
    assert_eq!(rect("body"), Rect::new(10, 36, 180, 72));
    // Footer hugs 16px height at bottom (y = 10 + 20 + 6 + 72 + 6 = 114)
    assert_eq!(rect("footer"), Rect::new(10, 114, 180, 16));
}

#[test]
fn const_style_padding_border_and_implicit_absolute_work() {
    use ecsui::ui::ComputedRect;

    const CARD: StylePreset = style!(
        padding: 12,
        bg_color: ColorToken::SurfaceVariant,
        border: (Color::rgb(10, 20, 30), 2),
        frame: (Dimension::FULL, 48),
        font_size: 14
    );
    const BADGE: StylePreset = style!(
        padding: (10, 4),
        left: 16,
        top: 12,
        bg_color: Color::rgb(40, 50, 60)
    );

    #[compose]
    fn phase2_page() {
        cx.mount(
            stack()
                .padding(Padding::hv(8, 6))
                .named("root")
                .child(view().style(CARD).named("card"))
                .child(view().style(BADGE).frame(30, 18).named("badge"))
                .child(
                    view()
                        .padding(Padding::all(6))
                        .border(Color::rgb(200, 20, 20), 3)
                        .left(24)
                        .top(40)
                        .frame(40, 20)
                        .named("shorthand"),
                )
                .child(
                    view()
                        .border_width(4)
                        .border_color(Color::rgb(20, 20, 200))
                        .frame(20, 20)
                        .named("ordered_border"),
                )
                .child(
                    view()
                        .border_color(Color::rgb(20, 200, 20))
                        .frame(20, 20)
                        .named("default_width_border"),
                )
                .child(
                    view()
                        .position(Position::Flex)
                        .left(99)
                        .frame(20, 20)
                        .named("explicit_flex"),
                ),
        );
    }

    let mut app = App::headless(200, 140);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    app.compose(root, phase2_page());
    app.render().unwrap();

    let style_of = |id| {
        app.world
            .get::<Style>(app.world.find_by_id(id).unwrap())
            .unwrap()
            .clone()
    };
    let rect_of = |id| {
        app.world
            .get::<ComputedRect>(app.world.find_by_id(id).unwrap())
            .unwrap()
            .0
    };

    assert_eq!(style_of("root").layout.padding, Padding::hv_px(8, 6));

    let card = style_of("card");
    assert_eq!(card.layout.padding, Padding::px(12));
    assert_eq!(card.bg_color, Some(ColorToken::SurfaceVariant.into()));
    assert_eq!(card.border_color, Some(Color::rgb(10, 20, 30).into()));
    assert_eq!(card.border_width, 2);
    assert_eq!(card.font_size, FontSize::Pixels(14));

    let badge = style_of("badge");
    assert_eq!(badge.layout.padding, Padding::hv_px(10, 4));
    assert_eq!(badge.layout.position, Position::Absolute);
    assert_eq!(rect_of("badge"), Rect::new(16, 12, 30, 18));

    let shorthand = style_of("shorthand");
    assert_eq!(shorthand.layout.padding, Padding::px(6));
    assert_eq!(shorthand.layout.position, Position::Absolute);
    assert_eq!(shorthand.border_color, Some(Color::rgb(200, 20, 20).into()));
    assert_eq!(shorthand.border_width, 3);
    assert_eq!(rect_of("shorthand"), Rect::new(24, 40, 40, 20));

    let ordered = style_of("ordered_border");
    assert_eq!(ordered.border_color, Some(Color::rgb(20, 20, 200).into()));
    assert_eq!(ordered.border_width, 4);

    let default_w = style_of("default_width_border");
    assert_eq!(default_w.border_color, Some(Color::rgb(20, 200, 20).into()));
    assert_eq!(default_w.border_width, 1);

    let explicit_flex = style_of("explicit_flex");
    assert_eq!(explicit_flex.layout.position, Position::Flex);
}

#[test]
fn text_paragraph_shorthands_work_in_const_style_and_ui() {
    use ecsui::ui::widgets::{ParagraphStyle, TextAlign, TextOverflow, TextWrap};

    const ELLIPSIS_HEADING: StylePreset<Text> = style!(
        font_size: 16,
        text_align: TextAlign::Center,
        text_wrap: TextWrap::NoWrap,
        overflow: TextOverflow::Ellipsis,
        max_lines: 1
    );
    const LAYERED_LABEL: StylePreset<Text> = style!(
        paragraph: ParagraphStyle::label(),
        text_align: TextAlign::End,
        overflow: TextOverflow::Ellipsis
    );

    #[compose]
    fn text_shorthand_page() {
        cx.mount(
            column()
                .gap(6)
                .child(
                    text("Preset")
                        .recipe(|b| b.style(ELLIPSIS_HEADING))
                        .named("preset_text"),
                )
                .child(
                    text("Layered")
                        .recipe(|b| b.style(LAYERED_LABEL))
                        .named("layered_text"),
                )
                .child(
                    text("Inline")
                        .paragraph(
                            ParagraphStyle::new()
                                .with_align(TextAlign::End)
                                .with_wrap(TextWrap::NoWrap)
                                .with_overflow(TextOverflow::Ellipsis)
                                .with_max_lines(2),
                        )
                        .named("inline_text"),
                )
                .child(
                    El::new((
                        Button::build(),
                        Text::new("Action").with_paragraph(
                            ParagraphStyle::label_start().with_overflow(TextOverflow::Ellipsis),
                        ),
                    ))
                    .named("inline_button"),
                ),
        );
    }

    let mut app = App::headless(200, 120);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    app.compose(root, text_shorthand_page());
    app.render().unwrap();

    let text_para = |id| {
        app.world
            .get::<Text>(app.world.find_by_id(id).unwrap())
            .unwrap()
            .paragraph()
            .clone()
    };

    assert_eq!(
        text_para("preset_text"),
        ParagraphStyle::new()
            .with_align(TextAlign::Center)
            .with_wrap(TextWrap::NoWrap)
            .with_overflow(TextOverflow::Ellipsis)
            .with_max_lines(1)
    );
    assert_eq!(
        text_para("layered_text"),
        ParagraphStyle::label_end().with_overflow(TextOverflow::Ellipsis)
    );
    assert_eq!(
        text_para("inline_text"),
        ParagraphStyle::new()
            .with_align(TextAlign::End)
            .with_wrap(TextWrap::NoWrap)
            .with_overflow(TextOverflow::Ellipsis)
            .with_max_lines(2)
    );
    assert_eq!(
        text_para("inline_button"),
        ParagraphStyle::label_start().with_overflow(TextOverflow::Ellipsis)
    );
}
