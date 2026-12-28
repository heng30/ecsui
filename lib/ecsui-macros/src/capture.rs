#[allow(unused_imports)]
use quote::quote;
#[allow(unused_imports)]
use syn::visit_mut::VisitMut;

/// 将表达式源码中捕获变量的自由使用改写为共享值绑定。
///
/// # 参数
/// - `output`: 待改写的表达式词法流
/// - `captures`: 需要包裹的捕获变量名
///
/// # 返回值
/// 没有捕获时原样返回；否则返回改写后表达式文本，解析失败时返回编译错误词法流。
#[allow(dead_code)]
pub(crate) fn capture_output(
    output: proc_macro2::TokenStream,
    captures: Vec<syn::Ident>,
) -> proc_macro2::TokenStream {
    if captures.is_empty() {
        return output;
    }
    let mut output: syn::Expr = match syn::parse2(output) {
        Ok(output) => output,
        Err(error) => return error.to_compile_error(),
    };
    BoundCaptureRewriter { captures }.visit_expr_mut(&mut output);
    quote!(#output)
}

/// 剥离绑定包装前缀 `__ecsui_bind(...)` 并返回普通与 prop 捕获名及剩余词法流。
///
/// # 参数
/// - `input`: 可能带绑定包装的宏输入词法流
///
/// # 返回值
/// 返回 `(全部捕获名, prop 捕获名, 剩余词法流)`；没有 `__ecsui_bind` 标记时前两项为空并原样返回输入。
///
/// # 错误
/// 标记后缺少圆括号绑定名单、名单语法非法、或缺少终止 `;` 时返回 `Err`。
#[allow(dead_code)]
pub(crate) fn strip_bound_captures(
    input: proc_macro2::TokenStream,
) -> syn::Result<(Vec<syn::Ident>, Vec<syn::Ident>, proc_macro2::TokenStream)> {
    use proc_macro2::{Delimiter, TokenTree};
    let mut iter = input.clone().into_iter();
    let Some(TokenTree::Ident(marker)) = iter.next() else {
        return Ok((Vec::new(), Vec::new(), input));
    };
    if marker != "__ecsui_bind" {
        return Ok((Vec::new(), Vec::new(), input));
    }
    let Some(TokenTree::Group(group)) = iter.next() else {
        return Err(syn::Error::new_spanned(marker, "expected bound names"));
    };
    if group.delimiter() != Delimiter::Parenthesis {
        return Err(syn::Error::new_spanned(group, "expected bound names"));
    }
    let names = syn::parse::Parser::parse2(
        syn::punctuated::Punctuated::<CaptureName, syn::Token![,]>::parse_terminated,
        group.stream(),
    )?;
    let Some(TokenTree::Punct(end)) = iter.next() else {
        return Err(syn::Error::new_spanned(
            marker,
            "expected `;` after bound names",
        ));
    };
    if end.as_char() != ';' {
        return Err(syn::Error::new_spanned(
            end,
            "expected `;` after bound names",
        ));
    }
    let props = names
        .iter()
        .filter(|name| name.prop)
        .map(|name| name.name.clone())
        .collect();
    Ok((
        names.into_iter().map(|name| name.name).collect(),
        props,
        iter.collect(),
    ))
}

#[allow(dead_code)]
struct CaptureName {
    name: syn::Ident,
    prop: bool,
}

#[allow(dead_code)]
impl syn::parse::Parse for CaptureName {
    /// 解析 `name` 或 `prop(name)` 形式的捕获名。
    ///
    /// # 参数
    /// - `input`: 捕获名解析流
    ///
    /// # 返回值
    /// 普通捕获或标记为 prop 的捕获项。
    ///
    /// # 错误
    /// 标识符解析失败，或 `prop(...)` 内包含多个或缺失名称时返回 `Err`。
    fn parse(input: syn::parse::ParseStream<'_>) -> syn::Result<Self> {
        let name: syn::Ident = input.parse()?;
        if name == "prop" && input.peek(syn::token::Paren) {
            let body;
            syn::parenthesized!(body in input);
            let name = body.parse()?;
            if !body.is_empty() {
                return Err(body.error("expected one prop name"));
            }
            Ok(Self { name, prop: true })
        } else {
            Ok(Self { name, prop: false })
        }
    }
}

#[allow(dead_code)]
struct BoundCaptureRewriter {
    captures: Vec<syn::Ident>,
}

#[allow(dead_code)]
impl BoundCaptureRewriter {
    /// 将表达式中对捕获变量的自由使用包裹为局部 `SharedValue` 绑定。
    ///
    /// # 参数
    /// - `expr`: 待改写的表达式，原地替换
    fn wrap(&self, expr: &mut syn::Expr) {
        let captures: Vec<_> = self
            .captures
            .iter()
            .filter(|name| FreeCaptureUse::contains(expr, name))
            .collect();
        if captures.is_empty() {
            return;
        }
        let original = core::mem::replace(expr, syn::parse_quote!(()));
        *expr = syn::parse_quote!({
            #(let #captures = ::ecsui::core::model::SharedValue::share(&#captures);)*
            #original
        });
    }

    /// 将事件回调表达式中用到的捕获变量提升为共享所有者并注册绑定依赖。
    ///
    /// # 参数
    /// - `expr`: 待改写的事件回调表达式，原地替换
    fn wrap_event(&self, expr: &mut syn::Expr) {
        let captures: Vec<_> = self
            .captures
            .iter()
            .filter(|name| FreeCaptureUse::contains(expr, name))
            .collect();
        if captures.is_empty() {
            return;
        }
        let owners: Vec<_> = captures
            .iter()
            .map(|name| {
                quote::format_ident!(
                    "__ecsui_capture_owner_{name}",
                    span = proc_macro2::Span::mixed_site()
                )
            })
            .collect();
        let original = core::mem::replace(expr, syn::parse_quote!(()));
        let callback = syn::Ident::new("__ecsui_bound_callback", proc_macro2::Span::mixed_site());
        let registered = owners.iter().fold(
            quote!(#callback),
            |value, owner| quote!(#value.require_binding(&#owner)),
        );
        *expr = syn::parse_quote!({
            #(let #owners = ::ecsui::core::model::SharedValue::share(&#captures);)*
            let #callback = {
                #(let #captures = ::ecsui::core::model::SharedValue::share(&#captures);)*
                #original
            };
            #registered
        });
    }
}

pub(crate) struct FreeCaptureUse<'a> {
    name: &'a syn::Ident,
    found: bool,
    shadowed: bool,
}

impl<'a> FreeCaptureUse<'a> {
    /// 判断模式是否绑定指定标识符。
    ///
    /// # 参数
    /// - `name`: 待查找的变量名
    /// - `pat`: 待检查的模式
    ///
    /// # 返回值
    /// 模式中任一处以该名称绑定时返回 `true`。
    pub(crate) fn bound_by(name: &'a syn::Ident, pat: &syn::Pat) -> bool {
        Self {
            name,
            found: false,
            shadowed: false,
        }
        .pattern_binds(pat)
    }
    /// 判断表达式中是否存在该标识符的自由使用（未被内部模式遮蔽）。
    ///
    /// # 参数
    /// - `expr`: 待检查表达式
    /// - `name`: 待查找变量名
    ///
    /// # 返回值
    /// 表达式自由引用该名称时返回 `true`。
    pub(crate) fn contains(expr: &syn::Expr, name: &'a syn::Ident) -> bool {
        use syn::visit::Visit;
        let mut visitor = Self {
            name,
            found: false,
            shadowed: false,
        };
        visitor.visit_expr(expr);
        visitor.found
    }

    /// 在模式树中查找绑定指定标识符的位置。
    ///
    /// # 参数
    /// - `pat`: 待检查模式
    ///
    /// # 返回值
    /// 模式绑定该名称时返回 `true`。
    fn pattern_binds(&self, pat: &syn::Pat) -> bool {
        use syn::visit::Visit;

        struct BindingFinder<'a> {
            name: &'a syn::Ident,
            found: bool,
        }

        impl<'ast> Visit<'ast> for BindingFinder<'_> {
            /// 检查 `PatIdent` 是否绑定目标名称并继续访问子模式。
            ///
            /// # 参数
            /// - `pat`: 访问到的标识符模式
            fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
                if pat.ident == *self.name {
                    self.found = true;
                }
                syn::visit::visit_pat_ident(self, pat);
            }
        }

        let mut finder = BindingFinder {
            name: self.name,
            found: false,
        };
        finder.visit_pat(pat);
        finder.found
    }

    /// 访问条件表达式，处理 `let` 链与 `&&` 左侧绑定的短时遮蔽。
    ///
    /// # 参数
    /// - `condition`: 条件表达式
    ///
    /// # 返回值
    /// 该条件是否在成功路径上绑定目标标识符。
    fn visit_condition(&mut self, condition: &syn::Expr) -> bool {
        use syn::visit::Visit;

        match condition {
            syn::Expr::Let(let_expr) => {
                self.visit_expr(&let_expr.expr);
                self.pattern_binds(&let_expr.pat)
            }
            syn::Expr::Binary(binary) if matches!(binary.op, syn::BinOp::And(_)) => {
                let left_binds = self.visit_condition(&binary.left);
                let was_shadowed = self.shadowed;
                self.shadowed |= left_binds;
                let right_binds = self.visit_condition(&binary.right);
                self.shadowed = was_shadowed;
                left_binds || right_binds
            }
            _ => {
                self.visit_expr(condition);
                false
            }
        }
    }

    /// 检查标准 `format!`/`format_args!` 调用是否隐式引用目标标识符。
    ///
    /// # 参数
    /// - `macro_call`: 待检查的宏调用
    ///
    /// # 返回值
    /// 若该宏是标准格式化宏则返回 `true`，同时可能将 `found` 置为 `true`；非标准路径或格式非法时返回 `false`。
    fn visit_format_macro(&mut self, macro_call: &syn::Macro) -> bool {
        use syn::parse::Parser;
        use syn::visit::Visit;

        let segments = &macro_call.path.segments;
        let standard_path = segments.len() == 1
            || (macro_call.path.leading_colon.is_some()
                && segments.len() == 2
                && segments.first().is_some_and(|segment| {
                    segment.ident == "std" || segment.ident == "alloc" || segment.ident == "core"
                }));
        if !standard_path
            || !segments
                .last()
                .is_some_and(|segment| segment.ident == "format" || segment.ident == "format_args")
        {
            return false;
        }
        let parser = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        let Ok(arguments) = parser.parse2(macro_call.tokens.clone()) else {
            return false;
        };
        let Some(syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(literal),
            ..
        })) = arguments.first()
        else {
            return false;
        };
        let mut explicitly_named = false;
        for argument in arguments.iter().skip(1) {
            if let syn::Expr::Assign(assign) = argument
                && let syn::Expr::Path(path) = &*assign.left
                && path.qself.is_none()
                && path.path.is_ident(self.name)
            {
                explicitly_named = true;
                self.visit_expr(&assign.right);
            } else {
                self.visit_expr(argument);
            }
        }
        if !self.shadowed
            && !explicitly_named
            && format_literal_uses_ident(&literal.value(), &self.name.to_string())
        {
            self.found = true;
        }
        true
    }
}

