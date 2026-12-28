/// 验证 `#[view]` 生成的视图显式要求参数角色：显式角色通过，原始参数、非组件过滤、重复观察、空角色与原始构造配置均编译失败。
#[test]
fn generated_views_use_explicit_parameter_roles() {
    let cases = trybuild::TestCases::new();
    cases.pass("tests/ui/view_explicit_roles.rs");
    cases.compile_fail("tests/ui/view_raw_parameter.rs");
    cases.compile_fail("tests/ui/view_non_component_filter.rs");
    cases.compile_fail("tests/ui/view_duplicate_watch.rs");
    cases.compile_fail("tests/ui/view_empty_roles.rs");
    cases.compile_fail("tests/ui/view_raw_constructors.rs");
    cases.compile_fail("tests/ui/view_raw_configuration.rs");
    cases.compile_fail("tests/ui/view_raw_types.rs");
}
