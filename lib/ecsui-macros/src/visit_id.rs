#[cfg(test)]
mod tests {
    use ecsil::visit_id::IdRewriter;
    use proc_macro2::TokenStream;
    use quote::quote;
    use syn::Expr;
    use syn::visit_mut::VisitMut;

    /// 解析表达式 token 流并执行 `id` 查找改写，返回改写后的源码与捕获的 ID 列表。
    ///
    /// # 参数
    /// - `tokens`: 待解析的表达式 token 流
    ///
    /// # 返回值
    /// 改写后的表达式源码字符串与按捕获顺序排列的 ID 字符串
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

    /// 验证 `id("hero")` 被改写为 `__id_lookup_0` 并记录参数 `hero`。
    #[test]
    fn captures_simple_id_call() {
        let (out, ids) = rewrite(quote!(id("hero")));
        assert_eq!(ids, vec!["hero".to_string()]);
        assert!(out.contains("__id_lookup_0"));
    }

    /// 验证非 `id` 函数调用不会被改写，也不产生捕获。
    #[test]
    fn leaves_other_calls_alone() {
        let (out, ids) = rewrite(quote!(other("hero")));
        assert!(ids.is_empty());
        assert!(out.contains("other"));
    }

    /// 验证裸标识符参数（如 `id(submit)`）被当作 ID 字符串捕获。
    #[test]
    fn captures_bare_ident_arg() {
        let (out, ids) = rewrite(quote!(id(submit)));
        assert_eq!(ids, vec!["submit".to_string()]);
        assert!(out.contains("__id_lookup_0"));
    }

    /// 验证既非字符串也非标识符的参数（如 `id(42)`）被跳过，不产生捕获。
    #[test]
    fn skips_non_string_non_ident_arg() {
        let (_, ids) = rewrite(quote!(id(42)));
        assert!(ids.is_empty());
    }

    /// 验证结构体字面量内部嵌套的 `id` 调用也会被捕获并改写。
    #[test]
    fn captures_nested_id_inside_struct_literal() {
        let (out, ids) = rewrite(quote!(MirrorOf {
            target: id("src"),
            fade: 128
        }));
        assert_eq!(ids, vec!["src".to_string()]);
        assert!(out.contains("__id_lookup_0"));
        assert!(out.contains("fade"));
    }

    /// 验证同一表达式内的多个 `id` 调用按出现顺序依次捕获并生成递增的局部变量名。
    #[test]
    fn captures_multiple_ids_in_same_expr() {
        let (out, ids) = rewrite(quote!(Pair {
            a: id("x"),
            b: id("y")
        }));
        assert_eq!(ids, vec!["x".to_string(), "y".to_string()]);
        assert!(out.contains("__id_lookup_0"));
        assert!(out.contains("__id_lookup_1"));
    }
}