impl<'ast> syn::visit::Visit<'ast> for FreeCaptureUse<'_> {
    /// 将未遮蔽的同名路径表达式记录为自由捕获使用。
    ///
    /// # 参数
    /// - `path`: 访问到的路径表达式
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if !self.shadowed && path.qself.is_none() && path.path.is_ident(self.name) {
            self.found = true;
        }
    }

    /// 按语句顺序访问代码块，并在每条 `let` 后更新模式遮蔽状态。
    ///
    /// # 参数
    /// - `block`: 待访问代码块
    fn visit_block(&mut self, block: &'ast syn::Block) {
        let was_shadowed = self.shadowed;
        for statement in &block.stmts {
            match statement {
                syn::Stmt::Local(local) => {
                    if let Some(init) = &local.init {
                        self.visit_expr(&init.expr);
                        if let Some((_, diverge)) = &init.diverge {
                            self.visit_expr(diverge);
                        }
                    }
                    self.shadowed |= self.pattern_binds(&local.pat);
                }
                syn::Stmt::Item(_) => {}
                syn::Stmt::Expr(expr, _) => self.visit_expr(expr),
                syn::Stmt::Macro(statement) => self.visit_macro(&statement.mac),
            }
        }
        self.shadowed = was_shadowed;
    }

    /// 访问闭包体，并把闭包参数视为块内的遮蔽绑定。
    ///
    /// # 参数
    /// - `closure`: 待访问闭包表达式
    fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
        let was_shadowed = self.shadowed;
        self.shadowed |= closure.inputs.iter().any(|pat| self.pattern_binds(pat));
        self.visit_expr(&closure.body);
        self.shadowed = was_shadowed;
    }

    /// 访问 `for` 循环迭代器与循环体，并把循环模式视为遮蔽绑定。
    ///
    /// # 参数
    /// - `loop_expr`: 待访问的 `for` 表达式
    fn visit_expr_for_loop(&mut self, loop_expr: &'ast syn::ExprForLoop) {
        self.visit_expr(&loop_expr.expr);
        let was_shadowed = self.shadowed;
        self.shadowed |= self.pattern_binds(&loop_expr.pat);
        self.visit_block(&loop_expr.body);
        self.shadowed = was_shadowed;
    }

    /// 访问 `if` 条件与分支，并把条件中 `let` 模式绑定视为仅作用于 `then` 分支的遮蔽。
    ///
    /// # 参数
    /// - `if_expr`: 待访问的 `if` 表达式
    fn visit_expr_if(&mut self, if_expr: &'ast syn::ExprIf) {
        let binds = self.visit_condition(&if_expr.cond);
        let was_shadowed = self.shadowed;
        self.shadowed |= binds;
        self.visit_block(&if_expr.then_branch);
        self.shadowed = was_shadowed;
        if let Some((_, else_branch)) = &if_expr.else_branch {
            self.visit_expr(else_branch);
        }
    }

    /// 访问 `while` 条件与循环体，并把条件中 `let` 模式绑定视为循环体遮蔽。
    ///
    /// # 参数
    /// - `while_expr`: 待访问的 `while` 表达式
    fn visit_expr_while(&mut self, while_expr: &'ast syn::ExprWhile) {
        let binds = self.visit_condition(&while_expr.cond);
        let was_shadowed = self.shadowed;
        self.shadowed |= binds;
        self.visit_block(&while_expr.body);
        self.shadowed = was_shadowed;
    }

    /// 访问 `match` 被匹配表达式与各分支，并按分支模式与守卫处理遮蔽。
    ///
    /// # 参数
    /// - `match_expr`: 待访问的 `match` 表达式
    fn visit_expr_match(&mut self, match_expr: &'ast syn::ExprMatch) {
        self.visit_expr(&match_expr.expr);
        for arm in &match_expr.arms {
            let was_shadowed = self.shadowed;
            let (pat, guard) = match &arm.pat {
                syn::Pat::Guard(guarded) => (&*guarded.pat, Some(&*guarded.guard)),
                pat => (pat, None),
            };
            self.shadowed |= self.pattern_binds(pat);
            if let Some(guard) = guard {
                self.visit_condition(guard);
            }
            self.visit_expr(&arm.body);
            self.shadowed = was_shadowed;
        }
    }

    /// 访问宏调用，特殊处理 `format!` 与 `matches!`，其余宏尝试按表达式参数扫描。
    ///
    /// # 参数
    /// - `macro_call`: 待访问宏调用
    fn visit_macro(&mut self, macro_call: &'ast syn::Macro) {
        use syn::parse::Parser;

        if self.visit_format_macro(macro_call) {
            return;
        }

        // `matches!` 的第一个参数之后是模式。
        if macro_call
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "matches")
            && let Ok(input) = syn::parse2::<MatchesMacroInput>(macro_call.tokens.clone())
        {
            self.visit_expr(&input.value);
            if let Some(guard) = &input.guard {
                let was_shadowed = self.shadowed;
                self.shadowed |= self.pattern_binds(&input.pattern);
                self.visit_expr(guard);
                self.shadowed = was_shadowed;
            }
            return;
        }

        let arguments = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(arguments) = arguments.parse2(macro_call.tokens.clone()) {
            for argument in &arguments {
                self.visit_expr(argument);
            }
        } else if !self.shadowed && token_stream_uses_ident(macro_call.tokens.clone(), self.name) {
            self.found = true;
        }
    }
}

