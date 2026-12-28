use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Attribute, Generics, ItemStruct, Type, parse_quote};

use super::accessor_attrs;
use crate::function_attrs::cfg_attrs;

pub(super) struct OwnedField {
    index: usize,
    pub name: syn::Ident,
    pub ty: Type,
    pub visibility: syn::Visibility,
    pub attrs: Vec<Attribute>,
    pub cfg_attrs: Vec<Attribute>,
}

mod keyword {
    syn::custom_keyword!(owned);
}

struct OwnedRole(Type);

impl syn::parse::Parse for OwnedRole {
    /// 解析 `owned` 关键字及其后的目标类型。
    ///
    /// # 参数
    /// - `input`: 待解析的词法流
    ///
    /// # 返回值
    /// 成功时返回包裹目标类型的 `OwnedRole`
    ///
    /// # 错误
    /// 首个标识符不是 `owned` 或后续类型解析失败时返回错误
    fn parse(input: syn::parse::ParseStream<'_>) -> syn::Result<Self> {
        input.parse::<keyword::owned>()?;
        Ok(Self(input.parse()?))
    }
}

/// 找出 `model!(owned T)` 字段并将其类型下沉为拥有型类型。
///
/// 同时校验字段合法性并收集访问器属性与条件编译属性。
///
/// # 参数
/// - `item`: 结构体定义，字段类型会被原地改写
///
/// # 返回值
/// 按字段顺序收集到的拥有型字段描述
///
/// # 错误
/// 拥有型字段为元组字段、被 `#[observe]` 标注，或宏参数非法时返回错误
pub(super) fn lower_fields(item: &mut ItemStruct) -> syn::Result<Vec<OwnedField>> {
    let mut fields = Vec::new();
    for field in &mut item.fields {
        let Type::Macro(role) = &field.ty else {
            continue;
        };
        if !role
            .mac
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "model")
        {
            continue;
        }
        let OwnedRole(ty) = syn::parse2(role.mac.tokens.clone())?;
        let Some(name) = field.ident.clone() else {
            return Err(syn::Error::new_spanned(
                field,
                "owned model fields require a name",
            ));
        };
        if field
            .attrs
            .iter()
            .any(|attr| attr.path().is_ident("observe"))
        {
            return Err(syn::Error::new_spanned(
                field,
                "observe the owned model's values or derived methods",
            ));
        }
        let conditional = cfg_attrs(&field.attrs);
        field.ty = parse_quote!(<#ty as ::ecsui::core::model::Model>::Owned);
        fields.push(OwnedField {
            index: fields.len(),
            name,
            ty,
            visibility: field.vis.clone(),
            attrs: accessor_attrs(&field.attrs),
            cfg_attrs: conditional,
        });
    }
    Ok(fields)
}

