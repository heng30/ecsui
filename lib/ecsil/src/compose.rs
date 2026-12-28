//! `#[compose]` / `#[compose(export)]` 函数与角色参数的归一化 IR。

use syn::parse::{Parse, ParseStream};
use syn::{Block, FnArg, Ident, ItemFn, Pat, ReturnType, Token, Type};

mod keyword {
    syn::custom_keyword!(optional);
    syn::custom_keyword!(with);
    syn::custom_keyword!(without);
}

/// 查询返回条目数与 `with`/`without` 过滤器总数各自允许的上限。
pub const MAX_QUERY_ARITY: usize = 8;

#[derive(Clone)]
pub enum QueryItemIr {
    Entity,
    Component {
        ty: Box<Type>,
        mutable: bool,
        optional: bool,
    },
}

#[derive(Clone)]
pub struct QueryIr {
    pub items: Vec<QueryItemIr>,
    pub with: Vec<Type>,
    pub without: Vec<Type>,
}

impl Parse for QueryIr {
    /// 解析查询签名，归一化可选/可变/借用写法并收集 `with`/`without` 过滤器。
    ///
    /// # 参数
    /// - `input`: 查询签名的 `ParseStream`
    ///
    /// # 返回值
    /// 包含返回条目列表与过滤器列表的 `QueryIr`
    ///
    /// # 错误
    /// 同时声明 `optional` 与 `mut`、重复 `Entity`、条目或过滤器超过上限、无任何条目、过滤器重复或冲突，以及缺少必需组件项或 `with` 过滤器时返回错误
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        use quote::ToTokens;

        let mut items = Vec::new();
        while !input.is_empty()
            && !input.peek(Token![;])
            && !input.peek(keyword::with)
            && !input.peek(keyword::without)
        {
            let mut optional = input.parse::<Option<keyword::optional>>()?.is_some();
            let mut mutable = input.parse::<Option<Token![mut]>>()?.is_some();
            if optional && mutable {
                return Err(input.error("use Option<&mut T> for optional mutable query items"));
            }
            let mut ty: Type = input.parse()?;
            if let Type::Path(path) = &ty
                && let Some(segment) = path.path.segments.last()
                && segment.ident == "Option"
                && let syn::PathArguments::AngleBracketed(args) = &segment.arguments
                && args.args.len() == 1
                && let Some(syn::GenericArgument::Type(inner)) = args.args.first()
            {
                if optional || mutable {
                    return Err(input.error("put the access mode inside Option"));
                }
                optional = true;
                ty = inner.clone();
            }
            let referenced = matches!(ty, Type::Reference(_));
            if let Type::Reference(reference) = ty {
                if mutable || reference.lifetime.is_some() {
                    return Err(input.error("invalid query reference"));
                }
                mutable = reference.mutability.is_some();
                ty = *reference.elem;
            }
            if matches!(&ty, Type::Path(path) if path.path.is_ident("Entity")) {
                if mutable
                    || optional
                    || referenced
                    || items.iter().any(|item| matches!(item, QueryItemIr::Entity))
                {
                    return Err(input.error("Entity must appear at most once as a bare query item"));
                }
                items.push(QueryItemIr::Entity);
            } else {
                items.push(QueryItemIr::Component {
                    ty: Box::new(ty),
                    mutable,
                    optional,
                });
            }
            if items.len() > MAX_QUERY_ARITY {
                return Err(input.error("query has too many returned items"));
            }
            if input.is_empty() || input.peek(Token![;]) {
                break;
            }
            input.parse::<Token![,]>()?;
        }
        if items.is_empty() {
            return Err(input.error("query requires at least one returned item"));
        }
        input.parse::<Option<Token![;]>>()?;
        let mut with = Vec::<Type>::new();
        let mut without = Vec::<Type>::new();
        while !input.is_empty() {
            let required = if input.peek(keyword::with) {
                input.parse::<keyword::with>()?;
                true
            } else {
                input.parse::<keyword::without>()?;
                false
            };
            let equals = input.parse::<Option<Token![=]>>()?.is_some();
            let types = match input.parse::<Type>()? {
                Type::Tuple(tuple) if equals => tuple.elems.into_iter().collect(),
                Type::Paren(paren) if equals => vec![*paren.elem],
                ty => vec![ty],
            };
            if types.is_empty() {
                return Err(input.error("query filter requires at least one component"));
            }
            for ty in types {
                if with.len() + without.len() == MAX_QUERY_ARITY {
                    return Err(input.error("query has too many filters"));
                }
                let key = ty.to_token_stream().to_string();
                if with
                    .iter()
                    .chain(&without)
                    .any(|previous| previous.to_token_stream().to_string() == key)
                {
                    return Err(syn::Error::new_spanned(
                        ty,
                        "duplicate or conflicting query filter",
                    ));
                }
                if required {
                    with.push(ty);
                } else {
                    without.push(ty);
                }
            }
            if equals {
                if !input.is_empty() {
                    input.parse::<Token![,]>()?;
                }
            } else {
                input.parse::<Token![;]>()?;
            }
        }
        if with.is_empty()
            && !items.iter().any(|item| {
                matches!(
                    item,
                    QueryItemIr::Component {
                        optional: false,
                        ..
                    }
                )
            })
        {
            return Err(input.error("query needs a required component item or with filter"));
        }
        Ok(Self {
            items,
            with,
            without,
        })
    }
}

#[derive(Clone)]
pub enum ComposeParamKind {
    Plain(Type),
    ModelRead(Type),
    ModelMut(Type),
    ModelOptional(Type),
    ResourceRead(Type),
    ResourceMut(Type),
    ResourceOptional(Type),
    Prop(Type),
    Query(QueryIr),
    Commands,
    Motion,
    Component { ty: Type, mutable: bool },
    Entity,
    Event(Type),
}

