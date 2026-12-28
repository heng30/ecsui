use crate::function_attrs::cfg_attrs;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::{Attribute, FnArg, ImplItem, Item, Type, parse_quote, spanned::Spanned};

mod methods;
mod owned;
mod persistence;

struct ObservedValue {
    name: syn::Ident,
    ty: Type,
    visibility: syn::Visibility,
    attrs: Vec<Attribute>,
    cfg_attrs: Vec<Attribute>,
}

struct EffectExtractor {
    name: syn::Ident,
    event: Type,
    array: Type,
    single: bool,
    cfg_attrs: Vec<Attribute>,
}

/// 判断属性列表中是否存在可能导致该项被条件编译剔除的属性。
///
/// `#[cfg]` 视为必然剔除；`#[cfg_attr]` 递归检查其嵌套属性，无法解析时按可能剔除处理。
///
/// # 参数
/// - `attrs`: 待检查的属性切片
///
/// # 返回值
/// 存在 `cfg` 或可能展开出 `cfg` 的 `cfg_attr` 时返回 `true`
fn may_be_cfg_removed(attrs: &[Attribute]) -> bool {
    /// 判断单个元属性是否会在条件编译下移除所在项。
    ///
    /// # 参数
    /// - `meta`: 待检查的属性元数据
    ///
    /// # 返回值
    /// `cfg` 恒为 `true`；`cfg_attr` 解析失败或任一嵌套属性会移除时返回 `true`，否则 `false`
    fn meta_removes_item(meta: &syn::Meta) -> bool {
        if meta.path().is_ident("cfg") {
            return true;
        }
        if !meta.path().is_ident("cfg_attr") {
            return false;
        }
        let syn::Meta::List(list) = meta else {
            return true;
        };
        list.parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
            .map(|nested| nested.iter().skip(1).any(meta_removes_item))
            .unwrap_or(true)
    }

    attrs.iter().any(|attr| meta_removes_item(&attr.meta))
}

/// 从字段或方法属性中筛选出需要转发到访问器上的属性。
///
/// 仅保留 `cfg`、`cfg_attr`、`doc` 与 `deprecated`。
///
/// # 参数
/// - `attrs`: 原始属性切片
///
/// # 返回值
/// 按原顺序克隆出的属性列表
fn accessor_attrs(attrs: &[Attribute]) -> Vec<Attribute> {
    attrs
        .iter()
        .filter(|attr| {
            attr.path().is_ident("cfg")
                || attr.path().is_ident("cfg_attr")
                || attr.path().is_ident("doc")
                || attr.path().is_ident("deprecated")
        })
        .cloned()
        .collect()
}

/// 递归检查类型中是否包含引用。
///
/// 检查数组、分组、括号、切片、元组元素以及路径泛型参数中的类型。
///
/// # 参数
/// - `ty`: 待检查的类型
///
/// # 返回值
/// 类型中出现引用时返回 `true`
fn returns_reference(ty: &Type) -> bool {
    match ty {
        Type::Reference(_) => true,
        Type::Array(ty) => returns_reference(&ty.elem),
        Type::Group(ty) => returns_reference(&ty.elem),
        Type::Paren(ty) => returns_reference(&ty.elem),
        Type::Slice(ty) => returns_reference(&ty.elem),
        Type::Tuple(ty) => ty.elems.iter().any(returns_reference),
        Type::Path(ty) => ty
            .path
            .segments
            .iter()
            .any(|segment| match &segment.arguments {
                syn::PathArguments::AngleBracketed(args) => args.args.iter().any(|arg| match arg {
                    syn::GenericArgument::Type(ty) => returns_reference(ty),
                    _ => false,
                }),
                _ => false,
            }),
        _ => false,
    }
}

/// syn 3 把 `&mut self` 的 `mut` 放进 `ReceiverKind::Reference`，`mut self` 仍在 `mutability`。
fn receiver_is_mut(receiver: &syn::Receiver) -> bool {
    receiver.mutability.is_some()
        || matches!(receiver.kind, syn::ReceiverKind::Reference(_, _, Some(_)))
}

/// 判断类型是否为规范形式的 `Result<T, E>`。
///
/// 接受裸 `Result`、`core::result::Result` 与 `std::result::Result`，
/// 要求恰有两个类型参数且不带限定自类型。
///
/// # 参数
/// - `ty`: 待判断的类型
///
/// # 返回值
/// 符合规范 `Result` 形式时返回 `true`
fn is_canonical_result(ty: &Type) -> bool {
    let ty = match ty {
        Type::Group(group) => return is_canonical_result(&group.elem),
        Type::Paren(paren) => return is_canonical_result(&paren.elem),
        other => other,
    };
    let Type::Path(path) = ty else {
        return false;
    };
    if path.qself.is_some() {
        return false;
    }
    let segments: Vec<_> = path.path.segments.iter().collect();
    let result = match segments.as_slice() {
        [result] if result.ident == "Result" => *result,
        [root, module, result]
            if (root.ident == "core" || root.ident == "std")
                && module.ident == "result"
                && result.ident == "Result" =>
        {
            *result
        }
        _ => return false,
    };
    let syn::PathArguments::AngleBracketed(arguments) = &result.arguments else {
        return false;
    };
    arguments.args.len() == 2
        && arguments
            .args
            .iter()
            .all(|argument| matches!(argument, syn::GenericArgument::Type(_)))
}

/// 判断函数返回类型是否为规范形式的 `Result<T, E>`。
///
/// # 参数
/// - `output`: 函数签名中的返回类型
///
/// # 返回值
/// 显式返回规范 `Result` 时返回 `true`，无返回类型时返回 `false`
fn returns_canonical_result(output: &syn::ReturnType) -> bool {
    match output {
        syn::ReturnType::Default => false,
        syn::ReturnType::Type(_, ty) => is_canonical_result(ty),
    }
}

struct ModelOptions {
    change: Option<syn::Type>,
    watches: Vec<(syn::Ident, syn::Expr)>,
    persistence: Option<persistence::Options>,
    export: bool,
}

/// 解析 `#[model(...)]` 属性参数为 `ModelOptions`。
///
/// 支持 `export`、`change = Type`、`watch(name = mask)` 与 `persistence(...)`。
///
/// # 参数
/// - `attr`: `#[model(...)]` 括号内的词法流
///
/// # 返回值
/// 解析成功时返回组装好的 `ModelOptions`
///
/// # 错误
/// 参数未知、重复声明、`change` 不是类型路径、`watch` 缺少标识符或名称重复，
/// 以及声明了 `watch` 却缺少 `change` 时返回错误
fn parse_options(attr: TokenStream) -> syn::Result<ModelOptions> {
    let mut options = ModelOptions {
        change: None,
        watches: Vec::new(),
        persistence: None,
        export: false,
    };
    let metas = Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated.parse2(attr)?;
    for meta in metas {
        match meta {
            syn::Meta::Path(path) if path.is_ident("export") => {
                options.export = true;
            }
            meta if meta.path().is_ident("export") => {
                return Err(syn::Error::new_spanned(
                    meta,
                    "`#[model(export)]` does not take arguments",
                ));
            }
            meta if meta.path().is_ident("persistence") => {
                if options.persistence.is_some() {
                    return Err(syn::Error::new_spanned(
                        meta,
                        "duplicate persistence declaration",
                    ));
                }
                options.persistence = Some(persistence::Options::parse(meta)?);
            }
            syn::Meta::NameValue(value) if value.path.is_ident("change") => {
                if options.change.is_some() {
                    return Err(syn::Error::new_spanned(value, "duplicate change type"));
                }
                let syn::Expr::Path(path) = value.value else {
                    return Err(syn::Error::new_spanned(
                        value.value,
                        "change expects a type path",
                    ));
                };
                options.change = Some(parse_quote!(#path));
            }
            syn::Meta::List(list) if list.path.is_ident("watch") => {
                let entries = list
                    .parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)?;
                for entry in entries {
                    let syn::Meta::NameValue(value) = entry else {
                        return Err(syn::Error::new_spanned(
                            entry,
                            "watch expects name = mask entries",
                        ));
                    };
                    let Some(name) = value.path.get_ident() else {
                        return Err(syn::Error::new_spanned(
                            value.path,
                            "watch name must be an identifier",
                        ));
                    };
                    if options.watches.iter().any(|(existing, _)| existing == name) {
                        return Err(syn::Error::new_spanned(name, "duplicate watch name"));
                    }
                    options.watches.push((name.clone(), value.value));
                }
            }
            other => {
                return Err(syn::Error::new_spanned(
                    other,
                    "expected change, watch, or persistence",
                ));
            }
        }
    }
    if options.change.is_none() && !options.watches.is_empty() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "watch requires change = Type",
        ));
    }
    Ok(options)
}

