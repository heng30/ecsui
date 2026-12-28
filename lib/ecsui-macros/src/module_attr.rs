//! `#[ecsui::module]` 与 `#[ecsui::resource]` 属性宏的展开实现。

use ecsui_schema::schema_abi_fingerprint;
use proc_macro2::TokenStream;
use quote::quote;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Attribute, Item, LitStr, Meta};

/// 展开 `#[ecsui::module]` 属性宏。
///
/// 带路径参数时为模块生成内嵌 `.mirx` 常量；否则为内联模块补充名称、
/// 源文件与 ABI 指纹常量。
///
/// # 参数
/// - `attr`: 属性参数词法流
/// - `item`: 被标注的 `mod` 项
///
/// # 返回值
/// 展开后的词法流
///
/// # 错误
/// 被标注项不是 `mod`、路径参数不是字符串字面量，
/// 或带路径参数却提供了非空模块体时返回错误
pub(crate) fn expand_module(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let mut item_mod: syn::ItemMod = syn::parse2(item).map_err(|_| {
        syn::Error::new(
            proc_macro2::Span::call_site(),
            "`#[ecsui::module]` applies to `mod` declarations only",
        )
    })?;
    let name_str = item_mod.ident.to_string();
    let abi_fp = schema_abi_fingerprint();

    // 形式 B：`#[ecsui::module("assets/face.mirx")] pub mod watch_face {}`
    // 使用空内联模块体，避免稳定版 Rust 触发 E0658 (#54727)。
    if !attr.is_empty() {
        let path_lit: LitStr = syn::parse2(attr).map_err(|err| {
            syn::Error::new(
                err.span(),
                "`#[ecsui::module(...)]` expects a relative `.mirx` path string literal",
            )
        })?;
        if let Some((_, items)) = &item_mod.content
            && !items.is_empty()
        {
            return Err(syn::Error::new_spanned(
                &item_mod,
                "`#[ecsui::module(\"path.mirx\")]` requires an empty module body `mod name {}`",
            ));
        }
        let vis = &item_mod.vis;
        let ident = &item_mod.ident;
        let attrs = &item_mod.attrs;
        return Ok(quote! {
            #(#attrs)*
            #vis mod #ident {
                pub const MODULE_NAME: &str = #name_str;
                pub const MIRX_PATH: &str = #path_lit;
                pub const SCHEMA_ABI_FINGERPRINT: u64 = #abi_fp;
                pub const BYTES: &'static [u8] =
                    ::core::include_bytes!(::core::concat!(::core::env!("CARGO_MANIFEST_DIR"), "/", #path_lit));
            }
        });
    }

    // 形式 A：`#[ecsui::module] mod foo;` 或 `#[ecsui::module] mod foo { ... }`
    // 使用 Rust 内置的 `file!()`，而不是在过程宏内读盘，
    // 以保留 Cargo 增量编译能力。
    if let Some((_, items)) = &mut item_mod.content {
        let meta_items: syn::File = syn::parse_quote! {
            #[doc(hidden)]
            pub const __ECSUI_MODULE_NAME: &str = #name_str;
            #[doc(hidden)]
            pub const __ECSUI_MODULE_SOURCE_FILE: &str = ::core::file!();
            #[doc(hidden)]
            pub const __ECSUI_SCHEMA_ABI: u64 = #abi_fp;
        };
        items.extend(meta_items.items);
        Ok(quote! { #item_mod })
    } else {
        Ok(quote! { #item_mod })
    }
}

/// 展开 `#[ecsui::resource]` 属性宏。
///
/// 结构体生成导出元数据常量，固有 `impl` 校验并移除方法上的 `#[export]` 属性。
///
/// # 参数
/// - `attr`: 属性参数词法流
/// - `item`: 被标注的项
///
/// # 返回值
/// 展开后的词法流
///
/// # 错误
/// 属性参数不是 `export`、被标注项不是结构体或固有 `impl`，
/// 或字段/方法上的 `#[export]` 形式非法时返回错误
pub(crate) fn expand_resource(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let mut exported = false;
    if !attr.is_empty() {
        let metas = Punctuated::<Meta, syn::Token![,]>::parse_terminated.parse2(attr)?;
        for meta in metas {
            if matches!(&meta, Meta::Path(path) if path.is_ident("export")) {
                exported = true;
            } else {
                return Err(syn::Error::new_spanned(
                    meta,
                    "`#[ecsui::resource]` only accepts bare `export`",
                ));
            }
        }
    }

    match syn::parse2::<Item>(item)? {
        Item::Struct(mut item_struct) => {
            let mut exported_fields: Vec<String> = Vec::new();
            for field in &mut item_struct.fields {
                let skipped = validate_and_check_export_skip(&field.attrs)?;
                field.attrs.retain(|a| !a.path().is_ident("export"));
                if !skipped && let Some(ident) = &field.ident {
                    exported_fields.push(ident.to_string());
                }
            }
            let ident = &item_struct.ident;
            let name_str = ident.to_string();
            let (impl_generics, ty_generics, where_clause) = item_struct.generics.split_for_impl();
            let field_lits = exported_fields.iter();
            Ok(quote! {
                #item_struct

                impl #impl_generics #ident #ty_generics #where_clause {
                    #[doc(hidden)]
                    pub const __ECSUI_EXPORTED_RESOURCE: bool = #exported;
                    #[doc(hidden)]
                    pub const __ECSUI_EXPORT_NAME: &'static str = #name_str;
                    #[doc(hidden)]
                    pub const __ECSUI_EXPORTED_FIELDS: &'static [&'static str] = &[#(#field_lits),*];
                }
            })
        }
        Item::Impl(mut item_impl) => {
            for impl_item in &mut item_impl.items {
                if let syn::ImplItem::Fn(method) = impl_item {
                    validate_method_export_attrs(&method.attrs)?;
                    method.attrs.retain(|a| !a.path().is_ident("export"));
                }
            }
            Ok(quote! { #item_impl })
        }
        other => Err(syn::Error::new(
            other.span(),
            "`#[ecsui::resource]` requires a struct or inherent impl",
        )),
    }
}

/// 校验字段上的 `#[export(...)]` 属性并判断是否跳过导出。
///
/// # 参数
/// - `attrs`: 字段属性切片
///
/// # 返回值
/// 存在 `#[export(skip)]` 时返回 `true`
///
/// # 错误
/// `#[export]` 使用除 `skip` 之外的形式时返回错误
fn validate_and_check_export_skip(attrs: &[Attribute]) -> syn::Result<bool> {
    let mut skipped = false;
    for attr in attrs {
        if !attr.path().is_ident("export") {
            continue;
        }
        match &attr.meta {
            Meta::List(list) if list.tokens.to_string().trim() == "skip" => {
                skipped = true;
            }
            _ => {
                return Err(syn::Error::new_spanned(
                    attr,
                    "field-level `#[export(...)]` only supports `#[export(skip)]`",
                ));
            }
        }
    }
    Ok(skipped)
}

/// 校验方法上的 `#[export]` 属性形式。
///
/// # 参数
/// - `attrs`: 方法属性切片
///
/// # 返回值
/// 所有 `#[export]` 均为裸属性或 `skip` 时返回 `Ok(())`
///
/// # 错误
/// `#[export]` 带其他参数时返回错误
fn validate_method_export_attrs(attrs: &[Attribute]) -> syn::Result<()> {
    for attr in attrs {
        if !attr.path().is_ident("export") {
            continue;
        }
        match &attr.meta {
            Meta::Path(_) => {}
            Meta::List(list) if list.tokens.to_string().trim() == "skip" => {}
            _ => {
                return Err(syn::Error::new_spanned(
                    attr,
                    "method-level `#[export]` only supports `#[export]` or `#[export(skip)]`",
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证内嵌模块宏接受空内联模块体并生成模块名、路径与字节常量。
    #[test]
    fn ecsx_embedded_module_accepts_empty_inline_block_on_stable() {
        let out = expand_module(
            quote!("assets/watch_face.mirx"),
            quote!(
                pub mod watch_face {}
            ),
        )
        .expect("expand empty inline module");
        let rendered = out.to_string();
        assert!(rendered.contains("MODULE_NAME"));
        assert!(rendered.contains("\"watch_face\""));
        assert!(rendered.contains("MIRX_PATH"));
        assert!(rendered.contains("\"assets/watch_face.mirx\""));
        assert!(rendered.contains("include_bytes"));
    }

    /// 验证带路径参数的内嵌模块宏拒绝非空模块体。
    #[test]
    fn ecsx_embedded_module_rejects_non_empty_body() {
        let err = expand_module(
            quote!("assets/watch_face.mirx"),
            quote!(
                pub mod watch_face {
                    pub fn extra() {}
                }
            ),
        )
        .expect_err("non-empty body must be rejected");
        assert!(err.to_string().contains("empty module body"));
    }
}
