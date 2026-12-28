extern crate proc_macro;

mod animate_attr;
mod binding;
mod callback_lowering;
mod capture;
mod child_scope;
mod component_attr;
mod compose_attr;
mod event_attr;
mod function_attrs;
mod install_attr;
mod style;

use capture::FreeCaptureUse;

mod vector;
mod view_attr;
mod visit_id;

use proc_macro::TokenStream;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::parse_macro_input;

mod model_attr;
mod module_attr;
mod system_attr;
mod timer_attr;

/// 声明一组带类型、可复用的控件样式字段。
#[proc_macro]
pub fn style(input: TokenStream) -> TokenStream {
    style::expand(input.into())
        .unwrap_or_else(|error| error.to_compile_error())
        .into()
}

/// 生成样式字段表与响应式属性映射的 `declare_styles!` 调用，供 `ecsui` 自身样式模块使用。
#[doc(hidden)]
#[proc_macro]
pub fn __style_fields(_input: TokenStream) -> TokenStream {
    style::emit_schema().into()
}

/// 声明带可选 Model 字段与输出依赖的实体数据。
///
/// `Entity` 或 `Option<Entity>` 字段上的 `#[depends_on(T)]` 请求该来源的当前输出；写在组件类型上时指代其所有者。类型级 `#[retain_previous(T)]` 请求保留所有者历史。声明在以此组件为过滤条件的 View 注册时激活；普通字段与组件实例保留作者书写的类型。
///
/// 在具名自定义组件字段上，`#[property(P)]` 通过声明的 [`Property`](https://docs.rs/ecsui/latest/ecsui/ui/property/trait.Property.html) 绑定响应式 `field: ${ expression }`。getter 的结果会转换为 `P::Value`。显示绑定在 View 附加后启动，在非活动分支中暂停，并随控件移除。静态字段值直接初始化组件。
#[proc_macro_attribute]
pub fn component(attr: TokenStream, item: TokenStream) -> TokenStream {
    let attr = proc_macro2::TokenStream::from(attr);
    let item = proc_macro2::TokenStream::from(item);
    component_attr::expand(attr, item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
/// 声明注册状态、可观察值与转发的业务方法。
///
/// 适用于结构体及其固有实现。`model!(owned Child)` 字段存储通过 `.into()` 构造的子级数据；注册父级时会一并注册其子级。字段 getter 在已有 Model 角色时返回子级实例。父子变更在投递效果前提交同一棵状态树。
///
/// 用 `#[effects]` 标记提取器，使其返回 `Option<E>` 或 `[Option<E>; N]`。通过 `model.on_effect(|event: &E| { ... })` 注册消费者；每个存在的事件在状态发布后分别借用。提取器由框架调用，不会暴露在已注册实例上。
///
/// `#[model(persistence)]` 与字段级 `#[persist]` 生成带类型的字段 codec；`persistence(key = "settings")` 附加根键元数据。字段按名称和归档类型匹配，与 `#[observe]` 无关。codec 支持根据 ecsui 自身的 `persistence` feature 编译，而非应用的自定义 feature 名。
#[proc_macro_attribute]
pub fn model(attr: TokenStream, item: TokenStream) -> TokenStream {
    let attr = proc_macro2::TokenStream::from(attr);
    let item = proc_macro2::TokenStream::from(item);
    model_attr::expand(attr, item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 声明带独立行为与绘制钩子的组件过滤控件。
///
/// 非空函数体提供绘制回调。空函数体省略绘制，但保留声明的系统、附加逻辑、输入与 model 订阅。生成的 `function_name::view()` 工厂用于创建该控件的描述符。
///
/// `attach = initialize::callback()` 在实体组装期间调用带类型的 `#[event]` 回调，时机在静态组件、父级链接与 ID 安装之后。初始化不需要事件负载；`entity!()` 标识新节点。延迟命令会在下一次附加运行前提交。
///
/// `input = handler::callback()` 注册带类型的 `#[event]` 回调；元组可注册多个回调。手势回调先于作者书写的节点监听器执行，而 Key 与 TextCommitted 回调后于作者书写的节点监听器执行。准备好的回调在注册它们的 App 内由匹配实体共享。
///
/// 只读 `query!` 参数沿用系统查询语法，并可获取其他实体。必需项、可选项与存在性过滤声明静态组件依赖；变更会按该控件的策略使其实例失效。查询必须以必需项或 `with` 过滤作为驱动，且不能请求可变组件访问。
///
/// ```ignore
/// #[view(component = TabContent, name = "TabPages", systems = [update_pages::system()])]
/// fn tab_pages_view() {}
///
/// app.with_widget(tab_pages_view::view());
/// ```
#[proc_macro_attribute]
pub fn view(attr: TokenStream, item: TokenStream) -> TokenStream {
    view_attr::expand(attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

struct ComponentRead {
    entity: syn::Expr,
    component: syn::Type,
}

impl Parse for ComponentRead {
    /// 解析 `实体表达式, 组件类型` 形式的 `com!` 输入。
    ///
    /// # 参数
    /// - `input`: 宏解析流
    ///
    /// # 返回值
    /// 返回包含实体表达式与组件类型的 `ComponentRead`。
    ///
    /// # 错误
    /// 缺少逗号或任一部分解析失败时返回 `syn::Error`。
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let entity = input.parse()?;
        input.parse::<syn::Token![,]>()?;
        let component = input.parse()?;
        Ok(Self { entity, component })
    }
}

/// 从当前生效的 `#[compose]` 上下文中读取一个组件。
/// 该读取不会订阅后续变更。
#[proc_macro]
pub fn com(input: TokenStream) -> TokenStream {
    let ComponentRead { entity, component } = parse_macro_input!(input as ComponentRead);
    quote! { cx.component::<#component>(#entity) }.into()
}

/// 在隐式 UI 作用域中组合控件树。
///
/// 用 `model!(T)` 或 `model!(optional T)` 声明绑定的 Model 参数。
/// Model 实例由调用方提供；组合过程不会创建或查找实例。
/// Model 绑定会与响应式属性、事件闭包及子组合共享。
///
/// ```no_run
/// # use ecsui::prelude::*;
/// # use ecsui::ui::widgets::{Button, Text};
/// #[model]
/// struct Counter {
///     #[observe]
///     count: u32,
/// }
///
/// #[model]
/// impl Counter {
///     fn increment(&mut self) {
///         self.count += 1;
///     }
/// }
///
/// #[compose]
/// fn counter_panel(counter: model!(Counter)) -> Entity {
///     ui! {
///         Column () {
///             Text (text: ${ counter.count().to_string() })
///             Button (text: "Increment") on Tap { counter.increment(); }
///         }
///     }
/// }
/// ```
///
/// 调用该函数会创建一个由调用栈持有的组合闭包，而不会执行其函数体。使用 `app.compose(parent, counter_panel(counter))` 在应用的构建作用域中执行它。参数模式、泛型约束与具体结果类型都属于执行体。作为子节点使用的函数必须返回其根 `Entity`；`ui!(helper(...))` 在当前作用域执行闭包并转发其结果。
///
/// 资源表达式通过 `res!(T).with(...)`、`res!(optional T).with(...)` 或 `res!(mut T).with(...)` 借用当前应用的存储。闭包输出不能保留资源引用。`res!().insert(value)` 与 `res!().remove::<T>()` 执行即时设置操作；回调中的 `commands!` 仍是延迟的。
///
/// `prop!(T)` 参数接受静态值或共享的只读 getter。UI 调用以 `${expression}` 传入以保留 getter；中间组合直接转发该 prop。控件的 `${name}` 在该控件的绑定中读取声明的 prop，并订阅原始来源。普通 Rust 调用方可以传入 `Prop::new(move || expression)`。getter 不会创建中间信号或效果。
///
/// 依赖资源的取值应先在 Rust 函数体中算好，再传给 `ui!` 或其他宏。资源表达式不会在另一个宏的词法流内部展开。
///
/// 该属性不接受参数，适用于无 receiver 的同步函数。参数名 `cx` 为生成的 UI 作用域保留。
#[proc_macro_attribute]
pub fn compose(attr: TokenStream, item: TokenStream) -> TokenStream {
    compose_attr::expand(attr.into(), item.into()).into()
}
/// 把 `path!` 宏中的路径步骤编译为 `ecsui::render::path::Path` 的静态路径命令表。
///
/// # 参数
/// - `input`: 路径宏输入；解析失败时返回编译错误
///
/// # 返回值
/// 返回构造静态 `Path` 的词法单元流；解析错误以 `compile_error!` 形式返回。
#[proc_macro]
pub fn path(input: TokenStream) -> TokenStream {
    vector::expand_path(input.into()).into()
}

/// 把 `scene!` 宏中的场景语句编译为静态 `SceneOp` 操作表。
///
/// # 参数
/// - `input`: 场景宏输入；解析失败时返回编译错误
///
/// # 返回值
/// 返回包含静态 `SceneOp` 切片表达式的词法单元流；解析错误以 `compile_error!` 形式返回。
#[proc_macro]
pub fn scene(input: TokenStream) -> TokenStream {
    vector::expand_scene(input.into()).into()
}

/// 声明定时器主体及其调度配置。
///
/// ```rust,ignore
/// #[timer(every = 3_000)]
/// fn cycle(model: model!(CycleModel), timer: entity!(), commands: commands!()) {
///     model.advance();
///     commands.insert(timer, CycleMarker);
/// }
///
/// app.add_timer(cycle::timer(model));
/// ```
#[proc_macro_attribute]
pub fn timer(args: TokenStream, item: TokenStream) -> TokenStream {
    timer_attr::expand(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 声明运动组件的带类型更新主体。
///
/// ```rust,ignore
/// #[animate(component = AnimateX)]
/// fn apply_x(value: motion!(), style: component!(mut Style)) {
///     style.layout.left = Dimension::Px(value);
/// }
///
/// app.add_system(AnimateX::system());
/// ```
#[proc_macro_attribute]
pub fn animate(args: TokenStream, item: TokenStream) -> TokenStream {
    animate_attr::expand(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 为 `trace_span!` 生成唯一的守卫标识符，避免同一作用域内多次调用互相遮蔽。
/// 在 2³² 处溢出仅是理论情况。
static TRACE_SPAN_COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 递增并返回 `trace_span!` 守卫标识符使用的全局序号。
///
/// # 返回值
/// 返回本次调用分配的唯一 `u32` 序号。
fn next_trace_span_id() -> u32 {
    TRACE_SPAN_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

mod trace_span_input {
    use syn::parse::{Parse, ParseStream};
    use syn::{Block, LitStr, Token};

    pub enum TraceSpanInput {
        Statement(LitStr),
        Expression(LitStr, Block),
    }

    impl Parse for TraceSpanInput {
        /// 解析 `trace_span!` 输入：仅名称字面量，或 `名称, { 块 }` 形式。
        ///
        /// # 参数
        /// - `input`: 宏解析流
        ///
        /// # 返回值
        /// 仅名称时返回 `TraceSpanInput::Statement`，带块时返回 `TraceSpanInput::Expression`。
        ///
        /// # 错误
        /// 名称解析失败、缺少逗号或块解析失败时返回 `syn::Error`。
        fn parse(input: ParseStream) -> syn::Result<Self> {
            let name: LitStr = input.parse()?;
            if input.is_empty() {
                Ok(TraceSpanInput::Statement(name))
            } else {
                input.parse::<Token![,]>()?;
                let body: Block = input.parse()?;
                Ok(TraceSpanInput::Expression(name, body))
            }
        }
    }
}

/// `trace_span!("name")` — RAII 语句：守卫存活到作用域结束。
/// 同一作用域内的多次调用各自获得唯一绑定。
///
/// `trace_span!("name", { ... })` — 块表达式形式，
/// 求值为该块的值。
#[proc_macro]
pub fn trace_span(input: TokenStream) -> TokenStream {
    let parsed = parse_macro_input!(input as trace_span_input::TraceSpanInput);
    match parsed {
        trace_span_input::TraceSpanInput::Statement(name) => {
            let id = next_trace_span_id();
            let ident = quote::format_ident!("__trace_span_guard_{}", id);
            quote::quote! {
                let #ident = ecsui::core::perf::is_enabled()
                    .then(|| ecsui::core::perf::enter(#name));
            }
            .into()
        }
        trace_span_input::TraceSpanInput::Expression(name, body) => {
            let id = next_trace_span_id();
            let ident = quote::format_ident!("__trace_span_guard_{}", id);
            quote::quote! {{
                let #ident = ecsui::core::perf::is_enabled()
                    .then(|| ecsui::core::perf::enter(#name));
                let __trace_span_value = #body;
                drop(#ident);
                __trace_span_value
            }}
            .into()
        }
    }
}

/// `#[trace_fn("name")]` — 等价于在函数体第一条语句处执行 `trace_span!("name");`。
#[proc_macro_attribute]
pub fn trace_fn(args: TokenStream, item: TokenStream) -> TokenStream {
    let name = parse_macro_input!(args as syn::LitStr);
    let mut func = parse_macro_input!(item as syn::ItemFn);
    let stmts = &func.block.stmts;
    let id = next_trace_span_id();
    let ident = quote::format_ident!("__trace_span_guard_{}", id);
    *func.block = syn::parse_quote! {{
        let #ident = ecsui::core::perf::is_enabled()
            .then(|| ecsui::core::perf::enter(#name));
        #(#stmts)*
    }};
    quote::quote! { #func }.into()
}

/// 使用显式的 model、资源、查询与延迟命令角色声明被调度的系统。
///
/// 生成的模块与函数同名，并暴露 `system()` 供注册使用。`model!(T)` 用于已注册的
/// model 实例，`res!(...)` 用于资源，`query!(...)` 用于组件访问，`commands!()`
/// 用于延迟的结构变更。`order` 接受裸 `SystemSlot` 变体名（如 `Animation`）；
/// 省略时选择 `Normal`。作者书写的函数体不能直接访问 `World`。
#[proc_macro_attribute]
pub fn system(args: TokenStream, item: TokenStream) -> TokenStream {
    system_attr::expand(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 声明带安装期 Model 与 Copy 值参数的带类型事件回调。
/// 生成的模块暴露 `callback(...)`；资源、查询、负载、当前实体与命令在调用期提供。
/// 负载参数使用 `event!(E)`。省略负载角色时，事件类型由绑定位置推断。
/// `entity!()` 需要支持实体的路由。
#[proc_macro_attribute]
pub fn event(args: TokenStream, item: TokenStream) -> TokenStream {
    event_attr::expand(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 嵌入预编译 `.mirx` 模块包，或标注内联双模式模块。
///
/// - `#[ecsui::module("assets/face.mirx")] pub mod watch_face {}` 在稳定版 Rust 上
///   通过相对于 `CARGO_MANIFEST_DIR` 的 `include_bytes!` 嵌入 `.mirx` 字节。
/// - `#[ecsui::module] mod foo { ... }` 为内联双模式模块附加模块名、`file!()` 源路径
///   与 schema ABI 元数据。
/// - 外部 `.rs` 模块使用普通 `mod panel;`，并在模块文件内通过 `#[model(export)]`
///   暴露 `file!()` 元数据。
#[proc_macro_attribute]
pub fn module(args: TokenStream, item: TokenStream) -> TokenStream {
    module_attr::expand_module(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 标记宿主资源类型，用于跨边界导出到 `mirvm` 模块。
#[proc_macro_attribute]
pub fn resource(args: TokenStream, item: TokenStream) -> TokenStream {
    module_attr::expand_resource(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

#[cfg(test)]
#[cfg(test)]
#[path = "../tests/unit/bound_capture_tests.rs"]
mod bound_capture_tests;

/** 声明应用安装器。捕获的参数会在把生成的闭包传给 `App::install` 之前提供。 */
#[proc_macro_attribute]
pub fn install(attr: TokenStream, item: TokenStream) -> TokenStream {
    install_attr::expand(attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
