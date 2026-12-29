# ecsui

一套 `no_std`、ECS 驱动的嵌入式 UI 框架。通过fork [mirui](https://github.com/W-Mai/mirui) 并移除非嵌入式后端和DSL相关布局代码，改用GPUI相关API布局界面。布局、命中测试和绘制几何都用 24.8 定点数，最终把像素提交给由调用方实现的 `Surface`（内置 `FramebufSurface` 面向裸机 framebuffer）。

- `no_std` + `alloc`，无 `std` 依赖，目标平台为裸机 MCU（RISC-V / Cortex-M）与嵌入式 Linux 之外的固件场景。
- 布局：flexbox + 绝对定位，定点数运算。
- 渲染：CPU 软件光栅化器，支持脏区域重绘、路径、贴图、SDF/点阵字形。
- 交互：输入事件分发、手势、命中测试、焦点、文本输入法会话。
- 数据：ECS 世界、响应式 Signal/Computed/Effect、模型集合（list/map/set/tree）、可选 `persistence`（serde + postcard）。

## 快速开始

```toml
[dependencies]
ecsui = { version = "0.1", default-features = false }
```

```rust,ignore
use ecsui::prelude::*;
use ecsui::render::texture::ColorFormat;
use ecsui::surface::framebuf::FramebufSurface;
use ecsui::types::PhysicalRect;
use ecsui::ui::element::{column, text};

#[compose]
fn build_ui() {
    cx.mount(
        column()
            .bg_color(ColorToken::Primary)
            .text_color(ColorToken::OnPrimary)
            .border_radius(8)
            .padding(Padding::all(10))
            .child(text("Hello ecsui!")),
    );
}

let backend = FramebufSurface::with_format(240, 240, ColorFormat::RGB565, |bytes: &[u8], area: PhysicalRect| {
    // 在这里把像素推给显示屏
});
let mut app = App::new(backend);
app.with_default_widgets().with_default_systems();

let root = app.spawn_root().id();
app.compose(root, build_ui());

app.run();
```

裸机上没有 `std`，时钟要由板级代码提供：

```rust,ignore
ecsui::core::time::set_clock(|| monotonic_ns());
```

## 特性

| feature | 说明 |
| --- | --- |
| `quad-aa` | 3D 变换四边形的定点 SDF 抗锯齿（默认开启） |
| `perf` | 性能采样与导出 |
| `sync` | 资源存储改用 `critical-section` 互斥，支持跨中断/多核共享 |
| `persistence` | 模型序列化（serde + postcard） |
| `test-hooks` | 仅宿主测试使用，固件构建不要开启 |
| `sim` | 宿主模拟器示例（eframe + png），固件构建不要开启 |
| `tool` | MIRX 资产转换工具 `ecsui-tool`（clap + syn + ttf-parser + png），固件构建不要开启 |

## 宿主模拟器

`examples/sim` 把 `FramebufSurface` 的画面显示到 egui 窗口，并把鼠标/键盘注入界面，
用来在桌面上调 UI 而不是每次烧板子：

```bash
cargo run --example sim --features sim                      # 开窗口
cargo run --example sim --features sim -- --snapshot out.png --steps 40   # 无头截图
```

窗口里按 `S` 存一张 `sim-<n>.png`；鼠标点按/拖拽、方向键、回车、退格、Home/End、滚轮
都会翻译成 ecsui 的输入事件。无头模式用固定节拍推进时钟，并按脚本点按滑块、开关和按钮，
适合在 CI 里出回归图。

`sim` 特性只给这个示例用，固件构建不要开启。

## MIRX 资产转换工具

`ecsui-tool` 给每种 MIRX 负载类型提供一个子命令：

```bash
# 字体：TTF/OTF → FONT（可扫源码收集字符）
cargo run --features tool --bin ecsui-tool -- font NotoSansSC.ttf src --out assets/ui.mirx --ppem 16
# 图像：PNG → IMAGE；默认 CHUNK，可加 --flat 写 FLAT，--format 支持 rgba8888/rgb888/rgb565/a8/l8
cargo run --features tool --bin ecsui-tool -- image logo.png --out assets/logo.mirx
# 矢量：SVG 子集 → VECTOR
cargo run --features tool --bin ecsui-tool -- vector icon.svg --out assets/icon.mirx
# 元数据：key = value 清单 → META（hex: / ext:kind:flags: 前缀表示字节与扩展值）
cargo run --features tool --bin ecsui-tool -- meta info.txt --out assets/info.mirx
# 调色板：十六进制颜色列表或 GIMP .gpl → PALETTE
cargo run --features tool --bin ecsui-tool -- palette colors.txt --out assets/colors.mirx
# 帧序列：等尺寸 PNG 序列 → FRAMES
cargo run --features tool --bin ecsui-tool -- frames frame0.png frame1.png --out assets/anim.mirx --duration-ms 40
# 模块：MRVM 字节码负载 → MODULE
cargo run --features tool --bin ecsui-tool -- module app.mrvm --out assets/app.mirx
```

`font` 字符集 = 可打印 ASCII + 扫到的 `.rs` 字符串/字符字面量（注释不算）+ `--chars` /
`--text` 补充；源字体缺的字会列出来但不入表。字形是 A8 覆盖率点阵（Coverage 表示），
按 GlyphMajor 布局打包，`--ppem` 决定栅格档位。

已知限制：CFF2 可变字体（例如 Noto Sans CJK VF 的 `.otf.ttc`）取不到轮廓，字体子命令
会直接报错，需要先实例化成静态字体；`vector` 只支持 SVG 的常见形状与样式子集（不支持
渐变、滤镜、裁剪与文本）。

## 目标平台验证

```bash
cargo build --target riscv32imc-unknown-none-elf --no-default-features
cargo test          # 宿主侧单元与集成测试
```

## 许可

MIT