/// 判断格式字符串字面量是否以命名参数或 `$` 格式说明引用了指定标识符。
///
/// # 参数
/// - `literal`: 格式字符串字面量
/// - `name`: 待查找的标识符名
///
/// # 返回值
/// 存在 `{name}`、`{name:...}` 或格式说明中 `$name` 引用时返回 `true`。
fn format_literal_uses_ident(literal: &str, name: &str) -> bool {
    let bytes = literal.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'{' {
            index += 1;
            continue;
        }
        if bytes.get(index + 1) == Some(&b'{') {
            index += 2;
            continue;
        }
        let start = index + 1;
        let Some(close) = bytes[start..].iter().position(|byte| *byte == b'}') else {
            break;
        };
        let end = start + close;
        let field = &literal[start..end];
        let argument = field.split([':', '!']).next().unwrap_or_default();
        if argument == name {
            return true;
        }
        if let Some((_, format_spec)) = field.split_once(':') {
            for (offset, _) in format_spec.match_indices(name) {
                let prefix = &format_spec[..offset];
                let suffix = &format_spec[offset + name.len()..];
                let begins_identifier = prefix
                    .chars()
                    .next_back()
                    .is_some_and(|character| character.is_alphanumeric() || character == '_');
                if !begins_identifier && suffix.starts_with('$') {
                    return true;
                }
            }
        }
        index = end + 1;
    }
    false
}

