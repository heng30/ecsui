//! 内置事件标识符与路由种类。

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventRouteKind {
    /// 标准通知或手势回调，返回 `()`。
    Notification = 0,
    /// 控件构造回调，返回 `Entity`（例如 `LazyList::CreateCell`）。
    WidgetConstruction = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventDescriptor {
    pub id: EventId,
    pub name: &'static str,
    pub route: EventRouteKind,
}

macro_rules! event_table {
    ($($id:ident => $route:ident),+ $(,)?) => {
        #[repr(u16)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum EventId {
            $($id),+
        }

        impl EventId {
            pub const COUNT: usize = BUILTIN_EVENTS.len();

            pub const fn from_u16(raw: u16) -> Option<Self> {
                match raw {
                    $(raw if raw == Self::$id as u16 => Some(Self::$id),)+
                    _ => None,
                }
            }
        }

        pub const BUILTIN_EVENTS: &[EventDescriptor] = &[
            $(EventDescriptor { id: EventId::$id, name: stringify!($id), route: EventRouteKind::$route }),+
        ];
    };
}

event_table! {
    Tap => Notification,
    DoubleTap => Notification,
    LongPress => Notification,
    Pinch => Notification,
    Rotate => Notification,
    Pressed => Notification,
    Released => Notification,
    PressCancelled => Notification,
    HoverChanged => Notification,
    FocusChanged => Notification,
    ValueChanged => Notification,
    Toggled => Notification,
    Submitted => Notification,
    CreateCell => WidgetConstruction,
    CreatePage => WidgetConstruction,
    ScrollChanged => Notification,
    Started => Notification,
    Resumed => Notification,
    Suspended => Notification,
    Quitting => Notification,
    DragStart => Notification,
    DragMove => Notification,
    DragEnd => Notification,
    DragCancel => Notification,
    ScrollStarted => Notification,
    ScrollEnded => Notification,
    TextChanged => Notification,
}

/// 按事件名称查找内置事件描述符。
///
/// `"Quit"` 和 `"Changed"` 会分别归一化为 `"Quitting"` 和 `"TextChanged"`。
///
/// # 参数
/// - `name`: 事件名称或兼容别名。
///
/// # 返回值
/// 找到规范化后名称匹配的描述符时返回 `Some`，否则返回 `None`。
pub fn event_by_name(name: &str) -> Option<&'static EventDescriptor> {
    let canonical = match name {
        "Quit" => "Quitting",
        "Changed" => "TextChanged",
        other => other,
    };
    BUILTIN_EVENTS.iter().find(|desc| desc.name == canonical)
}

/// 按事件 ID 查找内置事件描述符。
///
/// # 参数
/// - `id`: 事件枚举值。
///
/// # 返回值
/// 找到 ID 匹配的描述符时返回 `Some`，否则返回 `None`。
pub fn event_by_id(id: EventId) -> Option<&'static EventDescriptor> {
    BUILTIN_EVENTS.iter().find(|desc| desc.id == id)
}
