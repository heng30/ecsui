//! `@(...)` 布局响应式表达式的共享解析器与归一化器。

use proc_macro2::{Delimiter, Group, Ident, Span, TokenStream, TokenTree};
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::visit_mut::{self, VisitMut};
use syn::{
    Block, Expr, ExprField, ExprPath, LitStr, Member, Token, braced, bracketed, parenthesized,
};

/// 布局响应式占位宏的名字，预处理阶段会把 `@` 表达式改写成该占位宏调用。
pub const PLACEHOLDER: &str = "__ecsui_layout_value";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Axis {
    Width,
    Height,
}

impl Axis {
    /// 把 `width` / `height` 标识符解析为对应的布局轴。
    ///
    /// # 参数
    /// - `ident`: 轴标识符，仅接受 `width` 或 `height`
    ///
    /// # 错误
    /// 其他标识符返回错误
    pub fn parse(ident: &Ident) -> syn::Result<Self> {
        match ident.to_string().as_str() {
            "width" => Ok(Self::Width),
            "height" => Ok(Self::Height),
            _ => Err(syn::Error::new(
                ident.span(),
                "layout dependency axis must be `width` or `height`",
            )),
        }
    }

    /// 返回该轴对应的标识符，并沿用给定源码位置。
    ///
    /// # 参数
    /// - `span`: 生成标识符使用的源码位置
    ///
    /// # 返回值
    /// `width` 或 `height` 标识符
    pub fn ident(self, span: Span) -> Ident {
        Ident::new(
            match self {
                Self::Width => "width",
                Self::Height => "height",
            },
            span,
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Source {
    Nearest,
    Named(String),
}

#[derive(Clone, Debug)]
pub struct Dependency {
    pub source: Source,
    pub axis: Axis,
    pub alias: Option<Ident>,
    pub span: Span,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum BindingKey {
    Bare(String),
    Field(String, Axis),
}

impl BindingKey {
    /// 返回用于诊断信息的可读键名（如 `width`、`card.height`）。
    pub fn display(&self) -> String {
        match self {
            Self::Bare(name) => name.clone(),
            Self::Field(name, Axis::Width) => format!("{name}.width"),
            Self::Field(name, Axis::Height) => format!("{name}.height"),
        }
    }
}

impl Dependency {
    /// 计算该依赖在重写函数体时使用的绑定键：有别名时用别名，否则按来源与轴生成。
    pub fn binding_key(&self) -> BindingKey {
        if let Some(alias) = &self.alias {
            return BindingKey::Bare(alias.to_string());
        }
        match &self.source {
            Source::Nearest => BindingKey::Bare(self.axis.ident(self.span).to_string()),
            Source::Named(name) => BindingKey::Field(name.clone(), self.axis),
        }
    }

    /// 判断两个依赖是否具有相同的来源与轴（忽略别名与源码位置）。
    pub fn same_source(&self, other: &Self) -> bool {
        self.source == other.source && self.axis == other.axis
    }
}

impl Parse for Dependency {
    /// 解析 `id(name).axis` 或最近的轴，以及可选的 `as alias` 后缀。
    ///
    /// # 参数
    /// - `input`: 待解析的 `ParseStream`
    ///
    /// # 返回值
    /// 包含来源、轴、可选别名与源码位置的 `Dependency`
    ///
    /// # 错误
    /// `id(...)` 参数不是单个标识符/字符串字面量、参数多于一，或轴名不是 `width`/`height` 时返回错误
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let first: Ident = input.parse()?;
        let span = first.span();
        let (source, axis) = if first == "id" {
            let args;
            parenthesized!(args in input);
            let name = if args.peek(LitStr) {
                args.parse::<LitStr>()?.value()
            } else {
                args.parse::<Ident>()?.to_string()
            };
            if !args.is_empty() {
                return Err(args.error("id(...) accepts one identifier or string literal"));
            }
            input.parse::<Token![.]>()?;
            let axis_ident: Ident = input.parse()?;
            (Source::Named(name), Axis::parse(&axis_ident)?)
        } else {
            (Source::Nearest, Axis::parse(&first)?)
        };
        let alias = if input.peek(Token![as]) {
            input.parse::<Token![as]>()?;
            Some(input.parse()?)
        } else {
            None
        };
        Ok(Self {
            source,
            axis,
            alias,
            span,
        })
    }
}

#[derive(Clone)]
pub struct LayoutValue {
    pub dependencies: Vec<Dependency>,
    pub body: Block,
}

impl Parse for LayoutValue {
    /// 解析 `[deps] { body }` 形式的布局表达式。
    ///
    /// # 参数
    /// - `input`: 待解析的 `ParseStream`
    ///
    /// # 返回值
    /// 包含依赖列表与函数体的 `LayoutValue`
    ///
    /// # 错误
    /// 依赖为空或超过四项、字符串 ID 缺少 `as` 别名、绑定键重复、表达式尾部有多余 token，或函数体语法错误时返回错误
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let deps;
        bracketed!(deps in input);
        let dependencies = deps
            .parse_terminated(Dependency::parse, Token![,])?
            .into_iter()
            .collect::<Vec<_>>();
        if dependencies.is_empty() {
            return Err(deps.error("layout binding requires at least one dependency"));
        }
        if dependencies.len() > 4 {
            return Err(deps.error("layout binding supports at most four dependencies"));
        }
        let body_content;
        let brace = braced!(body_content in input);
        let body = Block {
            brace_token: brace,
            stmts: body_content.call(Block::parse_within)?,
        };
        if !input.is_empty() {
            return Err(input.error("unexpected tokens after layout expression"));
        }

        let mut keys = std::collections::BTreeSet::new();
        for dependency in &dependencies {
            if let Source::Named(name) = &dependency.source
                && syn::parse_str::<Ident>(name).is_err()
                && dependency.alias.is_none()
            {
                return Err(syn::Error::new(
                    dependency.span,
                    "string layout IDs require an `as alias` binding",
                ));
            }
            let key = dependency.binding_key();
            if !keys.insert(key.clone()) {
                return Err(syn::Error::new(
                    dependency.span,
                    format!("duplicate layout dependency `{}`", key.display()),
                ));
            }
        }

        Ok(Self { dependencies, body })
    }
}

impl LayoutValue {
    /// 若表达式是 `__ecsui_layout_value!` 占位宏调用则解析其内容，否则返回 `None`。
    ///
    /// # 参数
    /// - `expr`: 待检查的表达式
    ///
    /// # 返回值
    /// 表达式为布局占位宏时返回 `Some(LayoutValue)`，否则返回 `None`
    ///
    /// # 错误
    /// 占位宏内的 token 不是合法布局表达式时返回错误
    pub fn parse_expr(expr: &Expr) -> syn::Result<Option<Self>> {
        let Expr::Macro(expr) = expr else {
            return Ok(None);
        };
        if !expr.mac.path.is_ident(PLACEHOLDER) {
            return Ok(None);
        }
        syn::parse2(expr.mac.tokens.clone()).map(Some)
    }

    /// 按绑定键到标识符的映射重写函数体内的布局依赖引用。
    ///
    /// # 参数
    /// - `replacements`: 每个绑定键对应的替换标识符
    ///
    /// # 错误
    /// 函数体引用了未在依赖列表中声明的布局键时返回错误
    pub fn rewrite_body(&mut self, replacements: &[(BindingKey, Ident)]) -> syn::Result<()> {
        let mut rewriter = BodyRewriter {
            replacements,
            error: None,
        };
        rewriter.visit_block_mut(&mut self.body);
        if let Some(error) = rewriter.error {
            return Err(error);
        }
        Ok(())
    }
}

struct BodyRewriter<'a> {
    replacements: &'a [(BindingKey, Ident)],
    error: Option<syn::Error>,
}

impl BodyRewriter<'_> {
    /// 在替换表中查找绑定键对应的替换标识符。
    fn replacement(&self, key: &BindingKey) -> Option<&Ident> {
        self.replacements
            .iter()
            .find_map(|(candidate, ident)| (candidate == key).then_some(ident))
    }

