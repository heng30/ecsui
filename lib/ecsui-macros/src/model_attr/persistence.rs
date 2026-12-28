use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{
    Attribute, Generics, ItemStruct, LitStr, Meta, Type, ext::IdentExt, parse_quote,
    punctuated::Punctuated,
};

use crate::function_attrs::cfg_attrs;

pub(super) struct Options {
    key: Option<LitStr>,
}

#[cfg(test)]
mod tests;

impl Options {
    /// 解析 `persistence` 属性参数。
    ///
    /// # 参数
    /// - `meta`: `persistence` 属性元数据
    ///
    /// # 返回值
    /// 解析成功时返回包含可选键名的 `Options`
    ///
    /// # 错误
    /// 参数形式非法、`key` 重复或不是非空字符串字面量时返回错误
    pub fn parse(meta: Meta) -> syn::Result<Self> {
        let mut options = Self { key: None };
        match meta {
            Meta::Path(_) => {}
            Meta::List(list) => {
                for entry in
                    list.parse_args_with(Punctuated::<Meta, syn::Token![,]>::parse_terminated)?
                {
                    match entry {
                        Meta::NameValue(value) if value.path.is_ident("key") => {
                            if options.key.is_some() {
                                return Err(syn::Error::new_spanned(
                                    value,
                                    "duplicate persistence key",
                                ));
                            }
                            let syn::Expr::Lit(syn::ExprLit {
                                lit: syn::Lit::Str(key),
                                ..
                            }) = value.value
                            else {
                                return Err(syn::Error::new_spanned(
                                    value,
                                    "persistence key must be a string literal",
                                ));
                            };
                            if key.value().is_empty() {
                                return Err(syn::Error::new_spanned(
                                    key,
                                    "persistence key cannot be empty",
                                ));
                            }
                            options.key = Some(key);
                        }
                        other => {
                            return Err(syn::Error::new_spanned(other, "expected key = \"...\""));
                        }
                    }
                }
            }
            other => {
                return Err(syn::Error::new_spanned(
                    other,
                    "expected persistence or persistence(key = \"...\")",
                ));
            }
        }
        Ok(options)
    }
}

pub(super) struct Field {
    name: syn::Ident,
    stored_name: String,
    ty: Type,
    attrs: Vec<Attribute>,
}

/// 收集被 `#[persist]` 标注的结构体字段。
///
/// 若未启用持久化选项却出现 `#[persist]` 则报错，并移除该属性。
///
/// # 参数
/// - `item`: 结构体定义，匹配的属性会被原地移除
/// - `enabled`: 是否声明了 `#[model(persistence)]`
///
/// # 返回值
/// 按存储名排序的持久化字段列表
///
/// # 错误
/// 未启用持久化、重复标注、属性带参数或字段没有名称时返回错误
pub(super) fn take_fields(item: &mut ItemStruct, enabled: bool) -> syn::Result<Vec<Field>> {
    let mut fields = Vec::new();
    for field in &mut item.fields {
        let mut found = false;
        for attr in field
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("persist"))
        {
            if !enabled {
                return Err(syn::Error::new_spanned(
                    attr,
                    "#[persist] requires #[model(persistence)]",
                ));
            }
            if found {
                return Err(syn::Error::new_spanned(attr, "duplicate #[persist] marker"));
            }
            if !matches!(attr.meta, Meta::Path(_)) {
                return Err(syn::Error::new_spanned(
                    attr,
                    "#[persist] takes no arguments",
                ));
            }
            found = true;
        }
        if !found {
            continue;
        }
        let Some(name) = field.ident.clone() else {
            return Err(syn::Error::new_spanned(
                field,
                "#[persist] requires a named field",
            ));
        };
        field.attrs.retain(|attr| !attr.path().is_ident("persist"));
        fields.push(Field {
            stored_name: name.unraw().to_string(),
            name,
            ty: field.ty.clone(),
            attrs: cfg_attrs(&field.attrs),
        });
    }
    fields.sort_by(|a, b| a.stored_name.cmp(&b.stored_name));
    Ok(fields)
}

