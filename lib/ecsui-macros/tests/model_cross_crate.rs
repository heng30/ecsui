use std::{env, fs, path::PathBuf, process::Command};

/// 在启用与不启用 `extra` feature 时分别对外部夹具 crate 执行 `check` 与 `test`，验证模型契约可跨 crate 编译并通过测试。
#[test]
fn model_contracts_compile_in_external_crates() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture_dir = manifest_dir.join("tests/fixtures/model-contract-producer");
    let manifest = fixture_dir.join("Cargo.toml");
    // 从工作区 lockfile 复制到嵌套夹具 lockfile，使 `--offline` 复用工作区已解析的
    // registry 版本（即使之后 crates.io 上的更新版本被撤回也仍然可用）。
    fs::copy(
        manifest_dir.join("../../Cargo.lock"),
        fixture_dir.join("Cargo.lock"),
    )
    .expect("seed external model fixture Cargo.lock");
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let target_dir = env::var_os("CARGO_TARGET_DIR")
        .unwrap_or_else(|| manifest_dir.join("../target").into_os_string());
    for extra in [false, true] {
        for run_tests in [false, true] {
            let mut command = Command::new(&cargo);
            command
                .arg(if run_tests { "test" } else { "check" })
                .arg("--manifest-path")
                .arg(&manifest)
                .arg("-p")
                .arg("model-contract-consumer")
                .arg("--offline")
                .env("CARGO_TARGET_DIR", &target_dir);
            let features = match (run_tests, extra) {
                (false, false) => None,
                (false, true) => Some("extra"),
                (true, false) => Some("host-tests"),
                (true, true) => Some("host-tests,extra"),
            };
            if let Some(features) = features {
                command.arg("--features").arg(features);
            }
            let output = command.output().expect("run external model fixture");
            assert!(
                output.status.success(),
                "external model fixture failed (extra={extra}, tests={run_tests}):\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
