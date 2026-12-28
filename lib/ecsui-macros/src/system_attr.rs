use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Ident, ItemFn, LitStr, ReturnType, Token, Type, bracketed};

use crate::binding::{BindingCapability, BindingSource, BindingSpec, ModelSource};
use crate::callback_lowering::{lower_fetched_parameter, lower_helper_parameter};
use crate::child_scope::ChildScope;
use crate::function_attrs::{FunctionAttributes, classify_function_attributes};

struct SystemArgs {
    name: Option<LitStr>,
    order: Ident,
    expect: Vec<Type>,
}

impl Parse for SystemArgs {
    /// 解析 `#[system]` 属性参数：`name`、`order`、`expect` 以及无值的 `export` 标记。
    ///
    /// # 参数
    /// - `input`: 属性参数词法流
    ///
    /// # 返回值
    /// 返回填充后的 `SystemArgs`，未给出 `order` 时默认为 `Normal`。
    ///
    /// # 错误
    /// 参数重复、未知参数、`order` 不是裸 `SystemSlot` 名或 `expect` 列表为空时报错。
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut name = None;
        let mut order = None;
        let mut expect = None;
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
            match key.to_string().as_str() {
                "name" => {
                    if name.replace(input.parse()?).is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `name`"));
                    }
                }
                "order" => {
                    let slot = input.parse::<Ident>().map_err(|_| {
                        syn::Error::new(
                            input.span(),
                            "`order` expects a SystemSlot name such as `Animation`",
                        )
                    })?;
                    if input.peek(Token![::]) {
                        return Err(syn::Error::new(
                            input.span(),
                            "`order` expects a bare SystemSlot name such as `Animation`",
                        ));
                    }
                    validate_slot(&slot)?;
                    if order.replace(slot).is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `order`"));
                    }
                }
                "expect" => {
                    if expect.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `expect`"));
                    }
                    let types = if input.peek(syn::token::Bracket) {
                        let content;
                        bracketed!(content in input);
                        content
                            .parse_terminated(Type::parse, Token![,])?
                            .into_iter()
                            .collect()
                    } else {
                        vec![input.parse()?]
                    };
                    if types.is_empty() {
                        return Err(syn::Error::new(key.span(), "`expect` cannot be empty"));
                    }
                    expect = Some(types);
                }
                _ => {
                    return Err(syn::Error::new(
                        key.span(),
                        "unknown `#[system]` argument; expected `name`, `order`, or `expect`",
                    ));
                }
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(Self {
            name,
            order: order.unwrap_or_else(|| Ident::new("Normal", input.span())),
            expect: expect.unwrap_or_default(),
        })
    }
}

/// 校验 `order` 给出的标识符是否为已知的 `SystemSlot` 名。
///
/// # 参数
/// - `slot`: 待校验的槽位标识符
///
/// # 错误
/// 槽位名不在允许列表内时报错。
fn validate_slot(slot: &Ident) -> syn::Result<()> {
    match slot.to_string().as_str() {
        "SimInput" | "DeltaTime" | "InteractionState" | "Animation" | "Timer" | "ScrollInertia"
        | "LazyList" | "TabPages" | "Normal" | "PreRender" => Ok(()),
        _ => Err(syn::Error::new(
            slot.span(),
            "unknown SystemSlot; expected SimInput, DeltaTime, InteractionState, Animation, Timer, ScrollInertia, LazyList, TabPages, Normal, or PreRender",
        )),
    }
}

/// 解析 `#[system]` 属性与函数项，校验函数签名和绑定参数后下沉为系统注册模块的代码。
///
/// # 参数
/// - `attr`: 属性参数词法流
/// - `item`: 被标注的函数项词法流
///
/// # 错误
/// 属性或函数解析失败、签名非法、绑定参数不合法时返回错误。
pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let args = syn::parse2::<SystemArgs>(attr)?;
    let function = syn::parse2::<ItemFn>(item)?;
    validate_function(&function)?;
    let bindings = BindingSpec::parse_system_parameters(&function.sig.inputs)?;
    lower(function, args, bindings)
}

