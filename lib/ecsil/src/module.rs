//! 从 Rust 源文件或 `#[ecsui::module]` 块解析的模块级 IR，供 `mircc` 使用。

use syn::parse::{Parse, ParseStream};
use syn::{
    Attribute, Block, Expr, File, Ident, Item, ItemConst, ItemEnum, ItemFn, ItemStruct, ItemUse,
    Meta, Token,
};

use crate::compose::{ComposeFnIr, ComposeParamIr, parse_compose_fn};
use crate::model::{ModelImplIr, ModelStructIr, parse_model_impl, parse_model_struct};

#[derive(Clone)]
pub enum TimerScheduleIr {
    After(Expr),
    Every(Expr),
    Repeat { count: Expr, period: Expr },
    Until { deadline: Expr, period: Expr },
}

#[derive(Clone)]
pub struct TimerFnIr {
    pub exported: bool,
    pub name: Ident,
    pub schedule: TimerScheduleIr,
    pub params: Vec<ComposeParamIr>,
    pub body: Block,
}

/// 系统声明的调度顺序。
#[derive(Clone, Copy, Default)]
#[repr(u8)]
pub enum SystemSlot {
    SimInput,
    DeltaTime,
    InteractionState,
    Animation,
    Timer,
    ScrollInertia,
    LazyList,
    TabPages,
    #[default]
    Normal,
    PreRender,
}

#[derive(Clone)]
pub struct SystemFnIr {
    pub name: Ident,
    pub slot: SystemSlot,
    pub exported: bool,
    pub params: Vec<ComposeParamIr>,
    pub body: Block,
}

#[derive(Clone)]
pub struct AnimateFnIr {
    pub component_name: Ident,
    pub fn_name: Ident,
    pub exported: bool,
    pub params: Vec<ComposeParamIr>,
    pub body: Block,
}

