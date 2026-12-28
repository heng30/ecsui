//! 样式字段描述符与位掩码抽象。

use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleTarget {
    Common = 0,
    Layout = 1,
    Text = 2,
    Button = 3,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleConvert {
    Plain = 0,
    Color = 1,
    OptionalColor = 2,
    FontStack = 3,
    FontSize = 4,
    Dimension = 5,
    Fixed = 6,
    FlexFactor = 7,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleBinding {
    None,
    Reactive(&'static str),
    Responsive(&'static str),
    Both(&'static str),
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleChange {
    Visual = 0,
    Layout = 1,
    FontStack = 2,
    FontSize = 3,
    TextColor = 4,
}

/// 基于 [`StyleFieldId`] 的位集合，用于在样式编写、
/// class 合并与 VM 样式补丁中替代裸 `u64` 掩码。
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StyleFieldMask(u64);

impl StyleFieldMask {
    /// 不包含任何样式字段的空掩码。
    pub const EMPTY: Self = Self(0);

    /// 由原始 `u64` 位掩码构造掩码。
    ///
    /// # 参数
    /// - `raw`: 按位表示字段成员资格的原始掩码。
    ///
    /// # 返回值
    /// 包装后的 `StyleFieldMask`。
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// 返回底层的 `u64` 原始掩码。
    ///
    /// # 返回值
    /// 与当前掩码等价的原始位值。
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// 判断掩码是否不包含任何字段。
    ///
    /// # 返回值
    /// 原始位值为 0 时返回 `true`，否则返回 `false`。
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 判断当前掩码是否包含 `other` 的全部位。
    ///
    /// # 参数
    /// - `other`: 待检查的样式字段掩码。
    ///
    /// # 返回值
    /// `self` 是 `other` 的超集时返回 `true`，否则返回 `false`。
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// 判断当前掩码与 `other` 是否有公共位。
    ///
    /// # 参数
    /// - `other`: 待检查的样式字段掩码。
    ///
    /// # 返回值
    /// 两者按位与非零时返回 `true`，否则返回 `false`。
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// 返回当前掩码与 `other` 的并集。
    ///
    /// # 参数
    /// - `other`: 待合并的样式字段掩码。
    ///
    /// # 返回值
    /// 包含两者全部位的新掩码。
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 返回当前掩码与 `other` 的交集。
    ///
    /// # 参数
    /// - `other`: 待求交的样式字段掩码。
    ///
    /// # 返回值
    /// 仅包含两者共有的位的新掩码。
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// 返回当前掩码去除 `other` 所含位后的差集。
    ///
    /// # 参数
    /// - `other`: 要移除的样式字段掩码。
    ///
    /// # 返回值
    /// 保留 `self` 中不属于 `other` 的位的新掩码。
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// 返回当前掩码按位取反后的补集。
    ///
    /// # 返回值
    /// 包含所有未设置位的新掩码（覆盖全部 64 位）。
    pub const fn complement(self) -> Self {
        Self(!self.0)
    }
}

impl BitOr for StyleFieldMask {
    type Output = Self;

    /// 对两个掩码执行按位或，等价于 [`StyleFieldMask::union`]。
    ///
    /// # 参数
    /// - `rhs`: 右侧样式字段掩码。
    ///
    /// # 返回值
    /// 包含两者全部位的新掩码。
    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for StyleFieldMask {
    /// 就地并入右侧掩码的全部位。
    ///
    /// # 参数
    /// - `rhs`: 右侧样式字段掩码。
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for StyleFieldMask {
    type Output = Self;

    /// 对两个掩码执行按位与，等价于 [`StyleFieldMask::intersection`]。
    ///
    /// # 参数
    /// - `rhs`: 右侧样式字段掩码。
    ///
    /// # 返回值
    /// 仅包含两者共有位的新掩码。
    fn bitand(self, rhs: Self) -> Self::Output {
        self.intersection(rhs)
    }
}

impl BitAndAssign for StyleFieldMask {
    /// 就地保留与右侧掩码共有的位。
    ///
    /// # 参数
    /// - `rhs`: 右侧样式字段掩码。
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl Not for StyleFieldMask {
    type Output = Self;

    /// 对掩码按位取反，等价于 [`StyleFieldMask::complement`]。
    ///
    /// # 返回值
    /// 包含所有未设置位的新掩码。
    fn not(self) -> Self::Output {
        self.complement()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StyleFieldSpec {
    pub id: StyleFieldId,
    pub key: &'static str,
    pub aliases: &'static [&'static str],
    pub target: StyleTarget,
    pub ty: &'static str,
    pub convert: StyleConvert,
    pub binding: StyleBinding,
    pub change: StyleChange,
}

macro_rules! define_style_fields {
    ($( $id:ident : $target:ident $key:ident $(($($alias:literal),+))?: $ty:ty => $convert:ident, $binding:expr $(, $change:ident)? );+ $(;)?) => {
        #[repr(u8)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum StyleFieldId {
            $($id,)+
        }

        impl StyleFieldId {
            pub const COUNT: usize = [$(Self::$id),+].len();

            pub const fn bit(self) -> StyleFieldMask {
                StyleFieldMask::from_raw(1u64 << (self as u8))
            }

            pub const fn raw_bit(self) -> u64 {
                1u64 << (self as u8)
            }

            pub const fn from_u8(value: u8) -> Option<Self> {
                $(if value == Self::$id as u8 {
                    return Some(Self::$id);
                })+
                None
            }
        }

        pub const STYLE_FIELDS: &[StyleFieldSpec] = &[
            $(StyleFieldSpec {
                id: StyleFieldId::$id,
                key: stringify!($key),
                aliases: define_style_fields!(@aliases $($($alias),+)?),
                target: StyleTarget::$target,
                ty: stringify!($ty),
                convert: StyleConvert::$convert,
                binding: $binding,
                change: define_style_fields!(@change $target $($change)?),
            },)+
        ];
    };
    (@change $target:ident $change:ident) => { StyleChange::$change };
    (@change Layout) => { StyleChange::Layout };
    (@change Text) => { StyleChange::Layout };
    (@change $target:ident) => { StyleChange::Visual };
    (@aliases $($alias:literal),+) => { &[$($alias),+] };
    (@aliases) => { &[] };
}

use StyleBinding::{Both, None as Static, Reactive, Responsive};

define_style_fields! {
    BgColor: Common bg_color: Option<ThemedColor> => OptionalColor, Both("BackgroundColor");
    BorderColor: Common border_color: Option<ThemedColor> => OptionalColor, Reactive("BorderColor");
    BorderWidth: Common border_width: Fixed => Fixed, Reactive("BorderWidth");
    BorderRadius: Common border_radius: Fixed => Fixed, Both("BorderRadius"), Visual;
    TextColor: Common text_color: Option<ThemedColor> => OptionalColor, Both("TextColor"), TextColor;
    FontStack: Common font_stack("font"): Option<FontStack> => FontStack, Static, FontStack;
    FontSize: Common font_size: FontSize => FontSize, Both("FontSize"), FontSize;
    ClipChildren: Common clip_children: bool => Plain, Static, Layout;
    Direction: Layout direction: FlexDirection => Plain, Both("Direction");
    Wrap: Layout wrap: FlexWrap => Plain, Static;
    Justify: Layout justify: JustifyContent => Plain, Static;
    Align: Layout align: AlignItems => Plain, Static;
    Padding: Layout padding: Padding => Plain, Responsive("Padding");
    RowGap: Layout row_gap("gap"): Dimension => Dimension, Both("RowGap");
    ColumnGap: Layout column_gap("gap"): Dimension => Dimension, Both("ColumnGap");
    Width: Layout width: Dimension => Dimension, Both("Width");
    MinWidth: Layout min_width: Dimension => Dimension, Both("MinWidth");
    MaxWidth: Layout max_width: Dimension => Dimension, Both("MaxWidth");
    Height: Layout height: Dimension => Dimension, Both("Height");
    MinHeight: Layout min_height: Dimension => Dimension, Both("MinHeight");
    MaxHeight: Layout max_height: Dimension => Dimension, Both("MaxHeight");
    Grow: Layout grow: Fixed => FlexFactor, Static;
    Shrink: Layout shrink: Fixed => FlexFactor, Static;
    Position: Layout position: Position => Plain, Static;
    Left: Layout left: Dimension => Dimension, Both("Left");
    Top: Layout top: Dimension => Dimension, Both("Top");
    Paragraph: Text paragraph("line_height", "text_align", "text_wrap", "overflow", "max_lines"): ParagraphStyle => Plain, Both("Paragraph");
    NormalColor: Button normal_color: ThemedColor => Color, Both("ButtonNormalColor");
    PressedColor: Button pressed_color: ThemedColor => Color, Static;
    PressedTextColor: Button pressed_text_color: Option<ThemedColor> => OptionalColor, Static;
}

impl StyleFieldMask {
    /// 所有 `Common` 与 `Layout` 样式字段的位掩码。
    pub const COMMON: Self = {
        let mut mask = 0u64;
        let mut i = 0;
        while i < STYLE_FIELDS.len() {
            match STYLE_FIELDS[i].target {
                StyleTarget::Common | StyleTarget::Layout => {
                    mask |= STYLE_FIELDS[i].id.raw_bit();
                }
                StyleTarget::Text | StyleTarget::Button => {}
            }
            i += 1;
        }
        Self(mask)
    };
}

/// 返回键名或任一别名等于 `name` 的样式字段迭代器。
///
/// # 参数
/// - `name`: 样式字段的规范键名或别名。
///
/// # 返回值
/// 匹配字段的迭代器，按表内顺序产出引用。
pub fn fields_by_name(name: &str) -> impl Iterator<Item = &'static StyleFieldSpec> + '_ {
    STYLE_FIELDS
        .iter()
        .filter(move |field| field.key == name || field.aliases.contains(&name))
}

/// 按规范键名查找样式字段。
///
/// # 参数
/// - `key`: 样式字段的规范键名。
///
/// # 返回值
/// 找到键名完全匹配的字段时返回 `Some`，否则返回 `None`。
pub fn field_by_key(key: &str) -> Option<&'static StyleFieldSpec> {
    STYLE_FIELDS.iter().find(|field| field.key == key)
}

/// 返回所有 `Common` 与 `Layout` 样式字段的规范键名及别名，并在末尾追加 `"frame"`。
///
/// # 返回值
/// 依次产出字段名字符串的迭代器。
pub fn common_field_names() -> impl Iterator<Item = &'static str> {
    STYLE_FIELDS
        .iter()
        .filter(|field| matches!(field.target, StyleTarget::Common | StyleTarget::Layout))
        .flat_map(|field| core::iter::once(field.key).chain(field.aliases.iter().copied()))
        .chain(core::iter::once("frame"))
}

/// 查找样式字段在指定控件与响应模式下对应的属性名。
///
/// # 参数
/// - `widget`: 控件名称，用于校验 `Text`/`Button` 专属字段。
/// - `name`: 样式字段键名或别名。
/// - `responsive`: 是否查询自适应属性；为 `true` 时只匹配 `Responsive`/`Both`，为 `false` 时只匹配 `Reactive`/`Both`。
///
/// # 返回值
/// 字段存在、控件适配且绑定方式匹配时返回属性名，否则返回 `None`。
pub fn property_for_style_attr(widget: &str, name: &str, responsive: bool) -> Option<&'static str> {
    let field = field_by_key(name)?;
    if (field.target == StyleTarget::Text && !matches!(widget, "Text" | "Button"))
        || (field.target == StyleTarget::Button && widget != "Button")
    {
        return None;
    }
    match (field.binding, responsive) {
        (Both(name), _) | (Reactive(name), false) | (Responsive(name), true) => Some(name),
        _ => None,
    }
}

/// 判断属性名是否由 `Reactive` 或 `Both` 样式字段产生。
///
/// # 参数
/// - `property`: 属性在 Rust 侧的标识符名称。
///
/// # 返回值
/// 任一可响应式样式字段绑定到该属性名时返回 `true`，否则返回 `false`。
pub fn is_display_style_property(property: &str) -> bool {
    STYLE_FIELDS.iter().any(|field| match field.binding {
        Both(name) | Reactive(name) => name == property,
        _ => false,
    })
}