/// 校验系统函数签名不得为 `const`、`async`、`unsafe`、带 ABI、泛型或可变参数，且必须隐式返回 `()`。
///
/// # 参数
/// - `function`: 待校验的函数项
///
/// # 错误
/// 签名违反上述任一约束时报错。
fn validate_function(function: &ItemFn) -> syn::Result<()> {
    let signature = &function.sig;
    if let Some(token) = signature.constness {
        return Err(syn::Error::new(token.span(), "systems cannot be `const`"));
    }
    if let Some(token) = signature.asyncness {
        return Err(syn::Error::new(token.span(), "systems cannot be async"));
    }
    if let syn::Safety::Unsafe(token) = &signature.safety {
        return Err(syn::Error::new(token.span(), "systems cannot be unsafe"));
    }
    if let Some(abi) = &signature.abi {
        return Err(syn::Error::new_spanned(
            abi,
            "systems cannot declare an ABI",
        ));
    }
    if !signature.generics.params.is_empty() || signature.generics.where_clause.is_some() {
        return Err(syn::Error::new_spanned(
            &signature.generics,
            "systems cannot be generic",
        ));
    }
    if let Some(variadic) = &signature.variadic {
        return Err(syn::Error::new_spanned(
            variadic,
            "systems cannot be variadic",
        ));
    }
    if !matches!(signature.output, ReturnType::Default) {
        return Err(syn::Error::new_spanned(
            &signature.output,
            "systems return `()` implicitly",
        ));
    }
    Ok(())
}

