//! 宏、IR、编译器与 VM 共用的内置控件描述符。

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WidgetKind {
    Layout = 0,
    Component = 1,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DefaultDirection {
    Row = 0,
    Column = 1,
    Stack = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidgetDescriptor {
    pub id: WidgetId,
    pub name: &'static str,
    pub kind: WidgetKind,
    pub primary_attr: Option<&'static str>,
    pub default_direction: DefaultDirection,
    pub greedy_viewport: bool,
    pub ignore_hit_test_without_handlers: bool,
    pub clips_children: bool,
    pub component_style_fields: &'static [&'static str],
}

/// 保留给内置布局控件的名称列表。
pub const RESERVED_LAYOUT_NAMES: &[&str] = &["View", "Row", "Column", "Scroll", "Stack", "Spacer"];

/// `TextInput` 控件自有的样式字段键名列表。
const TEXT_INPUT_STYLE_FIELDS: &[&str] = &[
    "placeholder_color",
    "cursor_color",
    "focus_border_color",
    "lines",
];

macro_rules! widget_table {
    ($($id:ident => { $($fields:tt)* }),+ $(,)?) => {
        #[repr(u16)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum WidgetId {
            $($id),+
        }

        impl WidgetId {
            pub const COUNT: usize = BUILTIN_WIDGETS.len();

            pub const fn from_u16(raw: u16) -> Option<Self> {
                match raw {
                    $(raw if raw == Self::$id as u16 => Some(Self::$id),)+
                    _ => None,
                }
            }
        }

        pub const BUILTIN_WIDGETS: &[WidgetDescriptor] = &[
            $(WidgetDescriptor { id: WidgetId::$id, name: stringify!($id), $($fields)* }),+
        ];
    };
}

widget_table! {
    View => {
        kind: WidgetKind::Layout,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    Row => {
        kind: WidgetKind::Layout,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    Column => {
        kind: WidgetKind::Layout,
        primary_attr: None,
        default_direction: DefaultDirection::Column,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    Scroll => {
        kind: WidgetKind::Layout,
        primary_attr: None,
        default_direction: DefaultDirection::Column,
        greedy_viewport: true,
        ignore_hit_test_without_handlers: false,
        clips_children: true,
        component_style_fields: &[],
    },
    Stack => {
        kind: WidgetKind::Layout,
        primary_attr: None,
        default_direction: DefaultDirection::Stack,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    Spacer => {
        kind: WidgetKind::Layout,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: true,
        ignore_hit_test_without_handlers: true,
        clips_children: false,
        component_style_fields: &[],
    },
    Text => {
        kind: WidgetKind::Component,
        primary_attr: Some("text"),
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    Button => {
        kind: WidgetKind::Component,
        primary_attr: Some("text"),
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    Image => {
        kind: WidgetKind::Component,
        primary_attr: Some("src"),
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    Icon => {
        kind: WidgetKind::Component,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    ProgressBar => {
        kind: WidgetKind::Component,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    Slider => {
        kind: WidgetKind::Component,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    Switch => {
        kind: WidgetKind::Component,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    Checkbox => {
        kind: WidgetKind::Component,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    TextInput => {
        kind: WidgetKind::Component,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: TEXT_INPUT_STYLE_FIELDS,
    },
    LazyList => {
        kind: WidgetKind::Component,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: true,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    PageView => {
        kind: WidgetKind::Component,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: true,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    NavigationStack => {
        kind: WidgetKind::Component,
        primary_attr: None,
        default_direction: DefaultDirection::Row,
        greedy_viewport: true,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
    MirrorOf => {
        kind: WidgetKind::Component,
        primary_attr: Some("source"),
        default_direction: DefaultDirection::Row,
        greedy_viewport: false,
        ignore_hit_test_without_handlers: false,
        clips_children: false,
        component_style_fields: &[],
    },
}

/// 按控件名称查找内置控件描述符。
///
/// # 参数
/// - `name`: 控件名称，例如 `"Button"`。
///
/// # 返回值
/// 找到名称完全匹配的描述符时返回 `Some`，否则返回 `None`。
pub fn widget_by_name(name: &str) -> Option<&'static WidgetDescriptor> {
    BUILTIN_WIDGETS.iter().find(|desc| desc.name == name)
}

/// 按控件 ID 查找内置控件描述符。
///
/// # 参数
/// - `id`: 控件枚举值。
///
/// # 返回值
/// 找到 ID 匹配的描述符时返回 `Some`，否则返回 `None`。
pub fn widget_by_id(id: WidgetId) -> Option<&'static WidgetDescriptor> {
    BUILTIN_WIDGETS.iter().find(|desc| desc.id == id)
}

/// 判断名称是否为保留的内置布局控件名。
///
/// # 参数
/// - `name`: 待检查的控件名称。
///
/// # 返回值
/// 名称出现在 `RESERVED_LAYOUT_NAMES` 中时返回 `true`，否则返回 `false`。
pub fn is_reserved_layout_name(name: &str) -> bool {
    RESERVED_LAYOUT_NAMES.contains(&name)
}

/// 查询控件的主属性名称。
///
/// # 参数
/// - `widget_name`: 控件名称。
///
/// # 返回值
/// 控件存在且声明了主属性时返回该属性名，未知控件或未声明主属性时返回 `None`。
pub fn primary_attr_for(widget_name: &str) -> Option<&'static str> {
    widget_by_name(widget_name).and_then(|desc| desc.primary_attr)
}

/// 判断某个样式字段是否为指定控件自有的样式字段。
///
/// # 参数
/// - `widget_name`: 控件名称。
/// - `field`: 样式字段键名。
///
/// # 返回值
/// 控件存在且其 `component_style_fields` 包含该字段时返回 `true`，否则返回 `false`。
pub fn is_component_style_field(widget_name: &str, field: &str) -> bool {
    widget_by_name(widget_name).is_some_and(|desc| desc.component_style_fields.contains(&field))
}