struct MatchesMacroInput {
    value: syn::Expr,
    pattern: syn::Pat,
    guard: Option<syn::Expr>,
}

impl syn::parse::Parse for MatchesMacroInput {
    /// 解析 `matches!(value, pattern [if guard])` 的输入。
    ///
    /// # 参数
    /// - `input`: `matches!` 宏参数解析流
    ///
    /// # 返回值
    /// 包含被匹配表达式、模式与可选守卫的 `MatchesMacroInput`。
    ///
    /// # 错误
    /// 缺少逗号/模式或可选守卫语法非法时返回 `Err`。
    fn parse(input: syn::parse::ParseStream<'_>) -> syn::Result<Self> {
        let value = input.parse()?;
        input.parse::<syn::Token![,]>()?;
        let pattern = syn::Pat::parse_multi_with_leading_vert(input)?;
        let guard = if input.peek(syn::Token![if]) {
            input.parse::<syn::Token![if]>()?;
            Some(input.parse()?)
        } else {
            None
        };
        if input.peek(syn::Token![,]) {
            input.parse::<syn::Token![,]>()?;
        }
        Ok(Self {
            value,
            pattern,
            guard,
        })
    }
}

/// 在原始词法流中查找不在成员访问或路径限定位置的指定标识符。
///
/// # 参数
/// - `stream`: 待扫描词法流
/// - `name`: 待查找标识符
///
/// # 返回值
/// 找到非 `.name` 且非路径段形式的标识符时返回 `true`。
fn token_stream_uses_ident(stream: proc_macro2::TokenStream, name: &syn::Ident) -> bool {
    use proc_macro2::TokenTree;

    let tokens: Vec<_> = stream.into_iter().collect();
    tokens.iter().enumerate().any(|(index, token)| match token {
        TokenTree::Ident(ident) if ident == name => {
            let is_member = index > 0
                && matches!(&tokens[index - 1], TokenTree::Punct(punct) if punct.as_char() == '.');
            let is_path = (index > 0
                && matches!(&tokens[index - 1], TokenTree::Punct(punct) if punct.as_char() == ':'))
                || tokens.get(index + 1).is_some_and(
                    |next| matches!(next, TokenTree::Punct(punct) if punct.as_char() == ':'),
                );
            !is_member && !is_path
        }
        TokenTree::Group(group) => token_stream_uses_ident(group.stream(), name),
        _ => false,
    })
}

