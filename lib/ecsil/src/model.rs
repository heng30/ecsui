//! `#[model]` 结构体与固有 `impl` 块的归一化 IR。

use syn::{
    Attribute, Block, Fields, FnArg, Ident, ImplItem, ItemImpl, ItemStruct, Meta, ReturnType, Type,
};

#[derive(Clone)]
pub struct ModelFieldIr {
    pub name: Ident,
    pub ty: Type,
    pub observed: bool,
    pub persisted: bool,
    pub export_skipped: bool,
    pub owned_child_ty: Option<Type>,
}

#[derive(Clone)]
pub struct ModelStructIr {
    pub name: Ident,
    pub exported: bool,
    pub persistence_key: Option<String>,
    pub fields: Vec<ModelFieldIr>,
}

#[derive(Clone)]
pub struct ModelMethodParamIr {
    pub name: Ident,
    pub ty: Type,
}

#[derive(Clone)]
pub struct ModelMethodIr {
    pub name: Ident,
    pub mut_self: bool,
    pub is_effects: bool,
    pub params: Vec<ModelMethodParamIr>,
    pub return_ty: ReturnType,
    pub body: Block,
}

#[derive(Clone)]
pub struct ModelImplIr {
    pub self_ty: Type,
    pub methods: Vec<ModelMethodIr>,
}

/// 判断属性列表中是否存在路径标识符等于 `name` 的属性。
///
/// # 参数
/// - `attrs`: 待检查的属性列表
/// - `name`: 要匹配的属性路径名
///
/// # 返回值
/// 存在匹配属性时返回 `true`
pub fn has_attr(attrs: &[Attribute], name: &str) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident(name))
}

/// 判断属性列表是否包含 `#[export(skip)]`。
///
/// # 参数
/// - `attrs`: 待检查的属性列表
///
/// # 返回值
/// 存在 `export` 列表属性且其 token（去除首尾空白）等于 `skip` 时返回 `true`
pub fn has_export_skip(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("export") {
            return false;
        }
        let Meta::List(list) = &attr.meta else {
            return false;
        };
        list.tokens.to_string().trim() == "skip"
    })
}

/// 从 `model!(owned T)` 宏类型中提取拥有所有权的子模型类型 `T`。
///
/// # 参数
/// - `ty`: 字段类型
///
/// # 返回值
/// 当类型是 `model!(owned ...)` 且内部可解析为类型时返回 `Some(T)`，否则返回 `None`
fn parse_owned_child_type(ty: &Type) -> Option<Type> {
    let Type::Macro(mac) = ty else {
        return None;
    };
    if !mac.mac.path.is_ident("model") {
        return None;
    }
    let tokens = mac.mac.tokens.clone();
    let mut iter = tokens.into_iter();
    let first = iter.next()?;
    if first.to_string() != "owned" {
        return None;
    }
    let rest: proc_macro2::TokenStream = iter.collect();
    syn::parse2::<Type>(rest).ok()
}

/// 解析 `#[model]` 结构体的字段与相关属性。
///
/// # 参数
/// - `item`: 待解析的结构体项
/// - `exported`: 该模型是否带 `export` 标记
/// - `persistence_key`: 可选的持久化键
///
/// # 返回值
/// 包含结构体名、导出标记、持久化键与字段 IR 列表的结果
///
/// # 错误
/// 结构体不是具名字段形式，或某个字段缺少标识符时返回错误
pub fn parse_model_struct(
    item: &ItemStruct,
    exported: bool,
    persistence_key: Option<String>,
) -> syn::Result<ModelStructIr> {
    let Fields::Named(named) = &item.fields else {
        return Err(syn::Error::new_spanned(
            item,
            "`#[model]` requires a struct with named fields",
        ));
    };
    let mut fields = Vec::with_capacity(named.named.len());
    for field in &named.named {
        let name = field
            .ident
            .clone()
            .ok_or_else(|| syn::Error::new_spanned(field, "expected named field"))?;
        fields.push(ModelFieldIr {
            name,
            ty: field.ty.clone(),
            observed: has_attr(&field.attrs, "observe"),
            persisted: has_attr(&field.attrs, "persist"),
            export_skipped: has_export_skip(&field.attrs),
            owned_child_ty: parse_owned_child_type(&field.ty),
        });
    }
    Ok(ModelStructIr {
        name: item.ident.clone(),
        exported,
        persistence_key,
        fields,
    })
}

/// 解析 `#[model]` 固有 `impl` 块中的方法签名与函数体。
///
/// # 参数
/// - `item`: 待解析的 `impl` 项
///
/// # 返回值
/// 包含 `self` 类型与各方法 IR 的结果；非函数项被忽略
///
/// # 错误
/// 方法参数模式不是简单标识符时返回错误
pub fn parse_model_impl(item: &ItemImpl) -> syn::Result<ModelImplIr> {
    let mut methods = Vec::new();
    for impl_item in &item.items {
        let ImplItem::Fn(func) = impl_item else {
            continue;
        };
        let is_effects = has_attr(&func.attrs, "effects");
        let mut mut_self = false;
        let mut params = Vec::new();
        for arg in &func.sig.inputs {
            match arg {
                FnArg::Receiver(recv) => {
                    mut_self = recv.mutability.is_some()
                        || matches!(recv.kind, syn::ReceiverKind::Reference(_, _, Some(_)));
                }
                FnArg::Typed(pat_ty) => {
                    let syn::Pat::Ident(pat_ident) = pat_ty.pat.as_ref() else {
                        return Err(syn::Error::new_spanned(
                            &pat_ty.pat,
                            "model method parameters must be simple identifiers",
                        ));
                    };
                    params.push(ModelMethodParamIr {
                        name: pat_ident.ident.clone(),
                        ty: (*pat_ty.ty).clone(),
                    });
                }
            }
        }
        methods.push(ModelMethodIr {
            name: func.sig.ident.clone(),
            mut_self,
            is_effects,
            params,
            return_ty: func.sig.output.clone(),
            body: func.block.clone(),
        });
    }
    Ok(ModelImplIr {
        self_ty: (*item.self_ty).clone(),
        methods,
    })
}