/// 推导拥有型子模型集合的类型名称。
///
/// # 参数
/// - `item`: 原结构体定义
/// - `fields`: 拥有型字段列表
///
/// # 返回值
/// 无拥有型字段时为 `()`，否则为 `<结构体名>Children<泛型参数>`
pub(super) fn children_type(item: &ItemStruct, fields: &[OwnedField]) -> TokenStream {
    if fields.is_empty() {
        return quote!(());
    }
    let name = format_ident!("{}Children", item.ident);
    let (_, args, _) = item.generics.split_for_impl();
    quote!(#name #args)
}

/// 为指定字段生成子模型路径类型的标识符。
///
/// # 参数
/// - `parent`: 父结构体标识符
/// - `index`: 字段在拥有型字段列表中的序号
///
/// # 返回值
/// `<父结构体名>ModelField<序号>` 形式的标识符
fn field_type(parent: &syn::Ident, index: usize) -> syn::Ident {
    format_ident!("{}ModelField{}", parent, index)
}

/// 生成拥有型包装、子模型元数据与子模型访问器代码。
///
/// # 参数
/// - `item`: 结构体定义
/// - `fields`: 拥有型字段列表
/// - `model_generics`: `Model` 实现使用的泛型声明
///
/// # 返回值
/// 拥有型包装、子模型元数据及相关 trait 实现的词法流
pub(super) fn expand(
    item: &ItemStruct,
    fields: &[OwnedField],
    model_generics: &Generics,
) -> TokenStream {
    let name = &item.ident;
    let owned = format_ident!("{}Owned", name);
    let handle = format_ident!("{}Handle", name);
    let visibility = &item.vis;
    let (params, args, bounds) = model_generics.split_for_impl();
    let raw = quote!(#name #args);
    let shared_getters = fields.iter().map(|field| {
        let name = &field.name;
        let ty = &field.ty;
        let visibility = &field.visibility;
        let attrs = &field.attrs;
        let path = field_type(&item.ident, field.index);
        quote! {
            #(#attrs)*
            #visibility fn #name(&self) -> <#ty as ::ecsui::core::model::Model>::Handle {
                ::ecsui::core::model::ModelHandle::child::<#path #args>(self)
            }
        }
    });
    let wrappers = quote! {
        #[doc(hidden)]
        #visibility struct #owned #model_generics #bounds {
            __ecsui_storage: ::ecsui::core::model::OwnedStorage<#raw>,
        }

        impl #params ::core::convert::From<#raw> for #owned #args #bounds {
            fn from(value: #raw) -> Self {
                Self { __ecsui_storage: ::ecsui::core::model::OwnedStorage::new(value) }
            }
        }

        impl #params ::ecsui::core::model::OwnedModel for #owned #args #bounds {
            type Data = #raw;
            fn storage(&self) -> &::ecsui::core::model::OwnedStorage<#raw> { &self.__ecsui_storage }
            fn storage_mut(&mut self) -> &mut ::ecsui::core::model::OwnedStorage<#raw> { &mut self.__ecsui_storage }
            fn into_data(self) -> #raw { self.__ecsui_storage.into_data() }
        }

        impl #params #handle #args #bounds { #(#shared_getters)* }
    };
    if fields.is_empty() {
        return wrappers;
    }
    let children = format_ident!("{}Children", name);
    let metadata_fields = fields.iter().map(|field| {
        let field_name = &field.name;
        let ty = &field.ty;
        let attrs = &field.cfg_attrs;
        quote!(#(#attrs)* #field_name: ::ecsui::core::model::ChildNode<#ty>,)
    });
    let registrations = fields.iter().map(|field| {
        let field_name = &field.name;
        let path = field_type(name, field.index);
        let attrs = &field.cfg_attrs;
        quote! {
            #(#attrs)* #field_name: ::ecsui::core::model::ChildNode::new::<__EcsuiRoot, ::ecsui::core::model::ModelPathThen<__EcsuiPath, #path #args>>(__root, __owner, ::ecsui::core::model::ModelPathThen::new(__path), __value.as_deref_mut().map(|__value| ::ecsui::core::model::OwnedModel::storage_mut(&mut __value.#field_name))),
        }
    });
    let begins = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote! {
            #(#attrs)* self.#name.begin(::ecsui::core::model::OwnedModel::storage(&__value.#name));
        }
    });
    let activation_checks = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote! {
            #(#attrs)*
            if !self.#name.can_activate(::ecsui::core::model::OwnedModel::storage(&__value.#name), __owner) { return false; }
        }
    });
    let writable_checks = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote! { #(#attrs)* if !self.#name.is_writable() { return false; } }
    });
    let shape_checks = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote! {
            #(#attrs)*
            if !::ecsui::core::model::OwnedModel::read(&__value.#name, |__child| self.#name.accepts(__child)) { return false; }
        }
    });
    let activations = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote! {
            #(#attrs)* self.#name.activate_prepared(::ecsui::core::model::OwnedModel::storage_mut(&mut __value.#name), __owner);
        }
    });
    let rebind_checks = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote! {
            #(#attrs)*
            if !::ecsui::core::model::OwnedModel::read(&__value.#name, |__child| self.#name.can_rebind(__child, __owner)) { return false; }
        }
    });
    let extracts = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote! {
            #(#attrs)* self.#name.extract(::ecsui::core::model::OwnedModel::storage_mut(&mut __value.#name));
        }
    });
    let finishes = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote!(#(#attrs)* self.#name.finish(::ecsui::core::model::OwnedModel::storage_mut(&mut __value.#name), __reset);)
    });
    let afters = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote!(#(#attrs)* self.#name.capture_after(::ecsui::core::model::OwnedModel::storage(&__value.#name));)
    });
    let publications = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote!(#(#attrs)* self.#name.publish();)
    });
    let deliveries = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote!(#(#attrs)* self.#name.deliver();)
    });
    let discards = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote!(#(#attrs)* self.#name.discard();)
    });
    let retirements = fields.iter().map(|field| {
        let name = &field.name;
        let attrs = &field.cfg_attrs;
        quote!(#(#attrs)* self.#name.retire();)
    });
    let paths = fields.iter().map(|field| {
        let field_name = &field.name;
        let ty = &field.ty;
        let path = field_type(name, field.index);
        let attrs = &field.cfg_attrs;
        quote! {
            #(#attrs)*
            struct #path #model_generics #bounds { __ecsui_marker: ::core::marker::PhantomData<fn() -> #raw> }
            #(#attrs)*
            impl #params ::ecsui::core::model::ModelChildField<#raw> for #path #args #bounds {
                type Child = #ty;
                fn storage(value: &#raw) -> &::ecsui::core::model::OwnedStorage<#ty> {
                    ::ecsui::core::model::OwnedModel::storage(&value.#field_name)
                }
                fn storage_mut(value: &mut #raw) -> &mut ::ecsui::core::model::OwnedStorage<#ty> {
                    ::ecsui::core::model::OwnedModel::storage_mut(&mut value.#field_name)
                }
                fn node(metadata: &::ecsui::core::model::ModelMetadata<#raw>) -> &::ecsui::core::model::ChildNode<#ty> {
                    &metadata.children().#field_name
                }
            }
        }
    });
    quote! {
        #wrappers
        #[doc(hidden)]
        #visibility struct #children #model_generics #bounds { #(#metadata_fields)* __ecsui_marker: ::core::marker::PhantomData<fn() -> #raw> }
        #(#paths)*
        impl #params ::ecsui::core::model::ModelChildren<#raw> for #children #args #bounds {
            fn register<__EcsuiRoot, __EcsuiPath>(__root: &::ecsui::__macro_support::__Weak<::ecsui::core::model::ModelRoot<__EcsuiRoot>>, __owner: ::ecsui::core::model::BindingOwner, __path: __EcsuiPath, __value: &mut ::core::option::Option<&mut #raw>) -> Self
            where __EcsuiRoot: ::ecsui::core::model::Model, __EcsuiPath: ::ecsui::core::model::ModelPath<__EcsuiRoot, Target = #raw> {
                Self { #(#registrations)* __ecsui_marker: ::core::marker::PhantomData }
            }
            fn begin(&self, __value: &#raw) { #(#begins)* }
            fn is_writable(&self) -> bool { #(#writable_checks)* true }
            fn accepts(&self, __value: &#raw) -> bool { #(#shape_checks)* true }
            fn can_rebind(&self, __value: &#raw, __owner: ::ecsui::core::model::BindingOwner) -> bool { #(#rebind_checks)* true }
            fn can_activate(&self, __value: &#raw, __owner: ::ecsui::core::model::BindingOwner) -> bool { #(#activation_checks)* true }
            fn activate(&self, __value: &mut #raw, __owner: ::ecsui::core::model::BindingOwner) { #(#activations)* }
            fn extract(&self, __value: &mut #raw) { #(#extracts)* }
            fn finish(&self, __value: &mut #raw, __reset: bool) { #(#finishes)* }
            fn capture_after(&self, __value: &#raw) { #(#afters)* }
            fn publish(&self) { #(#publications)* }
            fn deliver(&self) { #(#deliveries)* }
            fn discard(&self) { #(#discards)* }
            fn retire(&self) { #(#retirements)* }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::lower_fields;
    use quote::quote;
    use syn::{ItemStruct, parse_quote};

    /// 验证元组形式的拥有型字段与被 `#[observe]` 标注的拥有型字段都会报错。
    #[test]
    fn owned_fields_require_named_slots_and_observe_their_own_values() {
        for mut item in [
            parse_quote!(
                struct Tuple(model!(owned Child));
            ),
            parse_quote!(
                struct Parent {
                    #[observe]
                    child: model!(owned Child),
                }
            ),
        ] {
            assert!(lower_fields(&mut item).is_err());
        }
    }

    /// 验证下沉字段时保留作者写的 `where` 约束，且不把未定义子类型暴露进约束。
    #[test]
    fn owned_fields_preserve_authored_bounds_without_exposing_child_types() {
        let mut item: ItemStruct = parse_quote! {
            struct Parent<T> where T: Model {
                child: model!(owned T),
                #[cfg(any())]
                missing: model!(owned NotDefined),
            }
        };
        let fields = lower_fields(&mut item).unwrap();
        assert_eq!(fields.len(), 2);
        let predicates = &item.generics.where_clause.unwrap().predicates;
        assert_eq!(predicates.len(), 1);
        assert!(!quote!(#predicates).to_string().contains("NotDefined"));
        assert!(fields[0].cfg_attrs.is_empty());
        assert_eq!(fields[1].cfg_attrs.len(), 1);
    }
}
