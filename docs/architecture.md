# ecsui 架构与 ECS GUI 模型

ecsui 是一个采用 `no_std + alloc` 的 **retained-mode（保留模式）ECS GUI 框架**：界面是常驻 `World` 的实体树，每帧只做输入分发、系统更新和脏区增量重绘；几何和布局全部使用 24.8 定点数（`types::Fixed`），最终通过 `Surface` trait 交给显示后端。

## ECS GUI 模型

核心是**“控件不是对象，而是实体上的组件组合”**：

- **World**：基于 `SparseSet` 存储组件，按 `TypeId` 索引，并支持资源 `TypeId -> Box<dyn Any>` 映射。
- **一个 UI 节点 = 一个 Entity**，挂载 `Widget`、`Style`、`Parent`、`Children`、`LayoutStyle`、`InteractionState`、`UserState`、`Dirty`、`VisualDirty` 等组件。父子关系也通过组件表达，而不是嵌套在结构体里。
- **控件三件套**：`#[component]` 提供数据，`#[view]` 注册 `View` 描述符，`widget_events!` 注册事件。`View` 是控件种类的注册表项，描述 paint 函数、attach 逻辑、输入工厂、观察绑定、随行系统和失效级别（`src/ui/view.rs`）。
- **作者接口**：元素 API（`ui::element::{view, column, text, …}`）+ `El` builder + `UiScope::mount` + `#[compose]`。`El` 是延迟构建的描述结构（配方、属性补丁、响应式绑定、子节点列表），`mount` 时才写入 `World`。

## 运行原理

一帧分两段（`src/app/runner.rs`）：

1. **`update_tick`**：输入分发与手势识别 → 插件 `on_tick` → `SystemScheduler` 运行全部系统 → flush 事件通知。
2. **`draw_tick` → `render_dirty`**：只渲染有失效标记的区域。

渲染流程（`src/app/frame.rs`、`src/ui/render_system/`）：

```mermaid
flowchart LR
  A[收集脏区域] --> B[布局: compute_layout / LayoutSnapshot]
  B --> C[prepare_paint_requests]
  C --> D[output_plan: 输出依赖图与离屏捕获]
  D --> E[遍历生成 DrawCommand]
  E --> F[Renderer 光栅化到 Surface]
  F --> G[flush + 标记已绘制区域]
```

- **布局**：`LayoutStyle` 支持 flexbox 与绝对定位；`compute_layout` 生成 `LayoutSnapshot`，尺寸和根节点匹配时直接复用，否则重建。
- **脏追踪**：`Dirty` 表示内容需要重绘，`VisualDirty` 表示视觉/变换级别的工作，`PaintCoverage` / `LastDirtyRegions` 记录上一帧覆盖范围。父级 `Dirty` 不传播给子节点，全局变更用 `mark_subtree_dirty`。
- **响应式**：`Property` trait 把属性写入 World，并返回 `PropertyChange`（`Unchanged / Visual / Transform / Layout`），据此标记对应级别的失效；`Signal / Computed / Effect` 与 model 观察者在变化时把实体的 effect 排入调度，不重建实体树。
- **绘制后端**：`Renderer` 接口接收 `DrawCommand`，内置 `sw` 软件光栅化与 `scene` 后端；最终由 `Surface`（如 `FramebufSurface`）输出像素并负责 flush / mirror。

## 特点与取舍

- 用 ECS 的组件组合让控件能力可插拔，系统可独立注册、按调度顺序运行。
- 数据驱动 + 分层失效（布局/变换/视觉）实现增量渲染，适合资源受限和嵌入式场景。
- 对固定缓冲、零分配和定点数有严格约束，换来了可预测性和裸机目标。
- 权衡是概念层次多：作者写元素，控件由宏注册，数据变化走响应式图，渲染再经过布局快照和输出规划，排查问题要跨这几层。
