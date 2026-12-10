//! ecsui — 一套 `no_std`、ECS 驱动的嵌入式 UI 框架。布局、命中测试和
//! 绘制几何都用 24.8 定点数，最终把像素提交给调用方实现的
//! [`Surface`][surface::Surface]（内置面向裸机 framebuffer 的
//! [`surface::framebuf::FramebufSurface`]）。
//!
//! # 快速开始
//!
//! ```toml
//! [dependencies]
//! ecsui = { version = "0.59", default-features = false }
//! ```
//!
//! 下面的片段用 `FramebufSurface` 把界面画进一个由 flush 回调接管的缓冲区；
//! 换成别的显示驱动时只需实现 [`Surface`][surface::Surface]。
//!
//! ```no_run
//! use ecsui::prelude::*;
//! use ecsui::surface::framebuf::FramebufSurface;
//! use ecsui::render::texture::ColorFormat;
//! use ecsui::types::PhysicalRect;
//! use ecsui::ui::element::{column, text};
//!
//! #[compose]
//! fn build_ui() {
//!     cx.mount(
//!         column()
//!             .bg_color(ColorToken::Primary)
//!             .text_color(ColorToken::OnPrimary)
//!             .border_radius(8)
//!             .padding(Padding::all(10))
//!             .child(text("Hello ecsui!")),
//!     );
//! }
//!
//! let backend = FramebufSurface::with_format(
//!     480, 320, ColorFormat::RGBA8888,
//!     |_bytes: &[u8], _area: PhysicalRect| { /* 把像素推给显示屏 */ },
//! );
//! let mut app = App::new(backend);
//! app.with_default_widgets().with_default_systems();
//!
//! let root = app.spawn_root().id();
//! app.compose(root, build_ui());
//!
//! app.run();
//! ```
//!
//! 裸机上没有 `std`，时钟由板级代码注入：`core::time::set_clock(|| ns)`。
//!
//! # 模块地图
//!
//! - [`app`]: [`App`][app::App] 入口、[`Plugin`][app::plugin::Plugin] 与内置插件。
//! - [`core`]: 缓存、资源、[`model`][core::model] 注册、
//!   [`reactive`][core::reactive] 运行时（Signal / Computed / Effect）、
//!   perf 追踪、时钟与定时器。
//! - [`ecs`]: World / Entity / Component / Resource / Query / System / 调度器。
//! - [`mod@ui`]: 组件树基础件（Style / View / Theme / Dirty）、
//!   [`ui::layout`]（flexbox + 绝对定位）与 [`ui::widgets`]（按钮、滑块、懒加载列表等）。
//! - [`render`] —— 软件光栅化器、路径、贴图、绘制命令、字体与
//!   [`render::backends`]（sw / scene）。
//! - [`input`] —— 输入分发、手势、命中测试、焦点与视觉反馈。
//! - [`surface`]: 后端 trait 与内置 framebuffer 实现。
//! - [`text`]: 有界 Unicode 布局、整形契约与字体格式适配。
//! - [`anim`] —— 缓动、弹簧与动画组件。
//! - [`types`]: Color / Dimension / Fixed / Point / Rect / Transform / Viewport。

#![cfg_attr(not(any(test, feature = "test-hooks")), no_std)]

extern crate alloc;
#[cfg(any(test, feature = "test-hooks"))]
extern crate std;

#[cfg(test)]
mod test_support;
// Lets `trace_span!` / `trace_fn` expand to `ecsui::core::perf::enter(...)`
// uniformly — the crate has to be able to refer to itself by name
// for the absolute path to resolve inside this crate.
extern crate self as ecsui;

pub mod anim;
pub mod app;
pub mod core;
pub mod ecs;
pub mod input;
pub mod render;
pub mod surface;
pub mod text;
pub mod types;
pub mod ui;

pub use ecsui_schema as schema;

/// Runtime types used only by generated authoring macros.
#[cfg(feature = "persistence")]
#[doc(hidden)]
#[macro_export]
macro_rules! __ecsui_persistence {
    (state;) => { type Persistence = $crate::core::model::Candidate; };
    ($($item:item)*) => { $($item)* };
}

#[cfg(not(feature = "persistence"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __ecsui_persistence {
    (state;) => {
        type Persistence = ();
    };
    ($($item:item)*) => {};
}

/// Runtime types used only by generated authoring macros.
#[doc(hidden)]
pub mod __macro_support {
    pub use crate::anim::is_exiting;
    pub use crate::ecs::world::WorldToken;
    pub use crate::ui::retirement::{
        order_exiting_children, order_keyed_children, retire_or_despawn_subtree,
    };
    pub use crate::ui::style::install_ui_presence;

    pub fn queue_pending_enter(world: &mut crate::ecs::World, entity: crate::ecs::Entity) {
        use crate::anim::{EntityPresence, PresencePhase, PropertyAnimationPool};
        if world
            .get::<EntityPresence>(entity)
            .is_some_and(|layers| layers.get(PresencePhase::Enter).is_some())
            || crate::ui::style::has_class_membership(world, entity)
        {
            PropertyAnimationPool::queue_pending_enter(world, entity);
        }
    }

