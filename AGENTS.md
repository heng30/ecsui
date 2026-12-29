# AGENTS.md

项目级上下文。动手前读「硬约定」与「陷阱」。

## 这个仓是什么

`no_std + alloc`、ECS 驱动的嵌入式 UI 框架。布局、命中测试、绘制几何一律 24.8 定点数
（`types::Fixed`），像素最终交给调用方实现的 `Surface`（内置 `FramebufSurface`）。

Cargo workspace，5 个 crate：

| crate | 位置 | 作用 |
|---|---|---|
| `ecsui` | 根 | 框架本体：ecs / ui / render / input / text / app |
| `ecsui-mirx` (`ecsx` 别名) | `lib/ecsx` | MIRX 二进制资产容器（图片、字体、矢量、帧序列）。`no_std`，零分配 `Reader` + COW `Document` |
| `ecsui-il` (`ecsil` 别名) | `lib/ecsil` | `syn` 前端与归一化 IR，供 `ecsui-macros` 与外部 `mircc` 共用；**不依赖 `proc_macro`** |
| `ecsui-macros` | `lib/ecsui-macros` | 过程宏 |
| `ecsui-schema` | `lib/ecsui-schema` | `no_std` 数字 ID / 位掩码 / ABI 指纹表，**零依赖** |

## 仓库地图

| 位置 | 内容 |
|---|---|
| `src/lib.rs` | 公开面：模块声明、`prelude`、`__macro_support`（宏展开专用，`#[doc(hidden)]`） |
| `src/ecs/*` | World / Entity / Component / Resource / Query / System / 调度器 |
| `src/ui/*` | 组件树基础件；`element.rs` 是作者侧元素 API（`view()`/`column()`/`text()`…），`widgets/` 是内建控件 |
| `src/ui/render_system/*` | 布局输出 → 绘制计划 → 光栅化的装配层 |
| `src/render/*` | 软件光栅化器、路径、贴图、字体、`backends/{sw,scene}` |
| `src/input/*` | 输入分发、手势、命中测试、焦点、滚动、视觉反馈 |
| `src/text/*` | Unicode 断行、整形契约、字体格式适配 |
| `src/core/*` | cache / resource / reactive(Signal·Computed·Effect) / model / perf / timer / persistence |
| `src/app/*` | `App` 入口、`Runner` 帧循环、`Plugin` 与内置插件 |
| `src/surface/*` | 后端 trait 与 framebuffer 实现 |
| `tests/*.rs` | 96 个集成测试 target，按主题一文件 |
| `tests/unit/**` | **不是**独立 target，由 `src` 里的 `#[path]` 引入成 lib 单测（115 处） |
| `tests/<name>/` | trybuild fixture 目录，配 `tests/<name>.rs` harness |
| `docs/*.md` | `navigation.md` / `text-editing.md`，被 `#![doc = include_str!]` 引成模块文档 → **会成为 doctest** |
| `assets/*.mirx` | 字体资源，`include_bytes!` 进二进制 |
| `bin/ecsui-tool.rs` | MIRX 资产转换工具（`tool` feature）：font/image/vector/meta/palette/frames/module |
| `examples/sim/` | eframe 宿主模拟器（`sim` feature） |
| `lib/ecsx/README.md` | 52 KB，MIRX 格式规范正文；`lib/ecsx/docs/*.md` 是分章节补充 |

## 依赖方向

```text
app → ui / input / render / surface / core / ecs / text → types
ecsui → ecsui-macros → ecsui-il → ecsui-schema
ecsui-mirx 独立（只依赖 ttf-parser）
```

同 crate 内跨层互调照样编译，没有机器检查，只有人眼会翻车。`types/` 是叶子，别的模块都能
import 它；反向依赖只有定点数类型需要，别扩大。

## 硬约定

- **几何一律 `Fixed`（24.8）**。`f32` 只出现在格式转换、统计上报与宿主侧解析
  （`types/fixed.rs`、`core/cache/stats.rs`、`ui/property.rs`、`render/scene/replay.rs`）。
  新增布局 / 绘制 / 命中测试路径不要引入浮点。
- **宏展开只走 `ecsui::` 绝对路径**。crate 根有 `extern crate self as ecsui`，宏生成代码里的
  类型走 `ecsui::…` 或 `$crate::__macro_support::…`；`__macro_support` 是宏的私有运行时面，
  往里加东西等于改宏 ABI。
- **元素 API 是唯一作者面**。`ui!` DSL 宏**已删除**（`cargo check` 里写 `ui!` 会报
  `cannot find macro ui`）。新代码用 `ecsui::ui::element::{view, column, row, text, …}` +
  `El` 的 builder 方法 + `cx.mount(...)`，或 `#[compose]` 函数。
- **控件三件套**：`#[component] struct` 声明数据、`#[crate::view(component = X, name = "X",
  priority = N)]` 注册渲染视图、`widget_events!{…}` 声明事件。缺 `#[view]` 就永远不上屏。
- **零分配是硬断言**。`tracked_allocations(|| …) == 0` 全仓 820 处；改绘制、绑定、文本热路径
  时先跑受影响的断言，别用 `format!` / `String` 图省事。
