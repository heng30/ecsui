//! 延迟构建的元素树：用自由函数与 builder 方法拼界面，不经过 DSL 宏。
//!
//! 一个 [`El`] 由「配方」（静态组件、样式绑定、事件）、属性补丁、响应式绑定与
//! 子节点列表组成。[`UiScope::mount`] 先按配方生成节点，再按书写顺序挂子节点。

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::ecs::{Entity, World};
use crate::types::{Dimension, Fixed};
use crate::ui::layout::{
    AlignItems, FlexDirection, FlexWrap, JustifyContent, LayoutStyle, Padding, Position,
};
use crate::ui::recipe::{WidgetRecipe, sealed};
use crate::ui::scope::UiScope;
use crate::ui::theme::ThemedColor;
use crate::ui::widgets::text::TextBuilder;
use crate::ui::widgets::{
    Button, Carousel, Checkbox, Icon, Image, ImageSource, LazyList, ListItems, ParagraphStyle,
    ProgressBar, Slider, Switch, TabBar, TabContent, Text, TextContent, TextInput,
};
use crate::ui::{FontSize, IgnoreHitTest, Style};

/// 可挂载的 UI 节点。
pub trait Element: 'static {
    /// 生成节点并挂到 `cx` 当前父节点下，返回该节点。
    fn mount(self, cx: &mut UiScope<'_>) -> Entity
    where
        Self: Sized;
}

/// 类型擦除后的节点，用于子节点列表。
pub trait DynElement: 'static {
    fn mount_dyn(self: Box<Self>, cx: &mut UiScope<'_>) -> Entity;
}

impl<T: Element> DynElement for T {
    fn mount_dyn(self: Box<Self>, cx: &mut UiScope<'_>) -> Entity {
        (*self).mount(cx)
    }
}

/// 一个延迟构建的节点：配方 + 属性补丁 + 响应式绑定 + 子节点。
#[allow(clippy::type_complexity)]
pub struct El<R = Layer> {
    recipe: R,
    attrs: Attrs,
    bindings: Vec<Box<dyn FnOnce(&mut UiScope<'_>, Entity)>>,
    children: Vec<Box<dyn DynElement>>,
}

impl<R: WidgetRecipe + 'static> El<R> {
    pub fn new(recipe: R) -> Self {
        Self {
            recipe,
            attrs: Attrs::default(),
            bindings: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn child(mut self, child: impl Element) -> Self {
        self.children.push(Box::new(child));
        self
    }

    pub fn children<I>(mut self, list: I) -> Self
    where
        I: IntoIterator,
        I::Item: Element,
    {
        self.children.extend(
            list.into_iter()
                .map(|el| Box::new(el) as Box<dyn DynElement>),
        );
        self
    }

    /// 在生成节点前再改一次配方，用来设置控件专有字段、样式与类名。
    pub fn recipe(mut self, f: impl FnOnce(R) -> R) -> Self {
        let recipe = self.recipe;
        self.recipe = f(recipe);
        self
    }

    /// 在节点生成后附加一个按需构造的组件，可以引用已挂载节点的 id。
    pub fn attach_lazy<C, F>(mut self, build: F) -> Self
    where
        C: crate::ecs::Component,
        F: FnOnce(&mut UiScope<'_>) -> C + 'static,
    {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                cx.defer(Box::new(move |world| {
                    let mut scope = UiScope::new(world, entity);
                    let component = build(&mut scope);
                    scope.attach(entity, component);
                }));
            }));
        self
    }

