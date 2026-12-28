/// 验证 `#[compose]` 契约对非法属性参数、模型角色、模型模式、投影、原始模型调用与不支持角色均报错。
#[test]
fn compose_role_contracts() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/compose_attribute_arguments.rs");
    cases.compile_fail("tests/ui/compose_invalid_model_role.rs");
    cases.compile_fail("tests/ui/compose_model_pattern.rs");
    cases.compile_fail("tests/ui/compose_projection.rs");
    cases.compile_fail("tests/ui/compose_raw_model_call.rs");
    cases.compile_fail("tests/ui/compose_unsupported_role.rs");
}
