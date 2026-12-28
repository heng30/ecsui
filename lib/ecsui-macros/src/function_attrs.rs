//! 回调函数体、声明与条件项的属性路由。
use syn::{Attribute, Meta, Token};

/// 从属性列表中提取决定项存在性的 `cfg` / `cfg_attr` 条件属性。
///
/// # 参数
/// - `attrs`: 待筛选的属性切片
///
/// # 返回值
/// 返回只保留 `cfg` 与带嵌套条件的 `cfg_attr` 的属性列表；不含嵌套条件的 `cfg_attr` 会被丢弃。
pub(crate) fn cfg_attrs(attrs: &[Attribute]) -> Vec<Attribute> {
    /// 递归提取元项中影响项存在性的 `cfg` / `cfg_attr` 部分。
    ///
    /// # 参数
    /// - `meta`: 待检查的元项
    ///
    /// # 返回值
    /// 元项为 `cfg` 时返回规范化的 `Some`；为 `cfg_attr` 且嵌套项中至少含一个条件属性时返回包裹后的 `Some`，否则返回 `None`；嵌套项无法解析时回退为保留原元项。
    fn presence_meta(meta: &Meta) -> Option<Meta> {
        if meta.path().is_ident("cfg") {
            return Some(meta.clone());
        }
        if !meta.path().is_ident("cfg_attr") {
            return None;
        }
        let Meta::List(list) = meta else {
            return Some(meta.clone());
        };
        let Ok(nested) =
            list.parse_args_with(syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated)
        else {
            return Some(meta.clone());
        };
        let mut nested = nested.into_iter();
        let Some(condition) = nested.next() else {
            return Some(meta.clone());
        };
        let presence: Vec<_> = nested.filter_map(|meta| presence_meta(&meta)).collect();
        if presence.is_empty() {
            None
        } else {
            Some(syn::parse_quote!(cfg_attr(#condition, #(#presence),*)))
        }
    }

    attrs
        .iter()
        .filter_map(|attr| presence_meta(&attr.meta))
        .map(|meta| syn::parse_quote!(#[#meta]))
        .collect()
}

pub(crate) struct FunctionAttributes {
    pub(crate) helper: Vec<Attribute>,
    pub(crate) declaration: Vec<Attribute>,
    pub(crate) conditional: Vec<Attribute>,
}

/// 把回调函数的属性拆分为辅助函数、声明与条件三类去向。
///
/// # 参数
/// - `attributes`: 原函数的属性列表
/// - `context`: 出错信息中使用的回调类别名称，如 `"event callbacks"`
///
/// # 返回值
/// 返回 `FunctionAttributes`：`helper` 进入辅助函数，`declaration` 进入公开声明，`conditional` 进入条件属性展开。
///
/// # 错误
/// `cfg_attr` 缺少条件或至少一个属性、出现嵌套 `cfg_attr`，或嵌套元项解析失败时返回 `syn::Error`。
pub(crate) fn classify_function_attributes(
    attributes: Vec<Attribute>,
    context: &str,
) -> syn::Result<FunctionAttributes> {
    let mut helper = Vec::new();
    let mut declaration = Vec::new();
    let mut conditional = Vec::new();
    for attribute in attributes {
        if attribute.path().is_ident("cfg") {
            helper.push(attribute.clone());
            conditional.push(attribute);
        } else if attribute.path().is_ident("cfg_attr") {
            let nested = attribute.parse_args_with(
                syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated,
            )?;
            let mut nested = nested.into_iter();
            let Some(condition) = nested.next() else {
                return Err(syn::Error::new_spanned(
                    attribute,
                    "`cfg_attr` requires a condition and at least one attribute",
                ));
            };
            let nested = nested.collect::<Vec<_>>();
            if nested.is_empty() {
                return Err(syn::Error::new_spanned(
                    attribute,
                    "`cfg_attr` requires at least one conditional attribute",
                ));
            }
            let mut helper_nested = Vec::new();
            let mut declaration_nested = Vec::new();
            let mut conditional_nested = Vec::new();
            for meta in nested {
                if meta.path().is_ident("cfg_attr") {
                    return Err(syn::Error::new_spanned(
                        meta,
                        format!("nested `cfg_attr` is not supported on {context}"),
                    ));
                }
                if meta.path().is_ident("cfg") {
                    helper_nested.push(meta.clone());
                    conditional_nested.push(meta);
                } else if meta.path().is_ident("doc") || meta.path().is_ident("deprecated") {
                    declaration_nested.push(meta);
                } else {
                    helper_nested.push(meta);
                }
            }
            if !helper_nested.is_empty() {
                helper.push(syn::parse_quote!(
                    #[cfg_attr(#condition, #(#helper_nested),*)]
                ));
            }
            if !declaration_nested.is_empty() {
                declaration.push(syn::parse_quote!(
                    #[cfg_attr(#condition, #(#declaration_nested),*)]
                ));
            }
            if !conditional_nested.is_empty() {
                conditional.push(syn::parse_quote!(
                    #[cfg_attr(#condition, #(#conditional_nested),*)]
                ));
            }
        } else if attribute.path().is_ident("doc") || attribute.path().is_ident("deprecated") {
            declaration.push(attribute);
        } else {
            helper.push(attribute);
        }
    }
    Ok(FunctionAttributes {
        helper,
        declaration,
        conditional,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use quote::quote;

    /// 验证 `cfg`、`doc`、`inline` 以及嵌套 `cfg_attr` 会被拆分到正确的目标分类。
    #[test]
    fn separates_body_declaration_and_conditional_attributes() {
        let function: syn::ItemFn = syn::parse_quote! {
            #[cfg(all())]
            #[doc = "A callback."]
            #[inline]
            #[cfg_attr(all(), cfg(any()), doc = "Conditional docs.", inline)]
            fn callback() {}
        };
        let FunctionAttributes {
            helper,
            declaration,
            conditional,
        } = classify_function_attributes(function.attrs, "callbacks").unwrap();
        assert_eq!(
            quote!(#(#helper)*).to_string(),
            quote!(
                #[cfg(all())]
                #[inline]
                #[cfg_attr(all(), cfg(any()), inline)]
            )
            .to_string()
        );
        assert_eq!(
            quote!(#(#declaration)*).to_string(),
            quote!(
                #[doc = "A callback."]
                #[cfg_attr(all(), doc = "Conditional docs.")]
            )
            .to_string()
        );
        assert_eq!(
            quote!(#(#conditional)*).to_string(),
            quote!(
                #[cfg(all())]
                #[cfg_attr(all(), cfg(any()))]
            )
            .to_string()
        );
    }

    /// 验证各回调类别都会拒绝空 `cfg_attr`、缺少属性或嵌套 `cfg_attr` 的写法。
    #[test]
    fn rejects_invalid_conditional_attributes_in_every_callback_lane() {
        for context in [
            "systems",
            "event callbacks",
            "timers",
            "views",
            "animations",
        ] {
            for function in [
                syn::parse_quote!(
                    #[cfg_attr()]
                    fn callback() {}
                ),
                syn::parse_quote!(
                    #[cfg_attr(all())]
                    fn callback() {}
                ),
                syn::parse_quote!(
                    #[cfg_attr(all(), cfg_attr(all(), inline))]
                    fn callback() {}
                ),
            ] {
                let function: syn::ItemFn = function;
                assert!(classify_function_attributes(function.attrs, context).is_err());
            }
        }
    }
}
