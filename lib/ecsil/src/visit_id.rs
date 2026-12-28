//! 把 `id("foo")` / `id(foo)` 查找调用改写成合成局部变量的 AST 访问器。

use syn::visit_mut::{self, VisitMut};
use syn::{Expr, ExprCall, ExprLit, ExprPath, Ident, Lit};

pub struct IdRewriter<'a> {
    pub captured: &'a mut Vec<(Ident, String)>,
}

impl VisitMut for IdRewriter<'_> {
    /// 把表达式树中的单个参数 `id(...)` 调用替换为唯一局部标识符并记录参数映射。
    ///
    /// # 参数
    /// - `expr`: 待改写的表达式节点
    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        if let Expr::Call(ExprCall { func, args, .. }) = expr
            && let Expr::Path(ExprPath {
                path, qself: None, ..
            }) = func.as_ref()
            && path.is_ident("id")
            && args.len() == 1
            && let Some(arg) = args.first()
            && let Some(id_str) = extract_id_arg(arg)
        {
            let var = Ident::new(
                &format!("__id_lookup_{}", self.captured.len()),
                proc_macro2::Span::call_site(),
            );
            *expr = syn::parse_quote! { #var };
            self.captured.push((var, id_str));
            return;
        }
        visit_mut::visit_expr_mut(self, expr);
    }
}

/// 从 `id` 调用的参数表达式中提取标识符字符串。
///
/// # 参数
/// - `arg`: 参数表达式
///
/// # 返回值
/// 参数为字符串字面量或简单路径标识符时返回对应字符串，否则返回 `None`
fn extract_id_arg(arg: &Expr) -> Option<String> {
    match arg {
        Expr::Lit(ExprLit {
            lit: Lit::Str(s), ..
        }) => Some(s.value()),
        Expr::Path(ExprPath {
            path, qself: None, ..
        }) => path.get_ident().map(|i| i.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proc_macro2::TokenStream;
    use quote::quote;

    /// 执行 `id` 重写并把改写后的表达式与捕获的 ID 列表转为字符串便于断言。
    ///
    /// # 参数
    /// - `tokens`: 待解析的表达式 token 流
    ///
    /// # 返回值
    /// 改写后表达式源码字符串与按捕获顺序排列的 ID 字符串列表
    fn rewrite(tokens: TokenStream) -> (String, Vec<String>) {
        let mut expr: Expr = syn::parse2(tokens).unwrap();
        let mut captured = Vec::new();
        IdRewriter {
            captured: &mut captured,
        }
        .visit_expr_mut(&mut expr);
        let keys = captured.into_iter().map(|(_, s)| s).collect();
        (quote!(#expr).to_string(), keys)
    }

    /// 验证嵌套表达式中的简单 `id` 调用被依次捕获并生成独立局部变量。
    #[test]
    fn captures_simple_and_nested_id_calls() {
        let (out, ids) = rewrite(quote!(Pair {
            a: id("x"),
            b: id(y)
        }));
        assert_eq!(ids, vec!["x".to_string(), "y".to_string()]);
        assert!(out.contains("__id_lookup_0"));
        assert!(out.contains("__id_lookup_1"));
    }
}