    /// 记录第一条未声明布局键的错误，后续错误不再覆盖。
    ///
    /// # 参数
    /// - `span`: 出错位置
    /// - `key`: 未声明的布局绑定键
    fn reject(&mut self, span: Span, key: BindingKey) {
        if self.error.is_none() {
            self.error = Some(syn::Error::new(
                span,
                format!(
                    "layout value `{}` is not declared in the `@` dependency list",
                    key.display()
                ),
            ));
        }
    }
}

impl VisitMut for BodyRewriter<'_> {
    /// 改写表达式中的布局依赖路径与 `x.width`/`x.height` 字段访问，并检查未声明键。
    ///
    /// # 参数
    /// - `expr`: 待改写的表达式节点
    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        if let Expr::Path(ExprPath {
            path, qself: None, ..
        }) = expr
            && let Some(ident) = path.get_ident()
        {
            let key = BindingKey::Bare(ident.to_string());
            if let Some(replacement) = self.replacement(&key).cloned() {
                *expr = syn::parse_quote_spanned! {ident.span()=> #replacement};
                return;
            }
            if matches!(ident.to_string().as_str(), "width" | "height") {
                self.reject(ident.span(), key);
                return;
            }
        }

        if let Expr::Field(ExprField {
            base,
            member: Member::Named(member),
            ..
        }) = expr
            && matches!(member.to_string().as_str(), "width" | "height")
            && let Expr::Path(ExprPath {
                path, qself: None, ..
            }) = base.as_ref()
            && let Some(source) = path.get_ident()
        {
            let axis = Axis::parse(member).expect("width/height already checked");
            let key = BindingKey::Field(source.to_string(), axis);
            if let Some(replacement) = self.replacement(&key).cloned() {
                *expr = syn::parse_quote_spanned! {member.span()=> #replacement};
            } else {
                self.reject(member.span(), key);
            }
            return;
        }
        visit_mut::visit_expr_mut(self, expr);
    }
}