    /// 绑定有界文本：按 `N` 字节容量原地写入，更新不分配。
    pub fn bind_text<const N: usize, D>(mut self, read: impl Fn() -> D + 'static) -> Self
    where
        D: core::fmt::Display + 'static,
    {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                let world = cx.world_mut();
                crate::__macro_support::with_world_scope(world, || {
                    crate::ui::bindings::effect_with_role(
                        entity,
                        crate::core::reactive::BindingRole::Display,
                        move || {
                            let value = read();
                            crate::ui::property::apply_bounded_text::<N>(
                                entity,
                                core::format_args!("{}", value),
                            );
                        },
                    );
                });
            }));
        self
    }

    /// 绑定组件字段的响应式值。
    pub fn bind_field<C, V>(
        mut self,
        slot: u16,
        read: fn(&C) -> &V,
        write: fn(&mut C) -> &mut V,
        value: impl Fn() -> V + 'static,
    ) -> Self
    where
        C: crate::ecs::Component,
        V: PartialEq + 'static,
    {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                let prepare = crate::ui::construction::DirectFieldProperty::<C, V>::new(
                    slot,
                    read,
                    write,
                    crate::ui::property::PropertyChange::Visual,
                )
                .prepare(false, value);
                prepare(cx.world_mut(), entity);
            }));
        self
    }

    /// 绑定组件字段，并在值变化时走补间动画。
    pub fn bind_animated_field<C, V>(
        mut self,
        slot: u16,
        read: fn(&C) -> &V,
        write: fn(&mut C) -> &mut V,
        transition: crate::anim::Transition,
        value: impl Fn() -> V + 'static,
    ) -> Self
    where
        C: crate::ecs::Component,
        V: PartialEq + crate::anim::Animatable + 'static,
    {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                let world = cx.world_mut();
                let prepare = crate::ui::construction::DirectFieldProperty::<C, V>::new(
                    slot,
                    read,
                    write,
                    crate::ui::property::PropertyChange::Visual,
                )
                .with_transition(transition)
                .prepare(false, value);
                prepare(world, entity);
            }));
        self
    }

    /// 设置节点的样式表类名。
    pub fn class(mut self, names: impl Into<crate::ui::ClassList>) -> Self {
        let names = names.into();
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                let world = cx.world_mut();
                let base = style_defaults(world, entity);
                crate::ui::style::install_classes(world, entity, names, 0, base);
            }));
        self
    }

    /// 绑定响应式类名列表。
    pub fn bind_class<L: Into<crate::ui::ClassList>>(
        mut self,
        read: impl Fn() -> L + 'static,
    ) -> Self {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                let world = cx.world_mut();
                let base = style_defaults(world, entity);
                crate::ui::style::install_classes(
                    world,
                    entity,
                    crate::ui::ClassList::default(),
                    0,
                    base,
                );
                let run = crate::ui::style::prepare_class_binding(entity, read);
                run(world, false);
            }));
        self
    }

    /// 应用一个静态样式预设。
    pub fn style<S>(mut self, preset: S) -> Self
    where
        S: crate::ui::style::StyleInput<()> + 'static,
    {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                crate::ui::style::apply_preset::<(), S>(cx.world_mut(), entity, preset, 0);
            }));
        self
    }

    /// 同时设置边框颜色与宽度。
    pub fn border(mut self, color: impl Into<ThemedColor>, width: impl Into<Fixed>) -> Self {
        self.attrs.border_color = Some(color.into());
        self.attrs.border_width = Some(width.into());
        self
    }

    /// 同时设置宽高。
    pub fn frame(mut self, width: impl Into<Dimension>, height: impl Into<Dimension>) -> Self {
        self.attrs
            .layout
            .get_or_insert_with(LayoutStyle::default)
            .width = width.into();
        self.attrs
            .layout
            .get_or_insert_with(LayoutStyle::default)
            .height = height.into();
        self
    }

    /// 绑定由响应式值算出的样式预设。
    pub fn bind_style<S>(mut self, read: impl Fn() -> S + 'static) -> Self
    where
        S: crate::ui::style::StyleInput<()> + 'static,
    {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                let world = cx.world_mut();
                let base = style_defaults(world, entity);
                let run = crate::ui::style::prepare_style_binding::<(), S>(entity, 0, base, read);
                run(world, false);
            }));
        self
    }

    /// 绑定可见性；隐藏分支里也必须立即生效，所以走维护角色而非显示角色。
    pub fn bind_visible(mut self, read: impl Fn() -> bool + 'static) -> Self {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                let world = cx.world_mut();
                let mounted = core::cell::Cell::new(false);
                crate::__macro_support::with_world_scope(world, || {
                    crate::ui::bindings::effect_with_role(
                        entity,
                        crate::core::reactive::BindingRole::Maintenance,
                        move || {
                            crate::ui::property::apply_binding::<
                                crate::ui::property::prop::Visible,
                            >(entity, read(), &mounted);
                        },
                    );
                });
            }));
        self
    }

    /// 声明进出场姿态，对应 DSL 的 `enter:` / `exit:`。
    pub fn presence(
        mut self,
        enter: Option<crate::anim::Presence>,
        exit: Option<crate::anim::Presence>,
    ) -> Self {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                let world = cx.world_mut();
                let mut presence = world
                    .remove::<crate::anim::EntityPresence>(entity)
                    .unwrap_or_default();
                if let Some(enter) = enter {
                    presence.upsert_ui(crate::anim::PresencePhase::Enter, enter);
                }
                if let Some(exit) = exit {
                    presence.upsert_ui(crate::anim::PresencePhase::Exit, exit);
                }
                world.insert(entity, presence);
            }));
        self
    }

    /// 声明该节点的补间过渡，对应 DSL 的 `animate: (field = TWEEN)`。
    pub fn transitions<const N: usize>(
        mut self,
        transitions: [(crate::anim::AnimSlot, crate::anim::Transition); N],
    ) -> Self {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                crate::ui::style::install_ui_transitions(cx.world_mut(), entity, transitions);
            }));
        self
    }

    /// 在节点生成后附加一个组件，对应 DSL 里的方括号附加项。
    pub fn attach<C: crate::ecs::Component>(mut self, component: C) -> Self {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                cx.attach(entity, component)
            }));
        self
    }

    /// 给节点命名，供 `IdMap` 查询与其他控件的 id 引用使用。
    pub fn named(mut self, id: impl Into<alloc::borrow::Cow<'static, str>>) -> Self {
        let name = crate::ui::NamedId::new(id);
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                cx.attach(entity, name)
            }));
        self
    }

    /// 在节点生成、静态属性安装之后挂一个响应式属性绑定。
    pub fn bind_property<P: crate::ui::property::Property>(
        mut self,
        read: impl Fn() -> P::Value + 'static,
    ) -> Self {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                let world = cx.world_mut();
                let mounted = core::cell::Cell::new(false);
                crate::__macro_support::with_world_scope(world, || {
                    crate::ui::bindings::effect_with_role(
                        entity,
                        crate::core::reactive::BindingRole::Display,
                        move || {
                            crate::ui::property::apply_binding::<P>(entity, read(), &mounted);
                        },
                    );
                });
            }));
        self
    }

    /// 安装一个不访问 World 角色参数的事件回调。
    ///
    /// 需要事件选项时先对 `key` 调 `configure(..)`；需要命令、资源或查询时用
    /// 生成的事件工厂，把结果交给 [`El::on_callback`]。
    pub fn on<E, Res, F>(
        self,
        key: crate::input::event::contract::EventKey<E>,
        name: &'static str,
        handler: F,
    ) -> Self
    where
        E: crate::input::event::contract::Event,
        E::Route: crate::input::event::callback::CallbackInvocation<(), crate::ecs::Entity>
            + crate::__macro_support::EntityInstallRoute<E>,
        E::Source: crate::input::event::contract::EntityEventSource,
        Res: crate::input::event::contract::EventResult<E::Route>,
        F: Fn(&E) -> Res + 'static,
    {
        // SAFETY: 回调不访问 World 参数，也不声明 Model 所有权要求。
        let callback = unsafe {
            key.__bind_plain::<crate::__macro_support::NodeContext, Res>(
                name,
                move |event, _scope| handler(event),
            )
        };
        self.on_callback(key, callback)
    }

    /// 安装一个拿到组合作用域的事件回调，可以在回调里继续挂子节点。
    /// 注册可直接访问 `World` 的事件回调，对应 DSL 的 `res!`/`query!` 角色参数闭包。
    pub fn on_world<E, Res, F>(
        self,
        key: crate::input::event::contract::EventKey<E>,
        name: &'static str,
        handler: F,
    ) -> Self
    where
        E: crate::input::event::contract::Event,
        E::Route: crate::input::event::callback::CallbackInvocation<(), crate::ecs::Entity>
            + crate::__macro_support::EntityInstallRoute<E>,
        E::Source: crate::input::event::contract::EntityEventSource,
        Res: crate::input::event::contract::EventResult<E::Route>,
        F: Fn(&mut World, &E) -> Res + 'static,
    {
        let callback = key.__bind_world::<crate::__macro_support::NodeContext, Res>(
            name,
            move |world, event, _target| handler(world, event),
        );
        self.on_callback(key, callback)
    }

    pub fn on_scoped<E, Res, F>(
        self,
        key: crate::input::event::contract::EventKey<E>,
        name: &'static str,
        handler: F,
    ) -> Self
    where
        E: crate::input::event::contract::Event,
        E::Route: crate::input::event::callback::CallbackInvocation<(), crate::ecs::Entity>
            + crate::__macro_support::EntityInstallRoute<E>,
        E::Source: crate::input::event::contract::EntityEventSource,
        Res: crate::input::event::contract::EventResult<E::Route>,
        F: for<'event, 'world> Fn(
                &'event E,
                &mut <E::Route as crate::input::event::contract::EventRoute>::Scope<'world>,
            ) -> Res
            + 'static,
    {
        // SAFETY: 回调不访问 World 参数，也不声明 Model 所有权要求。
        let callback =
            unsafe { key.__bind_plain::<crate::__macro_support::NodeContext, Res>(name, handler) };
        self.on_callback(key, callback)
    }

    /// 安装一个能提交延迟结构变更的事件回调。
    pub fn on_with_commands<E, Res, F>(
        self,
        key: crate::input::event::contract::EventKey<E>,
        name: &'static str,
        handler: F,
    ) -> Self
    where
        E: crate::input::event::contract::Event,
        E::Route: crate::input::event::callback::CallbackInvocation<(), crate::ecs::Entity>
            + crate::__macro_support::EntityInstallRoute<E>,
        E::Source: crate::input::event::contract::EntityEventSource,
        Res: crate::input::event::contract::EventResult<E::Route>,
        F: for<'event, 'commands> Fn(
                &'event E,
                crate::ecs::commands::DeferredCommands<'commands>,
            ) -> Res
            + 'static,
    {
        // SAFETY: 回调不访问 World 参数，也不声明 Model 所有权要求。
        let callback = unsafe {
            key.__bind_deferred::<crate::__macro_support::NodeContext, Res>(
                name,
                move |event, _scope, commands| handler(event, commands),
            )
        };
        self.on_callback(key, callback)
    }

    /// 安装已构造好的事件回调。
    pub fn on_callback<E>(
        mut self,
        key: crate::input::event::contract::EventKey<E>,
        callback: crate::__macro_support::EventCallback<E, crate::__macro_support::NodeContext>,
    ) -> Self
    where
        E: crate::input::event::contract::Event,
        E::Route: crate::__macro_support::EntityInstallRoute<E>,
        E::Source: crate::input::event::contract::EntityEventSource,
    {
        self.bindings
            .push(Box::new(move |cx: &mut UiScope<'_>, entity| {
                cx.on_event(entity, key, callback)
            }));
        self
    }

    pub fn bg_color(mut self, color: impl Into<ThemedColor>) -> Self {
        self.attrs.bg_color = Some(color.into());
        self
    }

    pub fn border_color(mut self, color: impl Into<ThemedColor>) -> Self {
        self.attrs.border_color = Some(color.into());
        self
    }

    pub fn border_width(mut self, width: impl Into<Fixed>) -> Self {
        self.attrs.border_width = Some(width.into());
        self
    }

    pub fn border_radius(mut self, radius: impl Into<Fixed>) -> Self {
        self.attrs.border_radius = Some(radius.into());
        self
    }

    pub fn text_color(mut self, color: impl Into<ThemedColor>) -> Self {
        self.attrs.text_color = Some(color.into());
        self
    }

    pub fn font(mut self, token: impl Into<crate::render::font::FontToken>) -> Self {
        self.attrs.font_stack = Some(crate::render::font::FontStack::new(token.into()));
        self
    }

    pub fn font_stack(mut self, stack: impl Into<crate::render::font::FontStack>) -> Self {
        self.attrs.font_stack = Some(stack.into());
        self
    }

    pub fn font_size(mut self, size: impl Into<FontSize>) -> Self {
        self.attrs.font_size = Some(size.into());
        self
    }

    pub fn clip_children(mut self, clip: bool) -> Self {
        self.attrs.clip_children = Some(clip);
        self
    }

    /// 整体补一份布局样式；其中等于默认值的字段不会覆盖节点的容器默认值。
    pub fn layout(mut self, layout: LayoutStyle) -> Self {
        self.attrs.positioned = layout.position != LayoutStyle::default().position;
        self.attrs.layout = Some(layout);
        self
    }

    pub fn width(self, width: impl Into<Dimension>) -> Self {
        self.layout_field(|l| l.width = width.into())
    }

    pub fn height(self, height: impl Into<Dimension>) -> Self {
        self.layout_field(|l| l.height = height.into())
    }

    pub fn min_width(self, width: impl Into<Dimension>) -> Self {
        self.layout_field(|l| l.min_width = width.into())
    }

    pub fn max_width(self, width: impl Into<Dimension>) -> Self {
        self.layout_field(|l| l.max_width = width.into())
    }

    pub fn min_height(self, height: impl Into<Dimension>) -> Self {
        self.layout_field(|l| l.min_height = height.into())
    }

    pub fn max_height(self, height: impl Into<Dimension>) -> Self {
        self.layout_field(|l| l.max_height = height.into())
    }

    /// 同时设置横竖间距。
    pub fn gap(self, gap: impl Into<Dimension>) -> Self {
        let gap = gap.into();
        self.layout_field(|l| {
            l.row_gap = gap;
            l.column_gap = gap;
        })
    }

    pub fn row_gap(self, gap: impl Into<Dimension>) -> Self {
        self.layout_field(|l| l.row_gap = gap.into())
    }

    pub fn column_gap(self, gap: impl Into<Dimension>) -> Self {
        self.layout_field(|l| l.column_gap = gap.into())
    }

    pub fn padding(self, padding: impl Into<Padding>) -> Self {
        self.layout_field(|l| l.padding = padding.into())
    }

    pub fn grow(self, grow: impl Into<Fixed>) -> Self {
        self.layout_field(|l| l.grow = grow.into())
    }

    pub fn shrink(self, shrink: impl Into<Fixed>) -> Self {
        self.layout_field(|l| l.shrink = shrink.into())
    }

    pub fn position(mut self, position: Position) -> Self {
        self.attrs.positioned = true;
        self.layout_field(|l| l.position = position)
    }

    pub fn left(self, left: impl Into<Dimension>) -> Self {
        self.layout_field(|l| l.left = left.into())
    }

    pub fn top(self, top: impl Into<Dimension>) -> Self {
        self.layout_field(|l| l.top = top.into())
    }

    pub fn wrap(self, wrap: FlexWrap) -> Self {
        self.layout_field(|l| l.wrap = wrap)
    }

    pub fn justify(self, justify: JustifyContent) -> Self {
        self.layout_field(|l| l.justify = justify)
    }

    pub fn align(self, align: AlignItems) -> Self {
        self.layout_field(|l| l.align = align)
    }

    fn layout_field(mut self, f: impl FnOnce(&mut LayoutStyle)) -> Self {
        f(self.attrs.layout.get_or_insert_with(LayoutStyle::default));
        self
    }
}

