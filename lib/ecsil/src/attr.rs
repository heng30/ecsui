//! `style!` 属性列表：括号内的 `name: value` 序列，`$` 标记响应式求值。

use syn::parse::{Parse, ParseStream};

/// 一条属性：可选的字段名、值，以及值前是否带 `$`。
pub struct DsAttr {
    pub name: Option<syn::Ident>,
    pub value: syn::Expr,
    pub reactive: bool,
}

/// `(a: v, b: w)` 形式的属性列表；没有括号时为空。
pub struct DsAttrs {
    pub attrs: Vec<DsAttr>,
}

impl Parse for DsAttr {
    /// 解析单条属性：可选的 `name:` 前缀后跟一个值表达式。
    ///
    /// # 参数
    /// - `input`: 待解析的 `ParseStream`
    ///
    /// # 返回值
    /// 带可选字段名、值表达式与响应式标记的 `DsAttr`
    ///
    /// # 错误
    /// 值不是合法的 `syn::Expr` 时返回错误
    fn parse(input: ParseStream) -> syn::Result<Self> {
        if input.peek(syn::Ident) && input.peek2(syn::Token![:]) {
            let name = input.parse::<syn::Ident>()?;
            input.parse::<syn::Token![:]>()?;
            let (value, reactive) = attr_value(input)?;
            Ok(Self {
                name: Some(name),
                value,
                reactive,
            })
        } else {
            let (value, reactive) = attr_value(input)?;
            Ok(Self {
                name: None,
                value,
                reactive,
            })
        }
    }
}

impl Parse for DsAttrs {
    /// 解析可选的括号属性列表，无括号时得到空列表。
    ///
    /// # 参数
    /// - `input`: 待解析的 `ParseStream`
    ///
    /// # 返回值
    /// 包含所有解析出的 `DsAttr` 的 `DsAttrs`
    ///
    /// # 错误
    /// 任一属性解析失败或括号内出现非法 token 时返回错误
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut attrs = Vec::new();
        if input.peek(syn::token::Paren) {
            let params;
            syn::parenthesized!(params in input);
            while !params.is_empty() {
                attrs.push(params.parse()?);
                if params.peek(syn::Token![,]) {
                    params.parse::<syn::Token![,]>()?;
                }
            }
        }
        Ok(Self { attrs })
    }
}

/// 解析一个值，剥掉可选的 `$` 前缀并报告它是否响应式。
fn attr_value(input: ParseStream) -> syn::Result<(syn::Expr, bool)> {
    if input.peek(syn::Token![$]) {
        input.parse::<syn::Token![$]>()?;
        if input.peek(syn::token::Brace) {
            return Ok((syn::Expr::Block(input.parse()?), true));
        }
        return Ok((input.parse::<syn::Expr>()?, true));
    }
    Ok((input.parse::<syn::Expr>()?, false))
}