/// 在 `xrune` 解析前，把 `@width { ... }` / `@(width, id(card).height) { ... }`
/// 属性语法改写为 `__ecsui_layout_value!([...] { ... })` 占位符。
pub fn preprocess(input: TokenStream) -> syn::Result<TokenStream> {
    rewrite_stream(input, false).map(|(stream, _)| stream)
}

/// 递归重写 token 流中的布局表达式，并报告是否发生改动。
///
/// # 参数
/// - `input`: 待扫描的 token 流
/// - `allow_layout`: 当前层级是否允许出现布局表达式（仅圆括号分组内允许）
///
/// # 返回值
/// 改写后的 token 流及是否存在改动的布尔值
///
/// # 错误
/// 布局表达式语法错误时返回错误
fn rewrite_stream(input: TokenStream, allow_layout: bool) -> syn::Result<(TokenStream, bool)> {
    let tokens = input.into_iter().collect::<Vec<_>>();
    let mut output = TokenStream::new();
    let mut changed = false;
    let mut index = 0;
    while index < tokens.len() {
        if allow_layout
            && is_at(&tokens[index])
            && let Some((consumed, replacement)) = rewrite_layout_value(&tokens[index + 1..])?
        {
            output.extend(replacement);
            changed = true;
            index += consumed + 1;
            continue;
        }

        match &tokens[index] {
            TokenTree::Group(group) => {
                let (inner, inner_changed) =
                    rewrite_stream(group.stream(), group.delimiter() == Delimiter::Parenthesis)?;
                if inner_changed {
                    let mut rewritten = Group::new(group.delimiter(), inner);
                    rewritten.set_span(group.span());
                    output.extend([TokenTree::Group(rewritten)]);
                    changed = true;
                } else {
                    output.extend([TokenTree::Group(group.clone())]);
                }
            }
            token => output.extend([token.clone()]),
        }
        index += 1;
    }
    Ok((output, changed))
}

