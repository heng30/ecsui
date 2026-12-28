# 组合文本编辑器

`TextEditing` 提供编辑器本地的选择、复制、带确认的剪切，以及感知选区的粘贴（通过 `commands.clipboard()` 与 `commands.selection()`）。共享文档在各编辑器中保留相互独立的选择。

`TextDocument` 存储 UTF-8 内容及其字节容量。`TextEditing` 把该文档绑定到某个编辑器的选区、焦点与输入处理。`TextInput` 负责绘制编辑器。自定义组件可以在同一实体上组合这些能力，而无需访问 World 或自行实现键盘处理。

从编辑器拖拽时，选区锚点固定在起始光标处，并扩展另一端。释放或取消会保留选中的范围。当编辑器失去焦点，或其内容/选区被外部修改时，拖拽停止。除非显式指定了策略，编辑器会安装 `TouchAction::PanY`，这样水平拖拽仍可用于选择，垂直拖拽仍可用于祖先滚动。

使用 `commands.selection().select_all(editor)` 可以选中编辑器中的整个文档，且不改变键盘焦点。`editor` 是目标实体；`TextEditing` 提供其自身的选区行为，也适用于挂载了它的自定义编辑器。共享同一文档的其他编辑器保留各自独立的选择。工具栏可挂载 `PointerFocus::Preserve` 以保持编辑器拥有焦点。选区变更沿用现有的 `SelectionChanged` 通知。

## 共享文档与自定义编辑器

`TextInput` 负责编辑器外观，`TextEditing` 提供文档绑定、选区、焦点与输入处理；两者挂在同一实体上即可工作。`text_input()` 元素默认自带一个绑定内联本地文档的 `TextEditing`；用 `.attach(TextEditing::new(document))`（或 `El::new((TextInput::build(), TextEditing::new(document)))`）即可改为绑定已注册的共享 `TextDocument`。把同一个文档句柄传给多个编辑器，它们共享内容并各自保留独立的光标与选区。

注册 View 会安装其行为，插入 Component 提供每节点状态，这是两个独立操作。`App::with_default_widgets()` 已经注册了 TextInput 与 TextEditing，因此使用该预设的应用无需额外注册它们。

`TextEditing::default()` 使用 32 字节的内联本地文档；需要更大的本地缓冲区时使用 `TextEditing::default().with_capacity(256)?`。共享文档则在组合其编辑器前通过已注册文档的 `set_capacity` 准备好容量。容量是 UTF-8 字节上限，而非字符数；被拒绝的编辑会让内容保持不变。准备容量可能会分配内存，而在已准备好的存储内进行替换则复用该存储。

编程方式修改通过已注册 `TextDocument` 模型句柄的 `set_text`、`replace` 或 `set_capacity` 进行，并通过 `revision()` / `capacity()` 向 Model 观察者发布。它们不会合成 `Changed` 或 `Submitted` 输入通知。每个编辑器保留自己的 UTF-8 选区；外部修改会钳制无效位置，而不是相对编辑历史移动它们。要从文档派生应用值，可观察其 `revision()` 并用 `read` 借用内容。

文档绑定在构造 `TextEditing` 时确定：`TextEditing::new(document)` 绑定共享文档，`TextEditing::default()` 使用本地文档。仅替换已挂载组件的字段不会重新绑定；若要更改已有编辑器的来源，请通过 `commands.insert` 替换其 `TextEditing` 组件。

## 软件输入法

通过 `App::with_input_method(InputMethod::software(...))` 安装软件输入法；其中 `TextInputChanged` 回调必需，`Key` 回调可选。`TextInputChanged::state` 在可用时包含聚焦编辑器的会话与光标矩形；会话不变时移动光标仍使用同一会话，`None` 表示提供者没有活跃编辑器。

