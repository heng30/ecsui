//! 共享的类型化参数与访问计划下沉。
use crate::binding::{
    BindingAccess, BindingCapability, BindingCardinality, BindingSource, BindingSpec, ModelSource,
    QueryDriver, QueryFilterKind, QueryItemSpec, QuerySpec,
};
use proc_macro2::TokenStream;
use quote::quote;
use syn::Type;
use syn::spanned::Spanned;

/// 将资源或查询绑定下沉为系统取数标记类型及访问元数据。
///
/// # 参数
/// - `binding`: 已解析的参数绑定
///
/// # 返回值
/// 取数参数的类型标记与访问元数据列表。
///
/// # 错误
/// 资源绑定组合不受支持，或绑定来源不是资源/查询时返回 `Err`。
pub(crate) fn lower_fetched_parameter(
    binding: &BindingSpec,
) -> syn::Result<(TokenStream, Vec<TokenStream>)> {
    match &binding.source {
        BindingSource::Resource(resource) => {
            let ty = &resource.ty;
            let (marker, access) = match (binding.access, binding.cardinality) {
                (BindingAccess::Read, BindingCardinality::Required) => (
                    quote!(::ecsui::__macro_support::Res<#ty>),
                    quote!(::ecsui::__macro_support::SystemAccess::read_resource::<#ty>()),
                ),
                (BindingAccess::Write, BindingCardinality::Required) => (
                    quote!(::ecsui::__macro_support::ResMut<#ty>),
                    quote!(::ecsui::__macro_support::SystemAccess::write_resource::<#ty>()),
                ),
                (BindingAccess::Read, BindingCardinality::Optional) => (
                    quote!(::ecsui::__macro_support::OptionalRes<#ty>),
                    quote!(::ecsui::__macro_support::SystemAccess::read_resource::<#ty>()),
                ),
                _ => {
                    return Err(syn::Error::new(
                        binding.syntax.span(),
                        "unsupported resource binding",
                    ));
                }
            };
            Ok((marker, vec![access]))
        }
        BindingSource::Query(query) => lower_query(query),
        _ => Err(syn::Error::new(
            binding.syntax.span(),
            "expected a resource or query binding",
        )),
    }
}

/// 为生成的辅助函数构造单个绑定形参声明。
///
/// # 参数
/// - `binding`: 参数绑定
/// - `context`: 错误信息中的上下文名称
///
/// # 返回值
/// 对应绑定来源与访问类型的形参 `TokenStream`。
///
/// # 错误
/// 资源访问组合不受支持、查询下沉失败，或绑定角色在当前上下文不可用时返回 `Err`。
pub(crate) fn lower_helper_parameter(
    binding: &BindingSpec,
    context: &str,
) -> syn::Result<TokenStream> {
    let name = &binding.name;
    match &binding.source {
        BindingSource::Model(ModelSource::Registered { ty }) => {
            Ok(quote!(#name: &<#ty as ::ecsui::core::model::BindType>::Shared))
        }
        BindingSource::Resource(resource) => {
            let ty = &resource.ty;
            match (binding.access, binding.cardinality) {
                (BindingAccess::Read, BindingCardinality::Required) => {
                    Ok(quote!(#name: ::ecsui::ecs::resource::ResourceRef<'_, #ty>))
                }
                (BindingAccess::Write, BindingCardinality::Required) => Ok(
                    quote!(#[allow(unused_mut)] mut #name: ::ecsui::ecs::resource::ResourceMut<'_, #ty>),
                ),
                (BindingAccess::Read, BindingCardinality::Optional) => Ok(
                    quote!(#name: ::core::option::Option<::ecsui::ecs::resource::ResourceRef<'_, #ty>>),
                ),
                _ => Err(syn::Error::new(
                    binding.syntax.span(),
                    "unsupported resource binding",
                )),
            }
        }
        BindingSource::Query(query) => {
            let marker = lower_query(query)?.0;
            let mutable = query.items.iter().any(|item| {
                matches!(
                    item,
                    QueryItemSpec::Component {
                        access: BindingAccess::Write,
                        ..
                    }
                )
            });
            let pattern = if mutable {
                quote!(#[allow(unused_mut)] mut #name)
            } else {
                quote!(#name)
            };
            Ok(quote!(
                #pattern: <#marker as ::ecsui::__macro_support::SystemParam>::Item<'_>
            ))
        }
        BindingSource::Capability(BindingCapability::Commands) => Ok(quote!(
            mut #name: ::ecsui::__macro_support::DeferredCommands<'_>
        )),
        _ => Err(syn::Error::new(
            binding.syntax.span(),
            format!("binding role is not available in `{context}`"),
        )),
    }
}

/// 将查询定义下沉为 `QueryParam` 标记类型与查询组件访问元数据。
///
/// # 参数
/// - `query`: 已解析的查询定义
///
/// # 返回值
/// 查询参数标记类型及每个组件项的访问元数据列表。
///
/// # 错误
/// 组件项使用不支持的访问/基数组合，或查询驱动项指向无效项或非 `with` 过滤器时返回 `Err`。
fn lower_query(query: &QuerySpec) -> syn::Result<(TokenStream, Vec<TokenStream>)> {
    let mut items = Vec::with_capacity(query.items.len());
    let mut metadata = Vec::new();
    for item in &query.items {
        match item {
            QueryItemSpec::Entity(_) => items.push(quote!(::ecsui::__macro_support::EntityItem)),
            QueryItemSpec::Component {
                ty,
                access,
                cardinality,
            } => {
                let marker = match (*access, *cardinality) {
                    (BindingAccess::Read, BindingCardinality::Required) => {
                        metadata.push(
                            quote!(::ecsui::__macro_support::SystemAccess::read_component::<#ty>()),
                        );
                        quote!(::ecsui::__macro_support::Read<#ty>)
                    }
                    (BindingAccess::Write, BindingCardinality::Required) => {
                        metadata.push(
                            quote!(::ecsui::__macro_support::SystemAccess::write_component::<#ty>()),
                        );
                        quote!(::ecsui::__macro_support::Write<#ty>)
                    }
                    (BindingAccess::Read, BindingCardinality::Optional) => {
                        metadata.push(
                            quote!(::ecsui::__macro_support::SystemAccess::read_component::<#ty>()),
                        );
                        quote!(::ecsui::__macro_support::OptionalRead<#ty>)
                    }
                    _ => {
                        return Err(syn::Error::new_spanned(
                            ty,
                            "unsupported query item binding",
                        ));
                    }
                };
                items.push(marker);
            }
        }
    }

    let driver_ty = match query.driver {
        QueryDriver::Item(index) => match query.items.get(index) {
            Some(QueryItemSpec::Component { ty, .. }) => ty,
            _ => return Err(syn::Error::new(query_span(query), "invalid query driver")),
        },
        QueryDriver::WithFilter(index) => match query.filters.get(index) {
            Some(filter) if filter.kind == QueryFilterKind::With => &filter.ty,
            _ => return Err(syn::Error::new(query_span(query), "invalid query driver")),
        },
    };
    let driver = quote!(::ecsui::__macro_support::ComponentDriver<#driver_ty>);
    let data = if items.len() == 1 {
        items[0].clone()
    } else {
        quote!((#(#items,)*))
    };
    let filters = query.filters.iter().map(|filter| {
        let ty = &filter.ty;
        match filter.kind {
            QueryFilterKind::With => quote!(::ecsui::__macro_support::With<#ty>),
            QueryFilterKind::Without => quote!(::ecsui::__macro_support::Without<#ty>),
        }
    });
    let filters = if query.filters.is_empty() {
        quote!(())
    } else {
        quote!((#(#filters,)*))
    };
    Ok((
        quote!(::ecsui::__macro_support::QueryParam<#driver, #data, #filters>),
        metadata,
    ))
}

/// 按查询顺序遍历组件项与过滤条件的组件类型。
///
/// # 参数
/// - `query`: 查询定义
///
/// # 返回值
/// 依次产出组件查询项类型与过滤组件类型的迭代器。
pub(crate) fn query_dependency_types(query: &QuerySpec) -> impl Iterator<Item = &Type> {
    query
        .items
        .iter()
        .filter_map(|item| match item {
            QueryItemSpec::Entity(_) => None,
            QueryItemSpec::Component { ty, .. } => Some(ty.as_ref()),
        })
        .chain(query.filters.iter().map(|filter| &filter.ty))
}

/// 返回查询首项的诊断位置，列表为空时回退到调用点。
///
/// # 参数
/// - `query`: 查询定义
///
/// # 返回值
/// 首个查询项的位置或 `Span::call_site()`。
fn query_span(query: &QuerySpec) -> proc_macro2::Span {
    query
        .items
        .first()
        .map(|item| match item {
            QueryItemSpec::Entity(entity) => entity.span(),
            QueryItemSpec::Component { ty, .. } => ty.span(),
        })
        .unwrap_or_else(proc_macro2::Span::call_site)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quote::ToTokens;

    /// 断言查询标记类型与依赖类型列表来自同一份共享查询定义，且顺序与内容一致。
    #[test]
    fn query_marker_and_dependency_types_come_from_the_same_shared_spec() {
        let parameter: syn::FnArg = syn::parse_quote!(
            rows: query!(Entity, Position, optional Velocity; with Active; without Hidden;)
        );
        let binding = BindingSpec::parse_system_parameter(&parameter).unwrap();
        let BindingSource::Query(query) = &binding.source else {
            panic!("expected a query binding");
        };
        let types = query_dependency_types(query)
            .map(|ty| ty.to_token_stream().to_string())
            .collect::<Vec<_>>();
        assert_eq!(types, ["Position", "Velocity", "Active", "Hidden"]);
        let marker: syn::TypePath =
            syn::parse2(lower_fetched_parameter(&binding).unwrap().0).unwrap();
        let syn::PathArguments::AngleBracketed(arguments) =
            &marker.path.segments.last().unwrap().arguments
        else {
            panic!("expected typed query arguments");
        };
        assert_eq!(
            arguments
                .args
                .iter()
                .map(|argument| argument.to_token_stream().to_string())
                .collect::<Vec<_>>(),
            [
                quote!(::ecsui::__macro_support::ComponentDriver<Position>),
                quote!((
                    ::ecsui::__macro_support::EntityItem,
                    ::ecsui::__macro_support::Read<Position>,
                    ::ecsui::__macro_support::OptionalRead<Velocity>,
                )),
                quote!((
                    ::ecsui::__macro_support::With<Active>,
                    ::ecsui::__macro_support::Without<Hidden>,
                )),
            ]
            .map(|argument| argument.to_string()),
        );
    }
}
