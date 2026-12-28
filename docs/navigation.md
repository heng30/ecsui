# 导航路径 {#navigation-paths}

## 跟随控件边界 {#following-widget-bounds}

给控件挂载 `FollowBounds` 可将其定位在另一个控件周围。它使用准备好的 `LayoutGeometry` 输出（含滚动与变换），并把目标映射到跟随者父节点的坐标系中。跟随者不占用 flex 空间；其子节点保留常规布局与内边距。

```rust
use ecsui::prelude::*;
use ecsui::ui::element::view;
use ecsui::ui::widgets::FollowBounds;

#[compose]
fn selection() {
    cx.mount(
        view().width(240).height(120)
            .child(
                view()
                    .named("selected")
                    .width(80)
                    .height(40)
                    .bg_color(Color::rgb(30, 70, 120)),
            )
            .child(
                view()
                    .border_width(2)
                    .border_color(Color::rgb(80, 160, 240))
                    .attach_lazy(|cx| {
                        FollowBounds::new(cx.find("selected").expect("selected")).with_outset(3)
                    }),
            ),
    );
}

let mut app = App::headless(240, 120);
app.with_default_widgets();
let root = app.spawn_root().id();
app.compose(root, selection());
app.render().unwrap();
```

`with_content(true)` 在解析内边距后选择目标的内容盒。`with_outset(value)` 扩展映射后的矩形；负值则内缩。`with_offset(x, y)` 平移它。两者都使用跟随者父节点的逻辑坐标。旋转会映射为轴对齐的包围矩形，而不是匹配任意轮廓。

跟随者遵守自身祖先的裁剪与目标祖先的裁剪。隐藏、已删除、已脱离、成环或无法映射的目标会使跟随者在绘制、输入与输出读取中都不可用，直到关系重新有效。自身作为目标，或目标位于跟随者子树内，均视为成环。移除 `FollowBounds` 会恢复编写的 `Style`；该组件从不覆盖该样式。使用 `follow_bounds::view()` 选择性注册控件，或用 `with_default_widgets()` 自动包含它。

边界默认立即更新。添加 `.with_transition(ecsui::anim::SNAPPY)` 或传入 `TweenConfig` 可为位置与尺寸变化加动画。首次有效放置以及从不可用目标中恢复都是立即完成的。重新指定目标会保留各轴已显示的位置；弹簧还会保留速度。渲染与命中测试使用已显示的边界，并裁剪到当前来源视口。`transition` 为 `None` 或零时长时立即切换。只有带动画的跟随者才分配运动组件存储，在启用动画时准备；推进与重新指定目标时复用该存储。

## 导航状态 {#navigation-state}

`NavigationPath<R>` 是一个可观察的 Model，包含已推入的目标。根页面不属于该路径。使用 `App::add_model` 注册一个实例，或将其存放在某个拥有的 Model 字段中。

```rust
use ecsui::app::App;
use ecsui::ui::widgets::navigation::NavigationPath;

#[derive(Clone)]
enum Route {
    Devices,
    Device(u32),
}

let mut app = App::headless(320, 240);
let path = app
    .add_model(NavigationPath::<Route>::with_capacity(8))
    .finish();

path.push(Route::Devices).unwrap();
path.push(Route::Device(7)).unwrap();
assert_eq!(path.len(), 2);
path.pop().unwrap();
assert_eq!(path.len(), 1);
path.clear().unwrap();
assert!(path.is_empty());
```

`len()`、`is_empty()` 与 `revision()` 是可观察的。成功的结构性变更会发布 Model 观察，包括拥有该 Model 的父 Model 上的派生值。从空路径移除不会发布变更。

`with_capacity(n)` 为至多 `n` 个目标准备存储。`push` 把目标移动进已准备的存储；它不会扩展存储，也不会克隆路由。相等的目标仍是独立条目。`pop` 与 `clear` 保留容量。被拒绝的变更会让路径保持不变。

## 保留式导航栈 {#retained-navigation-stacks}

