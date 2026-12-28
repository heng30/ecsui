use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{FnArg, Ident, ItemFn, ReturnType, parse_quote};

/// 展开 `#[install]` / `#[install(export)]` 属性，把安装器函数改写为返回 `FnOnce(&mut Setup)` 闭包工厂的函数。
///
/// # 参数
/// - `attr`: 属性参数；为空或裸 `export`（导出时追加 `#[allow(dead_code)]`）
/// - `item`: 被标注的函数项，必须是同步、安全且首参为 `Setup` 的普通函数
///
/// # 返回值
/// 返回生成后的函数项词法单元流；仅有一个形参的函数会原样返回。
///
/// # 错误
/// 属性不是裸 `export`、函数为 async 或 unsafe、首参不是类型化参数、存在 receiver，或捕获参数不是普通值/Model 绑定时返回 `syn::Error`。
pub fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let exported = !attr.is_empty();
    if exported && !syn::parse2::<Ident>(attr.clone()).is_ok_and(|arg| arg == "export") {
        return Err(syn::Error::new_spanned(attr, "expected bare `export`"));
    }
    let mut function: ItemFn = syn::parse2(item)?;
    if function.sig.asyncness.is_some() || matches!(&function.sig.safety, syn::Safety::Unsafe(_)) {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "installers must be synchronous and safe",
        ));
    }
    if exported {
        function.attrs.push(parse_quote!(#[allow(dead_code)]));
    }
    if function.sig.inputs.len() == 1 {
        return Ok(quote!(#function));
    }
    let mut original = function.sig.inputs.clone().into_iter();
    let Some(FnArg::Typed(setup)) = original.next() else {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "expected a Setup parameter",
        ));
    };
    let mut args = Vec::new();
    let mut outer = syn::punctuated::Punctuated::<_, syn::Token![,]>::new();
    let mut original: Vec<_> = original.collect();
    let mut checks = Vec::new();
    for (index, arg) in original.iter_mut().enumerate() {
        let FnArg::Typed(parameter) = arg else {
            return Err(syn::Error::new_spanned(arg, "unexpected receiver"));
        };
        let name = format_ident!(
            "__ecsui_install_arg_{index}",
            span = proc_macro2::Span::mixed_site()
        );
        let attrs = crate::function_attrs::cfg_attrs(&parameter.attrs);
        match ecsil::compose::parse_role_type(&parameter.ty)? {
            ecsil::compose::ComposeParamKind::ModelRead(ty)
            | ecsil::compose::ComposeParamKind::ModelMut(ty) => {
                *parameter.ty = parse_quote!(<#ty as ::ecsui::core::model::BindType>::Shared);
                checks.push(quote!(#(#attrs)* setup.__assert_binding(&#name);));
            }
            ecsil::compose::ComposeParamKind::ModelOptional(ty) => {
                *parameter.ty = parse_quote!(::core::option::Option<<#ty as ::ecsui::core::model::BindType>::Shared>);
                checks.push(quote!(#(#attrs)* if let Some(model) = &#name { setup.__assert_binding(model); }));
            }
            ecsil::compose::ComposeParamKind::Plain(_) => {}
            _ => {
                return Err(syn::Error::new_spanned(
                    &parameter.ty,
                    "installer captures must be values or Model bindings",
                ));
            }
        }
        let mut captured = parameter.clone();
        captured.pat = parse_quote!(#name);
        outer.push(FnArg::Typed(captured));
        args.push(quote!(#(#attrs)* #name));
    }
    let body = function.block;
    let output = function.sig.output;
    function.sig.inputs = outer;
    function.sig.output = parse_quote!(-> impl ::core::ops::FnOnce(&mut ::ecsui::app::Setup<'_>));
    let output = match output {
        ReturnType::Default => quote!(),
        other => quote!(#other),
    };
    function.block = parse_quote!({
        move |setup| {
            #(#checks)*
            (|#setup, #(#original),*| #output #body)(setup, #(#args),*)
        }
    });
    Ok(quote!(#function))
}
