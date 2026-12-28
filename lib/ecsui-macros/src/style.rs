use ecsil::style::{StyleEntryIr, TransformStyleEntry, parse_style};
pub(crate) use ecsui_schema::style::StyleTarget as Target;
use ecsui_schema::style::{
    STYLE_FIELDS as FIELDS, StyleBinding as Binding, StyleChange as Change,
    StyleConvert as Convert, StyleFieldSpec,
};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{Expr, ExprLit, Lit};

/// 依据 `FIELDS` 样式字段表生成 `declare_styles!` 调用的词法流，按 common、text、button 目标分组，并汇总响应式属性映射。
///
/// # 返回值
/// 返回包含分组字段表与属性映射的 `declare_styles!` 宏调用词法流。
pub(crate) fn emit_schema() -> TokenStream {
    let mut common = Vec::new();
    let mut text = Vec::new();
    let mut button = Vec::new();
    let mut properties = Vec::new();
    for field in FIELDS {
        let key = format_ident!("{}", field.key);
        let ty = field.ty.parse::<TokenStream>().expect("style field type");
        match field.binding {
            Binding::Reactive(name) | Binding::Responsive(name) | Binding::Both(name) => {
                let property = format_ident!("{name}");
                properties.push(quote! { #property => #key });
            }
            Binding::None => {}
        }
        let change = match field.change {
            Change::Visual => quote!(ComponentChangeKind::Visual),
            Change::Layout => quote!(ComponentChangeKind::Layout),
            Change::FontStack => quote!(ComponentChangeKind::InheritedStyle(FONT_STACK)),
            Change::FontSize => quote!(ComponentChangeKind::InheritedStyle(FONT_SIZE)),
            Change::TextColor => quote!(ComponentChangeKind::InheritedStyle(TEXT_COLOR)),
        };
        match field.target {
            Target::Common => common.push(quote! { #key: #ty => #key [#change] }),
            Target::Layout => common.push(quote! { #key: #ty => layout.#key [#change] }),
            Target::Text => text.push(quote! { #key: #ty }),
            Target::Button => button.push(quote! { #key: #ty }),
        }
    }
    quote! {
        declare_styles! {
            common { #(#common,)* }
            text { #(#text,)* }
            button { #(#button,)* }
            properties { #(#properties,)* }
        }
    }
}

pub(crate) trait StyleFieldCodegen {
    /// 把属性值表达式转换为布局赋值使用的词法流，`constant` 为真时按预设字面量直接构造。
    ///
    /// # 参数
    /// - `value`: 属性值表达式
    /// - `constant`: 是否以预设常量形态构造
    fn layout_value(&self, value: &Expr, constant: bool) -> TokenStream;
    /// 按字段转换规则把预设属性值包装为 `Option` 表达式词法流。
    ///
    /// # 参数
    /// - `name`: 属性名，用于选择 `font` 等特殊转换
    /// - `value`: 属性值表达式
    fn preset_value(&self, name: &str, value: &Expr) -> TokenStream;
}

impl StyleFieldCodegen for StyleFieldSpec {
    /// 按字段的转换类型把值表达式转换为布局赋值词法流：尺寸字面量转 `Dimension::px`，弹性系数转 `Fixed`，其余原样输出。
    ///
    /// # 参数
    /// - `value`: 属性值表达式
    /// - `constant`: 为真时尺寸按字面量直接构造 `Dimension::px`
    fn layout_value(&self, value: &Expr, constant: bool) -> TokenStream {
        match self.convert {
            Convert::Dimension if constant => dimension(value),
            Convert::Dimension => quote! { ::ecsui::types::Dimension::from(#value) },
            Convert::FlexFactor => fixed(value),
            _ => quote! { #value },
        }
    }

    /// 按字段的转换类型把预设值包装为 `Option` 词法流，例如颜色转 `ThemedColor`、字体栈转 `FontStack`、尺寸字面量转 `FontSize::pixels`，其余回退到布局转换。
    ///
    /// # 参数
    /// - `name`: 属性名，`font` 走字体栈分支
    /// - `value`: 属性值表达式
    fn preset_value(&self, name: &str, value: &Expr) -> TokenStream {
        match self.convert {
            Convert::Color => color(value),
            Convert::FontStack if name == "font" => quote! {
                Some(::ecsui::render::font::FontStack::new(::core::convert::Into::into(#value)))
            },
            Convert::FontStack => quote! { Some(::core::convert::Into::into(#value)) },
            Convert::OptionalColor => optional_color(value),
            Convert::FontSize
                if matches!(
                    value,
                    Expr::Lit(ExprLit {
                        lit: Lit::Int(_),
                        ..
                    })
                ) =>
            {
                quote! { ::ecsui::ui::FontSize::pixels(#value) }
            }
            Convert::FontSize if matches!(type_prefix(value).as_deref(), Some("FontSize")) => {
                quote! { #value }
            }
            Convert::FontSize => quote! { ::core::convert::Into::into(#value) },
            Convert::Fixed => fixed(value),
            _ => self.layout_value(value, true),
        }
    }
}

/// 解析样式 DSL 的 IR 并展开为构造 `StylePreset` 的表达式，需要时用 `let` 块绑定共享的局部变量。
///
/// # 参数
/// - `input`: 样式 DSL 的词法流
///
/// # 返回值
/// 返回构造 `StylePreset` 的表达式词法流。
///
/// # 错误
/// IR 解析失败、`padding` 二元组非法、动画键未知或文本与按钮字段混合时报错。
pub(crate) fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    let ir = parse_style(input)?;
    let mut common = Vec::new();
    let mut button = Vec::new();
    let mut locals: Vec<(syn::Ident, TokenStream)> = Vec::new();

    for entry in ir.common {
        match entry {
            StyleEntryIr::FramePair { width, height } => {
                let width = dimension(&width);
                let height = dimension(&height);
                common.push(quote! { width: Some(#width) });
                common.push(quote! { height: Some(#height) });
            }
            StyleEntryIr::FrameSingle { value } => {
                let local = syn::Ident::new("__ecsui_style_frame", proc_macro2::Span::mixed_site());
                locals.push((local.clone(), dimension(&value)));
                common.push(quote! { width: Some(#local) });
                common.push(quote! { height: Some(#local) });
            }
            StyleEntryIr::Border { color, width } => {
                let color = optional_color(&color);
                let width = fixed(&width);
                common.push(quote! { border_color: Some(#color) });
                common.push(quote! { border_width: Some(#width) });
            }
            StyleEntryIr::Gap { value } => {
                let local = syn::Ident::new("__ecsui_style_gap", proc_macro2::Span::mixed_site());
                locals.push((local.clone(), dimension(&value)));
                common.push(quote! { row_gap: Some(#local) });
                common.push(quote! { column_gap: Some(#local) });
            }
            StyleEntryIr::Field {
                spec,
                attr_name,
                value,
            } => {
                let field_name = format_ident!("{}", spec.key);
                let converted = if attr_name == "padding" {
                    padding(&value)?
                } else {
                    spec.preset_value(&attr_name, &value)
                };
                common.push(quote! { #field_name: Some(#converted) });
            }
        }
    }
    if ir.implies_absolute_position {
        common.push(quote! { position: Some(::ecsui::ui::layout::Position::Absolute) });
    }

    for (spec, attr_name, value) in ir.button {
        let field_name = format_ident!("{}", spec.key);
        let converted = spec.preset_value(&attr_name, &value);
        button.push(quote! { #field_name: Some(#converted) });
    }

    let paragraph = if ir.paragraph.is_present() {
        let mut paragraph_value = ir
            .paragraph
            .base
            .map(|base| quote! { #base })
            .unwrap_or_else(|| quote! { ::ecsui::ui::widgets::ParagraphStyle::new() });
        if let Some(align) = ir.paragraph.text_align {
            paragraph_value = quote! { (#paragraph_value).with_align(#align) };
        }
        if let Some(wrap) = ir.paragraph.text_wrap {
            paragraph_value = quote! { (#paragraph_value).with_wrap(#wrap) };
        }
        if let Some(overflow) = ir.paragraph.overflow {
            paragraph_value = quote! { (#paragraph_value).with_overflow(#overflow) };
        }
        if let Some(max_lines) = ir.paragraph.max_lines {
            paragraph_value = quote! { (#paragraph_value).with_max_lines(#max_lines) };
        }
        if let Some(line_height) = ir.paragraph.line_height {
            paragraph_value = quote! { (#paragraph_value).with_line_height(#line_height) };
        }
        Some(paragraph_value)
    } else {
        None
    };

    let transforms: Vec<_> = ir
        .transforms
        .iter()
        .map(|entry| match entry {
            TransformStyleEntry::Field(key, value) => {
                let field = format_ident!("{key}");
                let converted = match *key {
                    "origin" | "opacity" => quote!(#value),
                    _ => fixed(value),
                };
                quote!(#field: Some(#converted),)
            }
            TransformStyleEntry::UniformScale(value) => {
                let local = syn::Ident::new("__ecsui_style_scale", proc_macro2::Span::mixed_site());
                locals.push((local.clone(), fixed(value)));
                quote!(scale_x: Some(#local), scale_y: Some(#local),)
            }
        })
        .collect();
    let presence = presence_array(ir.enter.as_ref(), ir.exit.as_ref());
    let presence = presence.map_or_else(|| quote!(&[]), |entries| quote!(const { &#entries }));
    let transitions = if ir.transitions.is_empty() {
        quote!(&[])
    } else {
        let values = transition_array(&ir.transitions)?;
        quote!(const { &#values })
    };
    let common = quote! {
        ::ecsui::ui::style::StyleFields {
            transform: ::ecsui::ui::style::TransformStyleFields {
                #(#transforms)*
                ..::ecsui::ui::style::TransformStyleFields::EMPTY
            },
            #(#common,)*
            ..::ecsui::ui::style::StyleFields::EMPTY
        }
    };
    let preset = match (paragraph, button.is_empty()) {
        (None, true) => {
            quote! { ::ecsui::ui::StylePreset::from_common_parts(#common, #transitions, #presence) }
        }
        (Some(paragraph), true) => {
            quote! { ::ecsui::ui::StylePreset::from_text_parts(#common, #paragraph, #transitions, #presence) }
        }
        (None, false) => quote! {
            ::ecsui::ui::StylePreset::from_button_parts(#common, ::ecsui::ui::style::ButtonStyleFields {
                #(#button,)* ..::ecsui::ui::style::ButtonStyleFields::EMPTY
            }, #transitions, #presence)
        },
        (Some(_), false) => unreachable!("ecsil already rejects mixed text/button fields"),
    };
    Ok(if locals.is_empty() {
        preset
    } else {
        let bindings = locals
            .into_iter()
            .map(|(ident, expr)| quote! { let #ident = #expr; });
        quote! {{ #(#bindings)* #preset }}
    })
}

/// 把进入与退出动画表达式拼成 `PresencePhase` 二元组数组的词法流。
///
/// # 参数
/// - `enter`: 进入阶段表达式
/// - `exit`: 退出阶段表达式
///
/// # 返回值
/// 两者都为 `None` 时返回 `None`，否则返回构造数组的词法流。
pub(crate) fn presence_array(
    enter: Option<&syn::Expr>,
    exit: Option<&syn::Expr>,
) -> Option<TokenStream> {
    if enter.is_none() && exit.is_none() {
        return None;
    }
    let enter = enter.map(|value| quote!((::ecsui::anim::PresencePhase::Enter, #value),));
    let exit = exit.map(|value| quote!((::ecsui::anim::PresencePhase::Exit, #value),));
    Some(quote!([#enter #exit]))
}

/// 为每个过渡条目生成具名局部 `let` 绑定，并按 `AnimSlot` 排序后组装静态切片块表达式。
///
/// # 参数
/// - `entries`: 过渡 IR 条目列表
///
/// # 返回值
/// 返回块表达式词法流，块内先定义过渡局部变量，再产出按槽位排序的 `AnimSlot` 对数组。
///
/// # 错误
/// 条目没有匹配到任何动画槽位时报错。
pub(crate) fn transition_array(entries: &[ecsil::anim::TransitionIr]) -> syn::Result<TokenStream> {
    let mut locals = Vec::new();
    let mut pairs = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if entry.slots.is_empty() {
            return Err(syn::Error::new(entry.key.span(), "unknown animation key"));
        }
        let name = syn::Ident::new(
            &format!("__ecsui_transition_{index}"),
            proc_macro2::Span::mixed_site(),
        );
        let value = &entry.value;
        locals.push(quote!(let #name: ::ecsui::anim::Transition = #value;));
        for &slot in &entry.slots {
            let variant = format_ident!("{slot:?}");
            pairs.push((slot, quote!((::ecsui::anim::AnimSlot::#variant, #name))));
        }
    }
    pairs.sort_by_key(|(slot, _)| *slot);
    let pairs = pairs.into_iter().map(|(_, pair)| pair);
    Ok(quote!({ #(#locals)* [#(#pairs),*] }))
}

/// 把 `padding` 属性值转换为 `Padding` 构造表达式：支持二元组、整数字面量和 `Dimension` 值。
///
/// # 参数
/// - `value`: `padding` 属性值表达式
///
/// # 返回值
/// 返回构造 `Padding` 的词法流；其它表达式原样透传。
///
/// # 错误
/// 二元组成员数不为 2 时报错。
pub(crate) fn padding(value: &Expr) -> syn::Result<TokenStream> {
    match value {
        Expr::Tuple(tuple) => {
            if tuple.elems.len() != 2 {
                return Err(syn::Error::new(
                    tuple.span(),
                    "`padding` tuple must have exactly two elements: (horizontal, vertical)",
                ));
            }
            let horizontal = dimension(&tuple.elems[0]);
            let vertical = dimension(&tuple.elems[1]);
            Ok(quote! { ::ecsui::ui::layout::Padding::hv_dim(#horizontal, #vertical) })
        }
        Expr::Lit(ExprLit {
            lit: Lit::Int(number),
            ..
        }) if matches!(number.suffix(), "" | "i32" | "u16") => {
            let number = as_i32(number);
            Ok(quote! { ::ecsui::ui::layout::Padding::px(#number) })
        }
        other if matches!(type_prefix(other).as_deref(), Some("Dimension")) => {
            Ok(quote! { ::ecsui::ui::layout::Padding::from_dim(#other) })
        }
        other => Ok(quote! { #other }),
    }
}

/// 按值表达式的类型前缀包装为 `ThemedColor`：`ColorToken` 走 `Token`，`Color` 走 `Raw`，`ThemedColor` 原样返回，其余回退到 `Into`。
///
/// # 参数
/// - `value`: 颜色值表达式
fn color(value: &Expr) -> TokenStream {
    match type_prefix(value).as_deref() {
        Some("ColorToken") => quote! { ::ecsui::ui::theme::ThemedColor::Token(#value) },
        Some("Color") => quote! { ::ecsui::ui::theme::ThemedColor::Raw(#value) },
        Some("ThemedColor") => quote! { #value },
        _ => quote! { ::core::convert::Into::into(#value) },
    }
}

/// 把颜色值包装为可选颜色：`None` 路径直接返回 `None`，否则把 `color` 结果包成 `Some`。
///
/// # 参数
/// - `value`: 颜色值表达式
fn optional_color(value: &Expr) -> TokenStream {
    if matches!(value, Expr::Path(path) if path.path.is_ident("None")) {
        quote! { None }
    } else {
        let color = color(value);
        quote! { Some(#color) }
    }
}

/// 把值表达式转换为 `Dimension`：无后缀或 `i32`/`u16` 整数字面量转 `Dimension::px`，`Dimension` 类型原样透传，否则回退到 `Dimension::from`。
///
/// # 参数
/// - `value`: 尺寸表达式
fn dimension(value: &Expr) -> TokenStream {
    if let Expr::Lit(ExprLit {
        lit: Lit::Int(number),
        ..
    }) = value
        && matches!(number.suffix(), "" | "i32" | "u16")
    {
        let number = as_i32(number);
        quote! { ::ecsui::types::Dimension::px(#number) }
    } else if matches!(type_prefix(value).as_deref(), Some("Dimension")) {
        quote! { #value }
    } else {
        quote! { ::ecsui::types::Dimension::from(#value) }
    }
}

/// 把值表达式转换为 `Fixed`：整数字面量、浮点字面量（含一元负号）以及已是 `Fixed` 的表达式分别直接构造，其余回退到 `Fixed::from`。
///
/// # 参数
/// - `value`: 数值表达式
fn fixed(value: &Expr) -> TokenStream {
    match value {
        Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Neg(_)) => match unary.expr.as_ref() {
            Expr::Lit(ExprLit {
                lit: Lit::Int(number),
                ..
            }) if matches!(number.suffix(), "" | "i32") => {
                quote!(::ecsui::types::Fixed::from_int(-#number))
            }
            Expr::Lit(ExprLit {
                lit: Lit::Float(number),
                ..
            }) if matches!(number.suffix(), "" | "f32") => {
                quote!(::ecsui::types::Fixed::from_f32(-#number))
            }
            _ => quote!(::ecsui::types::Fixed::from(#value)),
        },
        Expr::Lit(ExprLit {
            lit: Lit::Int(number),
            ..
        }) if matches!(number.suffix(), "" | "i32" | "u16") => {
            let number = as_i32(number);
            quote! { ::ecsui::types::Fixed::from_int(#number) }
        }
        Expr::Lit(ExprLit {
            lit: Lit::Float(number),
            ..
        }) if matches!(number.suffix(), "" | "f32") => {
            quote! { ::ecsui::types::Fixed::from_f32(#number) }
        }
        other if matches!(type_prefix(other).as_deref(), Some("Fixed")) => {
            quote! { #other }
        }
        _ => quote! { ::ecsui::types::Fixed::from(#value) },
    }
}

/// 从路径表达式或函数调用路径中取出倒数第二段标识符，用作类型名前缀。
///
/// # 参数
/// - `expr`: 待检查的表达式
///
/// # 返回值
/// 路径段不少于两段时返回类型前缀，否则返回 `None`。
fn type_prefix(expr: &Expr) -> Option<String> {
    let path = match expr {
        Expr::Path(path) => &path.path,
        Expr::Call(call) => match call.func.as_ref() {
            Expr::Path(path) => &path.path,
            _ => return None,
        },
        _ => return None,
    };
    let len = path.segments.len();
    if len < 2 {
        return None;
    }
    Some(path.segments[len - 2].ident.to_string())
}

/// 将整数字面量转换为 `i32` 词法流：`u16` 后缀的字面量追加 `as i32`，其余原样返回。
///
/// # 参数
/// - `number`: 整数字面量
fn as_i32(number: &syn::LitInt) -> TokenStream {
    if number.suffix() == "u16" {
        quote! { #number as i32 }
    } else {
        quote! { #number }
    }
}
