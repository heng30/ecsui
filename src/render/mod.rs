pub mod backends;
pub(crate) mod budget;
pub mod canvas;
pub mod command;
pub mod ecsx_convert;
pub mod ecsx_frames;
pub mod engine;
pub mod factory;
pub mod font;
pub mod glyph_run;
pub mod membrane;
pub(crate) mod paint;
pub mod painter;
pub mod partial;
pub mod path;
mod prepared;
mod projective_fallback;
pub mod raster;
pub mod renderer;
mod sampling;
pub mod scene;
pub mod scratch;
pub mod target;
pub mod texture;

#[cfg(any())]
pub use backends::sdl_gpu;
pub use backends::sw;
#[cfg(any())]
pub use backends::web_canvas;
#[cfg(any())]
pub use backends::wgpu;
pub use canvas::{Canvas, Paint};
pub use command::{CompositeMode, DrawCommand};
pub use engine::RenderEngine;
pub use factory::{RendererFactory, SwRendererFactory};
pub use glyph_run::PosedGlyphs;
pub use prepared::PreparedDraw;
pub use projective_fallback::ProjectiveFallback;
pub use raster::FillRule;
pub use renderer::{
    DrawRequest, FallbackRegion, ProjectiveDrawError, RenderError, RenderFeature, RenderResource,
    RenderRoute, Renderer, TextRunIdentity,
};
pub use scratch::{AlignedPlane, PlaneError, PlaneLayout, PlaneRequirements};
pub use sw::SwRenderer;
#[cfg(feature = "perf")]
pub use sw::{PerfCtx, quad_perf};
pub use target::{BackendTarget, TargetAlpha, TargetDescriptor, TargetPlan, TargetUpdate};
