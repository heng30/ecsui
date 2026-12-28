//! 外部控件/属性/事件扩展的静态模式描述符。
//!
//! 外部 crate（例如 `ecsui-sprite-stack` 或宿主引擎）通过 [`ExtensionSchema`] 描述其
//! 控件与属性，而不是把控件名称硬编码进 `ecsui-macros`、`mircc` 或 `mirvm`。

use crate::enchant::EnchantArgDesc;
use crate::event::EventRouteKind;
use crate::prop::PropValueKind;
use crate::widget::DefaultDirection;

/// 为外部插件控件、属性和事件保留的数值 ID 基址，
/// 使扩展 ID 不会与内置模式 ID（`0..0x7FFF`）冲突。
pub const EXTENSION_ID_BASE: u16 = 0x8000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtensionPropDesc {
    pub local_id: u16,
    pub attr_name: &'static str,
    pub value_kind: PropValueKind,
    pub supports_reactive: bool,
    pub supports_responsive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtensionEventDesc {
    pub local_id: u16,
    pub name: &'static str,
    pub route: EventRouteKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtensionWidgetDesc {
    pub local_id: u16,
    pub name: &'static str,
    pub primary_attr: Option<&'static str>,
    pub default_direction: DefaultDirection,
    pub greedy_viewport: bool,
    pub props: &'static [ExtensionPropDesc],
    pub events: &'static [ExtensionEventDesc],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtensionEnchantDesc {
    pub local_id: u16,
    pub name: &'static str,
    pub args: &'static [EnchantArgDesc],
    pub supports_id_ref: bool,
    pub run_before_props: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtensionSchema {
    pub namespace: &'static str,
    pub version: u16,
    pub widgets: &'static [ExtensionWidgetDesc],
    pub enchants: &'static [ExtensionEnchantDesc],
}
