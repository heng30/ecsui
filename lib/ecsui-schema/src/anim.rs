//! 内置属性动画描述符。

macro_rules! anim_table {
    ($($id:ident => ($name:literal, $aliases:expr)),+ $(,)?) => {
        /// 可动画的内置控件字段。
        #[repr(u8)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum AnimSlot {
            $($id),+
        }

        impl AnimSlot {
            pub const COUNT: usize = ANIM_SLOTS.len();

            pub const fn from_u8(raw: u8) -> Option<Self> {
                match raw {
                    $(raw if raw == Self::$id as u8 => Some(Self::$id),)+
                    _ => None,
                }
            }
        }

        /// 槽位 ID、规范书写键，以及包含该槽位的所有简写键。
        pub const ANIM_SLOTS: &[(AnimSlot, &str, &[&str])] = &[
            $((AnimSlot::$id, $name, $aliases)),+
        ];
    };
}

anim_table! {
    BgColor => ("bg_color", &[]),
    BorderColor => ("border_color", &[]),
    BorderWidth => ("border_width", &[]),
    BorderRadius => ("border_radius", &[]),
    TextColor => ("text_color", &[]),
    ButtonNormalColor => ("normal_color", &[]),
    TranslateX => ("translate_x", &["translate"]),
    TranslateY => ("translate_y", &["translate"]),
    ScaleX => ("scale_x", &["scale"]),
    ScaleY => ("scale_y", &["scale"]),
    RotateDeg => ("rotate_deg", &["rotate"]),
    Width => ("width", &["frame"]),
    Height => ("height", &["frame"]),
    MinWidth => ("min_width", &[]),
    MaxWidth => ("max_width", &[]),
    MinHeight => ("min_height", &[]),
    MaxHeight => ("max_height", &[]),
    Left => ("left", &[]),
    Top => ("top", &[]),
    RowGap => ("row_gap", &["gap"]),
    ColumnGap => ("column_gap", &["gap"]),
    FontSize => ("font_size", &[]),
    Opacity => ("opacity", &[]),
}

/// 字节码模式使用的紧凑过渡描述符。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimTransitionSpec {
    pub kind_or_ease: u8,
    pub pad: u8,
    pub duration_ms: u16,
    pub param_raw: i32,
}

/// 编译期断言：`AnimTransitionSpec` 的大小必须为 8 字节。
const _: () = assert!(core::mem::size_of::<AnimTransitionSpec>() == 8);

impl AnimTransitionSpec {
    /// `kind_or_ease` 取该值时表示弹簧过渡。
    pub const SPRING: u8 = u8::MAX;

    /// 校验过渡描述符字段是否自洽。
    ///
    /// # 返回值
    /// 当 `pad` 为 0，且 `kind_or_ease` 为弹簧标记，或 `param_raw` 为 0 且 `kind_or_ease` 对应内置缓动曲线时返回 `true`，否则返回 `false`。
    pub fn is_valid(self) -> bool {
        self.pad == 0
            && (self.kind_or_ease == Self::SPRING
                || (self.param_raw == 0
                    && crate::ease::BUILTIN_EASES
                        .iter()
                        .any(|&(id, _)| id as u8 == self.kind_or_ease)))
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PresencePhase {
    Enter = 0,
    Exit = 1,
}

impl PresencePhase {
    /// 根据线格式字节值还原存在阶段。
    ///
    /// # 参数
    /// - `id`: 阶段数值，`0` 表示进入，`1` 表示退出。
    ///
    /// # 返回值
    /// `0` 返回 `Some(PresencePhase::Enter)`，`1` 返回 `Some(PresencePhase::Exit)`，其他值返回 `None`。
    pub const fn from_u8(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Enter),
            1 => Some(Self::Exit),
            _ => None,
        }
    }
}

/// 单个存在姿态及其过渡的线格式描述符。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresenceSpec {
    pub transition: AnimTransitionSpec,
    pub mask: u8,
    pub translate_x_raw: i32,
    pub translate_y_raw: i32,
    pub scale_x_raw: i32,
    pub scale_y_raw: i32,
    pub rotate_deg_raw: i32,
    pub opacity: u8,
}

impl PresenceSpec {
    /// 掩码位：`translate_x_raw` 有效。
    pub const TX: u8 = 1 << 0;
    /// 掩码位：`translate_y_raw` 有效。
    pub const TY: u8 = 1 << 1;
    /// 掩码位：`scale_x_raw` 有效。
    pub const SX: u8 = 1 << 2;
    /// 掩码位：`scale_y_raw` 有效。
    pub const SY: u8 = 1 << 3;
    /// 掩码位：`rotate_deg_raw` 有效。
    pub const ROTATE: u8 = 1 << 4;
    /// 掩码位：`opacity` 有效。
    pub const OPACITY: u8 = 1 << 5;
    /// 全部姿态字段掩码位的并集（`0x3f`）。
    pub const ALL_MASK: u8 = 0x3f;
    /// 掩码位：该姿态属于退出阶段。
    pub const IS_EXIT: u8 = 1 << 6;
    /// 掩码位：该姿态作用于 UI 层。
    pub const IS_UI_LAYER: u8 = 1 << 7;

    /// 校验姿态描述符与过渡描述符是否合法。
    ///
    /// # 返回值
    /// 当过渡合法、`mask` 不含 `ALL_MASK` 之外的位，且未被 `mask` 选中的字段均为 0 时返回 `true`，否则返回 `false`。
    pub fn is_valid(self) -> bool {
        self.transition.is_valid()
            && self.mask & !Self::ALL_MASK == 0
            && (self.mask & Self::TX != 0 || self.translate_x_raw == 0)
            && (self.mask & Self::TY != 0 || self.translate_y_raw == 0)
            && (self.mask & Self::SX != 0 || self.scale_x_raw == 0)
            && (self.mask & Self::SY != 0 || self.scale_y_raw == 0)
            && (self.mask & Self::ROTATE != 0 || self.rotate_deg_raw == 0)
            && (self.mask & Self::OPACITY != 0 || self.opacity == 0)
    }
}