impl El<TextBuilder> {
    pub fn paragraph(mut self, paragraph: ParagraphStyle) -> Self {
        let recipe = self.recipe;
        self.recipe = recipe.paragraph(paragraph);
        self
    }
}

impl<R: WidgetRecipe + 'static> Element for El<R> {
    #[allow(clippy::type_complexity)]
    fn mount(self, cx: &mut UiScope<'_>) -> Entity {
        let El {
            recipe,
            attrs,
            bindings,
            children,
        } = self;
        let node = cx.spawn(recipe);
        attrs.apply(cx.world_mut(), node);
        for bind in bindings {
            bind(cx, node);
        }
        for child in children {
            let mut sub = cx.with_parent(node);
            child.mount_dyn(&mut sub);
        }
        node
    }
}

/// 可响应分支：所有分支先构建一次，之后按条件切换可见性。
///
/// `when(a, x).or_when(b, y).otherwise(z)` 等价于 DSL 的 `if/elif/else`。
#[derive(Default)]
#[allow(clippy::type_complexity)]
pub struct Chain {
    arms: Vec<(Option<Box<dyn Fn() -> bool>>, Box<dyn DynElement>)>,
}

pub fn when<C, T>(cond: C, then: T) -> Chain
where
    C: Fn() -> bool + 'static,
    T: Element,
{
    Chain::default().or_when(cond, then)
}