/// 从效果提取方法的返回类型中解析事件类型。
///
/// 要求返回 `Option<Event>` 或 `[Option<Event>; N]`。
///
/// # 参数
/// - `output`: 方法的返回类型
///
/// # 返回值
/// 返回事件类型以及是否为单个 `Option`（而非数组）的标记
///
/// # 错误
/// 返回类型不是 `Option<Event>` 或 `[Option<Event>; N]` 时返回错误
fn effect_item_type(output: &syn::ReturnType) -> syn::Result<(syn::Type, bool)> {
    let syn::ReturnType::Type(_, result) = output else {
        return Err(syn::Error::new_spanned(
            output,
            "#[effects] requires Option<Event> or [Option<Event>; N]",
        ));
    };
    let (element, single) = match &**result {
        syn::Type::Array(array) => (&*array.elem, false),
        element => (element, true),
    };
    let syn::Type::Path(option) = element else {
        return Err(syn::Error::new_spanned(
            element,
            "#[effects] requires Option<Event> or [Option<Event>; N]",
        ));
    };
    let Some(segment) = option.path.segments.last() else {
        return Err(syn::Error::new_spanned(
            option,
            "#[effects] requires Option<Event> or [Option<Event>; N]",
        ));
    };
    if segment.ident != "Option" {
        return Err(syn::Error::new_spanned(
            option,
            "#[effects] requires Option<Event> or [Option<Event>; N]",
        ));
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return Err(syn::Error::new_spanned(option, "expected Option<Event>"));
    };
    let Some(syn::GenericArgument::Type(event)) = args.args.first() else {
        return Err(syn::Error::new_spanned(option, "expected Option<Event>"));
    };
    if args.args.len() != 1 {
        return Err(syn::Error::new_spanned(option, "expected Option<Event>"));
    }
    Ok((event.clone(), single))
}

/// 展开 `#[model]` 属性宏。
///
/// 结构体走字段观测与持久化展开；无参数的固有 `impl` 走方法转发展开。
///
/// # 参数
/// - `attr`: 属性参数词法流
/// - `item`: 被标注的项
///
/// # 返回值
/// 展开后的词法流
///
/// # 错误
/// 被标注项不是结构体或固有 `impl`，或参数与方法标记非法时返回错误
pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    match syn::parse2::<Item>(item)? {
        Item::Struct(item) => expand_struct(item, parse_options(attr)?),
        Item::Impl(item) if attr.is_empty() => expand_impl(item),
        Item::Impl(_) => Err(syn::Error::new_spanned(attr, "model impl takes no options")),
        other => Err(syn::Error::new_spanned(
            other,
            "#[model] requires a struct or inherent impl",
        )),
    }
}