`NavigationStack` 把路径绑定到页面工厂。它的普通子节点是根页面；工厂处理每一个已推入的目标。每种路由类型只注册一次 `navigation::view::<Route>()`，而不是每页注册一次。多个相互独立的导航区域使用各自的路径实例。

```rust
use ecsui::prelude::*;
use ecsui::anim::SMOOTH;
use ecsui::ui::element::{button, column, compose, text, El};
use ecsui::ui::widgets::navigation::{self, CreatePage, NavigationPath, NavigationStack, PageTransition};

#[derive(Clone, Copy)]
enum Route { Devices, Device(u32), Settings }

#[compose]
fn shell(path: model!(NavigationPath<Route>)) -> Entity {
    let to_devices = path.clone();
    let to_settings = path.clone();
    let pages = path.clone();
    cx.mount(
        El::new(NavigationStack::<Route> {
            path: Some(path.clone()),
            transition: PageTransition::slide(SMOOTH),
        })
        .grow(1.0)
        .child(
            column()
                .grow(1.0)
                .child(text("Home"))
                .child(
                    button("Devices").height(40).on(
                        ecsui::ui::Widget::Tap,
                        "on Tap",
                        move |_| {
                            to_devices.push(Route::Devices).unwrap();
                        },
                    ),
                )
                .child(
                    button("Settings").height(40).on(
                        ecsui::ui::Widget::Tap,
                        "on Tap",
                        move |_| {
                            to_settings.push(Route::Settings).unwrap();
                        },
                    ),
                ),
        )
        .on_callback(CreatePage::<Route>::EVENT, create_page::callback(pages)),
    )
}

#[event]
fn create_page(event: event!(CreatePage<Route>), path: model!(NavigationPath<Route>)) -> Entity {
    match *event.route() {
        Route::Devices => devices(path.clone())(cx),
        Route::Device(id) => detail(path.clone(), id)(cx),
        Route::Settings => settings(path.clone())(cx),
    }
}

#[compose]
fn devices(path: model!(NavigationPath<Route>)) -> Entity {
    let to_device = path.clone();
    let back_path = path.clone();
    cx.mount(
        column()
            .grow(1.0)
            .child(text("Devices"))
            .child(
                button("Device 7").height(40).on(
                    ecsui::ui::Widget::Tap,
                    "on Tap",
                    move |_| {
                        to_device.push(Route::Device(7)).unwrap();
                    },
                ),
            )
            .child(compose(back(back_path))),
    )
}

#[compose]
fn detail(path: model!(NavigationPath<Route>), id: u32) -> Entity {
    let back_path = path.clone();
    cx.mount(
        column()
            .grow(1.0)
            .child(text(format!("Device {id}")))
            .child(compose(back(back_path))),
    )
}

#[compose]
fn settings(path: model!(NavigationPath<Route>)) -> Entity {
    cx.mount(column().grow(1.0).child(text("Settings")).child(compose(back(path))))
}

#[compose]
fn back(path: model!(NavigationPath<Route>)) -> Entity {
    cx.mount(
        button("Back").height(40).on(
            ecsui::ui::Widget::Tap,
            "on Tap",
            move |_| {
                path.pop().unwrap();
            },
        ),
    )
}

fn main() {
    let mut app = App::headless(320, 240);
    app.with_default_widgets();
    app.with_widget(navigation::view::<Route>());
    let root = app.spawn_root().id();
    let path = app.add_model(NavigationPath::with_capacity(8)).finish();
    app.compose(root, shell(path.clone()));
    app.render().unwrap();
    path.push(Route::Devices).unwrap();
    app.render().unwrap();
    path.push(Route::Device(7)).unwrap();
    app.render().unwrap();
    path.pop().unwrap();
    app.render().unwrap();
}
```

返回已访问的条目会恢复其既有控件与滚动位置。隐藏页面不接收输入；其响应式副作用在重新显示时恢复。应用级系统保持安装。被移除的条目会释放其页面子树。初始的深层路径只构造其可见目标；未访问的祖先在首次显示时构造。一条路径只能驱动一个活跃栈；第二次绑定会警告并停留在其根页面。