/// 解析 `#[animate(component = Name[, export])]` 函数为动画 IR。
///
/// # 参数
/// - `attr`: `#[animate]` 属性
/// - `item`: 标注该属性的函数项
///
/// # 返回值
/// 包含组件名、函数信息、导出标记、参数与函数体的 IR
///
/// # 错误
/// 属性参数错误、缺少 `component = Name`、参数重复或未知，以及函数带显式返回类型时返回错误
fn parse_animate_fn(attr: &Attribute, item: &ItemFn) -> syn::Result<AnimateFnIr> {
    let (component_name, exported) = attr.parse_args_with(|input: ParseStream| {
        let mut component = None;
        let mut exported = false;
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            if key == "export" {
                parse_export(&key, &mut exported)?;
            } else if key == "component" && component.is_none() {
                input.parse::<Token![=]>()?;
                component = Some(input.parse::<Ident>()?);
            } else {
                return Err(syn::Error::new(
                    key.span(),
                    "unexpected or duplicate animate argument",
                ));
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok((
            component.ok_or_else(|| input.error("expected component = Name"))?,
            exported,
        ))
    })?;
    let function = parse_compose_fn(item, exported)?;
    if !matches!(function.return_ty, syn::ReturnType::Default) {
        return Err(syn::Error::new_spanned(
            function.return_ty,
            "animations return () implicitly",
        ));
    }
    Ok(AnimateFnIr {
        component_name,
        fn_name: function.name,
        exported,
        params: function.params,
        body: function.body,
    })
}

#[derive(Clone)]
pub struct EventFnIr {
    pub name: Ident,
    pub params: Vec<ComposeParamIr>,
    pub body: Block,
}

#[derive(Clone)]
pub struct InstallFnIr {
    pub name: Ident,
    pub exported: bool,
    pub setup: Ident,
    pub params: Vec<ComposeParamIr>,
    pub body: Block,
}

#[derive(Default)]
struct SystemArgs {
    slot: Option<SystemSlot>,
    exported: bool,
}

impl Parse for SystemArgs {
    /// 解析 `#[system]` 的参数列表，支持 `export` 与 `order = Slot`。
    ///
    /// # 参数
    /// - `input`: 属性参数的 `ParseStream`
    ///
    /// # 返回值
    /// 解析出的系统参数（调度槽位与导出标记）
    ///
    /// # 错误
    /// 出现未知或重复参数，或 `order` 值不是已知 `SystemSlot` 名称时返回错误
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut args = Self::default();
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            if key == "export" {
                parse_export(&key, &mut args.exported)?;
            } else if key == "order" && args.slot.is_none() {
                input.parse::<Token![=]>()?;
                let slot: Ident = input.parse()?;
                args.slot = Some(match slot.to_string().as_str() {
                    "SimInput" => SystemSlot::SimInput,
                    "DeltaTime" => SystemSlot::DeltaTime,
                    "InteractionState" => SystemSlot::InteractionState,
                    "Animation" => SystemSlot::Animation,
                    "Timer" => SystemSlot::Timer,
                    "ScrollInertia" => SystemSlot::ScrollInertia,
                    "LazyList" => SystemSlot::LazyList,
                    "TabPages" => SystemSlot::TabPages,
                    "Normal" => SystemSlot::Normal,
                    "PreRender" => SystemSlot::PreRender,
                    _ => return Err(syn::Error::new(slot.span(), "unknown SystemSlot")),
                });
            } else {
                return Err(syn::Error::new(
                    key.span(),
                    "unexpected or duplicate system argument",
                ));
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(args)
    }
}

/// 把导出标记置为 `true`，若此前已设置则报重复错误。
///
/// # 参数
/// - `key`: `export` 参数标识符，用于确定错误位置
/// - `exported`: 待设置的导出标记
///
/// # 错误
/// 重复出现 `export` 时返回错误
fn parse_export(key: &Ident, exported: &mut bool) -> syn::Result<()> {
    if core::mem::replace(exported, true) {
        return Err(syn::Error::new(key.span(), "duplicate `export`"));
    }
    Ok(())
}

/// 解析 `#[system]` 函数为系统 IR，并继承 `export` 与调度槽位。
///
/// # 参数
/// - `attr`: `#[system]` 属性
/// - `item_fn`: 标注该属性的函数项
///
/// # 返回值
/// 包含名称、槽位、导出标记、参数与函数体的 IR
///
/// # 错误
/// 属性参数解析失败，或函数参数不符合 `compose` 规则时返回错误
fn parse_system_fn(attr: &Attribute, item_fn: &ItemFn) -> syn::Result<SystemFnIr> {
    let args = match &attr.meta {
        Meta::Path(_) => SystemArgs::default(),
        _ => attr.parse_args()?,
    };
    let function = parse_compose_fn(item_fn, args.exported)?;
    Ok(SystemFnIr {
        name: function.name,
        slot: args.slot.unwrap_or_default(),
        exported: args.exported,
        params: function.params,
        body: function.body,
    })
}

/// 模块内组件声明及其原始 Rust 字段形态。
#[derive(Clone)]
pub struct ComponentStructIr {
    /// 声明的结构体名。
    pub name: Ident,
    /// 按声明顺序排列的字段。
    pub fields: syn::Fields,
}

/// 校验模块内组件字段类型不得是禁用类型。
///
/// # 参数
/// - `ty`: 待检查的字段类型
/// - `allow_option`: 是否允许最外层为 `Option<T>`
///
/// # 错误
/// 类型不是普通路径、带限定 `qself`、路径段含泛型参数、为不允许的 `Option`，或为 `f32`/`f64`/`i8`/`i16`/`i64`/`i128`/`u8`/`u16`/`u64`/`u128`/`usize`/`isize`/`char` 时返回错误
fn check_component_type(ty: &syn::Type, allow_option: bool) -> syn::Result<()> {
    use syn::{GenericArgument, PathArguments, Type};

    let invalid = || {
        syn::Error::new_spanned(
            ty,
            "module-local component fields require a scalar (bool, i32, u32, Fixed, Color, ColorToken, Dimension, enum, Entity, Transition, Str) or Option of a scalar",
        )
    };
    let Type::Path(path) = ty else {
        return Err(invalid());
    };
    let segment = path.path.segments.last().ok_or_else(invalid)?;
    if path.qself.is_some() {
        return Err(invalid());
    }
    if segment.ident == "Option"
        && allow_option
        && let PathArguments::AngleBracketed(args) = &segment.arguments
        && args.args.len() == 1
        && let Some(GenericArgument::Type(inner)) = args.args.first()
    {
        return check_component_type(inner, false);
    }
    // 普通路径可以指向模块图中其他文件声明的枚举。
    if segment.ident == "Option"
        || path
            .path
            .segments
            .iter()
            .any(|part| !part.arguments.is_empty())
        || matches!(
            segment.ident.to_string().as_str(),
            "f32"
                | "f64"
                | "i8"
                | "i16"
                | "i64"
                | "i128"
                | "u8"
                | "u16"
                | "u64"
                | "u128"
                | "usize"
                | "isize"
                | "char"
        )
    {
        return Err(invalid());
    }
    Ok(())
}

#[derive(Clone, Default)]
pub struct ModuleIr {
    pub uses: Vec<ItemUse>,
    pub consts: Vec<ItemConst>,
    pub enums: Vec<ItemEnum>,
    /// 源模块中的组件声明。
    pub components: Vec<ComponentStructIr>,
    pub plain_structs: Vec<ItemStruct>,
    pub models: Vec<ModelStructIr>,
    pub model_impls: Vec<ModelImplIr>,
    pub composes: Vec<ComposeFnIr>,
    pub systems: Vec<SystemFnIr>,
    pub animates: Vec<AnimateFnIr>,
    pub timers: Vec<TimerFnIr>,
    pub events: Vec<EventFnIr>,
    pub installs: Vec<InstallFnIr>,
    pub helper_fns: Vec<ItemFn>,
    pub submodules: Vec<syn::Ident>,
}

struct ParsedTimerArgs {
    schedule: TimerScheduleIr,
    exported: bool,
}

impl Parse for ParsedTimerArgs {
    /// 解析 `#[timer(after = ..)]` 及 `every`/`repeat`/`until` 调度参数。
    ///
    /// # 参数
    /// - `input`: 属性参数的 `ParseStream`
    ///
    /// # 返回值
    /// 解析出的调度方式与导出标记
    ///
    /// # 错误
    /// 调度方式重复、未知或缺失，或 `repeat`/`until` 参数不是两个时返回错误
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut schedule = None;
        let mut exported = false;
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            if key == "export" {
                parse_export(&key, &mut exported)?;
            } else {
                if schedule.is_some() {
                    return Err(syn::Error::new(
                        key.span(),
                        "timer schedules are mutually exclusive",
                    ));
                }
                input.parse::<Token![=]>()?;
                schedule = Some(match key.to_string().as_str() {
                    "after" => TimerScheduleIr::After(input.parse()?),
                    "every" => TimerScheduleIr::Every(input.parse()?),
                    "repeat" | "until" => {
                        let content;
                        syn::parenthesized!(content in input);
                        let first: Expr = content.parse()?;
                        content.parse::<Token![,]>()?;
                        let period: Expr = content.parse()?;
                        if !content.is_empty() {
                            content.parse::<Token![,]>()?;
                        }
                        if !content.is_empty() {
                            return Err(content.error("expected two timer schedule arguments"));
                        }
                        if key == "repeat" {
                            TimerScheduleIr::Repeat {
                                count: first,
                                period,
                            }
                        } else {
                            TimerScheduleIr::Until {
                                deadline: first,
                                period,
                            }
                        }
                    }
                    _ => return Err(syn::Error::new(key.span(), "unknown timer schedule")),
                });
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(Self {
            schedule: schedule.ok_or_else(|| input.error("expected a timer schedule"))?,
            exported,
        })
    }
}

/// 解析 `#[timer(...)]` 函数为定时器 IR。
///
/// # 参数
/// - `attr`: `#[timer]` 属性
/// - `item_fn`: 标注该属性的函数项
///
/// # 返回值
/// 包含名称、调度方式、导出标记、参数与函数体的 IR
///
/// # 错误
/// 属性参数解析失败，或函数参数不符合 `compose` 规则时返回错误
fn parse_timer_fn(attr: &Attribute, item_fn: &ItemFn) -> syn::Result<TimerFnIr> {
    let ParsedTimerArgs { schedule, exported } = attr.parse_args()?;
    let function = parse_compose_fn(item_fn, exported)?;
    Ok(TimerFnIr {
        name: function.name,
        schedule,
        exported,
        params: function.params,
        body: function.body,
    })
}

/// 判断属性路径的最后一段是否等于 `expected`。
///
/// # 参数
/// - `attr`: 待检查的属性
/// - `expected`: 期望的路径末段标识符
///
/// # 返回值
/// 末段标识符匹配时返回 `true`
fn attr_is(attr: &Attribute, expected: &str) -> bool {
    attr.path()
        .segments
        .last()
        .is_some_and(|seg| seg.ident == expected)
}

/// 判断属性参数是否为逗号分隔列表且包含 `export` 标记。
///
/// # 参数
/// - `attr`: 待检查的属性
///
/// # 返回值
/// 属性为列表形式且任一参数（去除首尾空白后）等于 `export` 时返回 `true`
fn attr_has_export(attr: &Attribute) -> bool {
    let Meta::List(list) = &attr.meta else {
        return false;
    };
    list.tokens
        .to_string()
        .split(',')
        .any(|part| part.trim() == "export")
}

/// 解析一段 Rust 源码文本为模块级 IR。
///
/// # 参数
/// - `source`: Rust 源文件内容
///
/// # 错误
/// 源码语法错误或模块条目解析失败时返回错误
pub fn parse_module_str(source: &str) -> syn::Result<ModuleIr> {
    let file: File = syn::parse_str(source)?;
    parse_module_items(&file.items)
}

/// 解析模块条目列表并按类别归入 `ModuleIr`。
///
/// # 参数
/// - `items`: 待分类的 `syn::Item` 切片
///
/// # 返回值
/// 汇总了 use、常量、枚举、组件、模型、组合函数、系统、动画、定时器、事件、安装器、辅助函数与子模块的 IR
///
/// # 错误
/// 任意被识别的条目（模型、组件、函数等）解析或校验失败时返回错误
pub fn parse_module_items(items: &[Item]) -> syn::Result<ModuleIr> {
    let mut module = ModuleIr::default();
    for item in items {
        match item {
            Item::Use(item_use) => module.uses.push(item_use.clone()),
            Item::Const(item_const) => module.consts.push(item_const.clone()),
            Item::Enum(item_enum) => module.enums.push(item_enum.clone()),
            Item::Mod(item_mod) => {
                module.submodules.push(item_mod.ident.clone());
            }
            Item::Struct(item_struct) => {
                if let Some(model_attr) = item_struct.attrs.iter().find(|a| attr_is(a, "model")) {
                    let exported = attr_has_export(model_attr);
                    module
                        .models
                        .push(parse_model_struct(item_struct, exported, None)?);
                } else if let Some(attr) = item_struct.attrs.iter().find(|attr| {
                    attr.path().is_ident("component")
                        || attr.path().segments.len() == 2
                            && attr.path().segments[0].ident == "ecsui"
                            && attr_is(attr, "component")
                }) {
                    if !matches!(attr.meta, Meta::Path(_))
                        || !item_struct.generics.params.is_empty()
                        || item_struct.generics.where_clause.is_some()
                    {
                        return Err(syn::Error::new_spanned(
                            item_struct,
                            "expected a non-generic struct with bare #[component]",
                        ));
                    }
                    for field in &item_struct.fields {
                        if let Some(attr) = field.attrs.iter().find(|attr| attr_is(attr, "animate"))
                        {
                            return Err(syn::Error::new_spanned(
                                attr,
                                "#[animate] is not a component field attribute",
                            ));
                        }
                        check_component_type(&field.ty, true)?;
                    }
                    module.components.push(ComponentStructIr {
                        name: item_struct.ident.clone(),
                        fields: item_struct.fields.clone(),
                    });
                } else {
                    module.plain_structs.push(item_struct.clone());
                }
            }
            Item::Impl(item_impl) => {
                if item_impl.attrs.iter().any(|a| attr_is(a, "model")) {
                    module.model_impls.push(parse_model_impl(item_impl)?);
                }
            }
            Item::Fn(item_fn) => {
                if let Some(compose_attr) = item_fn.attrs.iter().find(|a| attr_is(a, "compose")) {
                    let exported = attr_has_export(compose_attr);
                    module.composes.push(parse_compose_fn(item_fn, exported)?);
                } else if let Some(timer_attr) = item_fn.attrs.iter().find(|a| attr_is(a, "timer"))
                {
                    module.timers.push(parse_timer_fn(timer_attr, item_fn)?);
                } else if let Some(system_attr) =
                    item_fn.attrs.iter().find(|a| attr_is(a, "system"))
                {
                    module.systems.push(parse_system_fn(system_attr, item_fn)?);
                } else if let Some(attr) = item_fn.attrs.iter().find(|a| attr_is(a, "animate")) {
                    module.animates.push(parse_animate_fn(attr, item_fn)?);
                } else if item_fn.attrs.iter().any(|attr| attr_is(attr, "event")) {
                    let function = parse_compose_fn(item_fn, false)?;
                    module.events.push(EventFnIr {
                        name: function.name,
                        params: function.params,
                        body: function.body,
                    });
                } else if let Some(attr) =
                    item_fn.attrs.iter().find(|attr| attr_is(attr, "install"))
                {
                    let exported = match &attr.meta {
                        Meta::Path(_) => false,
                        Meta::List(list) if list.tokens.is_empty() => false,
                        _ if attr.parse_args::<Ident>().is_ok_and(|arg| arg == "export") => true,
                        _ => return Err(syn::Error::new_spanned(attr, "expected bare `export`")),
                    };
                    let mut function = parse_compose_fn(item_fn, exported)?;
                    let Some(first) = function.params.first() else {
                        return Err(syn::Error::new_spanned(
                            &item_fn.sig,
                            "expected a Setup parameter",
                        ));
                    };
                    let valid = matches!(&first.kind, crate::compose::ComposeParamKind::Plain(syn::Type::Reference(reference))
                        if reference.mutability.is_some() && matches!(reference.elem.as_ref(), syn::Type::Path(path)
                            if path.path.segments.last().is_some_and(|segment| segment.ident == "Setup")));
                    if !valid {
                        return Err(syn::Error::new_spanned(
                            &item_fn.sig,
                            "first installer parameter must be `&mut Setup<'_>`",
                        ));
                    }
                    let setup = function.params.remove(0).name;
                    module.installs.push(InstallFnIr {
                        name: function.name,
                        exported,
                        setup,
                        params: function.params,
                        body: function.body,
                    });
                } else {
                    module.helper_fns.push(item_fn.clone());
                }
            }
            _ => {}
        }
    }
    Ok(module)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证各 ECS 角色参数与两种查询过滤器写法的解析结果。
    #[test]
    fn parses_ecs_roles_and_both_query_filter_forms() {
        use crate::compose::{ComposeParamKind, QueryItemIr};

        let source = r#"
            #[compose]
            fn sample(
                rows: query!(Entity, Spin, mut TransformState, Option<&UserState>,
                    with = (HitTarget, Focusable), without = Hidden),
                commands: commands!(), entity: entity!(), event: event!(Tap),
                dt: res!(DeltaTimeMs), root: res!(optional WidgetRoot),
                resource: res!(mut Cache), model: model!(Model), prop: prop!(i32),
                canonical: query!(optional Text, &mut Style; with Active; without Hidden;),
                optional_mut: query!(Entity, Option<&mut Text>; with Active;),
            ) {}
        "#;
        let module = parse_module_str(source).unwrap();
        let params = &module.composes[0].params;
        let ComposeParamKind::Query(query) = &params[0].kind else {
            panic!("missing query")
        };
        assert_eq!(
            (query.items.len(), query.with.len(), query.without.len()),
            (4, 2, 1)
        );
        assert!(matches!(query.items[0], QueryItemIr::Entity));
        assert!(matches!(
            query.items[1],
            QueryItemIr::Component {
                mutable: false,
                optional: false,
                ..
            }
        ));
        assert!(matches!(
            query.items[2],
            QueryItemIr::Component {
                mutable: true,
                optional: false,
                ..
            }
        ));
        assert!(matches!(
            query.items[3],
            QueryItemIr::Component {
                mutable: false,
                optional: true,
                ..
            }
        ));
        assert!(matches!(params[1].kind, ComposeParamKind::Commands));
        assert!(matches!(params[2].kind, ComposeParamKind::Entity));
        assert!(
            matches!(&params[3].kind, ComposeParamKind::Event(ty) if quote::quote!(#ty).to_string() == "Tap")
        );
        assert!(
            matches!(&params[4].kind, ComposeParamKind::ResourceRead(ty) if quote::quote!(#ty).to_string() == "DeltaTimeMs")
        );
        assert!(matches!(
            params[5].kind,
            ComposeParamKind::ResourceOptional(_)
        ));
        assert!(matches!(params[6].kind, ComposeParamKind::ResourceMut(_)));
        assert!(matches!(params[7].kind, ComposeParamKind::ModelRead(_)));
        assert!(matches!(params[8].kind, ComposeParamKind::Prop(_)));
        assert!(
            matches!(&params[9].kind, ComposeParamKind::Query(query) if query.with.len() == 1 && query.without.len() == 1)
        );
        assert!(
            matches!(&params[10].kind, ComposeParamKind::Query(query) if matches!(query.items[1], QueryItemIr::Component { mutable: true, optional: true, .. }))
        );
    }

    /// 验证缺少必需驱动项、重复 `Entity` 或过滤器冲突的查询会被拒绝。
    #[test]
    fn rejects_queries_without_drivers_and_conflicting_filters() {
        for params in [
            "q: query!(Entity, Option<&Text>)",
            "q: query!(Style; with Active; without Active;)",
            "q: query!(Entity, Entity, Style)",
            "c: commands!(Text)",
            "e: entity!(Entity)",
        ] {
            let src = format!("#[compose] fn invalid({params}) {{}}");
            assert!(parse_module_str(&src).is_err(), "{src}");
        }
    }

    /// 验证同时包含模型与导出组合函数的模块文件能被正确解析。
    #[test]
    fn parses_dual_mode_module_file_with_exports() {
        let ir = parse_module_str(
            r#"
            #[model(export)]
            pub struct Counter {
                #[observe]
                pub count: i32,
                #[export(skip)]
                internal: u8,
            }

            #[model]
            impl Counter {
                pub fn inc(&mut self) { self.count += 1; }
            }

            #[compose(export)]
            pub fn panel(state: model!(Counter), title: prop!(String)) {
                ui! {
                    Column () {
                        Text ("hi")
                    }
                }
            }
            "#,
        )
        .unwrap();
        assert_eq!(ir.models.len(), 1);
        assert!(ir.models[0].exported);
        assert!(ir.models[0].fields[0].observed);
        assert!(ir.models[0].fields[1].export_skipped);
        assert_eq!(ir.model_impls.len(), 1);
        assert_eq!(ir.composes.len(), 1);
        assert!(ir.composes[0].exported);
        assert_eq!(ir.composes[0].params.len(), 2);
    }
}

#[cfg(test)]
mod component_tests {
    use super::*;

    /// 验证单元、元组与具名三种组件结构体形态均能被解析。
    #[test]
    fn parses_unit_tuple_and_named_components() {
        let ir = parse_module_str("#[component] struct Tag; #[ecsui::component] struct Speed(Fixed); #[component] struct Spin { speed: Fixed, active: Option<bool> }").unwrap();
        assert!(matches!(ir.components[0].fields, syn::Fields::Unit));
        assert!(matches!(ir.components[1].fields, syn::Fields::Unnamed(_)));
        assert!(matches!(ir.components[2].fields, syn::Fields::Named(_)));
        assert!(ir.plain_structs.is_empty());
    }

    /// 验证组件字段含不支持类型或非法 `#[animate]` 属性时会被拒绝。
    #[test]
    fn rejects_unsupported_component_fields() {
        for (field, expected) in [
            ("data: Vec<i32>", "scalar"),
            ("data: Option<Option<bool>>", "scalar"),
            ("data: f32", "scalar"),
            (
                "#[animate(Speed)] data: i32",
                "not a component field attribute",
            ),
        ] {
            let source = format!("#[component] struct Bad {{ {field} }}");
            let error = parse_module_str(&source).err().expect("rejected field");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
}
