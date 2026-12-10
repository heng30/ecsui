use ecsui::core::cache::MaxSize;
use ecsui::core::reactive::{Signal, flush_signal_dirty};
use ecsui::core::resource::ResourceManager;
use ecsui::prelude::*;
use ecsui::render::texture::{ColorFormat, Texture};
use ecsui::surface::FramebufferAccess;
use ecsui::ui::element::{compose, image, view, when};
use ecsui::ui::property::prop;
use ecsui::ui::widgets::{Image, image::ImageSource};
use std::rc::Rc;

static RED: [u8; 4] = [255, 0, 0, 255];
static BLUE: [u8; 4] = [0, 0, 255, 255];

fn texture(bytes: &'static [u8]) -> Texture<'static> {
    Texture::from_static(bytes, 1, 1, ColorFormat::RGBA8888).unwrap()
}

#[compose]
fn picture(source: prop!(ImageSource)) -> Entity {
    cx.mount(
        image(ImageSource::default())
            .width(8)
            .height(8)
            .bind_property::<prop::ImageSource>(move || source.get()),
    )
}

#[compose]
fn forwarded_picture(source: prop!(ImageSource)) -> Entity {
    picture(source)(cx)
}

#[test]
fn dynamic_sources_reuse_the_image_and_follow_the_new_resource() {
    let manager = ResourceManager::new(MaxSize::Bytes(64), texture(&RED))
        .with_static("red", texture(&RED))
        .with_static("blue", texture(&BLUE));
    let mut app = App::headless(8, 8);
    app.with_default_widgets();
    app.add_resource(manager);
    let root = app.spawn_root().id();
    let source = Rc::new(Signal::new("red"));
    let read = source.clone();
    let image = app.compose(root, |cx| {
        let picture = forwarded_picture(Prop::new(move || ImageSource::from(read.get())));
        picture(cx)
    });
    app.render_dirty().unwrap();
    assert_eq!(
        &app.backend.framebuffer().read_pixels().unwrap().bytes()[..4],
        &RED
    );

    source.set("blue");
    app.render_dirty().unwrap();
    assert_eq!(app.world.query::<Image>().collect(), [image]);
    assert_eq!(
        &app.backend.framebuffer().read_pixels().unwrap().bytes()[..4],
        &BLUE
    );
    app.world
        .resource::<ResourceManager<Texture<'static>>>()
        .unwrap()
        .add_static("blue", texture(&RED));
    app.render_dirty().unwrap();
    assert_eq!(
        &app.backend.framebuffer().read_pixels().unwrap().bytes()[..4],
        &RED
    );

    app.world
        .widget_mut(image)
        .unwrap()
        .set::<prop::ImageSource>(ImageSource::default());
    app.render_dirty().unwrap();
}

#[test]
fn builder_and_dsl_sources_resume_after_hidden_updates() {
    let mut app = App::headless(16, 8);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let source = Rc::new(Signal::new(ImageSource::from("red")));
    let builder_read = source.clone();
    let builder = app.compose(root, |tree| {
        tree.spawn(
            Image::build("unused").bind_property::<prop::ImageSource>(move || builder_read.get()),
        )
    });
    let shown = Signal::new(true);
    let show = shown.clone();
    let read = source.clone();
    app.compose(root, |cx| {
        cx.mount(view().child(when(
            move || show.get(),
            compose(forwarded_picture(Prop::new(move || read.get()))),
        )))
    });
    let dsl = app
        .world
        .query::<Image>()
        .collect()
        .into_iter()
        .find(|entity| *entity != builder)
        .unwrap();
    shown.set(false);
    flush_signal_dirty(&mut app.world);
    source.set("blue".into());
    flush_signal_dirty(&mut app.world);
    assert!(
        matches!(&app.world.get::<Image>(dsl).unwrap().src, ImageSource::Texture(token) if token == "red")
    );
    shown.set(true);
    flush_signal_dirty(&mut app.world);
    for entity in [builder, dsl] {
        assert_eq!(
            app.world.get::<Image>(entity).unwrap().src,
            ImageSource::from("blue")
        );
    }
}

#[test]
fn direct_texture_handles_cross_compose_and_update_the_existing_image() {
    let first = ImageSource::from(texture(&RED));
    let second = ImageSource::from(texture(&BLUE));
    let source = Signal::new(first);
    let read = source.clone();
    let mut app = App::headless(8, 8);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let image = app.compose(root, |cx| {
        forwarded_picture(Prop::new(move || read.get()))(cx)
    });
    app.render_dirty().unwrap();
    assert_eq!(
        &app.backend.framebuffer().read_pixels().unwrap().bytes()[..4],
        &RED
    );
    source.set(second.clone());
    app.render_dirty().unwrap();
    assert_eq!(app.world.query::<Image>().collect(), [image]);
    assert_eq!(app.world.get::<Image>(image).unwrap().src, second);
    assert_eq!(
        &app.backend.framebuffer().read_pixels().unwrap().bytes()[..4],
        &BLUE
    );
}

#[model]
struct PictureModel {
    #[observe]
    source: ImageSource,
}

#[model]
impl PictureModel {
    fn set_source(&mut self, source: ImageSource) {
        self.source = source;
    }
}

#[compose]
fn model_picture(picture: model!(PictureModel)) -> Entity {
    forwarded_picture(Prop::new(move || picture.source()))(cx)
}

#[test]
fn observed_model_sources_use_existing_bindings_for_tokens_paths_and_handles() {
    let source = ImageSource::from(texture(&RED));
    let mut app = App::headless(8, 8);
    app.with_default_widgets();
    let root = app.spawn_root().id();
    let model = app
        .add_model(PictureModel {
            source: source.clone(),
        })
        .finish();
    let image = app.compose(root, model_picture(model.clone()));
    app.render_dirty().unwrap();
    assert_eq!(
        &app.backend.framebuffer().read_pixels().unwrap().bytes()[..4],
        &RED
    );
    model.set_source(source);
    app.render_dirty().unwrap();
    assert_eq!(app.world.query::<Image>().collect(), [image]);
    model.set_source(ImageSource::from(texture(&BLUE)));
    app.render_dirty().unwrap();
    assert_eq!(
        &app.backend.framebuffer().read_pixels().unwrap().bytes()[..4],
        &BLUE
    );
    let path = ecsui::render::path::Path::from_static(&[ecsui::render::path::PathCmd::Close]);
    model.set_source(path.clone().into());
    flush_signal_dirty(&mut app.world);
    assert_eq!(
        app.world.get::<Image>(image).unwrap().src,
        ImageSource::from(path)
    );
    model.set_source("red".into());
    flush_signal_dirty(&mut app.world);
    assert_eq!(
        app.world.get::<Image>(image).unwrap().src,
        ImageSource::from("red")
    );
    assert_eq!(app.world.query::<Image>().collect(), [image]);
}