页面创建可能会分配内存，包括克隆拥有的路由负载的情况。路径变更与未变页面的协调会复用准备好的框架存储。失败的工厂会保留当前显示的页面，且不会每帧重试；下一次路径修订或工厂替换才允许再次尝试。应用根与共享 Model 不会被导航替换。

## 由应用状态选择页面 {#pages-selected-by-application-state}

`PageView` 跟随一个应用值，不保留历史。为每种路由类型注册其 View 一次，然后提供 `CreatePage` 回调。该回调返回一个新构造的页面根。相等的页面值保留既有子树；不同的值会先构造其替换页面，再退役旧子树。构造失败会使当前显示的页面保持不变，且在选择或工厂变化之前不会重试。

```rust
use ecsui::prelude::*;
use ecsui::ui::element::text;
use ecsui::ui::widgets::page_view::{self, CreatePage, PageView};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page { Home, Settings }

#[model]
struct Session {
    #[observe]
    page: Page,
}

#[model]
impl Session {
    fn show_settings(&mut self) { self.page = Page::Settings; }
}

#[event]
fn create_page(event: event!(CreatePage<Page>)) -> Entity {
    match event.route() {
        Page::Home => cx.mount(text("Home").grow(1.0)),
        Page::Settings => cx.mount(text("Settings").grow(1.0)),
    }
}

#[compose]
fn panel(session: model!(Session)) -> Entity {
    let page = session.clone();
    cx.mount(
        ecsui::ui::element::page_view(Page::Home)
            .grow(1.0)
            .bind_field::<PageView<Page>, Option<Page>>(
                0,
                |view| &view.page,
                |view| &mut view.page,
                move || Some(page.page()),
            )
            .on_callback(PageView::<Page>::CreatePage, create_page::callback()),
    )
}

fn main() {
    let mut app = App::headless(320, 240);
    app.with_default_widgets();
    app.with_widget(page_view::view::<Page>());
    let root = app.spawn_root().id();
    let session = app.add_model(Session { page: Page::Home }).finish();
    app.compose(root, panel(session.clone()));
    app.render().unwrap();
    session.show_settings();
    app.render().unwrap();
}
```

元素层用 `page_view(page)` 构造 `PageView`；`PageView::new(page)` 等价于把 `page` 字段设为 `Some(page)`，也可直接设置 `PageView { page: None, .. }` 使 `None` 表示不选择页面。路由需要 `Clone + PartialEq`，而非 `Default`。页面构造可能会分配内存；未变化的选择不会克隆其路由，也不会重建其控件。创建回调既可以用 `#[event]` 函数加 `.on_callback(PageView::<R>::CreatePage, ...)`，也可以用 `.on_scoped(PageView::<R>::CreatePage, "on CreatePage", |event, subtree| ...)` 的行内闭包形式；`NavigationStack` 使用对应的 `NavigationStack::<R>::CreatePage` 或 `CreatePage::<R>::EVENT`。

## 页面过渡 {#page-transitions}

```rust
use ecsui::anim::{BOUNCY, Easing, INTERACTIVE, SNAPPY, Transition, TweenConfig, ease};
use ecsui::types::Fixed;
use ecsui::ui::widgets::navigation::{PageDirection, PageTransition};

const MOVE: TweenConfig = TweenConfig::new(300, &ease::OUT_CUBIC);
let slide = PageTransition::slide(MOVE);
let returning = PageTransition::slide(MOVE).with_direction(PageDirection::Backward);
let fade = PageTransition::fade(BOUNCY);
let custom = PageTransition::custom(
    SNAPPY.slide_px(0, 24).scale(Fixed::from_f32(0.96)).fade(),
    INTERACTIVE.scale(Fixed::from_f32(0.96)).fade(),
);

fn custom_progress(t: Fixed) -> Fixed { t * t }
static CUSTOM: Easing = Easing::new(custom_progress);
let config: Transition = TweenConfig::new(240, &CUSTOM).into();
let mut motion = config.motion(Fixed::ZERO, Fixed::ONE);
motion.tick(16);
config.retarget(&mut motion, Fixed::from_int(2));
```