/// 为标注 `#[model]` 的结构体生成句柄、拥有型包装、快照与访问器代码。
///
/// # 参数
/// - `item`: 结构体定义
/// - `options`: `#[model(...)]` 解析出的选项
///
/// # 返回值
/// 包含原结构体与全部生成代码的词法流
///
/// # 错误
/// `#[observe]`、`#[export]` 使用非法、`watch` 与观测字段冲突，
/// 或持久化字段声明非法时返回错误
fn expand_struct(mut item: syn::ItemStruct, options: ModelOptions) -> syn::Result<TokenStream> {
    let owned_fields = owned::lower_fields(&mut item)?;
    let persisted = persistence::take_fields(&mut item, options.persistence.is_some())?;
    let name = &item.ident;
    let handle = format_ident!("{}Handle", name);
    let owned_name = format_ident!("{}Owned", name);
    let snapshot = format_ident!("{}ObservedSnapshot", name);
    let visibility = &item.vis;
    let generics = &item.generics;
    let (impl_generics, type_generics, where_clause) = generics.split_for_impl();
    let export_flag = options.export;
    let mut observed = Vec::new();
    let mut exported_fields: Vec<String> = Vec::new();
    for field in &mut item.fields {
        let mut export_skipped = false;
        for attr in &field.attrs {
            if !attr.path().is_ident("export") {
                continue;
            }
            match &attr.meta {
                syn::Meta::List(list) if list.tokens.to_string().trim() == "skip" => {
                    export_skipped = true;
                }
                _ => {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "field-level `#[export(...)]` only supports `#[export(skip)]`",
                    ));
                }
            }
        }
        field.attrs.retain(|attr| !attr.path().is_ident("export"));
        if !export_skipped && let Some(ident) = &field.ident {
            exported_fields.push(ident.to_string());
        }
        let markers: Vec<_> = field
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("observe"))
            .collect();
        if markers.is_empty() {
            continue;
        }
        if markers.len() > 1 {
            return Err(syn::Error::new_spanned(
                field,
                "duplicate #[observe] marker",
            ));
        }
        if !matches!(markers[0].meta, syn::Meta::Path(_)) {
            return Err(syn::Error::new_spanned(
                markers[0],
                "#[observe] does not take arguments",
            ));
        }
        let Some(field_name) = &field.ident else {
            return Err(syn::Error::new_spanned(
                field,
                "#[observe] requires a named field",
            ));
        };
        field.attrs.retain(|attr| !attr.path().is_ident("observe"));
        observed.push(ObservedValue {
            name: field_name.clone(),
            ty: field.ty.clone(),
            visibility: field.vis.clone(),
            attrs: accessor_attrs(&field.attrs),
            cfg_attrs: cfg_attrs(&field.attrs),
        });
    }
    let observed_names: Vec<_> = observed.iter().map(|value| &value.name).collect();
    for (name, _) in &options.watches {
        let getter = format_ident!("{}_revision", name);
        if observed_names.contains(&&getter) {
            return Err(syn::Error::new_spanned(
                name,
                "watch revision getter conflicts with an observed field",
            ));
        }
    }
    let source_count = observed.len();
    let mut model_generics = generics.clone();
    model_generics
        .make_where_clause()
        .predicates
        .push(parse_quote!(#name #type_generics: 'static));
    model_generics
        .make_where_clause()
        .predicates
        .push(parse_quote!(#name #type_generics: ::ecsui::core::model::ModelMethods));
    for ty in observed
        .iter()
        .filter(|value| !may_be_cfg_removed(&value.cfg_attrs))
        .map(|value| &value.ty)
    {
        model_generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(#ty: Clone + Eq + 'static));
    }
    let (_, _, model_where) = model_generics.split_for_impl();

    let mut snapshot_generics = generics.clone();
    for ty in observed
        .iter()
        .filter(|value| !may_be_cfg_removed(&value.cfg_attrs))
        .map(|value| &value.ty)
    {
        snapshot_generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(#ty: Clone + Eq + 'static));
    }
    let (_, _, snapshot_where) = snapshot_generics.split_for_impl();
    let snapshot_definition = if observed.is_empty() {
        quote!()
    } else {
        let fields = observed.iter().map(|value| {
            let name = &value.name;
            let ty = &value.ty;
            let attrs = &value.cfg_attrs;
            quote!(#(#attrs)* #name: #ty,)
        });
        quote! {
            #visibility struct #snapshot #snapshot_generics #snapshot_where {
                #(#fields)*
                __ecsui_marker: ::core::marker::PhantomData<#name #type_generics>,
            }
        }
    };
    let snapshot_type = if observed.is_empty() {
        quote!(())
    } else {
        quote!(#snapshot #type_generics)
    };
    let snapshot_value = if observed.is_empty() {
        quote!()
    } else {
        let fields = observed.iter().map(|value| {
            let name = &value.name;
            let attrs = &value.cfg_attrs;
            quote!(#(#attrs)* #name: ::core::clone::Clone::clone(&self.#name),)
        });
        quote!(#snapshot {
            #(#fields)*
            __ecsui_marker: ::core::marker::PhantomData,
        })
    };
    let comparisons = observed.iter().enumerate().map(|(index, value)| {
        let index = syn::Index::from(index);
        let name = &value.name;
        let attrs = &value.cfg_attrs;
        quote! {
            #(#attrs)*
            if snapshot.#name != self.#name {
                changes[#index] = true;
                ::core::clone::Clone::clone_from(&mut snapshot.#name, &self.#name);
            }
        }
    });
    let publish = observed.iter().enumerate().map(|(index, value)| {
        let index = syn::Index::from(index);
        let attrs = &value.cfg_attrs;
        quote! {
            #(#attrs)*
            if changes[#index] {
                sources[#index].notify();
            }
        }
    });
    let publish_body = if observed.is_empty() {
        quote!(let _ = (sources, changes);)
    } else {
        quote!(#(#publish)*)
    };
    let accessors = observed.iter().enumerate().map(|(index, value)| {
        let field = &value.name;
        let ty = &value.ty;
        let vis = &value.visibility;
        let attrs = &value.attrs;
        quote! {
            #(#attrs)*
            #vis fn #field(&self) -> #ty {
                ::ecsui::core::model::ModelHandle::read_observed(self, #index, |data| ::core::clone::Clone::clone(&data.#field))
            }
        }
    });
    let owned_accessors = observed.iter().map(|value| {
        let field = &value.name;
        let ty = &value.ty;
        let vis = &value.visibility;
        let attrs = &value.attrs;
        quote! {
            #(#attrs)*
            #vis fn #field(&self) -> #ty {
                ::ecsui::core::model::OwnedModel::read(self, |data| ::core::clone::Clone::clone(&data.#field))
            }
        }
    });
    let subscriptions = observed.iter().enumerate().map(|(index, value)| {
        let subscribe = format_ident!("__ecsui_subscribe_{}", value.name);
        let attrs = &value.cfg_attrs;
        quote! {
            #(#attrs)*
            #[doc(hidden)]
            pub fn #subscribe(
                &self,
                world: &::ecsui::ecs::World,
                entity: ::ecsui::ecs::Entity,
                invalidation: ::ecsui::core::model::ModelInvalidation,
            ) -> ::ecsui::core::model::ModelSubscription {
                ::ecsui::core::model::ModelHandle::subscribe_observed(
                    self,
                    #index,
                    world,
                    entity,
                    invalidation,
                )
            }
        }
    });
    let change_type = options
        .change
        .map_or_else(|| quote!(()), |change| quote!(#change));
    let watch_count = options.watches.len();
    let watch_getters = options
        .watches
        .iter()
        .enumerate()
        .map(|(index, (name, _))| {
            let getter = format_ident!("{}_revision", name);
            quote! {
                #visibility fn #getter(&self) -> u64 {
                    ::ecsui::core::model::ModelHandle::watch_revision(self, #index)
                }
            }
        });
    let watch_subscriptions = options
        .watches
        .iter()
        .enumerate()
        .map(|(index, (name, _))| {
            let subscribe = format_ident!("__ecsui_subscribe_{}_revision", name);
            quote! {
                #[doc(hidden)]
                pub fn #subscribe(
                    &self,
                    world: &::ecsui::ecs::World,
                    entity: ::ecsui::ecs::Entity,
                    invalidation: ::ecsui::core::model::ModelInvalidation,
                ) -> ::ecsui::core::model::ModelSubscription {
                    ::ecsui::core::model::ModelHandle::subscribe_watch(
                        self,
                        #index,
                        world,
                        entity,
                        invalidation,
                    )
                }
            }
        });
    let watch_publish = options
        .watches
        .iter()
        .enumerate()
        .map(|(index, (_, mask))| {
            quote! {
                if change.contains(#mask) {
                    pending[#index] = true;
                }
            }
        });
    let watch_publish_body = if options.watches.is_empty() {
        quote!(let _ = (pending, change);)
    } else {
        quote!(#(#watch_publish)*)
    };

    let owned_definition = owned::expand(&item, &owned_fields, &model_generics);
    let children_type = owned::children_type(&item, &owned_fields);
    let persistence_state = if options.persistence.is_some() {
        quote!(::ecsui::__ecsui_persistence!(state;);)
    } else {
        quote!(
            type Persistence = ();
        )
    };
    let persistence = options
        .persistence
        .as_ref()
        .map(|options| persistence::expand(&item, &model_generics, &persisted, options));

    let allow_dead_code = export_flag.then(|| quote!(#[allow(dead_code)]));
    if export_flag {
        item.attrs.push(syn::parse_quote!(#[allow(dead_code)]));
    }

    Ok(quote! {
        #item

        #snapshot_definition

        #allow_dead_code
        #owned_definition

        #persistence

        #allow_dead_code
        #visibility struct #handle #generics #where_clause {
            access: ::ecsui::core::model::ModelRef<#name #type_generics>,
        }

        impl #impl_generics ::core::clone::Clone for #handle #type_generics #where_clause {
            fn clone(&self) -> Self {
                Self { access: self.access.clone() }
            }
        }

        impl #impl_generics ::ecsui::core::model::Model for #name #type_generics #model_where {
            #persistence_state
            type Handle = #handle #type_generics;
            type Owned = #owned_name #type_generics;
            type Children = #children_type;
            type Snapshot = #snapshot_type;
            type ObservationChanges = [bool; #source_count];
            type Sources = [::ecsui::core::reactive::ModelSource; #source_count];
            type Change = #change_type;
            type Watches = [::ecsui::core::model::ModelWatch; #watch_count];
            type PendingWatches = [bool; #watch_count];

            fn handle(
                access: ::ecsui::core::model::ModelRef<Self>,
            ) -> Self::Handle {
                #handle { access }
            }

            fn snapshot(&self) -> Self::Snapshot {
                #snapshot_value
            }

            fn compare_observed(&self, snapshot: &mut Self::Snapshot) -> Self::ObservationChanges {
                let mut changes = Self::unchanged_observed();
                let _ = (&snapshot, &mut changes);
                #(#comparisons)*
                changes
            }

            fn unchanged_observed() -> Self::ObservationChanges {
                [false; #source_count]
            }

            fn sources() -> Self::Sources {
                ::core::array::from_fn(|_| ::ecsui::core::reactive::ModelSource::new())
            }

            fn publish(sources: &Self::Sources, changes: Self::ObservationChanges) {
                #publish_body
            }

            fn watches() -> Self::Watches {
                ::core::array::from_fn(|_| ::ecsui::core::model::ModelWatch::new())
            }

            fn pending_watches() -> Self::PendingWatches {
                [false; #watch_count]
            }

            fn record_change(pending: &mut Self::PendingWatches, change: Self::Change) {
                #watch_publish_body
            }
        }

        impl #impl_generics ::ecsui::core::model::ModelHandle for #handle #type_generics #model_where {
            type Data = #name #type_generics;

            fn access(&self) -> &::ecsui::core::model::ModelRef<Self::Data> {
                &self.access
            }
        }

        #allow_dead_code
        impl #impl_generics #handle #type_generics #model_where {
            /// 在该模型实例上注册一个借用式效果消费者。
            pub fn on_effect<__EcsuiEffect>(
                &self,
                handler: impl ::core::ops::Fn(&__EcsuiEffect) + 'static,
            ) -> ::core::result::Result<(), ::ecsui::core::model::EffectRegistrationError>
            where
                #name #type_generics: ::ecsui::core::model::Produces<__EcsuiEffect>,
            {
                ::ecsui::core::model::ModelHandle::on_effect(self, handler)
            }
        }

        impl #impl_generics ::ecsui::core::model::BindType for #name #type_generics #model_where {
            type Shared = #handle #type_generics;
        }

        impl #impl_generics ::ecsui::core::model::BindType for #handle #type_generics #model_where {
            type Shared = Self;
        }

        impl #impl_generics ::ecsui::core::model::SharedValue for #handle #type_generics #model_where {
            fn callback_ready(&self) -> bool {
                ::ecsui::core::model::ModelHandle::callback_ready(self)
            }
            fn binding_owner(&self) -> ::ecsui::core::model::BindingOwner {
                ::ecsui::core::model::BindingOwner::registered(self)
            }
        }

        #allow_dead_code
        impl #impl_generics #handle #type_generics #model_where {
            #(#accessors)*
            #(#watch_getters)*
            #(#subscriptions)*
            #(#watch_subscriptions)*
        }

        #allow_dead_code
        impl #impl_generics #owned_name #type_generics #model_where {
            #(#owned_accessors)*
        }

        #allow_dead_code
        impl #impl_generics #name #type_generics #model_where {
            #[doc(hidden)]
            pub const __ECSUI_EXPORTED_MODEL: bool = #export_flag;
            #[doc(hidden)]
            pub const __ECSUI_EXPORTED_FIELDS: &'static [&'static str] = &[#(#exported_fields),*];
            #[doc(hidden)]
            pub const __ECSUI_SOURCE_FILE: &'static str = ::core::file!();
        }
    })
}

/// 为标注 `#[model]` 的固有 `impl` 生成句柄与拥有型包装的方法转发。
///
/// # 参数
/// - `item`: 固有 `impl` 项
///
/// # 返回值
/// 包含原 `impl` 与生成代码的词法流
///
/// # 错误
/// 目标不是固有 `impl`、自类型不是具名路径、方法签名不满足约束
/// （非同步安全方法、返回引用、观测方法带参数或泛型等）时返回错误
fn expand_impl(mut item: syn::ItemImpl) -> syn::Result<TokenStream> {
    if item.trait_.is_some() {
        return Err(syn::Error::new_spanned(
            item,
            "#[model] only supports inherent impl blocks",
        ));
    }
    let syn::Type::Path(self_type) = &*item.self_ty else {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "model impl target must be a local named type",
        ));
    };
    if self_type.qself.is_some() {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "model impl target must use a named type path",
        ));
    }
    let Some(target) = self_type.path.segments.last() else {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "model impl target must use a named type path",
        ));
    };
    let name = target.ident.clone();
    let handle = format_ident!("{}Handle", name);
    let mut handle_path = self_type.path.clone();
    handle_path.segments.last_mut().unwrap().ident = handle.clone();
    let mut owned_path = self_type.path.clone();
    owned_path.segments.last_mut().unwrap().ident = format_ident!("{}Owned", name);
    let snapshot = format_ident!("{}DerivedSnapshot", name);
    let generics = methods::lower_generics(&item.generics, self_type);
    let (_, _, impl_where) = generics.split_for_impl();
    let type_args = target.arguments.clone();
    let mut forwards = Vec::new();
    let mut owned_forwards = Vec::new();
    let mut observed = Vec::new();
    let mut effects = Vec::new();
    for member in &mut item.items {
        let ImplItem::Fn(method) = member else {
            continue;
        };
        let local_markers: Vec<_> = method
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("model"))
            .collect();
        let markers: Vec<_> = method
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("observe"))
            .collect();
        let is_observed = !markers.is_empty();
        let effect_markers: Vec<_> = method
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("effects"))
            .collect();
        let is_effect = !effect_markers.is_empty();
        if local_markers.len() > 1 {
            return Err(syn::Error::new_spanned(
                method,
                "duplicate #[model(local)] marker",
            ));
        }
        let is_local = if let Some(marker) = local_markers.first() {
            let valid = match &marker.meta {
                syn::Meta::List(list) => list
                    .parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
                    .map(|args| {
                        args.len() == 1
                            && matches!(args.first(), Some(syn::Meta::Path(path)) if path.is_ident("local"))
                    })
                    .unwrap_or(false),
                _ => false,
            };
            if !valid {
                return Err(syn::Error::new_spanned(
                    marker,
                    "model method markers must be written as #[model(local)]",
                ));
            }
            true
        } else {
            false
        };
        if is_local && (is_observed || is_effect) {
            return Err(syn::Error::new_spanned(
                method,
                "#[model(local)] cannot be combined with #[observe] or #[effects]",
            ));
        }
        if is_observed && is_effect {
            return Err(syn::Error::new_spanned(
                method,
                "a model method cannot be both observed and an effect extractor",
            ));
        }
        if effect_markers.len() > 1 {
            return Err(syn::Error::new_spanned(
                method,
                "duplicate #[effects] marker",
            ));
        }
        if is_effect && !matches!(effect_markers[0].meta, syn::Meta::Path(_)) {
            return Err(syn::Error::new_spanned(
                effect_markers[0],
                "#[effects] does not take arguments",
            ));
        }
        if markers.len() > 1 {
            return Err(syn::Error::new_spanned(
                method,
                "duplicate #[observe] marker",
            ));
        }
        if is_observed && !matches!(markers[0].meta, syn::Meta::Path(_)) {
            return Err(syn::Error::new_spanned(
                markers[0],
                "#[observe] does not take arguments",
            ));
        }
        method.attrs.retain(|attr| {
            !attr.path().is_ident("model")
                && !attr.path().is_ident("observe")
                && !attr.path().is_ident("effects")
                && !attr.path().is_ident("export")
        });
        if is_local {
            continue;
        }
        let method_cfg_attrs = cfg_attrs(&method.attrs);
        let Some(FnArg::Receiver(receiver)) = method.sig.inputs.first() else {
            if is_observed || is_effect {
                return Err(syn::Error::new_spanned(
                    &method.sig,
                    "observed methods require &self",
                ));
            }
            continue;
        };
        if method.sig.asyncness.is_some()
            || matches!(&method.sig.safety, syn::Safety::Unsafe(_))
            || method.sig.constness.is_some()
            || !matches!(receiver.kind, syn::ReceiverKind::Reference(..))
        {
            return Err(syn::Error::new(
                method.sig.span(),
                "model methods must be synchronous safe methods taking &self or &mut self",
            ));
        }
        if let syn::ReturnType::Type(_, ty) = &method.sig.output
            && returns_reference(ty)
        {
            return Err(syn::Error::new_spanned(
                ty,
                "model methods cannot return references; return an owned value",
            ));
        }
        if is_observed {
            if receiver_is_mut(receiver)
                || method.sig.inputs.len() != 1
                || !method.sig.generics.params.is_empty()
            {
                return Err(syn::Error::new_spanned(
                    &method.sig,
                    "observed methods require &self, no arguments, and no generics",
                ));
            }
            let syn::ReturnType::Type(_, ty) = &method.sig.output else {
                return Err(syn::Error::new_spanned(
                    &method.sig,
                    "observed methods require a Clone + Eq return value",
                ));
            };
            observed.push(ObservedValue {
                name: method.sig.ident.clone(),
                ty: methods::lower_type(ty, self_type),
                visibility: method.vis.clone(),
                attrs: accessor_attrs(&method.attrs),
                cfg_attrs: method_cfg_attrs,
            });
            owned_forwards.push(methods::method(method, self_type, methods::Facade::Owned)?);
            continue;
        }
        if is_effect {
            if !receiver_is_mut(receiver)
                || method.sig.inputs.len() != 1
                || !method.sig.generics.params.is_empty()
            {
                return Err(syn::Error::new_spanned(
                    &method.sig,
                    "effect extractors require &mut self, no arguments, and no generics",
                ));
            }
            let (event, single) = effect_item_type(&method.sig.output)?;
            let event = methods::lower_type(&event, self_type);
            if effects.iter().any(|existing: &EffectExtractor| {
                let existing_event = &existing.event;
                existing.cfg_attrs.len() == method_cfg_attrs.len()
                    && existing
                        .cfg_attrs
                        .iter()
                        .zip(&method_cfg_attrs)
                        .all(|(left, right)| {
                            quote!(#left).to_string() == quote!(#right).to_string()
                        })
                    && quote!(#event).to_string() == quote!(#existing_event).to_string()
            }) {
                return Err(syn::Error::new_spanned(event, "duplicate effect type"));
            }
            let syn::ReturnType::Type(_, array) = &method.sig.output else {
                unreachable!();
            };
            let array = if single {
                parse_quote!([::core::option::Option<#event>; 1])
            } else {
                methods::lower_type(array, self_type)
            };
            effects.push(EffectExtractor {
                name: method.sig.ident.clone(),
                event,
                array,
                single,
                cfg_attrs: method_cfg_attrs,
            });
            continue;
        }
        forwards.push(methods::method(
            method,
            self_type,
            methods::Facade::Registered,
        )?);
        owned_forwards.push(methods::method(method, self_type, methods::Facade::Owned)?);
    }
    let source_count = observed.len();
    let mut derived_generics = generics.clone();
    for ty in observed
        .iter()
        .filter(|value| !may_be_cfg_removed(&value.cfg_attrs))
        .map(|value| &value.ty)
    {
        derived_generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(#ty: Clone + Eq + 'static));
    }
    let (derived_impl_generics, _, derived_where) = derived_generics.split_for_impl();
    let snapshot_definition = if observed.is_empty() {
        quote!()
    } else {
        let fields = observed.iter().map(|value| {
            let name = &value.name;
            let ty = &value.ty;
            let attrs = &value.cfg_attrs;
            quote!(#(#attrs)* #name: #ty,)
        });
        quote! {
            pub struct #snapshot #derived_generics #derived_where {
                #(#fields)*
                __ecsui_marker: ::core::marker::PhantomData<#self_type>,
            }
        }
    };
    let snapshot_type = if observed.is_empty() {
        quote!(())
    } else {
        quote!(#snapshot #type_args)
    };
    let snapshot_value = if observed.is_empty() {
        quote!()
    } else {
        let fields = observed.iter().map(|value| {
            let name = &value.name;
            let attrs = &value.cfg_attrs;
            quote!(#(#attrs)* #name: self.#name(),)
        });
        quote!(#snapshot {
            #(#fields)*
            __ecsui_marker: ::core::marker::PhantomData,
        })
    };
    let comparisons = observed.iter().enumerate().map(|(index, value)| {
        let index = syn::Index::from(index);
        let name = &value.name;
        let attrs = &value.cfg_attrs;
        quote! {
            #(#attrs)*
            { changes[#index] = before.#name != self.#name(); }
        }
    });
    let publish = observed.iter().enumerate().map(|(index, value)| {
        let index = syn::Index::from(index);
        let attrs = &value.cfg_attrs;
        quote! {
            #(#attrs)*
            if changes[#index] {
                sources[#index].notify();
            }
        }
    });
    let publish_body = if observed.is_empty() {
        quote!(let _ = (sources, changes);)
    } else {
        quote!(#(#publish)*)
    };
    let accessors = observed.iter().enumerate().map(|(index, value)| {
        let method = &value.name;
        let ty = &value.ty;
        let vis = &value.visibility;
        let attrs = &value.attrs;
        quote! {
            #(#attrs)*
            #vis fn #method(&self) -> #ty {
                ::ecsui::core::model::ModelHandle::read_derived(self, #index, |data| data.#method())
            }
        }
    });
    let subscriptions = observed.iter().enumerate().map(|(index, value)| {
        let subscribe = format_ident!("__ecsui_subscribe_{}", value.name);
        let attrs = &value.cfg_attrs;
        quote! {
            #(#attrs)*
            #[doc(hidden)]
            pub fn #subscribe(
                &self,
                world: &::ecsui::ecs::World,
                entity: ::ecsui::ecs::Entity,
                invalidation: ::ecsui::core::model::ModelInvalidation,
            ) -> ::ecsui::core::model::ModelSubscription {
                ::ecsui::core::model::ModelHandle::subscribe_derived(
                    self,
                    #index,
                    world,
                    entity,
                    invalidation,
                )
            }
        }
    });
    let event_batch = format_ident!("{}EffectBatch", name);
    let route_store = format_ident!("{}EffectRoutes", name);
    let item_route_store = format_ident!("{}ItemEffectRoutes", name);
    let effect_storage = if effects.is_empty() {
        quote!()
    } else {
        let event_fields = effects.iter().map(|effect| {
            let name = &effect.name;
            let array = &effect.array;
            let attrs = &effect.cfg_attrs;
            quote!(#(#attrs)* #name: #array,)
        });
        let route_fields = effects.iter().map(|effect| {
            let name = &effect.name;
            let event = &effect.event;
            let attrs = &effect.cfg_attrs;
            quote!(#(#attrs)* #name: ::ecsui::core::model::EffectRoute<#event>,)
        });
        let item_route_fields = effects.iter().map(|effect| {
            let name = &effect.name;
            let event = &effect.event;
            let attrs = &effect.cfg_attrs;
            quote!(#(#attrs)* #name: ::ecsui::core::model::EffectRoute<::ecsui::core::model::ModelItemEffect<#event>>,)
        });
        quote! {
            pub struct #event_batch #generics #impl_where {
                #(#event_fields)*
                __ecsui_marker: ::core::marker::PhantomData<#self_type>,
            }

            pub struct #route_store #generics #impl_where {
                #(#route_fields)*
                __ecsui_marker: ::core::marker::PhantomData<#self_type>,
            }

            pub struct #item_route_store #generics #impl_where {
                #(#item_route_fields)*
                __ecsui_marker: ::core::marker::PhantomData<#self_type>,
            }
        }
    };
    let (
        events_type,
        routes_type,
        item_routes_type,
        take_body,
        routes_body,
        item_routes_body,
        deliver_body,
    ) = if effects.is_empty() {
        (
            quote!(()),
            quote!(()),
            quote!(()),
            quote!(),
            quote!(),
            quote!(),
            quote!(let _ = (routes, events, item);),
        )
    } else {
        let dispatches = effects.iter().map(|effect| {
            let name = &effect.name;
            let attrs = &effect.cfg_attrs;
            quote! {
                #(#attrs)*
                for event in events.#name.into_iter().flatten() {
                    if let ::core::option::Option::Some((id, item_routes)) = item {
                        let effect = ::ecsui::core::model::ModelItemEffect { id, event };
                        routes.#name.deliver(&effect.event);
                        item_routes.#name.deliver(&effect);
                    } else {
                        routes.#name.deliver(&event);
                    }
                }
            }
        });
        let take_fields = effects.iter().map(|effect| {
            let name = &effect.name;
            let attrs = &effect.cfg_attrs;
            let value = if effect.single {
                quote!([self.#name()])
            } else {
                quote!(self.#name())
            };
            quote!(#(#attrs)* #name: #value,)
        });
        let route_values = effects.iter().map(|effect| {
            let name = &effect.name;
            let event = &effect.event;
            let attrs = &effect.cfg_attrs;
            quote!(#(#attrs)* #name: ::ecsui::core::model::EffectRoute::<#event>::new(),)
        });
        let item_route_values = effects.iter().map(|effect| {
            let name = &effect.name;
            let attrs = &effect.cfg_attrs;
            quote!(#(#attrs)* #name: ::ecsui::core::model::EffectRoute::new(),)
        });
        (
            quote!(#event_batch #type_args),
            quote!(#route_store #type_args),
            quote!(#item_route_store #type_args),
            quote!(#event_batch {
                #(#take_fields)*
                __ecsui_marker: ::core::marker::PhantomData,
            }),
            quote!(#route_store {
                #(#route_values)*
                __ecsui_marker: ::core::marker::PhantomData,
            }),
            quote!(#item_route_store {
                #(#item_route_values)*
                __ecsui_marker: ::core::marker::PhantomData,
            }),
            quote!(#(#dispatches)*),
        )
    };
    let retire_routes: Vec<_> = effects
        .iter()
        .map(|effect| {
            let name = &effect.name;
            let attrs = &effect.cfg_attrs;
            quote!(#(#attrs)* routes.#name.retire();)
        })
        .collect();
    let effect_traits = effects.iter().map(|effect| {
        let event = &effect.event;
        let name = &effect.name;
        let attrs = &effect.cfg_attrs;
        quote! {
            #(#attrs)*
            impl #derived_impl_generics ::ecsui::core::model::Produces<#event>
                for #self_type #derived_where
            {
                fn route(metadata: &::ecsui::core::model::ModelMetadata<Self>) -> &::ecsui::core::model::EffectRoute<#event> {
                    &metadata.routes().#name
                }
            }

            #(#attrs)*
            impl #derived_impl_generics ::ecsui::core::model::ItemEffectSource<#event>
                for #self_type #derived_where
            {
                fn item_route(routes: &Self::ItemRoutes) -> &::ecsui::core::model::EffectRoute<::ecsui::core::model::ModelItemEffect<#event>> {
                    &routes.#name
                }
            }
        }
    });
    Ok(quote! {
        #item

        #snapshot_definition
        #effect_storage

        impl #derived_impl_generics ::ecsui::core::model::ModelMethods for #self_type #derived_where {
            type DerivedSnapshot = #snapshot_type;
            type DerivedChanges = [bool; #source_count];
            type DerivedSources = [::ecsui::core::reactive::ModelSource; #source_count];
            type Events = #events_type;
            type Routes = #routes_type;
            type ItemRoutes = #item_routes_type;

            fn derived_snapshot(&self) -> Self::DerivedSnapshot {
                #snapshot_value
            }

            fn compare_derived(&self, before: &Self::DerivedSnapshot) -> Self::DerivedChanges {
                let mut changes = Self::unchanged_derived();
                let _ = (&before, &mut changes);
                #(#comparisons)*
                changes
            }

            fn unchanged_derived() -> Self::DerivedChanges {
                [false; #source_count]
            }

            fn derived_sources() -> Self::DerivedSources {
                ::core::array::from_fn::<_, #source_count, _>(|_| ::ecsui::core::reactive::ModelSource::new())
            }

            fn publish_derived(
                sources: &Self::DerivedSources,
                changes: Self::DerivedChanges,
            ) {
                #publish_body
            }

            fn take_events(&mut self) -> Self::Events {
                #take_body
            }

            fn routes() -> Self::Routes {
                #routes_body
            }

            fn retire_routes(routes: &Self::Routes) {
                let _ = routes;
                #(#retire_routes)*
            }

            fn item_routes() -> Self::ItemRoutes {
                #item_routes_body
            }

            fn retire_item_routes(routes: &Self::ItemRoutes) {
                let _ = routes;
                #(#retire_routes)*
            }

            fn deliver_events(
                routes: &Self::Routes,
                events: Self::Events,
                item: ::core::option::Option<(::ecsui::core::model::ModelItemId, &Self::ItemRoutes)>,
            ) {
                #deliver_body
            }
        }

        #(#effect_traits)*

        impl #derived_impl_generics #handle_path #derived_where {
            #(#forwards)*
            #(#accessors)*
            #(#subscriptions)*
        }

        impl #derived_impl_generics #owned_path #derived_where {
            #(#owned_forwards)*
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{cfg_attrs, expand, is_canonical_result, may_be_cfg_removed};
    use quote::quote;
    use syn::parse_quote;

    /// 验证 `cfg_attr` 仅带 `doc` 时不会被视为条件编译，而嵌套 `cfg` 时会。
    #[test]
    fn cfg_attr_without_cfg_keeps_observed_bounds() {
        assert!(!may_be_cfg_removed(&[parse_quote!(
            #[cfg_attr(feature = "extra", doc = "note")]
        )]));
        assert!(may_be_cfg_removed(&[parse_quote!(
            #[cfg_attr(feature = "extra", cfg(feature = "other"))]
        )]));
    }

    /// 验证生成的 `cfg_attr` 前瞻属性只保留 `cfg`/`cfg_attr`，丢弃 `doc`。
    #[test]
    fn generated_presence_attrs_drop_expression_docs() {
        let attrs = cfg_attrs(&[parse_quote!(
            #[cfg_attr(feature = "x", cfg(feature = "y"), doc = "note")]
        )]);
        let generated = quote!(#(#attrs)*).to_string();
        assert!(generated.contains("cfg_attr"));
        assert!(generated.contains("feature = \"y\""));
        assert!(!generated.contains("doc"));
    }

    /// 验证每个 `#[observe]` 字段生成独立来源与访问器，未标注字段不生成。
    #[test]
    fn observed_fields_generate_independent_sources() {
        let expanded = expand(
            quote!(),
            quote! {
                struct Counter {
                    #[observe]
                    count: u32,
                    #[observe]
                    active: bool,
                    scratch: u32,
                }
            },
        )
        .unwrap()
        .to_string();
        assert!(expanded.contains("ModelSource ; 2"));
        assert!(expanded.contains("fn count"));
        assert!(expanded.contains("fn active"));
        assert!(!expanded.contains("fn scratch"));
    }

    /// 验证同一字段重复标注 `#[observe]` 会被拒绝。
    #[test]
    fn rejects_duplicate_observe_markers() {
        let error = expand(
            quote!(),
            quote!(
                struct Counter {
                    #[observe]
                    #[observe]
                    value: u32,
                }
            ),
        )
        .unwrap_err();
        assert!(error.to_string().contains("duplicate"));
    }

    /// 验证 `#[observe(...)]` 带参数会被拒绝。
    #[test]
    fn rejects_observe_arguments() {
        let error = expand(
            quote!(),
            quote!(
                struct Counter {
                    #[observe(change)]
                    value: u32,
                }
            ),
        )
        .unwrap_err();
        assert!(error.to_string().contains("does not take arguments"));
    }

    /// 验证 `impl` 中的 `#[observe]` 方法生成派生来源与 `read_derived` 访问器，普通方法正常转发。
    #[test]
    fn derived_observation_generates_a_separate_source() {
        let expanded = expand(
            quote!(),
            quote! {
                impl Counter {
                    #[observe]
                    fn doubled(&self) -> u32 { self.count * 2 }
                    fn increment(&mut self) { self.count += 1; }
                }
            },
        )
        .unwrap()
        .to_string();
        assert!(expanded.contains("DerivedSources"));
        assert!(expanded.contains("read_derived"));
        assert!(expanded.contains("fn increment"));
    }

    /// 验证 `Handle` 与 `Owned` 两种门面保留原始自类型与参数类型，且可变方法只出现在拥有型门面。
    #[test]
    fn owned_and_registered_facades_keep_raw_types_and_method_roles() {
        let expanded = expand(
            quote!(),
            quote! {
                impl<T: Copy + Eq + 'static> super::Counter<T>
                where Self: Copy + Eq + 'static {
                    fn new(value: T) -> Self { Self { value } }

                    #[model(local)]
                    fn value_ref(&self) -> &T { &self.value }

                    fn replace(&mut self, other: Self) { self.value = other.value; }

                    fn map<U>(&self, map: impl FnOnce(Self) -> U) -> U { map(*self) }

                    #[observe]
                    fn duplicate(&self) -> Self { *self }

                    #[effects]
                    fn take(&mut self) -> [Option<Self>; 1] { [Some(*self)] }
                }
            },
        )
        .unwrap();
        let file: syn::File = syn::parse2(expanded.clone()).unwrap();
        for (name, protocol) in [
            ("CounterHandle", "ModelHandle"),
            ("CounterOwned", "OwnedModel"),
        ] {
            let facade = file
                .items
                .iter()
                .find_map(|item| {
                    let syn::Item::Impl(item) = item else {
                        return None;
                    };
                    let syn::Type::Path(path) = &*item.self_ty else {
                        return None;
                    };
                    (item.trait_.is_none() && path.path.segments.last().unwrap().ident == name)
                        .then_some(item)
                })
                .unwrap();
            let target = &facade.self_ty;
            assert_eq!(
                quote!(#target).to_string(),
                format!("super :: {name} < T >")
            );
            let where_clause = &facade.generics.where_clause;
            assert!(
                quote!(#where_clause)
                    .to_string()
                    .contains("super :: Counter < T > : Copy")
            );
            let text = quote!(#facade).to_string();
            assert!(text.contains("other : super :: Counter < T >"));
            assert!(text.contains("FnOnce (super :: Counter < T >) -> U"));
            assert!(text.contains("data . map :: < U > (map)"));
            assert!(text.contains(&format!("{protocol} :: update")));
            assert!(!text.contains("fn new"));
            assert!(!text.contains("fn value_ref"));
            assert!(!text.contains("fn take"));
            if name == "CounterOwned" {
                assert!(text.contains("fn replace (& mut self"));
                assert!(text.contains("OwnedModel :: read"));
                assert!(!text.contains("read_derived"));
            } else {
                assert!(text.contains("fn replace (& self"));
                assert!(text.contains("read_derived"));
            }
        }
        let text = expanded.to_string();
        assert_eq!(text.matches("fn new").count(), 1);
        assert_eq!(text.matches("fn value_ref").count(), 1);
        assert_eq!(text.matches("fn take (").count(), 1);
    }

    /// 验证派生与效果存储结构体使用原始自类型（不含 `Self`）并保留 `cfg` 条件。
    #[test]
    fn generated_derived_and_effect_storage_preserves_raw_self_and_cfg() {
        let expanded = expand(
            quote!(),
            quote! {
                impl<T: Copy + Eq + 'static> super::Counter<T>
                where Self: Copy + Eq + 'static {
                    #[cfg(feature = "extra")]
                    #[observe]
                    fn duplicate(&self) -> Option<Self> { Some(*self) }

                    #[cfg(feature = "extra")]
                    #[effects]
                    fn take(&mut self) -> [Option<Self>; 1] { [Some(*self)] }
                }
            },
        )
        .unwrap();
        let file: syn::File = syn::parse2(expanded.clone()).unwrap();
        let mut storage_count = 0;
        for item in &file.items {
            let syn::Item::Struct(storage) = item else {
                continue;
            };
            storage_count += 1;
            let text = quote!(#storage).to_string();
            assert!(!text.contains("Self"));
            assert!(text.contains("super :: Counter < T >"));
            assert!(text.contains("feature = \"extra\""));
        }
        assert_eq!(storage_count, 4);
        assert!(
            expanded
                .to_string()
                .contains("Produces < super :: Counter < T > >")
        );
        assert!(
            expanded
                .to_string()
                .contains("ItemEffectSource < super :: Counter < T > >")
        );
    }

    /// 验证返回 `Result` 的可变方法转发为 `try_update`。
    #[test]
    fn fallible_mutation_uses_try_update() {
        let expanded = expand(
            quote!(),
            quote! {
                impl Counter {
                    fn increment(&mut self) -> Result<Change, Error> { todo!() }
                }
            },
        )
        .unwrap()
        .to_string();
        assert!(expanded.contains("ModelHandle :: try_update"));
        assert!(expanded.contains("-> Result < Change , Error >"));
    }

    /// 验证返回 `Result` 的只读方法仍转发为 `read` 而非 `try_update`。
    #[test]
    fn fallible_read_stays_on_read() {
        let expanded = expand(
            quote!(),
            quote! {
                impl Counter {
                    fn inspect(&self) -> core::result::Result<Value, Error> { todo!() }
                }
            },
        )
        .unwrap()
        .to_string();
        assert!(expanded.contains("ModelHandle :: read"));
        assert!(!expanded.contains("ModelHandle :: try_update"));
    }

    /// 验证无 `Result` 返回值的可变方法转发为 `update`。
    #[test]
    fn infallible_mutation_stays_on_update() {
        let expanded = expand(
            quote!(),
            quote! {
                impl Counter {
                    fn increment(&mut self) -> Change { todo!() }
                }
            },
        )
        .unwrap()
        .to_string();
        assert!(expanded.contains("ModelHandle :: update"));
        assert!(!expanded.contains("ModelHandle :: try_update"));
    }

    /// 验证 `#[model(local)]` 方法保留原签名且不生成句柄转发。
    #[test]
    fn local_methods_keep_ordinary_rust_signatures_without_handle_forwarding() {
        let expanded = expand(
            quote!(),
            quote! {
                impl Counter {
                    #[model(local)]
                    const fn value_ref(&self) -> &u32 { &self.count }

                    #[model(local)]
                    fn wrap<T>(value: T) -> Result<T, ()> { Ok(value) }

                    fn increment(&mut self) -> Change { todo!() }
                }
            },
        )
        .unwrap()
        .to_string();
        assert_eq!(expanded.matches("fn value_ref").count(), 1);
        assert!(expanded.contains("const fn value_ref"));
        assert!(expanded.contains("-> & u32"));
        assert!(!expanded.contains("data . value_ref"));
        assert_eq!(expanded.matches("fn wrap").count(), 1);
        assert!(!expanded.contains("data . wrap"));
        assert!(expanded.contains("data . increment"));
    }

    /// 验证重复的 `#[model(local)]` 标记被拒绝。
    #[test]
    fn rejects_duplicate_local_markers() {
        let error = expand(
            quote!(),
            quote! {
                impl Counter {
                    #[model(local)]
                    #[model(local)]
                    fn helper(&self) {}
                }
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("duplicate #[model(local)]"));
    }

    /// 验证 `#[model]`、`#[model(remote)]` 等非 `local` 写法被拒绝。
    #[test]
    fn rejects_non_local_model_method_markers() {
        for marker in [
            quote!(#[model]),
            quote!(#[model(remote)]),
            quote!(#[model(local, remote)]),
        ] {
            let error = expand(
                quote!(),
                quote! {
                    impl Counter {
                        #marker
                        fn helper(&self) {}
                    }
                },
            )
            .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("must be written as #[model(local)]")
            );
        }
    }

    /// 验证 `#[model(local)]` 不能与 `#[observe]` 或 `#[effects]` 组合。
    #[test]
    fn rejects_local_observer_and_effect_combinations() {
        for marker in [quote!(#[observe]), quote!(#[effects])] {
            let error = expand(
                quote!(),
                quote! {
                    impl Counter {
                        #[model(local)]
                        #marker
                        fn helper(&mut self) {}
                    }
                },
            )
            .unwrap_err();
            assert!(error.to_string().contains("cannot be combined"));
        }
    }

    /// 验证 `is_canonical_result` 能剥离分组与括号，并识别 `core`/`std` 的 `Result`。
    #[test]
    fn canonical_result_detection_peels_groups_and_parentheses() {
        assert!(is_canonical_result(&parse_quote!((Result<Change, Error>))));
        assert!(is_canonical_result(
            &parse_quote!(::std::result::Result<Change, Error>)
        ));
        assert!(is_canonical_result(
            &parse_quote!(core::result::Result<Change, Error>)
        ));
        assert!(!is_canonical_result(
            &parse_quote!(other::Result<Change, Error>)
        ));
        assert!(!is_canonical_result(&parse_quote!(Result<Change>)));
    }

    /// 验证带参数的 `#[observe]` 方法被拒绝。
    #[test]
    fn rejects_derived_observation_with_arguments() {
        let error = expand(
            quote!(),
            quote! {
                impl Counter {
                    #[observe]
                    fn plus(&self, extra: u32) -> u32 { self.count + extra }
                }
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("no arguments"));
    }

    /// 验证 `change` 与 `watch` 选项生成具名修订号访问器并在发布时检查掩码。
    #[test]
    fn change_masks_generate_named_revision_getters() {
        let expanded = expand(
            quote!(change = ChangeSet, watch(visual = ChangeSet::VISUAL)),
            quote!(
                struct Board {
                    pixels: u32,
                }
            ),
        )
        .unwrap()
        .to_string();
        assert!(expanded.contains("type Change = ChangeSet"));
        assert!(expanded.contains("fn visual_revision"));
        assert!(expanded.contains("change . contains"));
    }

    /// 验证声明 `watch` 但缺少 `change` 类型时被拒绝。
    #[test]
    fn rejects_watch_without_change_type() {
        let error = expand(
            quote!(watch(visual = ChangeSet::VISUAL)),
            quote!(
                struct Board {
                    pixels: u32,
                }
            ),
        )
        .unwrap_err();
        assert!(error.to_string().contains("requires change"));
    }

    /// 验证 `watch` 生成的修订号访问器与观测字段同名时被拒绝。
    #[test]
    fn rejects_revision_getter_collision_with_observed_field() {
        let error = expand(
            quote!(change = ChangeSet, watch(visual = ChangeSet::VISUAL)),
            quote!(
                struct Board {
                    #[observe]
                    visual_revision: u64,
                }
            ),
        )
        .unwrap_err();
        assert!(error.to_string().contains("conflicts"));
    }

    /// 验证 `#[effects]` 方法生成类型化路由且不生成提取器转发方法。
    #[test]
    fn effects_generate_typed_routes_without_forwarding_extractors() {
        let expanded = expand(
            quote!(),
            quote! {
                impl Player {
                    fn play(&mut self) {}
                    #[effects]
                    fn take_notes(&mut self) -> [Option<Note>; 4] { [None; 4] }
                }
            },
        )
        .unwrap()
        .to_string();
        assert!(expanded.contains("Produces < Note >"));
        assert!(expanded.contains("fn play"));
        assert!(!expanded.contains("fn take_notes (& self"));
    }

    /// 验证返回 `Option<Event>` 的效果使用单槽数组并以借用方式投递。
    #[test]
    fn optional_effect_uses_one_slot_and_the_same_borrowed_delivery() {
        let expanded = expand(
            quote!(),
            quote! {
                impl Player {
                    #[effects]
                    fn take_note(&mut self) -> core::option::Option<Note> { None }
                }
            },
        )
        .unwrap()
        .to_string();
        assert!(expanded.contains("take_note : [:: core :: option :: Option < Note > ; 1]"));
        assert!(expanded.contains("take_note : [self . take_note ()]"));
        assert!(expanded.contains("deliver (& event)"));
        assert!(!expanded.contains("fn take_note (& self"));
    }

    /// 验证同一事件类型的多个效果提取器被拒绝。
    #[test]
    fn rejects_duplicate_effect_types() {
        let error = expand(
            quote!(),
            quote! {
                impl Player {
                    #[effects]
                    fn first(&mut self) -> Option<Note> { None }
                    #[effects]
                    fn second(&mut self) -> [Option<Note>; 4] { [None; 4] }
                }
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("duplicate effect type"));
    }

    /// 验证返回 `Vec<Note>` 的效果提取器被拒绝，仅接受 `Option` 与数组形式。
    #[test]
    fn rejects_unbounded_effect_result() {
        let error = expand(
            quote!(),
            quote! {
                impl Player {
                    #[effects]
                    fn take_notes(&mut self) -> Vec<Note> { Vec::new() }
                }
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("[Option<Event>; N]"));
    }

    /// 验证同一 `cfg` 下重复的事件类型被拒绝。
    #[test]
    fn rejects_duplicate_effect_types_under_the_same_cfg() {
        let error = expand(
            quote!(),
            quote! {
                impl Player {
                    #[cfg(feature = "sound")]
                    #[effects]
                    fn first(&mut self) -> [Option<Note>; 1] { [None] }
                    #[cfg(feature = "sound")]
                    #[effects]
                    fn second(&mut self) -> [Option<Note>; 1] { [None] }
                }
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("duplicate effect type"));
    }

    /// 验证不同 `cfg` 条件下相同事件类型可以共存。
    #[test]
    fn allows_effect_types_under_distinct_cfgs() {
        expand(
            quote!(),
            quote! {
                impl Player {
                    #[cfg(feature = "sound")]
                    #[effects]
                    fn first(&mut self) -> [Option<Note>; 1] { [None] }
                    #[cfg(not(feature = "sound"))]
                    #[effects]
                    fn second(&mut self) -> [Option<Note>; 1] { [None] }
                }
            },
        )
        .unwrap();
    }

    /// 验证嵌套在 `Option` 中的引用返回类型被拒绝。
    #[test]
    fn rejects_nested_reference_returns() {
        let error = expand(
            quote!(),
            quote! {
                impl Player {
                    fn borrowed(&self) -> Option<&u8> { None }
                }
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("cannot return references"));
    }
}