    pub use crate::ui::construction::{
        AnimatedFieldProperty, DirectFieldProperty, FieldProperty, ForwardProp,
        apply_component_field, component_event, component_type,
    };
    pub fn despawn_subtree(world: &mut crate::ecs::World, entity: crate::ecs::Entity) {
        crate::ui::despawn_subtree(world, entity);
    }

    pub fn with_world<R>(f: impl FnOnce(&mut crate::ecs::World) -> R) -> Option<R> {
        crate::core::reactive::with_world(f)
    }

    pub fn with_world_scope<R>(world: &mut crate::ecs::World, f: impl FnOnce() -> R) -> R {
        crate::core::reactive::with_world_scope(world, f)
    }

    pub fn new_scope(
        world: &mut crate::ecs::World,
        parent: crate::ecs::Entity,
    ) -> crate::ui::UiScope<'_> {
        crate::ui::UiScope::new(world, parent)
    }

    pub trait ScopeWorldAccess {
        fn __ecsui_world(&mut self) -> &mut crate::ecs::World;
        fn __ecsui_parent(&self) -> crate::ecs::Entity;
    }

    impl ScopeWorldAccess for crate::ui::UiScope<'_> {
        fn __ecsui_world(&mut self) -> &mut crate::ecs::World {
            self.world_mut()
        }
        fn __ecsui_parent(&self) -> crate::ecs::Entity {
            self.parent()
        }
    }

    pub use crate::anim::MotionComponent;
    pub use crate::anim::generated::{MotionFrame, advance_motion};
    pub use crate::core::model::{BindingOwner, ModelOwnerError};
    pub use crate::core::reactive::{
        BindingRole, OwnedEffects, effect_with_role, with_owned_effects,
    };
    pub use crate::core::timer::generated::{
        TimerSchedule, bound_timer, dynamic_world_timer, require_timer_model, reschedule_timer,
        static_timer,
    };
    pub use crate::ecs::commands::{CommandCommitError, CommandError, DeferredCommands};
    pub use crate::ecs::query::system::QueryReadScope;
    pub use crate::ecs::query::system::{
        ComponentDriver, EntityItem, OptionalRead, Read, With, Without, Write,
    };
    pub use crate::ecs::system::access::{AccessError, SystemAccess};
    pub use crate::ecs::system::generated::{
        bound_deferred_system, bound_system, deferred_system, dynamic_deferred_system,
        require_same_owner, static_system, with_metadata,
    };
    pub use crate::ecs::system::param::{
        OptionalRes, QueryParam, Res, ResMut, SystemParam, fetch_system_params,
    };
    pub use crate::input::event::binding::{
        EntityEventBindings, EntityInstallRoute, EventBinding, install_app_event,
        install_app_event_tracked, install_entity_event, remove_event_listener,
    };
    pub use crate::input::event::callback::{
        AppContext, CallbackContext, CallbackInvocation, EntityContext, EventCallback, NodeContext,
        PreparationError, PreparedEvent, deferred_event_callback, event_callback,
    };
    pub use crate::input::event::emission::{flush_notifications, prepare_notifications};
    pub use crate::input::event::listeners::{
        EventListeners, ListenerCapacity, ListenerDecision, ListenerError, ListenerId,
        ListenerSelector, ListenerSnapshot, ListenerTarget,
    };
    pub use crate::input::event::notification::{
        Notification, NotificationCapacity, NotificationError, NotificationFlushError,
        NotificationQueue,
    };
    pub use crate::input::event::runtime::{RuntimeInstallError, RuntimeRunError};
    pub use crate::input::event::view_attach::{AttachDefinition, PreparedAttach, prepare_attach};
    pub use crate::input::event::view_input::{PreparedInputs, prepare_inputs};
    pub use crate::ui::bindings::widget_binding::{PreparedWidgetEffect, prepare_widget_effect};
    pub use crate::ui::builder::WidgetBuilder;
    pub use crate::ui::construction::{ReservedWidget, finish_widget_static};
    pub use crate::ui::delivery::{
        dispatch_gesture as dispatch_entity_gesture, flush as flush_entity_events,
    };
    pub use crate::ui::layout_binding::LayoutBinding;
    pub use crate::ui::recipe::{PropertyBindings, WidgetRecipe};
    pub use crate::ui::view::generated::{
        ViewDescriptor, ViewObservationBindings, assemble_view, report_query_reads,
    };
    pub use ::core::cell::{Cell as __Cell, RefCell as __RefCell};
    pub use alloc::borrow::Cow as __Cow;
    pub use alloc::rc::{Rc as __Rc, Weak as __Weak};
    pub use alloc::vec::Vec as __Vec;
}

pub use ecsui_macros::{
    animate, com, component, compose, event, install, model, module, path, resource, scene, style,
    system, timer, trace_fn, trace_span, view,
};

