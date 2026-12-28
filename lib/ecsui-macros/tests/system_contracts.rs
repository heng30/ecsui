/// 验证生成的系统内部对作者代码不可见：世界转义、原始构造、宏构造、优先级修改、重复绑定与参数属性均编译失败，相对路径可正常使用。
#[test]
fn generated_system_internals_are_not_visible_to_authored_code() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/system_world_escape.rs");
    cases.compile_fail("tests/ui/system_raw_constructor.rs");
    cases.compile_fail("tests/ui/system_macro_constructor.rs");
    cases.compile_fail("tests/ui/system_priority_mutation.rs");
    cases.compile_fail("tests/ui/system_duplicate_binding.rs");
    cases.compile_fail("tests/ui/system_parameter_attribute.rs");
    cases.pass("tests/ui/system_relative_paths.rs");
}
