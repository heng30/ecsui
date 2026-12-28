use crate::function_attrs::{FunctionAttributes, classify_function_attributes};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Ident, ItemFn, LitStr, ReturnType, Token};

use crate::binding::{BindingAccess, BindingCapability, BindingSource, BindingSpec, ModelSource};

struct AnimateArgs {
    component: Ident,
}

impl Parse for AnimateArgs {
    /// 解析 `#[animate]` 的参数列表，支持 `component = Name` 与裸 `export`。
    ///
    /// # 参数
    /// - `input`: 属性参数的词法流，允许以逗号分隔的键值对
    ///
    /// # 返回值
    /// 成功时返回包含 `component` 名称的 `AnimateArgs`。
    ///
    /// # 错误
    /// 缺少 `component`、重复 `export`/`component` 或出现未知键时返回 `Err`。
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut component = None;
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
                "component" => {
                    if component.replace(input.parse()?).is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `component`"));
                    }
                }
                _ => {
                    return Err(syn::Error::new(
                        key.span(),
                        "unknown `#[animate]` argument; expected `component`",
                    ));
                }
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        let component = component.ok_or_else(|| {
            input.error("`#[animate]` requires `component = MotionComponentName`")
        })?;
        Ok(Self { component })
    }
}

/// 展开 `#[animate]` 属性宏：校验函数签名、解析绑定参数并生成动画组件与系统代码。
///
/// # 参数
/// - `attr`: 属性参数，必须包含 `component = MotionComponentName`
/// - `item`: 被标注的函数项，必须是普通同步函数
///
/// # 返回值
/// 成功时返回生成的 `TokenStream`。
///
/// # 错误
/// 参数解析失败、函数签名不合法、绑定角色非法或生成组件与组件绑定重名时返回 `Err`。
pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let args = syn::parse2::<AnimateArgs>(attr)?;
    let function = syn::parse2::<ItemFn>(item)?;
    validate_function(&function)?;
    let bindings = BindingSpec::parse_animate_parameters(&function.sig.inputs)?;
    reject_motion_component_alias(&args.component, &bindings)?;
    lower(function, args, bindings)
}

/// 校验被 `#[animate]` 标注的函数是否满足动画函数约束。
///
/// # 参数
/// - `function`: 待校验的函数项
///
/// # 返回值
/// 函数为普通、非泛型、无返回值的同步函数时返回 `Ok(())`。
///
/// # 错误
/// 函数带 `const`、`async`、`unsafe`、ABI、泛型、可变参数或显式返回类型时返回对应位置的错误。
fn validate_function(function: &ItemFn) -> syn::Result<()> {
    let signature = &function.sig;
    if let Some(token) = signature.constness {
        return Err(syn::Error::new(
            token.span(),
            "animations cannot be `const`",
        ));
    }
    if let Some(token) = signature.asyncness {
        return Err(syn::Error::new(token.span(), "animations cannot be async"));
    }
    if let syn::Safety::Unsafe(token) = &signature.safety {
        return Err(syn::Error::new(token.span(), "animations cannot be unsafe"));
    }
    if let Some(abi) = &signature.abi {
        return Err(syn::Error::new_spanned(
            abi,
            "animations cannot declare an ABI",
        ));
    }
    if !signature.generics.params.is_empty() || signature.generics.where_clause.is_some() {
        return Err(syn::Error::new_spanned(
            &signature.generics,
            "animations cannot be generic",
        ));
    }
    if let Some(variadic) = &signature.variadic {
        return Err(syn::Error::new_spanned(
            variadic,
            "animations cannot be variadic",
        ));
    }
    if !matches!(signature.output, ReturnType::Default) {
        return Err(syn::Error::new_spanned(
            &signature.output,
            "animations return `()` implicitly",
        ));
    }
    Ok(())
}