/// 把 `#[system]` 函数展开为隐藏辅助函数加注册模块的词法流，按绑定角色收集模型、获取参数、命令与访问元数据。
///
/// # 参数
/// - `function`: 已校验的函数项
/// - `args`: 解析后的系统属性参数
/// - `bindings`: 已解析的绑定规格列表
///
/// # 返回值
/// 返回展开后的词法流，模块内提供 `system()` 注册入口、访问常量与回调。
///
/// # 错误
/// 属性声明或绑定不能用于系统时报错。
fn lower(
    function: ItemFn,
    args: SystemArgs,
    bindings: Vec<BindingSpec>,
) -> syn::Result<TokenStream> {
    let function_name = function.sig.ident;
    let visibility = function.vis;
    let attributes = classify_function_attributes(function.attrs, "systems")?;
    let body = function.block;
    let system_name = args
        .name
        .unwrap_or_else(|| LitStr::new(&function_name.to_string(), function_name.span()));
    let slot = args.order;
    let helper_name = format_ident!(
        "__ecsui_system_body_{function_name}",
        span = Span::mixed_site()
    );
    let helper_parameters = bindings
        .iter()
        .map(|binding| lower_helper_parameter(binding, "#[system]"))
        .collect::<syn::Result<Vec<_>>>()?;
    let helper_arguments = bindings
        .iter()
        .map(|binding| binding.name.clone())
        .collect::<Vec<_>>();

    let mut models = Vec::new();
    let mut fetched_names = Vec::new();
    let mut fetched_types = Vec::new();
    let mut metadata = args
        .expect
        .iter()
        .map(|ty| {
            let ty = ChildScope::ty(ty);
            quote!(::ecsui::__macro_support::SystemAccess::expect_component::<#ty>())
        })
        .collect::<Vec<_>>();
    let mut commands = None;

    for binding in &bindings {
        match &binding.source {
            BindingSource::Model(ModelSource::Registered { ty }) => {
                models.push((binding.name.clone(), ChildScope::ty(ty)));
            }
            BindingSource::Resource(_) | BindingSource::Query(_) => {
                let (marker, access) = lower_fetched_parameter(binding)?;
                fetched_names.push(binding.name.clone());
                let marker: Type = syn::parse2(marker)?;
                let marker = ChildScope::ty(&marker);
                fetched_types.push(quote!(#marker));
                for access in access {
                    let expression: syn::Expr = syn::parse2(access)?;
                    let expression = ChildScope::expression(&expression);
                    metadata.push(quote!(#expression));
                }
            }
            BindingSource::Capability(BindingCapability::Commands) => {
                commands = Some(binding.name.clone());
            }
            _ => {
                return Err(syn::Error::new(
                    binding.syntax.span(),
                    "binding role is not available in `#[system]`",
                ));
            }
        }
    }

    let registration_inputs = models
        .iter()
        .map(|(name, ty)| quote!(#name: <#ty as ::ecsui::core::model::BindType>::Shared));
    let captures = models.iter().map(|(name, _)| {
        let captured = capture_name(name);
        quote!(
            let #captured = ::ecsui::core::model::SharedValue::share(&#name);
        )
    });
    let model_aliases = models.iter().map(|(name, _)| {
        let captured = capture_name(name);
        quote!(let #name = &#captured;)
    });
    let world = internal_ident("world");
    let deferred_commands = internal_ident("commands");
    let fetch = lower_fetch(&fetched_names, &fetched_types, &system_name, &world);
    let commands_alias = commands
        .as_ref()
        .map(|name| quote!(let mut #name = #deferred_commands;));
    let metadata_const = quote! {
        const __ACCESS: &[::ecsui::__macro_support::SystemAccess] = &[#(#metadata),*];
    };
    let has_metadata = !metadata.is_empty();
    let has_commands = commands.is_some();

    let output = if models.is_empty() {
        let callback = if has_commands {
            quote! {
                fn __run(
                    #world: &mut ::ecsui::ecs::World,
                    #deferred_commands: ::ecsui::__macro_support::DeferredCommands<'_>,
                ) -> ::core::result::Result<(), ::ecsui::ecs::CommandError> {
                    #fetch
                    #commands_alias
                    super::#helper_name(#(#helper_arguments),*);
                    ::core::result::Result::Ok(())
                }
            }
        } else {
            quote! {
                fn __run(#world: &mut ::ecsui::ecs::World)
                    -> ::core::result::Result<(), ::ecsui::ecs::CommandError>
                {
                    #fetch
                    super::#helper_name(#(#helper_arguments),*);
                    ::core::result::Result::Ok(())
                }
            }
        };
        let constructor = if has_commands {
            unsafe_constructor(quote!(::ecsui::__macro_support::deferred_system(
                #system_name,
                ::ecsui::ecs::SystemSlot::#slot.priority(),
                __run,
            )))
        } else {
            unsafe_constructor(quote!(::ecsui::__macro_support::static_system(
                #system_name,
                ::ecsui::ecs::SystemSlot::#slot.priority(),
                __run,
            )))
        };
        let constructor = with_metadata(constructor, has_metadata);
        quote! {
            #callback

            pub const fn system() -> ::ecsui::ecs::System {
                #constructor
            }
        }
    } else {
        let first_model = &models[0].0;
        let callback = if has_commands {
            quote! {
                move |
                    #world: &mut ::ecsui::ecs::World,
                    #deferred_commands: ::ecsui::__macro_support::DeferredCommands<'_>,
                | -> ::core::result::Result<(), ::ecsui::ecs::CommandError> {
                    #(#model_aliases)*
                    #fetch
                    #commands_alias
                    super::#helper_name(#(#helper_arguments),*);
                    ::core::result::Result::Ok(())
                }
            }
        } else {
            quote! {
                move |#world: &mut ::ecsui::ecs::World|
                    -> ::core::result::Result<(), ::ecsui::ecs::CommandError>
                {
                    #(#model_aliases)*
                    #fetch
                    super::#helper_name(#(#helper_arguments),*);
                    ::core::result::Result::Ok(())
                }
            }
        };
        let constructor = if has_commands {
            unsafe_constructor(quote!(::ecsui::__macro_support::bound_deferred_system(
                #system_name,
                ::ecsui::ecs::SystemSlot::#slot.priority(),
                &#first_model,
                callback,
            )))
        } else {
            unsafe_constructor(quote!(::ecsui::__macro_support::bound_system(
                #system_name,
                ::ecsui::ecs::SystemSlot::#slot.priority(),
                &#first_model,
                callback,
            )))
        };
        let constructor = models.iter().skip(1).fold(constructor, |system, (name, _)| {
            quote!(::ecsui::__macro_support::require_same_owner(#system, &#name))
        });
        let constructor = with_metadata(constructor, has_metadata);
        quote! {
            pub fn system(#(#registration_inputs),*) -> ::ecsui::ecs::System {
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
        #[allow(clippy::too_many_arguments)]
        fn #helper_name(#(#helper_parameters),*) {
            #body
        }

        #(#conditional)*
        #(#declaration)*
        #[allow(non_snake_case, non_camel_case_types)]
        #visibility mod #function_name {
            #[allow(unused_imports)]
            use super::*;

            #metadata_const
            #output
        }
    })
}

/// 用 `unsafe` 块包裹生成的系统构造表达式。
///
/// # 参数
/// - `constructor`: 构造表达式词法流
fn unsafe_constructor(constructor: TokenStream) -> TokenStream {
    quote!({
        // SAFETY: 回调由已校验的绑定列表生成，只能通过与绑定匹配的类型化获取操作访问 World。
        unsafe { #constructor }
    })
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

/// 存在访问元数据时用 `with_metadata` 包裹构造表达式并传入 `__ACCESS` 常量，否则原样返回。
///
/// # 参数
/// - `constructor`: 构造表达式词法流
/// - `has_metadata`: 是否存在访问元数据
fn with_metadata(constructor: TokenStream, has_metadata: bool) -> TokenStream {
    if has_metadata {
        quote! {
            // SAFETY: 生成的元数据涵盖该生成回调执行的全部类型化资源与组件访问。
            unsafe { ::ecsui::__macro_support::with_metadata(#constructor, __ACCESS) }
        }
    } else {
        constructor
    }
}

/// 为资源与查询绑定生成一次性解构取值的词法流；无绑定参数时返回空词法流。
///
/// # 参数
/// - `names`: 绑定变量名列表
/// - `types`: 对应的获取类型标记列表
/// - `system_name`: 系统名称字面量，用于错误信息
/// - `world`: 世界参数标识符
fn lower_fetch(
    names: &[Ident],
    types: &[TokenStream],
    system_name: &LitStr,
    world: &Ident,
) -> TokenStream {
    if names.is_empty() {
        return TokenStream::new();
    }
    quote! {
        let (#(#names,)*) = unsafe {
            ::ecsui::__macro_support::fetch_system_params::<(#(#types,)*)>(#world, #system_name)
        };
    }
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

    /// 验证展开结果覆盖全部绑定角色与静态访问：槽位优先级、获取类型、命令与元数据均出现，且原始 `!` 宏名被消除。
    #[test]
    fn lowers_every_system_role_and_static_access() {
        let output = expand_ok(
            quote!(order = Animation, expect = Active),
            quote! {
                fn tick(
                    game: model!(Game),
                    time: res!(Time),
                    settings: res!(mut Settings),
                    metrics: res!(optional Metrics),
                    rows: query!(Entity, Transform, mut Velocity, optional Label; with Active; without Hidden;),
                    commands: commands!(),
                ) {
                    game.advance(time.delta());
                    for (entity, transform, velocity, label) in rows {
                        commands.insert(entity, Done);
                    }
                }
            },
        );
        assert!(output.contains("SystemSlot :: Animation . priority"));
        assert!(output.contains("BindType > :: Shared"));
        assert!(output.contains("let game = & __ecsui_model_game"));
        assert!(output.contains("Res < Time >"));
        assert!(output.contains("ResMut < Settings >"));
        assert!(output.contains("OptionalRes < Metrics >"));
        assert!(output.contains("ComponentDriver < Transform >"));
        assert!(output.contains("Write < Velocity >"));
        assert!(output.contains("OptionalRead < Label >"));
        assert!(output.contains("With < Active >"));
        assert!(output.contains("Without < Hidden >"));
        assert!(output.contains("bound_deferred_system"));
        assert!(output.contains("expect_component :: < Active >"));
        assert!(output.contains("write_component :: < Velocity >"));
        assert!(!output.contains("model !"));
        assert!(!output.contains("query !"));
    }

    /// 验证无模型或无参的系统会生成 `const fn system` 门面并使用 `static_system`，默认槽位为 `Normal`。
    #[test]
    fn no_model_system_keeps_a_const_registration_facade() {
        let output = expand_ok(
            TokenStream::new(),
            quote! {
                pub fn tick(time: res!(Time)) {
                    let _ = time;
                }
            },
        );
        assert!(output.contains("pub const fn system"));
        assert!(output.contains("static_system"));
        assert!(output.contains("SystemSlot :: Normal . priority"));
    }

    /// 验证裸 `World` 参数与非法 `order` 写法（数字、带路径的槽位名）返回对应的错误信息。
    #[test]
    fn rejects_raw_world_and_non_slot_order() {
        let raw = expand(
            TokenStream::new(),
            quote!(
                fn tick(world: &mut World) {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(raw.contains("must use `model!`, `res!`, `query!`, `commands!`"));

        let numeric = expand(
            quote!(order = 150),
            quote!(
                fn tick() {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(numeric.contains("expects a SystemSlot name"));

        let path = expand(
            quote!(order = SystemSlot::Animation),
            quote!(
                fn tick() {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(path.contains("expects a bare SystemSlot name"));
    }
}

#[cfg(test)]
mod export_arg_tests {
    use super::*;

    /// 验证无值 `export` 可出现在参数任意位置，重复出现时报错。
    #[test]
    fn accepts_bare_export_in_either_position() {
        assert!(syn::parse_str::<SystemArgs>("export, order = Animation").is_ok());
        assert!(syn::parse_str::<SystemArgs>("order = Animation, export").is_ok());
        assert!(syn::parse_str::<SystemArgs>("order = Animation, export, export").is_err());
    }
}