impl Chain {
    pub fn or_when<C, T>(mut self, cond: C, then: T) -> Self
    where
        C: Fn() -> bool + 'static,
        T: Element,
    {
        self.arms.push((Some(Box::new(cond)), Box::new(then)));
        self
    }

    /// 兜底分支，等价于 `else`。
    pub fn otherwise<T: Element>(mut self, el: T) -> Self {
        self.arms.push((None, Box::new(el)));
        self
    }
}

impl Element for Chain {
    fn mount(self, cx: &mut UiScope<'_>) -> Entity {
        let Chain { arms } = self;
        let mut children = Vec::with_capacity(arms.len());
        let mut conds = Vec::with_capacity(arms.len());
        for (cond, arm) in arms {
            children.push(arm);
            conds.push(cond);
        }
        mount_branches(cx, children, move || {
            conds.iter().position(|cond| match cond {
                Some(read) => read(),
                None => true,
            })
        })
    }
}

fn style_defaults(world: &World, entity: Entity) -> crate::ui::style::StyleDefaults {
    let style = world.get::<Style>(entity);
    crate::ui::style::StyleDefaults {
        direction: style.map_or(FlexDirection::default(), |style| style.layout.direction),
        clip_children: style.is_some_and(|style| style.clip_children),
    }
}