/// 检查组件绑定中是否通过 `component!(...)` 重复请求即将生成的动画组件。
///
/// # 参数
/// - `motion_component`: 将生成的动画组件标识符
/// - `bindings`: 已解析的参数绑定列表
///
/// # 返回值
/// 没有绑定引用该组件时返回 `Ok(())`。
///
/// # 错误
/// 任一组件绑定的类型与 `motion_component` 相同（按词法单元文本比较）时返回错误。
fn reject_motion_component_alias(
    motion_component: &Ident,
    bindings: &[BindingSpec],
) -> syn::Result<()> {
    for binding in bindings {
        let BindingSource::Component(component) = &binding.source else {
            continue;
        };
        let ty = &component.ty;
        if quote!(#motion_component).to_string() == quote!(#ty).to_string() {
            return Err(syn::Error::new(
                binding.syntax.span(),
                "the generated motion component cannot also be requested through `component!(...)`",
            ));
        }
    }
    Ok(())
}

/// 将 `#[animate]` 函数降低为动画组件、辅助函数与动画系统。
///
/// # 参数
/// - `function`: 已校验的用户函数项
/// - `args`: 属性参数，含生成的动画组件名
/// - `bindings`: 已解析并校验的参数绑定
///
/// # 返回值
/// 生成组件定义、`MotionComponent` 实现、用户函数体的辅助函数、动画顺序系统及 `system()` 构造函数的 `TokenStream`。
///
/// # 错误
/// 函数属性分类失败，或辅助函数参数/实参无法按绑定角色降低时返回 `Err`。
fn lower(
    function: ItemFn,
    args: AnimateArgs,
    bindings: Vec<BindingSpec>,
) -> syn::Result<TokenStream> {
    let function_name = function.sig.ident;
    let visibility = function.vis;
    let attributes = classify_function_attributes(function.attrs, "animations")?;
    let body = function.block;
    let motion_component = args.component;
    let system_name = LitStr::new(&motion_component.to_string(), motion_component.span());
    let helper_name = format_ident!(
        "__ecsui_animate_body_{function_name}",
        span = Span::mixed_site()
    );
    let system_function = format_ident!(
        "__ecsui_animate_system_{function_name}",
        span = Span::mixed_site()
    );
    let delta = internal_ident("delta");
    let delta_ms = internal_ident("delta_ms");
    let rows = internal_ident("rows");
    let entity = internal_ident("entity");
    let motion = internal_ident("motion");
    let frame = internal_ident("frame");
    let commands = internal_ident("commands");

    let helper_parameters = bindings
        .iter()
        .map(lower_helper_parameter)
        .collect::<syn::Result<Vec<_>>>()?;
    let helper_arguments = bindings
        .iter()
        .map(|binding| lower_helper_argument(binding, &entity, &frame, &commands))
        .collect::<syn::Result<Vec<_>>>()?;

    let models = bindings
        .iter()
        .filter_map(|binding| match &binding.source {
            BindingSource::Model(ModelSource::Registered { ty }) => {
                Some((binding.name.clone(), ty.clone()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let components = bindings
        .iter()
        .filter_map(|binding| match &binding.source {
            BindingSource::Component(component) => {
                Some((binding.name.clone(), component.ty.clone(), binding.access))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let model_parameters = models.iter().map(|(name, ty)| quote!(#name: model!(#ty)));
    let registration_inputs = models
        .iter()
        .map(|(name, ty)| quote!(#name: <#ty as ::ecsui::core::model::BindType>::Shared));
    let registration_arguments = models.iter().map(|(name, _)| name);
    let component_query_items = components.iter().map(|(_, ty, access)| match access {
        BindingAccess::Read => quote!(#ty),
        BindingAccess::Write => quote!(mut #ty),
        BindingAccess::Command => unreachable!("components cannot use command access"),
    });
    let component_names = components.iter().map(|(name, _, _)| name);

    let system_constructor = if models.is_empty() {
        quote! {
            #visibility const fn system() -> ::ecsui::ecs::System {
                #system_function::system()
            }
        }
    } else {
        quote! {
            #visibility fn system(#(#registration_inputs),*) -> ::ecsui::ecs::System {
                #system_function::system(#(#registration_arguments),*)
            }
        }
    };

    let FunctionAttributes {
        helper,
        declaration,
        conditional,
    } = attributes;
    Ok(quote! {
        #(#conditional)*
        #(#declaration)*
        #visibility struct #motion_component(#visibility ::ecsui::anim::Motion);

        #(#conditional)*
        impl ::ecsui::ecs::Component for #motion_component {}

        #(#conditional)*
        impl ::ecsui::__macro_support::MotionComponent for #motion_component {
            fn motion(&self) -> &::ecsui::anim::Motion {
                &self.0
            }

            fn motion_mut(&mut self) -> &mut ::ecsui::anim::Motion {
                &mut self.0
            }
        }

        #(#helper)*
        #[doc(hidden)]
        fn #helper_name(#(#helper_parameters),*) {
            #body
        }

        #(#conditional)*
        #[::ecsui::system(name = #system_name, order = Animation, expect = #motion_component)]
        fn #system_function(
            #(#model_parameters,)*
            #delta: res!(optional ::ecsui::ecs::DeltaTimeMs),
            #rows: query!(
                Entity,
                mut #motion_component,
                #(#component_query_items,)*
            ),
            #commands: commands!(),
        ) {
            let #delta_ms = #delta.map_or(16, |value| value.0);
            for (#entity, #motion, #(#component_names,)*) in #rows {
                let #frame = ::ecsui::__macro_support::advance_motion(#motion, #delta_ms);
                #helper_name(#(#helper_arguments),*);
                if #frame.done {
                    #commands.remove::<#motion_component>(#entity);
                }
            }
        }

        #(#conditional)*
        impl #motion_component {
            #system_constructor
        }
    })
}

/// 为生成的动画辅助函数构造单个绑定参数的类型声明。
///
/// # 参数
/// - `binding`: 参数绑定描述
///
/// # 返回值
/// 对应绑定角色的形参 `TokenStream`。
///
/// # 错误
/// 组件绑定使用命令访问，或绑定角色在 `#[animate]` 中不可用时返回 `Err`。
fn lower_helper_parameter(binding: &BindingSpec) -> syn::Result<TokenStream> {
    let name = &binding.name;
    match &binding.source {
        BindingSource::Model(ModelSource::Registered { ty }) => {
            Ok(quote!(#name: &<#ty as ::ecsui::core::model::BindType>::Shared))
        }
        BindingSource::Component(component) => {
            let ty = &component.ty;
            match binding.access {
                BindingAccess::Read => Ok(quote!(#name: &#ty)),
                BindingAccess::Write => Ok(quote!(#name: &mut #ty)),
                BindingAccess::Command => Err(syn::Error::new(
                    binding.syntax.span(),
                    "component bindings cannot use command access",
                )),
            }
        }
        BindingSource::Capability(BindingCapability::Entity) => {
            Ok(quote!(#name: ::ecsui::ecs::Entity))
        }
        BindingSource::Capability(BindingCapability::Motion) => {
            Ok(quote!(#name: ::ecsui::types::Fixed))
        }
        BindingSource::Capability(BindingCapability::Commands) => Ok(quote!(
            #name: &mut ::ecsui::__macro_support::DeferredCommands<'_>
        )),
        _ => Err(syn::Error::new(
            binding.syntax.span(),
            "binding role is not available in `#[animate]`",
        )),
    }
}

/// 为生成的动画辅助函数调用构造单个实参表达式。
///
/// # 参数
/// - `binding`: 参数绑定描述
/// - `entity`: 当前实体标识符的变量名
/// - `frame`: 当前动画帧变量的名字
/// - `commands`: 延迟命令变量的名字
///
/// # 返回值
/// 对应绑定角色在系统循环中取值的 `TokenStream`。
///
/// # 错误
/// 绑定角色在 `#[animate]` 中不可用时返回 `Err`。
fn lower_helper_argument(
    binding: &BindingSpec,
    entity: &Ident,
    frame: &Ident,
    commands: &Ident,
) -> syn::Result<TokenStream> {
    match &binding.source {
        BindingSource::Model(ModelSource::Registered { .. }) | BindingSource::Component(_) => {
            let name = &binding.name;
            Ok(quote!(#name))
        }
        BindingSource::Capability(BindingCapability::Entity) => Ok(quote!(#entity)),
        BindingSource::Capability(BindingCapability::Motion) => Ok(quote!(#frame.value)),
        BindingSource::Capability(BindingCapability::Commands) => Ok(quote!(&mut #commands)),
        _ => Err(syn::Error::new(
            binding.syntax.span(),
            "binding role is not available in `#[animate]`",
        )),
    }
}

/// 生成带混合调用点位置的内部标识符 `__ecsui_<name>`。
///
/// # 参数
/// - `name`: 内部变量的基础名称
///
/// # 返回值
/// 添加 `__ecsui_` 前缀且使用 `Span::mixed_site()` 的标识符。
fn internal_ident(name: &str) -> Ident {
    format_ident!("__ecsui_{name}", span = Span::mixed_site())
}

#[cfg(test)]
mod tests {
    use super::*;
    use quote::quote;

    /// 调用 `expand` 并将成功展开结果转成字符串，失败时 panic。
    ///
    /// # 参数
    /// - `attr`: 属性参数词法流
    /// - `item`: 待展开的函数项词法流
    ///
    /// # 返回值
    /// 展开后生成的 `TokenStream` 文本。
    ///
    /// # Panic
    /// `expand` 返回错误时 panic。
    fn expand_ok(attr: TokenStream, item: TokenStream) -> String {
        expand(attr, item)
            .unwrap_or_else(|error| panic!("unexpected expansion error: {error}"))
            .to_string()
    }

    /// 断言带类型化能力参数与组件绑定的动画会生成组件、系统及辅助函数，且不暴露 `&mut World`。
    #[test]
    fn lowers_typed_capabilities_and_motion_system() {
        let output = expand_ok(
            quote!(component = AnimateThumbX),
            quote! {
                pub(crate) fn apply_thumb(
                    game: model!(Game),
                    entity: entity!(),
                    value: motion!(),
                    transform: component!(mut Transform),
                    marker: component!(Marker),
                    commands: commands!(),
                ) {
                    transform.x = value;
                    commands.remove::<Marker>(entity);
                    game.observe();
                }
            },
        );
        assert!(output.contains("struct AnimateThumbX"));
        assert!(output.contains("impl :: ecsui :: ecs :: Component for AnimateThumbX"));
        assert!(
            output
                .contains("impl :: ecsui :: __macro_support :: MotionComponent for AnimateThumbX")
        );
        assert!(output.contains("mut AnimateThumbX"));
        assert!(output.contains("mut Transform"));
        assert!(output.contains("advance_motion"));
        assert!(output.contains("remove :: < AnimateThumbX >"));
        assert!(output.contains("BindType > :: Shared"));
        assert!(output.contains("fn system"));
        assert!(!output.contains("& mut World"));
    }

    /// 断言不含模型参数时生成的 `system()` 构造函数为 `const fn`。
    #[test]
    fn no_model_animation_exposes_const_system_constructor() {
        let output = expand_ok(
            quote!(component = Pulse),
            quote!(
                fn apply(value: motion!()) {
                    let _ = value;
                }
            ),
        );
        assert!(output.contains("const fn system"));
    }

    /// 断言缺少组件名以及直接写 `&mut World` 参数时都会返回对应诊断。
    #[test]
    fn rejects_missing_component_name_and_raw_parameters() {
        let missing = expand(
            TokenStream::new(),
            quote!(
                fn apply(value: motion!()) {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(missing.contains("requires `component = MotionComponentName`"));

        let raw = expand(
            quote!(component = Pulse),
            quote!(
                fn apply(world: &mut World) {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(raw.contains("animate parameters must use"));
    }

    /// 断言通过 `component!(...)` 绑定即将生成的动画组件会被拒绝。
    #[test]
    fn rejects_binding_the_generated_motion_component() {
        let error = expand(
            quote!(component = Pulse),
            quote!(
                fn apply(pulse: component!(mut Pulse)) {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("generated motion component"));
    }
}

#[cfg(test)]
mod export_arg_tests {
    use super::*;

    /// 断言裸 `export` 可位于 `component` 之前或之后，且重复出现会被拒绝。
    #[test]
    fn accepts_bare_export_in_either_position() {
        assert!(syn::parse_str::<AnimateArgs>("export, component = Comp").is_ok());
        assert!(syn::parse_str::<AnimateArgs>("component = Comp, export").is_ok());
        assert!(syn::parse_str::<AnimateArgs>("component = Comp, export, export").is_err());
    }
}