#[allow(dead_code)]
impl syn::visit_mut::VisitMut for BoundCaptureRewriter {
    /// 为 `__compose_factory(...)` 初始化调用中的捕获变量实参套上共享值。
    ///
    /// # 参数
    /// - `local`: 待访问的局部变量语句
    fn visit_local_mut(&mut self, local: &mut syn::Local) {
        syn::visit_mut::visit_local_mut(self, local);
        if !matches!(&local.pat, syn::Pat::Ident(pattern)
            if pattern.ident == "__compose_factory")
        {
            return;
        }
        let Some(initializer) = &mut local.init else {
            return;
        };
        let syn::Expr::Call(call) = &mut *initializer.expr else {
            return;
        };
        for argument in &mut call.args {
            let syn::Expr::Path(path) = argument else {
                continue;
            };
            let Some(name) = path.path.get_ident() else {
                continue;
            };
            if self.captures.contains(name) {
                *argument = syn::parse_quote!(::ecsui::core::model::SharedValue::share(&#name));
            }
        }
    }

    /// 按需改写字段准备闭包与生成事件绑定表达式的捕获引用。
    ///
    /// # 参数
    /// - `expr`: 待访问并可能改写的表达式
    fn visit_expr_mut(&mut self, expr: &mut syn::Expr) {
        syn::visit_mut::visit_expr_mut(self, expr);
        if let syn::Expr::MethodCall(call) = expr
            && call.method == "__ecsui_prepare_field"
            && let Some(closure @ syn::Expr::Closure(_)) = call.args.last_mut()
        {
            self.wrap(closure);
        }
        let generated_event = matches!(expr, syn::Expr::MethodCall(call)
            if matches!(call.method.to_string().as_str(),
                "__bind_callback" | "__bind_plain" | "__bind_deferred" | "__bind_params" | "__bind_params_deferred")
                && matches!(&*call.receiver, syn::Expr::Path(path)
                    if path.path.is_ident("__ecsui_event_key")));
        if generated_event {
            self.wrap_event(expr);
        }
    }

    /// 识别特定工厂/效果准备调用并改写其末尾闭包参数。
    ///
    /// # 参数
    /// - `call`: 待访问的函数调用表达式
    fn visit_expr_call_mut(&mut self, call: &mut syn::ExprCall) {
        syn::visit_mut::visit_expr_call_mut(self, call);
        let syn::Expr::Path(path) = &*call.func else {
            return;
        };
        let input_getter = path
            .path
            .segments
            .iter()
            .map(|part| part.ident.to_string())
            .eq(["ecsui", "ui", "Prop", "new"].map(String::from));
        if !input_getter
            && !path.path.segments.last().is_some_and(|segment| {
                segment.ident == "effect_with_widget"
                    || segment.ident == "effect_with_role"
                    || segment.ident == "prepare_widget_effect"
                    || segment.ident == "prepare_style_binding"
                    || segment.ident == "prepare_class_binding"
            })
        {
            return;
        }
        if let Some(closure @ syn::Expr::Closure(_)) = call.args.last_mut() {
            self.wrap(closure);
        }
    }
}