/// 先构建全部分支，再按选择器切换可见性。
fn mount_branches(
    cx: &mut UiScope<'_>,
    arms: Vec<Box<dyn DynElement>>,
    select: impl Fn() -> Option<usize> + 'static,
) -> Entity {
    let parent = cx.parent();
    let mut branches = Vec::with_capacity(arms.len());
    for arm in arms {
        let start = child_count(cx.world_mut(), parent);
        arm.mount_dyn(cx);
        let end = child_count(cx.world_mut(), parent);
        let roots = cx
            .world_mut()
            .get::<crate::ui::Children>(parent)
            .map(|children| children.0[start..end].to_vec())
            .unwrap_or_default();
        branches.push(roots);
    }

    let world = cx.world_mut();
    crate::ui::branch::prepare(world, parent, &branches);

    let selected = core::cell::Cell::new(None::<usize>);
    let mounted = core::cell::Cell::new(false);
    crate::__macro_support::with_world_scope(world, || {
        crate::ui::bindings::effect_with_role(
            parent,
            crate::core::reactive::BindingRole::Maintenance,
            move || {
                let next = select();
                let previous = selected.get();
                let initial = !mounted.replace(true);
                if previous != next {
                    crate::core::reactive::with_world(|world| {
                        crate::ui::branch::select(world, &branches, previous, next, initial);
                        selected.set(next);
                    });
                }
            },
        );
    });
    parent
}

/// 什么都不挂的占位元素。
pub struct Nothing;

pub fn nothing() -> Nothing {
    Nothing
}

impl Element for Nothing {
    fn mount(self, cx: &mut UiScope<'_>) -> Entity {
        cx.parent()
    }
}

/// 按取值结构重建的响应式分支：取值变化时退役旧根、重建新根。
pub struct Rebuild<R, B> {
    read: R,
    build: B,
}