/// 判断 token 是否为 `@` 标点。
fn is_at(token: &TokenTree) -> bool {
    matches!(token, TokenTree::Punct(punct) if punct.as_char() == '@')
}

/// 尝试从 token 流开头解析一个 `@` 布局表达式并替换为占位宏调用。
///
/// # 参数
/// - `tokens`: `@` 之后的 token 切片
///
/// # 返回值
/// 匹配布局表达式时返回 `Some((消费的 token 数, 占位宏 token 流))`，否则返回 `None`
///
/// # 错误
/// `as` 后缺少别名标识符时返回错误
fn rewrite_layout_value(tokens: &[TokenTree]) -> syn::Result<Option<(usize, TokenStream)>> {
    let Some(first) = tokens.first() else {
        return Ok(None);
    };
    let mut body_index = match first {
        TokenTree::Ident(ident) if ident == "width" || ident == "height" => 1,
        TokenTree::Ident(ident) if ident == "id" => {
            if tokens.len() < 5 {
                return Ok(None);
            }
            let valid = matches!(&tokens[1], TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis)
                && matches!(&tokens[2], TokenTree::Punct(p) if p.as_char() == '.')
                && matches!(&tokens[3], TokenTree::Ident(axis) if axis == "width" || axis == "height");
            if !valid {
                return Ok(None);
            }
            4
        }
        TokenTree::Group(group) if group.delimiter() == Delimiter::Parenthesis => {
            let Some(TokenTree::Group(body)) = tokens.get(1) else {
                return Ok(None);
            };
            if body.delimiter() != Delimiter::Brace {
                return Ok(None);
            }
            return Ok(Some(make_placeholder(group.stream(), body, 2)));
        }
        _ => return Ok(None),
    };
    if matches!(tokens.get(body_index), Some(TokenTree::Ident(as_token)) if as_token == "as") {
        if !matches!(tokens.get(body_index + 1), Some(TokenTree::Ident(_))) {
            return Err(syn::Error::new(
                tokens[body_index].span(),
                "layout dependency alias requires an identifier",
            ));
        }
        body_index += 2;
    }
    let Some(TokenTree::Group(body)) = tokens.get(body_index) else {
        return Ok(None);
    };
    if body.delimiter() != Delimiter::Brace {
        return Ok(None);
    }

    let dependency_tokens = tokens[..body_index].iter().cloned().collect();
    Ok(Some(make_placeholder(
        dependency_tokens,
        body,
        body_index + 1,
    )))
}

/// 构造 `__ecsui_layout_value!([依赖] { 函数体 })` 占位宏调用。
///
/// # 参数
/// - `dependency_tokens`: 方括号内的依赖 token
/// - `body`: 花括号函数体分组
/// - `consumed`: 该表达式在原始 token 流中消费的 token 数
///
/// # 返回值
/// 消费的 token 数与占位宏 token 流
fn make_placeholder(
    dependency_tokens: TokenStream,
    body: &Group,
    consumed: usize,
) -> (usize, TokenStream) {
    let mut args = TokenStream::new();
    args.extend([TokenTree::Group(Group::new(
        Delimiter::Bracket,
        dependency_tokens,
    ))]);
    args.extend([TokenTree::Group(body.clone())]);
    let placeholder = Ident::new(PLACEHOLDER, Span::call_site());
    (consumed, quote! { #placeholder!(#args) })
}

/// 判断表达式是否为布局响应式占位宏调用。
pub fn is_layout_placeholder(expr: &Expr) -> bool {
    matches!(expr, Expr::Macro(expr) if expr.mac.path.is_ident(PLACEHOLDER))
}