#[derive(Clone)]
pub struct ComposeParamIr {
    pub name: Ident,
    pub kind: ComposeParamKind,
}

#[derive(Clone)]
pub struct ComposeFnIr {
    pub name: Ident,
    pub exported: bool,
    pub params: Vec<ComposeParamIr>,
    pub return_ty: ReturnType,
    pub body: Block,
}

/// 把参数类型中的角色宏（如 `query!`、`model!`、`res!`）解析为对应参数类别。
///
/// # 参数
/// - `ty`: 参数声明的类型
///
/// # 返回值
/// 识别出的 `ComposeParamKind`；非角色宏或未知宏返回包装原类型的 `Plain`
///
/// # 错误
/// 角色宏未用圆括号分隔、无参角色带了参数，或 `model!`/`res!` 内部类型无法解析时返回错误
pub fn parse_role_type(ty: &Type) -> syn::Result<ComposeParamKind> {
    let Type::Macro(mac) = ty else {
        return Ok(ComposeParamKind::Plain(ty.clone()));
    };
    let Some(ident) = mac.mac.path.get_ident() else {
        return Ok(ComposeParamKind::Plain(ty.clone()));
    };
    let name = ident.to_string();
    let tokens = mac.mac.tokens.clone();
    if matches!(
        name.as_str(),
        "query" | "commands" | "entity" | "event" | "res" | "motion" | "component"
    ) && !matches!(mac.mac.delimiter, syn::MacroDelimiter::Paren(_))
    {
        return Err(syn::Error::new_spanned(
            mac,
            "binding roles use parentheses",
        ));
    }
    match name.as_str() {
        "query" => syn::parse2(tokens).map(ComposeParamKind::Query),
        "commands" if tokens.is_empty() => Ok(ComposeParamKind::Commands),
        "entity" if tokens.is_empty() => Ok(ComposeParamKind::Entity),
        "motion" if tokens.is_empty() => Ok(ComposeParamKind::Motion),
        "component" => syn::parse::Parser::parse2(
            |input: syn::parse::ParseStream| {
                let mutable = input.parse::<Option<syn::Token![mut]>>()?.is_some();
                Ok(ComposeParamKind::Component {
                    ty: input.parse()?,
                    mutable,
                })
            },
            tokens,
        ),
        "commands" | "entity" | "motion" => {
            Err(syn::Error::new_spanned(mac, "role takes no arguments"))
        }
        "event" => syn::parse2(tokens).map(ComposeParamKind::Event),
        "model" => {
            let mut iter = tokens.into_iter().peekable();
            let mode = iter.peek().map(ToString::to_string);
            match mode.as_deref() {
                Some("mut") => {
                    iter.next();
                    let inner: Type = syn::parse2(iter.collect())?;
                    Ok(ComposeParamKind::ModelMut(inner))
                }
                Some("optional") => {
                    iter.next();
                    let inner: Type = syn::parse2(iter.collect())?;
                    Ok(ComposeParamKind::ModelOptional(inner))
                }
                _ => {
                    let inner: Type = syn::parse2(iter.collect())?;
                    Ok(ComposeParamKind::ModelRead(inner))
                }
            }
        }
        "res" => {
            let mut iter = tokens.into_iter().peekable();
            let mode = iter.peek().map(ToString::to_string);
            match mode.as_deref() {
                Some("mut") => {
                    iter.next();
                    let inner: Type = syn::parse2(iter.collect())?;
                    Ok(ComposeParamKind::ResourceMut(inner))
                }
                Some("optional") => {
                    iter.next();
                    let inner: Type = syn::parse2(iter.collect())?;
                    Ok(ComposeParamKind::ResourceOptional(inner))
                }
                _ => {
                    let inner: Type = syn::parse2(iter.collect())?;
                    Ok(ComposeParamKind::ResourceRead(inner))
                }
            }
        }
        "prop" => {
            let inner: Type = syn::parse2(tokens)?;
            Ok(ComposeParamKind::Prop(inner))
        }
        _ => Ok(ComposeParamKind::Plain(ty.clone())),
    }
}

/// 把 `#[compose]` 函数的签名与函数体归一化为 `ComposeFnIr`。
///
/// # 参数
/// - `item`: 带 `#[compose]` 的函数项
/// - `exported`: 该函数是否带 `export` 标记
///
/// # 返回值
/// 包含函数名、导出标记、解析后的参数类别、返回类型与函数体的 IR
///
/// # 错误
/// 参数包含 `self`、参数模式不是简单标识符，或参数类型解析失败时返回错误
pub fn parse_compose_fn(item: &ItemFn, exported: bool) -> syn::Result<ComposeFnIr> {
    let mut params = Vec::with_capacity(item.sig.inputs.len());
    for arg in &item.sig.inputs {
        let FnArg::Typed(pat_ty) = arg else {
            return Err(syn::Error::new_spanned(
                arg,
                "`#[compose]` functions cannot take `self`",
            ));
        };
        let Pat::Ident(pat_ident) = pat_ty.pat.as_ref() else {
            return Err(syn::Error::new_spanned(
                &pat_ty.pat,
                "`#[compose]` parameters must be simple identifiers",
            ));
        };
        params.push(ComposeParamIr {
            name: pat_ident.ident.clone(),
            kind: parse_role_type(&pat_ty.ty)?,
        });
    }
    Ok(ComposeFnIr {
        name: item.sig.ident.clone(),
        exported,
        params,
        return_ty: item.sig.output.clone(),
        body: (*item.block).clone(),
    })
}