/// Glob-imports the types and macros nearly every application file
/// needs. Default prelude — `use ecsui::prelude::*;`.
///
/// Sub-preludes for less common surfaces:
///
/// - [`prelude::plugin`] for writing custom [`Plugin`][app::plugin::Plugin]s
/// - [`prelude::backend`] for picking / wiring a [`Surface`][surface::Surface]
/// - [`prelude::draw`] for emitting [`DrawCommand`][render::DrawCommand]s
///   from a custom widget view
pub mod prelude {
    pub use crate::anim::{
        Animatable, AnimatedValue, BOUNCY, INTERACTIVE, MotionPolicy, Presence, PresencePhase,
        SMOOTH, SNAPPY, Transition, with_transition, without_animation,
    };
    pub use crate::app::{App, EventCapacity, RendererFactory, Setup};
    pub use crate::core::reactive::{Computed, Effect, Signal};
    pub use crate::ecs::{CommandCapacity, Component, Entity, IntoBundle, MonoClock};
    pub use crate::input::event::contract::{Event, EventKey};
    pub use crate::input::event::focus::{FocusChanged, FocusSelectors, Focusable, PointerFocus};
    pub use crate::input::event::gesture::{
        DragCancel, DragEnd, DragMove, DragStart, GestureSelectors, LongPress, Pinch, Rotate, Tap,
    };
    pub use crate::input::event::hover::{HoverChanged, HoverSelectors};
    pub use crate::input::event::input::{
        InputSelectors, Key, KeyModifiers, PhysicalKey, Rotary, TextCommitted, Wheel,
    };
    pub use crate::input::event::layout::{LayoutSelectors, LayoutSize, SizeChanged};
    pub use crate::input::event::lifecycle::{
        HostFocusChanged, HostInteraction, HostVisibilityChanged, MemoryWarning, Quit, Resumed,
        SafeAreaChanged, Started, Suspended, ViewportChanged,
    };
    pub use crate::input::event::press::{
        PressCancelReason, PressCancelled, PressSelectors, Pressed, Released,
    };
    pub use crate::input::event::scroll::{
        ScrollChanged, ScrollEndReason, ScrollEnded, ScrollSelectors, ScrollStarted,
    };
    pub use crate::render::font::FontToken;
    pub use crate::render::path::{Path, PathId};
    pub use crate::surface::{SafeAreaInsets, Surface};
    pub use crate::text::{
        PathCaretHit, PathDirection, PathSelectionRibbon, PathTextGeometryError, TextGeometry,
        TextGeometryRead, TextPath,
    };
    pub use crate::types::{Color, Dimension, Fixed, PhysicalRect, Point, Rect};
    pub use crate::ui::layout::{
        AlignItems, FlexDirection, FlexWrap, JustifyContent, LayoutStyle, Padding, Position,
    };
    pub use crate::ui::text_input::{
        CompositionEndReason, CompositionEnded, CompositionStarted, CompositionUpdated,
        InputMethod, TextInputChanged, TextInputMode, TextInputSession, TextInputState,
    };
    pub use crate::ui::theme::{
        ColorToken, Theme, ThemeCatalog, ThemeError, ThemeId, ThemeInfo, ThemeSource, ThemedColor,
    };
    pub use crate::ui::{
        ClassList, FontSize, HitTarget, InteractionFeedback, Prop, RespectSafeArea, Style,
        StylePreset, StyleSheet, StyleSheetPlugin, Widget,
    };
    pub use crate::ui::{WidgetMut, property};

    pub use ecsui_macros::{
        animate, com, component, compose, event, install, model, path, scene, style, system, timer,
        trace_fn, trace_span, view,
    };

    /// Surface integration — picking and wiring a backend.
    pub mod backend {
        pub use crate::app::RendererFactory;
        pub use crate::render::SwRendererFactory;
        pub use crate::render::texture::{ColorFormat, Texture, TexturePixels, TexturePixelsMut};
        pub use crate::surface::{FramebufferAccess, InputEvent, Surface};
    }

    /// Plugin authorship — writing a custom `Plugin` impl.
    ///
    /// The `std`-only built-in clock plugin is reachable on its own
    /// path: `use ecsui::app::plugins::StdInstantClockPlugin;`. It
    /// stays out of this prelude so the prelude itself is unconditional.
    pub mod plugin {
        pub use crate::app::plugin::Plugin;
        pub use crate::app::plugins::{FpsSummaryPlugin, InputFeedbackPlugin};
        pub use crate::core::perf;
        pub use crate::ecs::{FrameStats, FrameTimings, System, SystemScheduler, SystemSlot};
    }

    /// Custom widget / view authorship — emitting `DrawCommand`s.
    pub mod draw {
        pub use crate::render::path::Path;
        pub use crate::render::{CompositeMode, DrawCommand, FillRule};
        pub use crate::ui::view::{PaintCtx, ViewInvalidation};
    }
}