```rust
use ecsui::prelude::*;
use ecsui::ui::element::{button, column, row, text_input};

#[model]
#[derive(Default)]
struct Keyboard { session: Option<TextInputSession> }

#[model]
impl Keyboard {
    fn session(&self) -> Option<TextInputSession> { self.session }
    fn set_session(&mut self, session: Option<TextInputSession>) { self.session = session; }
}

#[event]
fn context(event: event!(TextInputChanged), keyboard: model!(Keyboard)) {
    keyboard.set_session(event.state.map(|state| state.session));
}

#[compose]
fn keyboard_panel(keyboard: model!(Keyboard)) {
    let preedit_keys = keyboard.clone();
    let commit_keys = keyboard.clone();
    cx.mount(
        column().row_gap(8).child(
            text_input().width(240).height(36).recipe(|input| {
                input
                    .capacity(128)
                    .expect("TextInput capacity")
                    .preedit_capacity(256)
                    .expect("TextInput preedit capacity")
            }),
        ),
    );
    cx.mount(
        row()
            .height(36)
            .column_gap(8)
            .attach(PointerFocus::Preserve)
            .child(button("ni").width(80).on_with_commands(
                ecsui::ui::Widget::Tap,
                "on Tap",
                move |_, mut commands| {
                    if let Some(session) = preedit_keys.session() {
                        commands.text_input().preedit(session, "ni", Some(2..2));
                    }
                },
            ))
            .child(button("你").width(80).on_with_commands(
                ecsui::ui::Widget::Tap,
                "on Tap",
                move |_, mut commands| {
                    if let Some(session) = commit_keys.session() {
                        commands.text_input().commit(session, "你");
                    }
                },
            )),
    );
}

# fn main() {
let mut app = App::headless(320, 160);
app.with_default_widgets();
let keyboard = app.add_model(Keyboard::default()).finish();
app.with_input_method(InputMethod::software((context::callback(keyboard.clone()),)));
let root = app.spawn_root().id();
app.compose(root, keyboard_panel(keyboard));
# }
```

先选中编辑器，再使用键盘按钮。Preedit 只在该编辑器的显示中替换选中的范围；共享文档的其他编辑器保留已提交的内容。`commit` 会走原编辑器正常的拦截与编辑路径发送 `TextCommitted`。`cancel` 清除预览而不改动文档。`key` 向编辑器发送编辑键，而不将其返回给软件提供者。

`commands.text_input().set_mode(TextInputMode::Native)` 选择平台文本输入；`Software` 选择已安装的软件提供者。切换模式会取消当前组合并使会话失效。软件模式忽略平台提交的文本。可选的提供者 `Key` 回调在编辑器之前处理受支持的编辑键；返回 `false` 则保留编辑器正常的处理逻辑。该回调不提供原始字符转换或键盘布局映射。

`capacity` 限制已提交的 UTF-8 字节数。`preedit_capacity` 限制未提交片段，默认为 `capacity` 的两倍；显式给出的值相互独立。显示存储会在挂载或显式更改容量时准备，并在更新时复用。超大的预览会被清除而非截断，之后有效的预览可正常显示。静态片段是被借用的；已有的 `String` 可被移动进请求。动态构造文本仍属于输入来源的职责。

请求在回调借用释放后送达。默认事件预设包含文本输入命令；显式配置需使用 `CommandCapacity::text_input(count)` 且设置非零的 flush 上限。软件请求队列根据配置的命令记录数准备。无效会话被丢弃；容量耗尽会记录警告并丢弃新请求，不重放也不回滚。

输入事件与通知顺序见 `crate::input::event` 模块文档。

## 原生输入后端

App 在轮询输入前与每帧结束后调用 `Surface::set_text_input(Option<TextInputState>)`。`Some` 选择原生编辑器会话及其逻辑 surface 空间的光标矩形；`None` 停止原生文本输入。移动光标不会替换会话。没有原生文本输入能力的 Surface 可以使用默认的空实现。

后端从 `poll_event` 返回 `InputEvent::TextInput(TextInputEvent)`，负载由 `state.session` 的构造函数生成：`session.preedit(text, selection)`、`session.commit(text)` 或 `session.cancel()`。Preedit 选区使用 UTF-8 字节偏移。这些构造函数接受拥有的字符串或静态借用字符串；分发时借用负载。已退役或不匹配的会话请求会被丢弃，而不会重新分配给当前聚焦的编辑器。

编辑器切换、内容或选区失效、输入法替换以及模式切换都会使当前会话退役；`TextInputChanged` 会在旧会话退役时通知提供者。
