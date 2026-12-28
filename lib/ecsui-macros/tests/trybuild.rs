/// 验证模型契约的 trybuild 失败用例均按预期编译失败。
#[test]
fn model_contracts() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/model_async_method.rs");
    t.compile_fail("tests/ui/model_borrowed_read.rs");
    t.compile_fail("tests/ui/model_borrowed_write.rs");
    t.compile_fail("tests/ui/model_duplicate_impl.rs");
    t.compile_fail("tests/ui/model_effect_alias_collision.rs");
    t.compile_fail("tests/ui/model_private_observer.rs");
}
