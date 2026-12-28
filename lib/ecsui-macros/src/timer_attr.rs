use crate::child_scope::ChildScope;
use crate::function_attrs::{FunctionAttributes, classify_function_attributes};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use std::collections::HashSet;
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Expr, FnArg, Ident, ItemFn, Pat, ReturnType, Token};

use crate::binding::{
    BindingAccess, BindingCapability, BindingCardinality, BindingSource, BindingSpec,
    BindingSyntax, LogicalType, ModelSource, RoleKind, TIMER_ROLES,
};

enum Schedule {
    After(Expr),
    Every(Expr),
    Repeat { count: Expr, period: Expr },
    Until { deadline: Expr, period: Expr },
}

impl Schedule {
    /// 把调度枚举转换为对应 `TimerSchedule` 构造函数调用的词法流。
    fn lower(&self) -> TokenStream {
        match self {
            Self::After(period) => {
                quote!(::ecsui::__macro_support::TimerSchedule::after(#period))
            }
            Self::Every(period) => {
                quote!(::ecsui::__macro_support::TimerSchedule::every(#period))
            }
            Self::Repeat { count, period } => {
                quote!(::ecsui::__macro_support::TimerSchedule::repeat(#count, #period))
            }
            Self::Until { deadline, period } => {
                quote!(::ecsui::__macro_support::TimerSchedule::until(#deadline, #period))
            }
        }
    }
}

struct TimerArgs {
    schedule: Schedule,
}

impl Parse for TimerArgs {
    /// 解析 `#[timer]` 属性：可选的 `export` 标记与唯一一个调度表达式（`after`、`every`、`repeat` 或 `until`）。
    ///
    /// # 参数
    /// - `input`: 属性参数词法流
    ///
    /// # 返回值
    /// 返回填充后的 `TimerArgs`。
    ///
    /// # 错误
    /// 调度缺失、重复或未知、`export` 重复或参数格式错误时报错。
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut schedule = None;
        let mut exported = false;
        while !input.is_empty() {
            let key = input.parse::<Ident>()?;
            if key == "export" {
                if core::mem::replace(&mut exported, true) {
                    return Err(syn::Error::new(key.span(), "duplicate `export`"));
                }
                if !input.is_empty() {
                    input.parse::<Token![,]>()?;
                }
                continue;
            }
            input.parse::<Token![=]>()?;
            if schedule.is_some() {
                return Err(syn::Error::new(
                    key.span(),
                    "timer schedule forms are mutually exclusive; choose exactly one of `after`, `every`, `repeat`, or `until`",
                ));
            }
            schedule = Some(match key.to_string().as_str() {
                "after" => Schedule::After(input.parse()?),
                "every" => Schedule::Every(input.parse()?),
                "repeat" => {
                    let (count, period) = parse_pair(input, "repeat", "count, period")?;
                    Schedule::Repeat { count, period }
                }
                "until" => {
                    let (deadline, period) = parse_pair(input, "until", "deadline, period")?;
                    Schedule::Until { deadline, period }
                }
                _ => {
                    return Err(syn::Error::new(
                        key.span(),
                        "unknown timer schedule; expected `after`, `every`, `repeat`, or `until`",
                    ));
                }
            });
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        let schedule = schedule.ok_or_else(|| {
            input.error(
                "`#[timer]` requires exactly one schedule: `after = ms`, `every = ms`, `repeat = (count, ms)`, or `until = (deadline, ms)`",
            )
        })?;
        Ok(Self { schedule })
    }
}

/// 解析括号内的二元表达式对 `(第一项, 第二项)` 并拒绝多余元素。
///
/// # 参数
/// - `input`: 属性参数词法流
/// - `schedule`: 调度名，用于错误信息
/// - `expected`: 预期格式描述，用于错误信息
///
/// # 返回值
/// 返回解析出的两个表达式。
///
/// # 错误
/// 缺少逗号、存在多余元素或括号内表达式解析失败时报错。
fn parse_pair(input: ParseStream<'_>, schedule: &str, expected: &str) -> syn::Result<(Expr, Expr)> {
    let content;
    syn::parenthesized!(content in input);
    let first = content.parse::<Expr>()?;
    content.parse::<Token![,]>().map_err(|_| {
        syn::Error::new(
            content.span(),
            format!("`{schedule}` expects `({expected})`"),
        )
    })?;
    let second = content.parse::<Expr>()?;
    if content.peek(Token![,]) {
        content.parse::<Token![,]>()?;
    }
    if !content.is_empty() {
        return Err(content.error(format!("`{schedule}` expects exactly `({expected})`")));
    }
    Ok((first, second))
}

/// 解析 `#[timer]` 属性与函数项，校验签名和绑定参数后下沉为计时器注册模块的代码。
///
/// # 参数
/// - `attr`: 属性参数词法流
/// - `item`: 被标注的函数项词法流
///
/// # 错误
/// 属性或函数解析失败、签名非法、绑定参数不合法时返回错误。
pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let args = syn::parse2::<TimerArgs>(attr)?;
    let function = syn::parse2::<ItemFn>(item)?;
    validate_function(&function)?;
    let bindings = parse_parameters(&function.sig.inputs)?;
    lower(function, args, bindings)
}

/// 校验计时器函数签名不得为 `const`、`async`、`unsafe`、带 ABI、泛型或可变参数，且必须隐式返回 `()`。
///
/// # 参数
/// - `function`: 待校验的函数项
///
/// # 错误
/// 签名违反上述任一约束时报错。
fn validate_function(function: &ItemFn) -> syn::Result<()> {
    let signature = &function.sig;
    if let Some(token) = signature.constness {
        return Err(syn::Error::new(token.span(), "timers cannot be `const`"));
    }
    if let Some(token) = signature.asyncness {
        return Err(syn::Error::new(token.span(), "timers cannot be async"));
    }
    if let syn::Safety::Unsafe(token) = &signature.safety {
        return Err(syn::Error::new(token.span(), "timers cannot be unsafe"));
    }
    if let Some(abi) = &signature.abi {
        return Err(syn::Error::new_spanned(abi, "timers cannot declare an ABI"));
    }
    if !signature.generics.params.is_empty() || signature.generics.where_clause.is_some() {
        return Err(syn::Error::new_spanned(
            &signature.generics,
            "timers cannot be generic",
        ));
    }
    if let Some(variadic) = &signature.variadic {
        return Err(syn::Error::new_spanned(
            variadic,
            "timers cannot be variadic",
        ));
    }
    if !matches!(signature.output, ReturnType::Default) {
        return Err(syn::Error::new_spanned(
            &signature.output,
            "timers return `()` implicitly",
        ));
    }
    Ok(())
}

/// 解析全部形参为绑定规格，并校验绑定名不重复、`entity!()` 与 `commands!()` 各至多出现一次。
///
/// # 参数
/// - `inputs`: 函数形参列表
///
/// # 返回值
/// 返回解析出的绑定规格列表。
///
/// # 错误
/// 形参解析失败、绑定名重复或能力绑定超过一次时报错。
fn parse_parameters(
    inputs: &syn::punctuated::Punctuated<FnArg, Token![,]>,
) -> syn::Result<Vec<BindingSpec>> {
    let mut bindings = Vec::with_capacity(inputs.len());
    let mut names = HashSet::with_capacity(inputs.len());
    let mut entity_seen = false;
    let mut commands_seen = false;

    for input in inputs {
        let binding = parse_parameter(input)?;
        if !names.insert(binding.name.to_string()) {
            return Err(syn::Error::new(
                binding.name.span(),
                format!(
                    "timer binding `{}` is declared more than once",
                    binding.name
                ),
            ));
        }
        match &binding.source {
            BindingSource::Capability(BindingCapability::Entity) => {
                if entity_seen {
                    return Err(syn::Error::new(
                        binding.syntax.span(),
                        "`#[timer]` accepts at most one `entity!()` parameter",
                    ));
                }
                entity_seen = true;
            }
            BindingSource::Capability(BindingCapability::Commands) => {
                if commands_seen {
                    return Err(syn::Error::new(
                        binding.syntax.span(),
                        "`#[timer]` accepts at most one `commands!()` parameter",
                    ));
                }
                commands_seen = true;
            }
            _ => {}
        }
        bindings.push(binding);
    }
    Ok(bindings)
}

/// 解析单个形参为计时器绑定规格：拒绝接收者、属性修饰与非纯标识符模式，角色宏须为 `model!`、`entity!()` 或 `commands!()`。
///
/// # 参数
/// - `input`: 单个形参
///
/// # 返回值
/// 返回解析出的绑定规格。
///
/// # 错误
/// 形参形式不合法、角色宏不受支持或模型绑定不是必需的注册实例时报错。
fn parse_parameter(input: &FnArg) -> syn::Result<BindingSpec> {
    let FnArg::Typed(parameter) = input else {
        return Err(syn::Error::new_spanned(
            input,
            "timers cannot have a receiver; use a named binding parameter",
        ));
    };
    if let Some(attribute) = parameter.attrs.first() {
        return Err(syn::Error::new_spanned(
            attribute,
            "timer binding parameters do not accept attributes",
        ));
    }
    let Pat::Ident(pattern) = &*parameter.pat else {
        return Err(syn::Error::new_spanned(
            &parameter.pat,
            "timer binding parameters must use a plain identifier",
        ));
    };
    if pattern.by_ref.is_some() || pattern.mutability.is_some() || pattern.subpat.is_some() {
        return Err(syn::Error::new_spanned(
            &parameter.pat,
            "timer binding parameters must use a plain identifier",
        ));
    }
    let (role, type_role) =
        TIMER_ROLES.parse_required(&parameter.ty, "#[timer]", "timer parameters")?;
    let name = pattern.ident.clone();

    match role {
        RoleKind::Model => {
            let Some(binding) = BindingSpec::parse_model_type_role(name, &parameter.ty)? else {
                unreachable!("the role path was checked above")
            };
            if !matches!(
                &binding.source,
                BindingSource::Model(ModelSource::Registered { .. })
            ) || binding.cardinality != BindingCardinality::Required
            {
                return Err(syn::Error::new(
                    binding.syntax.span(),
                    "timer Model bindings are required registered instances; use `model!(T)`",
                ));
            }
            Ok(binding)
        }
        RoleKind::Entity => parse_capability(name, type_role, BindingCapability::Entity),
        RoleKind::Commands => parse_capability(name, type_role, BindingCapability::Commands),
        _ => unreachable!("RoleSet admitted an unsupported timer role"),
    }
}

/// 将 `entity!()` 或 `commands!()` 角色解析为能力绑定，要求宏体为空。
///
/// # 参数
/// - `name`: 绑定变量名
/// - `type_role`: 角色宏的语法节点
/// - `capability`: 对应的能力类型
///
/// # 返回值
/// 返回解析出的绑定规格。
///
/// # 错误
/// 角色宏带参数时返回错误。
fn parse_capability(
    name: Ident,
    type_role: syn::TypeMacro,
    capability: BindingCapability,
) -> syn::Result<BindingSpec> {
    type_role.mac.parse_body::<EmptyRole>()?;
    Ok(BindingSpec {
        name,
        syntax: BindingSyntax::TypeRole(type_role),
        logical_type: LogicalType::SourceDefined,
        source: BindingSource::Capability(capability),
        access: if capability == BindingCapability::Commands {
            BindingAccess::Command
        } else {
            BindingAccess::Read
        },
        cardinality: BindingCardinality::Required,
        watch_selectors: Vec::new(),
        invalidation: None,
    })
}

struct EmptyRole;

impl Parse for EmptyRole {
    /// 只接受空的宏参数列表，非空时报错。
    ///
    /// # 参数
    /// - `input`: 宏参数词法流
    ///
    /// # 返回值
    /// 参数为空时返回 `EmptyRole`。
    ///
    /// # 错误
    /// 参数非空时报错。
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            Ok(Self)
        } else {
            Err(input.error("timer capability roles do not accept arguments"))
        }
    }
}

/// 把 `#[timer]` 函数展开为隐藏辅助函数加注册模块的词法流，按绑定角色收集模型、实体与命令。
///
/// # 参数
/// - `function`: 已校验的函数项
/// - `args`: 解析后的计时器属性参数
/// - `bindings`: 已解析的绑定规格列表
///
/// # 返回值
/// 返回展开后的词法流，模块内提供 `timer()` 注册入口与回调。
///
/// # 错误
/// 绑定不能用于计时器时报错。
fn lower(
    function: ItemFn,
    args: TimerArgs,
    bindings: Vec<BindingSpec>,
) -> syn::Result<TokenStream> {
    let function_name = function.sig.ident;
    let visibility = function.vis;
    let attributes = classify_function_attributes(function.attrs, "timers")?;
    let body = function.block;
    let schedule: Expr = syn::parse2(args.schedule.lower())?;
    let schedule = ChildScope::expression(&schedule);
    let helper_name = format_ident!(
        "__ecsui_timer_body_{function_name}",
        span = Span::mixed_site()
    );
    let helper_parameters = bindings
        .iter()
        .map(lower_helper_parameter)
        .collect::<syn::Result<Vec<_>>>()?;
    let helper_arguments = bindings
        .iter()
        .map(|binding| binding.name.clone())
        .collect::<Vec<_>>();

    let mut models = Vec::new();
    let mut entity = None;
    let mut commands = None;
    for binding in &bindings {
        match &binding.source {
            BindingSource::Model(ModelSource::Registered { ty }) => {
                models.push((binding.name.clone(), ChildScope::ty(ty)));
            }
            BindingSource::Capability(BindingCapability::Entity) => {
                entity = Some(binding.name.clone());
            }
            BindingSource::Capability(BindingCapability::Commands) => {
                commands = Some(binding.name.clone());
            }
            _ => {
                return Err(syn::Error::new(
                    binding.syntax.span(),
                    "binding role is not available in `#[timer]`",
                ));
            }
        }
    }

    let registration_inputs = models
        .iter()
        .map(|(name, ty)| quote!(#name: <#ty as ::ecsui::core::model::BindType>::Shared));
    let captures = models.iter().map(|(name, _)| {
        let captured = capture_name(name);
        quote!(let #captured = ::ecsui::core::model::SharedValue::share(&#name);)
    });
    let model_aliases = models.iter().map(|(name, _)| {
        let captured = capture_name(name);
        quote!(let #name = &#captured;)
    });
    let callback_entity = internal_ident("entity");
    let deferred_commands = internal_ident("commands");
    let entity_alias = entity
        .as_ref()
        .map(|name| quote!(let #name = #callback_entity;));
    let commands_alias = commands
        .as_ref()
        .map(|name| quote!(let #name = #deferred_commands;));

    let output = if models.is_empty() {
        quote! {
            fn __run(
                #callback_entity: ::ecsui::ecs::Entity,
                #deferred_commands: ::ecsui::__macro_support::DeferredCommands<'_>,
            ) {
                #entity_alias
                #commands_alias
                super::#helper_name(#(#helper_arguments),*);
            }

            pub fn timer() -> ::ecsui::core::timer::Timer {
                ::ecsui::__macro_support::static_timer(#schedule, __run)
            }
        }
    } else {
        let first_model = &models[0].0;
        let callback = quote! {
            move |
                #callback_entity: ::ecsui::ecs::Entity,
                #deferred_commands: ::ecsui::__macro_support::DeferredCommands<'_>,
            | {
                #(#model_aliases)*
                #entity_alias
                #commands_alias
                super::#helper_name(#(#helper_arguments),*);
            }
        };
        let constructor = quote!(::ecsui::__macro_support::bound_timer(
            #schedule,
            &#first_model,
            callback,
        ));
        let constructor = models.iter().skip(1).fold(constructor, |timer, (name, _)| {
            quote!(::ecsui::__macro_support::require_timer_model(#timer, &#name))
        });
        quote! {
            pub fn timer(#(#registration_inputs),*) -> ::ecsui::core::timer::Timer {
                #(#captures)*
                let callback = #callback;
                #constructor
            }
        }
    };

    let FunctionAttributes {
        helper,
        declaration,
        conditional,
    } = attributes;
    Ok(quote! {
        #(#helper)*
        #[doc(hidden)]
        fn #helper_name(#(#helper_parameters),*) {
            #body
        }

        #(#conditional)*
        #(#declaration)*
        #[allow(non_snake_case, non_camel_case_types)]
        #visibility mod #function_name {
            #[allow(unused_imports)]
            use super::*;

            #output
        }
    })
}

/// 根据绑定来源生成隐藏辅助函数的形参词法流：模型为共享引用，实体为 `Entity`，命令为可变的 `DeferredCommands`。
///
/// # 参数
/// - `binding`: 绑定规格
///
/// # 返回值
/// 返回对应形参声明。
///
/// # 错误
/// 绑定角色不支持用于计时器时报错。
fn lower_helper_parameter(binding: &BindingSpec) -> syn::Result<TokenStream> {
    let name = &binding.name;
    match &binding.source {
        BindingSource::Model(ModelSource::Registered { ty }) => {
            Ok(quote!(#name: &<#ty as ::ecsui::core::model::BindType>::Shared))
        }
        BindingSource::Capability(BindingCapability::Entity) => {
            Ok(quote!(#name: ::ecsui::ecs::Entity))
        }
        BindingSource::Capability(BindingCapability::Commands) => Ok(quote!(
            mut #name: ::ecsui::__macro_support::DeferredCommands<'_>
        )),
        _ => Err(syn::Error::new(
            binding.syntax.span(),
            "binding role is not available in `#[timer]`",
        )),
    }
}

/// 为模型绑定生成混合卫生性的捕获变量标识符 `__ecsui_model_<name>`。
///
/// # 参数
/// - `name`: 模型绑定的标识符
fn capture_name(name: &Ident) -> Ident {
    format_ident!("__ecsui_model_{name}", span = Span::mixed_site())
}

/// 生成带混合卫生性的内部标识符 `__ecsui_<name>`。
///
/// # 参数
/// - `name`: 标识符主体名
fn internal_ident(name: &str) -> Ident {
    format_ident!("__ecsui_{name}", span = Span::mixed_site())
}

#[cfg(test)]
mod tests {
    use super::*;
    use quote::quote;

    /// 调用 `expand` 并在失败时 panic，返回展开结果的字符串形式用于断言。
    ///
    /// # 参数
    /// - `attr`: 属性参数词法流
    /// - `item`: 函数项词法流
    fn expand_ok(attr: TokenStream, item: TokenStream) -> String {
        expand(attr, item)
            .unwrap_or_else(|error| panic!("unexpected expansion error: {error}"))
            .to_string()
    }

    /// 验证四种调度写法各自展开为对应的 `TimerSchedule` 构造函数调用。
    #[test]
    fn lowers_each_schedule_form() {
        let schedules = [
            (quote!(after = 10), "TimerSchedule :: after (10)"),
            (quote!(every = 20), "TimerSchedule :: every (20)"),
            (quote!(repeat = (3, 30)), "TimerSchedule :: repeat (3 , 30)"),
            (
                quote!(until = (deadline(), 40)),
                "TimerSchedule :: until (deadline () , 40)",
            ),
        ];
        for (attr, expected) in schedules {
            let output = expand_ok(
                attr,
                quote!(
                    fn tick() {}
                ),
            );
            assert!(
                output.contains(expected),
                "missing `{expected}` in `{output}`"
            );
        }
    }

    /// 验证模型、实体与命令角色同时使用时生成 `bound_timer` 绑定并正确重命名局部别名。
    #[test]
    fn lowers_model_entity_and_commands_roles() {
        let output = expand_ok(
            quote!(every = 25),
            quote! {
                pub fn cycle(
                    game: model!(Game),
                    timer: entity!(),
                    commands: commands!(),
                ) {
                    game.advance();
                    commands.remove::<Marker>(timer);
                }
            },
        );
        assert!(output.contains("BindType > :: Shared"));
        assert!(output.contains("bound_timer"));
        assert!(output.contains("let timer = __ecsui_entity"));
        assert!(output.contains("let commands = __ecsui_commands"));
        assert!(!output.contains("model !"));
        assert!(!output.contains("entity !"));
        assert!(!output.contains("commands !"));
    }

    /// 验证缺失调度与同时给出多个调度都会被拒绝并给出对应错误信息。
    #[test]
    fn rejects_missing_or_multiple_schedule_forms() {
        let missing = expand(
            TokenStream::new(),
            quote!(
                fn tick() {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(missing.contains("requires exactly one schedule"));

        let multiple = expand(
            quote!(after = 1, every = 2),
            quote!(
                fn tick() {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(multiple.contains("mutually exclusive"));
    }

    /// 验证裸 `World` 参数以及不被 `#[timer]` 支持的角色（如 `res!(Time)`）返回对应错误。
    #[test]
    fn rejects_raw_or_context_invalid_parameters() {
        let raw = expand(
            quote!(after = 1),
            quote!(
                fn tick(world: &mut World) {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(raw.contains("must use `model!`, `entity!`, `commands!`"));

        let resource = expand(
            quote!(after = 1),
            quote!(
                fn tick(time: res!(Time)) {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(resource.contains("not available in `#[timer]`"));
    }
}

#[cfg(test)]
mod export_arg_tests {
    use super::*;

    /// 验证无值 `export` 可出现在参数任意位置，重复出现时报错。
    #[test]
    fn accepts_bare_export_in_either_position() {
        assert!(syn::parse_str::<TimerArgs>("export, every = 50").is_ok());
        assert!(syn::parse_str::<TimerArgs>("every = 50, export").is_ok());
        assert!(syn::parse_str::<TimerArgs>("every = 50, export, export").is_err());
    }
}