在元素 API 中通过 `PageView` / `NavigationStack` 的 `transition` 字段设置过渡配置（可在 `.recipe(...)` 里构造，或用 `.bind_field::<PageView<R>, PageTransition>(0, |view| &view.transition, |view| &mut view.transition, ...)` 响应式绑定）。变更作用于后续过渡；进行中的运动保持其当前配置与速度。

`FollowBounds::with_transition` 与 `PageTransition::slide` / `fade` 接受共享的 `anim::Transition` 配置。`Transition::Tween(TweenConfig)` 与 `Transition::Spring(SpringConfig)` 选择运动算法；任一配置都可直接转换。`TweenConfig::new(300, &ease::OUT_CUBIC)` 选择 300 ms 的补间；`SMOOTH`、`SNAPPY`、`BOUNCY` 与 `INTERACTIVE` 是弹簧预设。配置负责创建并重定向既有的 `Motion` 状态；页面效果决定其值如何应用到页面子树。

被跟随的边界在布局准备期间、绘制与输入之前，通过已注册的 View 协调。位置与裁剪变化复用已准备的布局；尺寸变化通过既有的有界布局循环收敛。未激活的关系计划会释放其存储，隐藏的关系保留空计划而不反复分配。

`PageView` 与 `NavigationStack` 都接受 `PageTransition::slide(config)`、`PageTransition::fade(config)` 与 `PageTransition::custom(enter, exit)`。Slide 与 fade 为页面配对使用一个共享的补间或弹簧。自定义过渡使用独立的 `Presence` 姿态与曲线：进入的页面从其进入姿态移动到静止位置，离开的页面从静止位置移动到其退出姿态。默认是 `PageTransition::None`。首次挂载、立即配置，以及 `MotionPolicy::Reduced` 都会立即切换页面。在过渡进行中切换到减少动效会完成当前页面切换。

使用 `PageTransition::slide(config).with_direction(PageDirection::Backward)` 从左进入并将当前页面向右移动；`Forward` 则相反。显式方向会覆盖容器的自动方向。通过 `.bind_field` 或 `.recipe` 设置完整的 `transition` 字段，可在一次 Model 更新中与页面一起变化。仅改变方向不会替换页面或改变进行中的配对。返回到该配对中的任一成员会重定向既有运动；待处理的第三个页面在其过渡开始时使用最新配置。方向设置适用于 slide。栈推入与返回默认以相反方向滑动。`PageView` 默认向前移动。

目标重复且配置未变时不会重启运动。补间重定向从显示值开始，在完整的配置时长内运行，不继承速度。弹簧重定向保留位置与速度。切换算法会从显示值开始所选运动。页面容器在反向过程中保留活跃过渡的配置；属性变更作用于下一次过渡。`FollowBounds` 把配置变更应用到其当前运动。Loop 与 ping-pong 模式仍可用于普通动画，而不用于有限过渡。

Slide 与 fade 在共享运动完成时结束。自定义过渡在两个运动都完成时结束。重定向回离开页面会从当前显示姿态反转活跃配对，并保持两棵页面树挂载。其他变化只保留最新目标直到配对完成。两个过渡中的页面都拒绝输入；选中的页面在过渡完成后恢复输入。页面局部变换保持完整，滑动偏移跟随当前容器尺寸。Slide 在裁剪视口内保留过冲；fade 仅钳制合成后的不透明度。

仅含滑动与变换的自定义姿态不需要像素缓冲。Fade 会自动合成两棵页面子树。自定义过渡会自动合成每个姿态声明了不透明度的页面。离屏池使用 `app.with_offscreen_pool_budget(bytes)` 设置的预算。在缩放为 1 时，两个 `W × H` 的 RGBA 捕获使用 `8 × W × H` 像素字节，外加元数据与其他保留的输出。如果预算不足或后端不支持合成，切换会立即完成并记录警告。

滑动页面会保留未变化的本地离屏内容。把缓存子节点移动到另一个捕获内会使包含它的捕获失效，而编辑子节点的内容会使两者都失效。脏区域查询保留待处理损坏，而不重建未变化的纹理。