- **`clippy` 用 `#[allow]`**（81 处 `too_many_arguments`，0 处 `expect`）；只有需要人读理由的
  平台条件用 `#[cfg_attr(…, expect(clippy::x, reason = "…"))]`。
- **禁用代码用 `#[cfg(any())]` 原地保留**（29 处），不要改成注释块。
- **注释语言统一中文**：`lib/` 四个子 crate 的注释与文档注释已全部中文化，`src/` 后续改动
  与新写代码一律用中文注释，不再按文件切换语言。
- **`assets/` 是内嵌资源的唯一真源**，改 `.mirx` 等于改二进制；`tests/fixtures/*.mirx` 是测试
  夹具，两者不要混用。
- **版本号唯一真源 = 根 `Cargo.toml` 的 `[workspace.package] version`**。注意 `src/lib.rs`
  文档示例里的 `version = "0.59"` 是残留，别当依据。

## 陷阱

- **`cargo test --doc` 当前是红的**：`docs/navigation.md`、`docs/text-editing.md` 里的元素 API
  片段缺 `use` 导入（4 例），`ecsui-macros` 的 `#[compose]` 文档示例还在写 `ui!`（1 例）。
  改文档时顺手修，但别以为是自己的改动引入的。
- **`tests/ui_diagnostics_fail.rs` 指向的目录已不存在**，trybuild 只打一行
  `There are no trybuild tests enabled yet.` 然后**通过**。删 fixture 要同步删 harness 登记，
  否则这个 target 会一直假绿。
- **`#[global_allocator]` 每个测试二进制只能有一个**：`src/test_support.rs` 给 lib 单测用，
  `tests/support/tracking_allocator.rs` 由各集成测试 `#[path]` 引入。别在同一个 target 里
  同时引两个。
- **`tests/unit/**` 里的文件不是集成测试**，只能靠 `src` 里的
  `#[cfg(test)] #[path = "…"] mod tests;` 挂进去（115 处）。新建文件忘了挂 = 静默不编译。
- **`docs/*.md` 是被 `include_str!` 编进模块文档的**，写错代码块会变成编译失败的 doctest。
  里面引的 `examples/first-app/…` 在本仓不存在。
- **`lib/ecsui-macros` 的 trybuild 契约测试需要 `critical-section` 的 `std` 特性**才能链接通过，
  已在 dev-dependencies 里显式打开；删它会让 6 个 contract 测试在链接阶段失败。
- **`[workspace.dependencies]` 全部 `default-features = false`**，需要默认特性的成员必须自己
  显式打开（`crc32fast` 的 `std`、`trybuild` 的 `diff`、`quote`/`proc-macro2` 的 `proc-macro`）。
- **同 crate 的 `dev-dependencies` 自引用**：根 `Cargo.toml` 里
  `ecsui = { path = ".", features = ["test-hooks"] }` 仍会带上默认特性，`workspace = true`
  管不到这一条。
- **测试里的共享状态要串行**：reactive 用线程局部 `RT`，跨 App 的 `WorldId` 会残留；
  `App::with_factory` 会 `reset_world_context()`，但自己起 App 的用例仍应串行。
- **帧缓冲断言优先于截图肉看**：`tests/sdf_render_regression.rs` 用 fnv1a64 golden hash 锁死
  渲染结果，动字体或文本渲染必须同步更新哈希。

## 构建 / 测试

无 CI 配置、无 Makefile、无 git hook，检查全靠自觉。

```bash
cargo check --workspace --all-targets --features tool,sim   # 全量编译
cargo test --lib                                            # 2818 个 lib 单测（含 tests/unit）
cargo test --workspace --all-targets --features tool,sim    # 集成 + 契约 + 宏测试
cargo test --test <name>                                    # 单个集成测试
cargo clippy --workspace --all-targets --features tool,sim   # 当前零告警
cargo fmt --check                                           # 当前干净
cargo build --target riscv32imc-unknown-none-elf --no-default-features  # 裸机目标
cargo run --features tool --bin ecsui-tool -- font <字体.ttf> src --out assets/x.mirx --ppem 16
cargo run --features tool --bin ecsui-tool -- image <图片.png> --out assets/x.mirx
cargo run --example sim --features sim -- --snapshot out.png --steps 40
```

- `cargo fmt` 不接受 `--bin`，只能用 `cargo fmt --check`。
- 契约测试（trybuild）跑得慢，`prelude_contracts` 单个约 35 s，改宏或 prelude 时才需要。
- `sim` 无头截图只覆盖 `examples/sim/main.rs` 里 `autoplay` 脚本主动触发的交互；新增交互路径
  必须同步写进 `autoplay` 才能被 `--snapshot` 验证到。

## 提交纪律

用中文提交，一行一件事，行间不留空行，前缀标改动性质：新增 `[+]`、删除 `[-]`、修改 `[*]`；
多类改动按 新增 > 删除 > 修改 排序。用显式路径暂存（`git add <文件>`），不要 `git add -A`。
纯格式化与逻辑改动分开提交。没让提交就不要提交。