/// 生成 `PersistModel` 与 `PersistValue` 的实现及持久化准备结构体。
///
/// # 参数
/// - `item`: 结构体定义
/// - `generics`: 结构体泛型声明
/// - `fields`: 持久化字段列表
/// - `options`: 持久化选项
///
/// # 返回值
/// 持久化相关实现与结构体定义的词法流
pub(super) fn expand(
    item: &ItemStruct,
    generics: &Generics,
    fields: &[Field],
    options: &Options,
) -> TokenStream {
    let name = &item.ident;
    let visibility = &item.vis;
    let owned = format_ident!("{}Owned", name);
    let prepared = format_ident!("{}PersistencePrepared", name);
    let (declaration_params, declaration_args, declaration_bounds) = generics.split_for_impl();
    let mut marker = format_ident!("__ecsui_marker");
    while fields.iter().any(|field| marker == field.stored_name) {
        marker = format_ident!("{}_", marker);
    }
    let mut generics = generics.clone();
    for field in fields
        .iter()
        .filter(|field| !super::may_be_cfg_removed(&field.attrs))
    {
        let ty = &field.ty;
        generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(#ty: ::ecsui::core::persistence::value::PersistValue));
    }
    let (params, args, bounds) = generics.split_for_impl();
    let fields_schema = fields.iter().map(
        |Field {
             stored_name,
             ty,
             attrs,
             ..
         }| {
            quote! {
                #(#attrs)* ::ecsui::core::persistence::archive::Field {
                    name: #stored_name,
                    schema: &<#ty as ::ecsui::core::persistence::value::PersistValue>::SCHEMA,
                },
            }
        },
    );
    let patch_fields = fields.iter().map(|Field { name, ty, attrs, .. }| quote! {
        #(#attrs)* #name: ::core::option::Option<<#ty as ::ecsui::core::persistence::value::PersistValue>::Prepared>,
    });
    let encode = fields.iter().map(|Field { name, attrs, .. }| quote! {
        #(#attrs)* __writer.sized(|__writer| ::ecsui::core::persistence::value::PersistValue::encode(&self.#name, __writer))?;
    });
    let prepare = fields.iter().map(|Field { name, stored_name, attrs, .. }| quote! {
        #(#attrs)* #name: ::ecsui::core::persistence::value::prepare_field(&self.#name, __value, #stored_name)?,
    });
    let apply = fields.iter().map(|Field { name, attrs, .. }| {
        quote! {
            #(#attrs)* if let ::core::option::Option::Some(__field) = __prepared.#name {
                ::ecsui::core::persistence::value::PersistValue::apply(&mut self.#name, __field);
            }
        }
    });
    let key = options.key.as_ref().map_or_else(
        || quote!(::core::option::Option::None),
        |key| quote!(::core::option::Option::Some(#key)),
    );
    quote! {
        impl #declaration_params ::ecsui::core::model::PersistModel for #name #declaration_args #declaration_bounds {
            const KEY: ::core::option::Option<&'static str> = #key;
        }
        ::ecsui::__ecsui_persistence! {
            #[doc(hidden)]
            #visibility struct #prepared #generics #bounds {
                #(#patch_fields)*
                #marker: ::core::marker::PhantomData<fn() -> #name #args>,
            }

            impl #params ::ecsui::core::persistence::value::PersistValue for #name #args #bounds {
                const SCHEMA: ::ecsui::core::persistence::archive::Schema = ::ecsui::core::persistence::archive::Schema::Record(&[#(#fields_schema)*]);
                type Prepared = #prepared #args;
                fn encode(&self, __writer: &mut ::ecsui::core::persistence::archive::Writer<'_>) -> ::core::result::Result<(), ::ecsui::core::persistence::PersistenceError> {
                    #(#encode)*
                    Ok(())
                }
                fn prepare(&self, __value: ::ecsui::core::persistence::archive::Value<'_>) -> ::core::result::Result<Self::Prepared, ::ecsui::core::persistence::PersistenceError> {
                    if !__value.matches(&<Self as ::ecsui::core::persistence::value::PersistValue>::SCHEMA) { return Err(::ecsui::core::persistence::PersistenceError::InvalidArchive); }
                    Ok(#prepared { #(#prepare)* #marker: ::core::marker::PhantomData })
                }
                fn apply(&mut self, __prepared: Self::Prepared) { #(#apply)* }
            }

            impl #params ::ecsui::core::persistence::value::PersistValue for #owned #args #bounds {
                const SCHEMA: ::ecsui::core::persistence::archive::Schema = <#name #args as ::ecsui::core::persistence::value::PersistValue>::SCHEMA;
                type Prepared = <#name #args as ::ecsui::core::persistence::value::PersistValue>::Prepared;
                fn encode(&self, __writer: &mut ::ecsui::core::persistence::archive::Writer<'_>) -> ::core::result::Result<(), ::ecsui::core::persistence::PersistenceError> {
                    ::ecsui::core::model::OwnedModel::read(self, |__value| ::ecsui::core::persistence::value::PersistValue::encode(__value, __writer))
                }
                fn prepare(&self, __value: ::ecsui::core::persistence::archive::Value<'_>) -> ::core::result::Result<Self::Prepared, ::ecsui::core::persistence::PersistenceError> {
                    ::ecsui::core::model::OwnedModel::read(self, |__current| ::ecsui::core::persistence::value::PersistValue::prepare(__current, __value))
                }
                fn apply(&mut self, __prepared: Self::Prepared) {
                    ::ecsui::core::model::OwnedModel::storage_mut(self).apply_persisted(__prepared);
                }
            }
        }
    }
}