pub fn rebuild<T, R, B>(read: R, build: B) -> Rebuild<R, B>
where
    T: PartialEq + Clone + 'static,
    R: Fn() -> T + 'static,
    B: Fn(&mut UiScope<'_>, &T) + 'static,
{
    Rebuild { read, build }
}

impl<T, R, B> Element for Rebuild<R, B>
where
    T: PartialEq + Clone + 'static,
    R: Fn() -> T + 'static,
    B: Fn(&mut UiScope<'_>, &T) + 'static,
{
    fn mount(self, cx: &mut UiScope<'_>) -> Entity {
        let parent = cx.parent();
        let world = cx.world_mut();
        let Rebuild { read, build } = self;
        let anchor = child_count(world, parent);
        let mounted_once = core::cell::Cell::new(false);
        let state: core::cell::RefCell<(
            Option<T>,
            Vec<Entity>,
            Option<crate::core::reactive::OwnedEffects>,
        )> = core::cell::RefCell::new((None, Vec::new(), None));

        crate::__macro_support::with_world_scope(world, || {
            crate::ui::bindings::effect_with_role(
                parent,
                crate::core::reactive::BindingRole::Maintenance,
                move || {
                    let initial = !mounted_once.replace(true);
                    let value = read();
                    crate::core::reactive::with_world(|world| {
                        let mut state = state.borrow_mut();
                        if state.0.as_ref() == Some(&value) {
                            return;
                        }
                        {
                            let (_, roots, effects) = &mut *state;
                            ::core::mem::drop(effects.take());
                            for root in roots.drain(..) {
                                crate::__macro_support::retire_or_despawn_subtree(world, root);
                            }
                        }
                        crate::__macro_support::order_exiting_children(world, parent);
                        let start = child_count(world, parent);
                        let ((), owned) = crate::core::reactive::with_owned_effects(|| {
                            let mut scope = UiScope::new(world, parent);
                            build(&mut scope, &value);
                        });
                        let end = child_count(world, parent);
                        let mounted = world
                            .get::<crate::ui::Children>(parent)
                            .map(|children| children.0[start..end].to_vec())
                            .unwrap_or_default();
                        for (offset, entity) in mounted.iter().enumerate() {
                            place_child(world, parent, *entity, anchor + offset);
                            if !initial {
                                crate::__macro_support::queue_pending_enter(world, *entity);
                            }
                        }
                        state.0 = Some(value.clone());
                        state.1 = mounted;
                        state.2 = Some(owned);
                    });
                },
            );
        });
        parent
    }
}

/// 不产生节点的多根容器：子元素直接挂到当前父节点下。
pub struct Fragment<V> {
    children: V,
}

pub fn fragment<V>(children: V) -> Fragment<V>
where
    V: IntoIterator,
    V::Item: Element,
{
    Fragment { children }
}

impl<V> Element for Fragment<V>
where
    V: IntoIterator + 'static,
    V::Item: Element,
{
    fn mount(self, cx: &mut UiScope<'_>) -> Entity {
        let parent = cx.parent();
        for child in self.children {
            child.mount(cx);
        }
        parent
    }
}

/// 按选择器切换可见性的多分支容器。
pub struct Pick<S> {
    select: S,
    arms: Vec<Box<dyn DynElement>>,
}

pub fn pick<S>(select: S) -> Pick<S>
where
    S: Fn() -> Option<usize> + 'static,
{
    Pick {
        select,
        arms: Vec::new(),
    }
}

impl<S> Pick<S> {
    pub fn arm(mut self, el: impl Element) -> Self {
        self.arms.push(Box::new(el));
        self
    }
}

impl<S> Element for Pick<S>
where
    S: Fn() -> Option<usize> + 'static,
{
    fn mount(self, cx: &mut UiScope<'_>) -> Entity {
        let Pick { select, arms } = self;
        mount_branches(cx, arms, select)
    }
}

/// 按数量可响应展开的列表：只为新增下标建节点，退役时连同该行持有的效果一起释放。
pub struct Each<C, F> {
    count: C,
    build: F,
}

pub fn each<C, F>(count: C, build: F) -> Each<C, F>
where
    C: Fn() -> usize + 'static,
    F: 'static,
{
    Each { count, build }
}

impl<C, F, E> Element for Each<C, F>
where
    C: Fn() -> usize + 'static,
    F: Fn(usize) -> E + 'static,
    E: Element,
{
    fn mount(self, cx: &mut UiScope<'_>) -> Entity {
        type Row = (Vec<Entity>, crate::core::reactive::OwnedEffects);

        let parent = cx.parent();
        let world = cx.world_mut();
        let Each { count, build } = self;
        let anchor = child_count(world, parent);
        let rows: core::cell::RefCell<Vec<Row>> = core::cell::RefCell::new(Vec::new());
        let mounted_once = core::cell::Cell::new(false);

        crate::__macro_support::with_world_scope(world, || {
            crate::ui::bindings::effect_with_role(
                parent,
                crate::core::reactive::BindingRole::Maintenance,
                move || {
                    let initial = !mounted_once.replace(true);
                    let target = count();
                    crate::core::reactive::with_world(|world| {
                        let mut rows = rows.borrow_mut();
                        let old = rows.len();
                        if target > old {
                            for index in old..target {
                                crate::__macro_support::order_exiting_children(world, parent);
                                let start = child_count(world, parent);
                                let ((), effects) =
                                    crate::core::reactive::with_owned_effects(|| {
                                        let mut scope = UiScope::new(world, parent);
                                        build(index).mount(&mut scope);
                                    });
                                let end = child_count(world, parent);
                                let roots: Vec<Entity> = world
                                    .get::<crate::ui::Children>(parent)
                                    .map(|children| children.0[start..end].to_vec())
                                    .unwrap_or_default();
                                let placed: usize =
                                    anchor + rows.iter().map(|row| row.0.len()).sum::<usize>();
                                for (offset, root) in roots.iter().enumerate() {
                                    place_child(world, parent, *root, placed + offset);
                                    if !initial {
                                        crate::__macro_support::queue_pending_enter(world, *root);
                                    }
                                }
                                rows.push((roots, effects));
                            }
                        } else if target < old {
                            for _ in target..old {
                                let (roots, effects) = rows.pop().expect("row");
                                for root in roots {
                                    crate::__macro_support::retire_or_despawn_subtree(world, root);
                                }
                                drop(effects);
                            }
                            crate::__macro_support::order_exiting_children(world, parent);
                        }
                    });
                },
            );
        });
        parent
    }
}

/// 按 key 对齐的可响应列表：旧 key 复用行，新 key 建行，消失的 key 退役。
pub struct Walk<T, Q, R, K, B> {
    read: R,
    key: K,
    build: B,
    items: Vec<T>,
    marker: core::marker::PhantomData<fn() -> Q>,
}

#[allow(clippy::type_complexity)]
pub fn walk<T, Q, R, K, B, E>(read: R, key: K, build: B) -> Walk<T, Q, R, K, B>
where
    T: 'static,
    Q: PartialEq + 'static,
    R: Fn(&mut Vec<T>) + 'static,
    K: Fn(&T) -> Q + 'static,
    B: Fn(&T, usize) -> E + 'static,
    E: Element,
{
    Walk {
        read,
        key,
        build,
        items: Vec::new(),
        marker: core::marker::PhantomData,
    }
}

impl<T, Q, R, K, B, E> Element for Walk<T, Q, R, K, B>
where
    T: 'static,
    Q: PartialEq + 'static,
    R: Fn(&mut Vec<T>) + 'static,
    K: Fn(&T) -> Q + 'static,
    B: Fn(&T, usize) -> E + 'static,
    E: Element,
{
    #[allow(clippy::type_complexity)]
    fn mount(self, cx: &mut UiScope<'_>) -> Entity {
        type Row<Q> = (Q, Vec<Entity>, crate::core::reactive::OwnedEffects);

        let parent = cx.parent();
        let world = cx.world_mut();
        let Walk {
            read,
            key,
            build,
            items,
            ..
        } = self;
        let items = core::cell::RefCell::new(items);
        let rows: core::cell::RefCell<(Vec<Row<Q>>, Vec<Row<Q>>)> =
            core::cell::RefCell::new((Vec::new(), Vec::new()));
        let mounted_once = core::cell::Cell::new(false);

        crate::__macro_support::with_world_scope(world, || {
            crate::ui::bindings::effect_with_role(
                parent,
                crate::core::reactive::BindingRole::Maintenance,
                move || {
                    let initial = !mounted_once.replace(true);
                    let mut items = items.borrow_mut();
                    items.clear();
                    read(&mut items);
                    crate::core::reactive::with_world(|world| {
                        let mut buffers = rows.borrow_mut();
                        let (old, new) = &mut *buffers;
                        new.clear();
                        for (index, item) in items.iter().enumerate() {
                            let row_key = key(item);
                            match old.iter().position(|(existing, ..)| *existing == row_key) {
                                Some(position) => new.push(old.remove(position)),
                                None => {
                                    crate::__macro_support::order_exiting_children(world, parent);
                                    let start = child_count(world, parent);
                                    let ((), effects) =
                                        crate::core::reactive::with_owned_effects(|| {
                                            let mut scope = UiScope::new(world, parent);
                                            build(item, index).mount(&mut scope);
                                        });
                                    let end = child_count(world, parent);
                                    let roots: Vec<Entity> = world
                                        .get::<crate::ui::Children>(parent)
                                        .map(|children| children.0[start..end].to_vec())
                                        .unwrap_or_default();
                                    if !initial {
                                        for root in &roots {
                                            crate::__macro_support::queue_pending_enter(
                                                world, *root,
                                            );
                                        }
                                    }
                                    new.push((row_key, roots, effects));
                                }
                            }
                        }
                        for (_, roots, effects) in old.drain(..) {
                            for root in roots {
                                crate::__macro_support::retire_or_despawn_subtree(world, root);
                            }
                            drop(effects);
                        }
                        let roots = new.iter().flat_map(|row| row.1.iter().copied());
                        let contains =
                            |entity: &Entity| new.iter().any(|row| row.1.contains(entity));
                        crate::__macro_support::order_keyed_children(
                            world, parent, roots, contains,
                        );
                        // 让另一份缓冲也带上容量，下一轮复用行时不重新分配
                        old.reserve(new.len());
                        core::mem::swap(old, new);
                    });
                },
            );
        });
        parent
    }
}

/// 把刚挂到末尾的节点挪回它在父节点里的逻辑位置。
fn place_child(world: &mut World, parent: Entity, entity: Entity, target: usize) {
    let Some(children) = world.get_mut::<crate::ui::Children>(parent) else {
        return;
    };
    let Some(position) = children.0.iter().rposition(|child| *child == entity) else {
        return;
    };
    if position == target {
        return;
    }
    let entity = children.0.remove(position);
    let target = target.min(children.0.len());
    children.0.insert(target, entity);
}

fn child_count(world: &mut World, parent: Entity) -> usize {
    world
        .get::<crate::ui::Children>(parent)
        .map_or(0, |children| children.0.len())
}

/// 把 `#[compose]` 函数当作节点挂到当前父节点下。
pub struct Compose<F>(F);

pub fn compose<F>(build: F) -> Compose<F>
where
    F: FnOnce(&mut UiScope<'_>) -> Entity + 'static,
{
    Compose(build)
}

impl<F> Element for Compose<F>
where
    F: FnOnce(&mut UiScope<'_>) -> Entity + 'static,
{
    fn mount(self, cx: &mut UiScope<'_>) -> Entity {
        cx.__begin_composed_root();
        let root = (self.0)(cx);
        cx.__finish_composed_root(root);
        crate::ui::scope::flush_deferred(cx.world_mut());
        root
    }
}

/// 纯布局节点的配方：一份 `Style` 加所属容器的默认方向。
pub struct Layer {
    style: Style,
    ignore_hit_test: bool,
}

impl sealed::Recipe for Layer {}

impl WidgetRecipe for Layer {
    type Properties = ();
    type Events = ();

    fn insert(self, world: &mut World, entity: Entity) -> ((), ()) {
        world.insert(entity, self.style);
        if self.ignore_hit_test {
            world.insert(entity, IgnoreHitTest);
        }
        ((), ())
    }
}

fn layer(direction: FlexDirection, clip: bool, greedy: bool, ignore_hit_test: bool) -> El<Layer> {
    let mut style = Style {
        layout: LayoutStyle {
            direction,
            ..LayoutStyle::default()
        },
        clip_children: clip,
        ..Style::default()
    };
    if greedy {
        style.layout.grow = Fixed::ONE;
        style.layout.min_width = Dimension::ZERO;
        style.layout.min_height = Dimension::ZERO;
    }
    El::new(Layer {
        style,
        ignore_hit_test,
    })
}

pub fn view() -> El<Layer> {
    layer(FlexDirection::Row, false, false, false)
}

pub fn row() -> El<Layer> {
    layer(FlexDirection::Row, false, false, false)
}

pub fn column() -> El<Layer> {
    layer(FlexDirection::Column, false, false, false)
}

pub fn scroll() -> El<Layer> {
    layer(FlexDirection::Column, true, true, false)
}

pub fn stack() -> El<Layer> {
    layer(FlexDirection::Stack, false, false, false)
}

pub fn spacer() -> El<Layer> {
    layer(FlexDirection::Row, false, true, true)
}

pub fn text(source: impl Into<Text>) -> El<TextBuilder> {
    El::new(Text::build(source))
}

/// 带标签的按钮；标签是一枚独立的 `Text` 组件。空标签等于无文字按钮。
pub fn button(
    label: impl Into<TextContent>,
) -> El<(crate::ui::widgets::button::ButtonBuilder, Text)> {
    El::new((Button::build(), Text::label(label)))
}

pub fn image(src: impl Into<ImageSource>) -> El<crate::ui::widgets::image::ImageBuilder> {
    El::new(Image::build(src))
}

pub fn icon(path: impl Into<crate::render::path::Path>) -> El<Icon> {
    El::new(Icon::new(path))
}

pub fn carousel() -> El<Carousel> {
    El::new(Carousel::new())
}

pub fn progress_bar() -> El<crate::ui::widgets::progress_bar::ProgressBarBuilder> {
    El::new(ProgressBar::build())
}

pub fn slider(
    min: impl Into<Fixed>,
    max: impl Into<Fixed>,
) -> El<crate::ui::widgets::slider::SliderBuilder> {
    El::new(Slider::build(min, max))
}

pub fn switch() -> El<crate::ui::widgets::switch::SwitchBuilder> {
    El::new(Switch::build())
}

pub fn checkbox() -> El<crate::ui::widgets::checkbox::CheckboxBuilder> {
    El::new(Checkbox::build())
}

pub fn text_input() -> El<crate::ui::widgets::text_input::TextInputBuilder> {
    El::new(TextInput::build())
}

pub fn lazy_list(items: impl Into<ListItems>, item_extent: impl Into<Fixed>) -> El<LazyList> {
    El::new(LazyList::new(items, item_extent))
}

pub fn tab_bar(count: u8) -> El<crate::ui::widgets::tabbar::TabBarBuilder> {
    El::new(TabBar::build(count))
}

pub fn mirror_of(source: Entity) -> El<crate::ui::widgets::MirrorOf> {
    El::new(crate::ui::widgets::MirrorOf::new(source))
}

pub fn navigation_stack<R: Clone + 'static>()
-> El<crate::ui::widgets::navigation::NavigationStack<R>> {
    El::new(crate::ui::widgets::navigation::NavigationStack::<R>::default())
}

pub fn page_view<R: Clone + PartialEq + 'static>(
    page: R,
) -> El<crate::ui::widgets::page_view::PageView<R>> {
    El::new(crate::ui::widgets::page_view::PageView::new(page))
}

pub fn tab_content(tab_bar: Entity, index: u8) -> El<TabContent> {
    El::new(TabContent { tab_bar, index })
}

impl<'w> UiScope<'w> {
    /// 生成一个元素及其整棵子树，返回根节点。
    pub fn mount(&mut self, el: impl Element) -> Entity {
        el.mount(self)
    }
}

#[derive(Default)]
struct Attrs {
    bg_color: Option<ThemedColor>,
    border_color: Option<ThemedColor>,
    border_width: Option<Fixed>,
    border_radius: Option<Fixed>,
    text_color: Option<ThemedColor>,
    font_stack: Option<crate::render::font::FontStack>,
    font_size: Option<FontSize>,
    clip_children: Option<bool>,
    layout: Option<LayoutStyle>,
    positioned: bool,
}

impl Attrs {
    fn apply(self, world: &mut World, entity: Entity) {
        let Some(style) = world.get_mut::<Style>(entity) else {
            return;
        };
        if let Some(color) = self.bg_color {
            style.bg_color = Some(color);
        }
        if let Some(color) = self.border_color {
            style.border_color = Some(color);
        }
        match (self.border_color, self.border_width) {
            // 只给颜色时补 1px 边线，与 DSL 的 `border_color` 简写一致。
            (Some(_), None) => style.border_width = Fixed::ONE,
            (_, width) => {
                if let Some(width) = width {
                    style.border_width = width;
                }
            }
        }
        if let Some(radius) = self.border_radius {
            style.border_radius = radius;
        }
        if let Some(color) = self.text_color {
            style.text_color = Some(color);
        }
        if let Some(stack) = self.font_stack {
            style.font_stack = Some(stack);
        }
        if let Some(size) = self.font_size {
            style.font_size = size;
        }
        if let Some(clip) = self.clip_children {
            style.clip_children = clip;
        }
        if let Some(layout) = self.layout {
            let default = LayoutStyle::default();
            let anchors = layout.left != default.left || layout.top != default.top;
            let positioned = self.positioned;
            merge_layout(&mut style.layout, layout);
            // 只给锚点时按绝对定位处理，与 DSL 的隐式规则一致。
            if anchors && !positioned {
                style.layout.position = Position::Absolute;
            }
        }
    }
}

/// 只覆盖补丁里显式给出的布局字段，保留容器默认方向与贪婪尺寸。
fn merge_layout(base: &mut LayoutStyle, patch: LayoutStyle) {
    let default = LayoutStyle::default();
    macro_rules! merge {
        ($($field:ident),+ $(,)?) => {
            $(if patch.$field != default.$field {
                base.$field = patch.$field;
            })+
        };
    }
    merge!(
        direction, wrap, justify, align, padding, row_gap, column_gap, width, min_width, max_width,
        height, min_height, max_height, grow, shrink, position, left, top,
    );
}

#[cfg(test)]
#[path = "element_tests.rs"]
mod tests;
