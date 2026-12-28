/// 验证已移除的读取相关 API 仍然无法通过编译访问。
#[test]
fn retired_read_apis_remain_inaccessible() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/public_api_fail/*.rs");
}
