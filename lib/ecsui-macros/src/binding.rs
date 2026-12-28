//! 属性宏编写侧的共享绑定角色 IR。
//!
//! 角色宏是由外层属性宏消费的语法，绝不会作为独立宏调用发出。

use proc_macro2::Span;
use quote::ToTokens;
use std::collections::HashSet;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{ExprMacro, FnArg, Ident, Macro, Member, Pat, Type};

mod keyword {
    syn::custom_keyword!(optional);
    syn::custom_keyword!(with);
    syn::custom_keyword!(without);
}

/// 单个 `query!` 可接受的最大返回项数与过滤条件数量。
const MAX_QUERY_ARITY: usize = 8;
/// `#[system]` 可接受的最大资源/查询参数数量。
pub(crate) const MAX_FETCH_ARITY: usize = 8;
/// 单个 `#[animate]` 可接受的最大组件参数数量。
const MAX_ANIMATE_COMPONENTS: usize = MAX_QUERY_ARITY - 2;

/// 角色语法归一化后的一个编写侧参数。
#[derive(Clone)]
pub(crate) struct BindingSpec {
    pub(crate) name: Ident,
    /// 编写时完整的角色语法及其诊断位置。
    pub(crate) syntax: BindingSyntax,
    pub(crate) logical_type: LogicalType,
    pub(crate) source: BindingSource,
    pub(crate) access: BindingAccess,
    pub(crate) cardinality: BindingCardinality,
    /// View 绑定所观察的具名 Model getter。
    pub(crate) watch_selectors: Vec<Ident>,
    /// 被观察值变化时应用的脏标记策略。
    pub(crate) invalidation: Option<BindingInvalidation>,
}

/// 与归一化绑定语义分开保留的原始语法。
#[derive(Clone)]
pub(crate) enum BindingSyntax {
    TypeRole(syn::TypeMacro),
    ExprRole(syn::ExprMacro),
}

pub(crate) enum ComposeResourceExpression {
    Resource(Box<BindingSpec>),
    Gateway(ExprMacro),
}

impl BindingSyntax {
    /// 返回绑定语法在源码中的诊断位置。
    ///
    /// # 返回值
    /// 类型角色宏或表达式角色宏的整体位置。
    pub(crate) fn span(&self) -> Span {
        match self {
            Self::TypeRole(role) => role.span(),
            Self::ExprRole(role) => role.span(),
        }
    }
}

/// 暴露给编写侧代码的值类型。
///
/// 查询与内建能力在 `BindingSource` 中描述其值形状，因此这里使用
/// `SourceDefined`，而不是凭空发明一个标量类型。
#[derive(Clone)]
pub(crate) enum LogicalType {
    Explicit(Box<Type>),
    SourceDefined,
}

/// 绑定获取其值的运行时域。
#[derive(Clone)]
pub(crate) enum BindingSource {
    Model(ModelSource),
    Resource(ResourceSource),
    Component(ComponentSource),
    Query(QuerySpec),
    Event,
    Capability(BindingCapability),
}

#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum ModelSource {
    Registered { ty: Type },
    ViewComponentField { field: Member },
}

#[derive(Clone)]
pub(crate) struct ResourceSource {
    pub(crate) ty: Type,
}

#[derive(Clone)]
pub(crate) struct ComponentSource {
    pub(crate) ty: Type,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindingCapability {
    Commands,
    Entity,
    Paint,
    Motion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoleKind {
    Model,
    Prop,
    Event,
    Res,
    Query,
    Commands,
    Component,
    Entity,
    Paint,
    Motion,
}

impl RoleKind {
    /// 根据角色宏路径的标识符识别绑定角色。
    ///
    /// # 参数
    /// - `role`: 待识别的宏调用
    ///
    /// # 返回值
    /// 已知角色名时返回对应 `RoleKind`；路径不是单一已知标识符时返回 `None`。
    fn from_macro(role: &Macro) -> Option<Self> {
        let name = role.path.get_ident()?;
        Some(match name.to_string().as_str() {
            "model" => Self::Model,
            "prop" => Self::Prop,
            "event" => Self::Event,
            "res" => Self::Res,
            "query" => Self::Query,
            "commands" => Self::Commands,
            "component" => Self::Component,
            "entity" => Self::Entity,
            "paint" => Self::Paint,
            "motion" => Self::Motion,
            _ => return None,
        })
    }

    /// 返回角色的小写关键字名称。
    ///
    /// # 返回值
    /// 与宏名一致的静态字符串。
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Prop => "prop",
            Self::Event => "event",
            Self::Res => "res",
            Self::Query => "query",
            Self::Commands => "commands",
            Self::Component => "component",
            Self::Entity => "entity",
            Self::Paint => "paint",
            Self::Motion => "motion",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RoleSet {
    roles: &'static [RoleKind],
}

/// `component!` 视图字段仅允许的绑定角色集合。
pub(crate) const COMPONENT_FIELD_ROLES: RoleSet = RoleSet::new(&[RoleKind::Model]);
/// `#[compose]` 参数允许的绑定角色集合。
pub(crate) const COMPOSE_ROLES: RoleSet = RoleSet::new(&[RoleKind::Model, RoleKind::Prop]);
/// `#[view]` 参数允许的绑定角色集合。
pub(crate) const VIEW_ROLES: RoleSet = RoleSet::new(&[
    RoleKind::Component,
    RoleKind::Model,
    RoleKind::Res,
    RoleKind::Query,
    RoleKind::Entity,
    RoleKind::Paint,
]);
/// `#[system]` 参数允许的绑定角色集合。
pub(crate) const SYSTEM_ROLES: RoleSet = RoleSet::new(&[
    RoleKind::Model,
    RoleKind::Res,
    RoleKind::Query,
    RoleKind::Commands,
]);
/// `#[event]` 参数允许的绑定角色集合。
pub(crate) const EVENT_ROLES: RoleSet = RoleSet::new(&[
    RoleKind::Model,
    RoleKind::Event,
    RoleKind::Res,
    RoleKind::Query,
    RoleKind::Entity,
    RoleKind::Commands,
]);
/// `#[timer]` 参数允许的绑定角色集合。
pub(crate) const TIMER_ROLES: RoleSet =
    RoleSet::new(&[RoleKind::Model, RoleKind::Entity, RoleKind::Commands]);
/// `#[animate]` 参数允许的绑定角色集合。
pub(crate) const ANIMATE_ROLES: RoleSet = RoleSet::new(&[
    RoleKind::Model,
    RoleKind::Entity,
    RoleKind::Motion,
    RoleKind::Component,
    RoleKind::Commands,
]);

impl RoleSet {
    /// 用给定角色列表构造角色集合。
    ///
    /// # 参数
    /// - `roles`: 允许的角色静态切片
    ///
    /// # 返回值
    /// 包装该切片的新 `RoleSet`。
    const fn new(roles: &'static [RoleKind]) -> Self {
        Self { roles }
    }

    /// 若类型是已知类型角色宏则分类并校验其当前上下文可用性。
    ///
    /// # 参数
    /// - `ty`: 待检查的参数类型
    /// - `context`: 用于错误信息的上下文名称，如 `#[system]`
    ///
    /// # 返回值
    /// 类型不是角色宏或角色未知时返回 `Ok(None)`；角色已知时返回 `Ok(Some((kind, 宏类型)))`。
    ///
    /// # 错误
    /// 角色不在当前 `RoleSet` 中或未使用圆括号分隔符时返回 `Err`。
    pub(crate) fn classify(
        self,
        ty: &Type,
        context: &str,
    ) -> syn::Result<Option<(RoleKind, syn::TypeMacro)>> {
        let Type::Macro(type_role) = ty else {
            return Ok(None);
        };
        let Some(kind) = RoleKind::from_macro(&type_role.mac) else {
            return Ok(None);
        };
        self.require(kind, &type_role.mac, context)?;
        require_parentheses(&type_role.mac)?;
        Ok(Some((kind, type_role.clone())))
    }

    /// 解析必须使用绑定角色语法的参数类型。
    ///
    /// # 参数
    /// - `ty`: 待解析的参数类型
    /// - `context`: 错误信息中的上下文名称
    /// - `subject`: 错误信息中的位置描述，如 `system parameters`
    ///
    /// # 返回值
    /// 成功时返回角色种类与原始类型角色宏。
    ///
    /// # 错误
    /// 类型不是角色宏、角色未知或不在当前 `RoleSet` 中、或未使用圆括号分隔符时返回 `Err`。
    pub(crate) fn parse_required(
        self,
        ty: &Type,
        context: &str,
        subject: &str,
    ) -> syn::Result<(RoleKind, syn::TypeMacro)> {
        let Type::Macro(type_role) = ty else {
            return Err(syn::Error::new_spanned(
                ty,
                format!("{subject} must use {}", self.expected()),
            ));
        };
        let Some(kind) = RoleKind::from_macro(&type_role.mac) else {
            let path = type_role.mac.path.to_token_stream().to_string();
            return Err(syn::Error::new_spanned(
                &type_role.mac.path,
                format!(
                    "unknown binding role `{path}!` in `{context}`; expected {}",
                    self.expected()
                ),
            ));
        };
        self.require(kind, &type_role.mac, context)?;
        require_parentheses(&type_role.mac)?;
        Ok((kind, type_role.clone()))
    }

    /// 校验角色是否被当前集合允许。
    ///
    /// # 参数
    /// - `kind`: 待校验的角色
    /// - `role`: 用于定位诊断的原始宏
    /// - `context`: 错误信息中的上下文名称
    ///
    /// # 返回值
    /// 角色在集合中时返回 `Ok(())`。
    ///
    /// # 错误
    /// 角色不在集合中时返回列出允许角色的错误。
    fn require(self, kind: RoleKind, role: &Macro, context: &str) -> syn::Result<()> {
        if self.roles.contains(&kind) {
            return Ok(());
        }
        Err(syn::Error::new_spanned(
            &role.path,
            format!(
                "binding role `{}!` is not available in `{context}`; expected {}",
                kind.name(),
                self.expected()
            ),
        ))
    }

    /// 生成当前集合允许角色的可读列表。
    ///
    /// # 返回值
    /// 形如 `` `model!`, `res!` `` 的逗号分隔字符串。
    fn expected(self) -> String {
        self.roles
            .iter()
            .map(|kind| format!("`{}!`", kind.name()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindingAccess {
    Read,
    Write,
    Command,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindingCardinality {
    Required,
    Optional,
    Many,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindingInvalidation {
    Visual,
    Layout,
}

/// 为类型化查询下沉保留的层级查询定义。
#[derive(Clone)]
pub(crate) struct QuerySpec {
    pub(crate) items: Vec<QueryItemSpec>,
    pub(crate) filters: Vec<QueryFilterSpec>,
    /// 按优先级选择的首个必需组件项，否则为第一个 `with` 过滤器。
    pub(crate) driver: QueryDriver,
}

#[derive(Clone)]
pub(crate) enum QueryItemSpec {
    Entity(Ident),
    Component {
        ty: Box<Type>,
        access: BindingAccess,
        cardinality: BindingCardinality,
    },
}

#[derive(Clone)]
pub(crate) struct QueryFilterSpec {
    pub(crate) kind: QueryFilterKind,
    pub(crate) ty: Type,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueryFilterKind {
    With,
    Without,
}

/// 指向匹配的查询项或过滤器向量的下标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueryDriver {
    Item(usize),
    WithFilter(usize),
}

impl BindingSpec {
    /// 将 Compose 资源角色表达式解析为共享资源绑定或空参数网关。
    ///
    /// # 参数
    /// - `expression`: 待解析的宏表达式
    ///
    /// # 返回值
    /// 不是 `res!` 时返回 `Ok(None)`；`res!()` 返回 `Gateway`；其余返回带类型、访问与基数的 `Resource` 绑定。
    ///
    /// # 错误
    /// 分隔符不是圆括号或资源角色语法非法时返回 `Err`。
    pub(crate) fn parse_compose_resource_expression(
        expression: ExprMacro,
    ) -> syn::Result<Option<ComposeResourceExpression>> {
        if RoleKind::from_macro(&expression.mac) != Some(RoleKind::Res) {
            return Ok(None);
        }
        require_parentheses(&expression.mac)?;
        if expression.mac.tokens.is_empty() {
            return Ok(Some(ComposeResourceExpression::Gateway(expression)));
        }
        let parsed = expression.mac.parse_body::<ResourceRole>()?;
        let name = expression
            .mac
            .path
            .segments
            .last()
            .expect("a Compose resource role has a final segment")
            .ident
            .clone();
        Ok(Some(ComposeResourceExpression::Resource(Box::new(
            resource_binding(name, BindingSyntax::ExprRole(expression), parsed),
        ))))
    }

    /// 若表达式是空参数 `commands!()` 事件角色则解析为命令能力绑定。
    ///
    /// # 参数
    /// - `expression`: 事件参数中的宏表达式
    ///
    /// # 返回值
    /// 路径不是 `commands` 时返回 `Ok(None)`；是则返回命令能力绑定。
    ///
    /// # 错误
    /// 分隔符不是圆括号或 `commands!` 带参数时返回 `Err`。
    pub(crate) fn parse_event_expression(expression: ExprMacro) -> syn::Result<Option<Self>> {
        if !is_event_commands(&expression.mac.path) {
            return Ok(None);
        }
        require_parentheses(&expression.mac)?;
        expression.mac.parse_body::<EmptyCommandsRole>()?;
        let syntax = BindingSyntax::ExprRole(expression.clone());
        let name = expression
            .mac
            .path
            .segments
            .last()
            .expect("an event role path has a final segment")
            .ident
            .clone();
        Ok(Some(Self {
            name,
            syntax,
            logical_type: LogicalType::SourceDefined,
            source: BindingSource::Capability(BindingCapability::Commands),
            access: BindingAccess::Command,
            cardinality: BindingCardinality::Required,
            watch_selectors: Vec::new(),
            invalidation: None,
        }))
    }

    /// 解析直接的 `model!(...)` 类型角色，供也接受普通 Rust 类型的
    /// 编写侧前端使用。
    ///
    /// `Ok(None)` 表示该类型不是 Model 角色。具体上下文的前端仍会
    /// 判断注册型与投影型 Model 来源在该位置是否合法。
    pub(crate) fn parse_model_type_role(name: Ident, ty: &Type) -> syn::Result<Option<Self>> {
        let Type::Macro(type_role) = ty else {
            return Ok(None);
        };
        if RoleKind::from_macro(&type_role.mac) != Some(RoleKind::Model) {
            return Ok(None);
        }
        require_parentheses(&type_role.mac)?;
        parse_model_binding(name, type_role.clone()).map(Some)
    }

    /// 解析并校验一个 `#[animate]` 的完整参数列表。
    pub(crate) fn parse_animate_parameters(
        inputs: &Punctuated<FnArg, syn::Token![,]>,
    ) -> syn::Result<Vec<Self>> {
        let mut bindings = Vec::with_capacity(inputs.len());
        let mut names = HashSet::with_capacity(inputs.len());
        let mut component_types = HashSet::new();
        let mut component_count = 0usize;
        let mut entity_seen = false;
        let mut motion_seen = false;
        let mut commands_seen = false;

        for input in inputs {
            let binding = Self::parse_animate_parameter(input)?;
            if !names.insert(binding.name.to_string()) {
                return Err(syn::Error::new(
                    binding.name.span(),
                    format!(
                        "animate binding `{}` is declared more than once",
                        binding.name
                    ),
                ));
            }
            match &binding.source {
                BindingSource::Component(component) => {
                    if component_count == MAX_ANIMATE_COMPONENTS {
                        return Err(syn::Error::new(
                            binding.syntax.span(),
                            format!(
                                "`#[animate]` supports at most {MAX_ANIMATE_COMPONENTS} component parameters",
                            ),
                        ));
                    }
                    component_count += 1;
                    let key = component.ty.to_token_stream().to_string();
                    if !component_types.insert(key) {
                        return Err(syn::Error::new_spanned(
                            &component.ty,
                            "an animated entity component can only be bound once",
                        ));
                    }
                }
                BindingSource::Capability(capability) => {
                    let (seen, role) = match capability {
                        BindingCapability::Entity => (&mut entity_seen, "entity"),
                        BindingCapability::Motion => (&mut motion_seen, "motion"),
                        BindingCapability::Commands => (&mut commands_seen, "commands"),
                        _ => {
                            return Err(syn::Error::new(
                                binding.syntax.span(),
                                "binding capability is not available in `#[animate]`",
                            ));
                        }
                    };
                    if core::mem::replace(seen, true) {
                        return Err(syn::Error::new(
                            binding.syntax.span(),
                            format!("`#[animate]` accepts at most one `{role}!()` parameter"),
                        ));
                    }
                }
                _ => {}
            }
            bindings.push(binding);
        }
        Ok(bindings)
    }

    /// 解析并校验单个 `#[animate]` 函数参数。
    ///
    /// # 参数
    /// - `input`: 函数形式参数
    ///
    /// # 返回值
    /// 归一化后的绑定描述。
    ///
    /// # 错误
    /// 接收者、参数属性、非普通标识符、角色不可用或 Model 绑定不合法时返回 `Err`。
    fn parse_animate_parameter(input: &FnArg) -> syn::Result<Self> {
        let FnArg::Typed(parameter) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "animations cannot have a receiver; use a named binding parameter",
            ));
        };
        if let Some(attribute) = parameter.attrs.first() {
            return Err(syn::Error::new_spanned(
                attribute,
                "animate binding parameters do not accept attributes",
            ));
        }
        let Pat::Ident(pattern) = &*parameter.pat else {
            return Err(syn::Error::new_spanned(
                &parameter.pat,
                "animate binding parameters must use a plain identifier",
            ));
        };
        if pattern.by_ref.is_some() || pattern.mutability.is_some() || pattern.subpat.is_some() {
            return Err(syn::Error::new_spanned(
                &parameter.pat,
                "animate binding parameters must use a plain identifier",
            ));
        }
        let (role, type_role) =
            ANIMATE_ROLES.parse_required(&parameter.ty, "#[animate]", "animate parameters")?;
        let name = pattern.ident.clone();
        match role {
            RoleKind::Model => {
                let binding = parse_model_binding(name, type_role)?;
                if !matches!(
                    &binding.source,
                    BindingSource::Model(ModelSource::Registered { .. })
                ) || binding.cardinality != BindingCardinality::Required
                {
                    return Err(syn::Error::new(
                        binding.syntax.span(),
                        "Animate Model bindings capture registered instances; use `model!(T)`",
                    ));
                }
                Ok(binding)
            }
            RoleKind::Component => parse_animate_component(name, type_role),
            RoleKind::Entity => {
                parse_animate_capability(name, type_role, BindingCapability::Entity)
            }
            RoleKind::Motion => {
                parse_animate_capability(name, type_role, BindingCapability::Motion)
            }
            RoleKind::Commands => {
                parse_animate_capability(name, type_role, BindingCapability::Commands)
            }
            _ => unreachable!("RoleSet admitted an unsupported animate role"),
        }
    }

    /// 解析并校验一个 `#[system]` 的完整参数列表。
    ///
    /// 语法与上下文校验在此完成；Rust 类型检查负责验证组件/模型
    /// trait，调度器注册在类型归一化后校验别名，回调准备阶段处理
    /// 缺失的必需资源。
    pub(crate) fn parse_system_parameters(
        inputs: &Punctuated<FnArg, syn::Token![,]>,
    ) -> syn::Result<Vec<Self>> {
        let mut bindings = Vec::with_capacity(inputs.len());
        let mut names = HashSet::with_capacity(inputs.len());
        let mut fetch_count = 0usize;
        let mut commands_seen = false;

        for input in inputs {
            let binding = Self::parse_system_parameter(input)?;
            if !names.insert(binding.name.to_string()) {
                return Err(syn::Error::new(
                    binding.name.span(),
                    format!(
                        "system binding `{}` is declared more than once",
                        binding.name
                    ),
                ));
            }
            match &binding.source {
                BindingSource::Resource(_) | BindingSource::Query(_) => {
                    if fetch_count == MAX_FETCH_ARITY {
                        return Err(syn::Error::new(
                            binding.syntax.span(),
                            format!(
                                "`#[system]` supports at most {MAX_FETCH_ARITY} resource/query parameters",
                            ),
                        ));
                    }
                    fetch_count += 1;
                }
                BindingSource::Capability(BindingCapability::Commands) => {
                    if commands_seen {
                        return Err(syn::Error::new(
                            binding.syntax.span(),
                            "`#[system]` accepts at most one `commands!()` parameter",
                        ));
                    }
                    commands_seen = true;
                }
                _ => {}
            }
            bindings.push(binding);
        }
        Ok(bindings)
    }

    /// 按冻结的 `#[system]` 角色语法解析单个参数。
    pub(crate) fn parse_system_parameter(input: &FnArg) -> syn::Result<Self> {
        let FnArg::Typed(parameter) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "systems cannot have a receiver; use a named binding parameter",
            ));
        };
        if let Some(attribute) = parameter.attrs.first() {
            return Err(syn::Error::new_spanned(
                attribute,
                "system binding parameters do not accept attributes",
            ));
        }
        let Pat::Ident(pattern) = &*parameter.pat else {
            return Err(syn::Error::new_spanned(
                &parameter.pat,
                "system binding parameters must use a plain identifier",
            ));
        };
        if pattern.by_ref.is_some() || pattern.mutability.is_some() || pattern.subpat.is_some() {
            return Err(syn::Error::new_spanned(
                &parameter.pat,
                "system binding parameters must use a plain identifier",
            ));
        }

        let (role, type_role) =
            SYSTEM_ROLES.parse_required(&parameter.ty, "#[system]", "system parameters")?;

        let name = pattern.ident.clone();
        match role {
            RoleKind::Model => parse_system_model(name, type_role),
            RoleKind::Res => parse_resource_role(name, type_role),
            RoleKind::Query => parse_query_role(name, type_role),
            RoleKind::Commands => parse_system_commands(name, type_role),
            _ => unreachable!("RoleSet admitted an unsupported system role"),
        }
    }

    /// 按 `#[event]` 角色集合解析单个参数。
    ///
    /// # 参数
    /// - `name`: 参数标识符
    /// - `ty`: 参数类型
    ///
    /// # 返回值
    /// 类型不是事件角色宏时返回 `Ok(None)`；否则返回对应绑定描述。
    ///
    /// # 错误
    /// 角色宏语法非法、Model 绑定不是必需注册实例或角色在当前上下文不可用时返回 `Err`。
    pub(crate) fn parse_event_parameter(name: Ident, ty: &Type) -> syn::Result<Option<Self>> {
        let Some((role, type_role)) = EVENT_ROLES.classify(ty, "#[event]")? else {
            return Ok(None);
        };
        let binding = match role {
            RoleKind::Model => {
                let binding = parse_model_binding(name, type_role)?;
                if !matches!(
                    binding.source,
                    BindingSource::Model(ModelSource::Registered { .. })
                ) || binding.cardinality != BindingCardinality::Required
                {
                    return Err(syn::Error::new(
                        binding.syntax.span(),
                        "event model bindings use `model!(T)`",
                    ));
                }
                binding
            }
            RoleKind::Event => {
                let ty = type_role.mac.parse_body::<Type>()?;
                BindingSpec {
                    name,
                    syntax: BindingSyntax::TypeRole(type_role),
                    logical_type: LogicalType::Explicit(Box::new(ty)),
                    source: BindingSource::Event,
                    access: BindingAccess::Read,
                    cardinality: BindingCardinality::Required,
                    watch_selectors: Vec::new(),
                    invalidation: None,
                }
            }
            RoleKind::Res => parse_resource_role(name, type_role)?,
            RoleKind::Query => parse_query_role(name, type_role)?,
            RoleKind::Entity => {
                parse_animate_capability(name, type_role, BindingCapability::Entity)?
            }
            RoleKind::Commands => parse_system_commands(name, type_role)?,
            _ => unreachable!("RoleSet admitted an unsupported event role"),
        };
        Ok(Some(binding))
    }
}

/// 判断路径是否指向裸 `commands` 或 `ecsui::commands`/`crate::commands` 事件命令宏。
///
/// # 参数
/// - `path`: 宏调用路径
///
/// # 返回值
/// 路径段数与名称匹配事件命令形式时返回 `true`。
fn is_event_commands(path: &syn::Path) -> bool {
    let segments = path.segments.iter().collect::<Vec<_>>();
    let name = match segments.as_slice() {
        [name] => &name.ident,
        [root, name] if root.ident == "ecsui" || root.ident == "crate" => &name.ident,
        _ => return false,
    };
    name == "commands"
}

/// 解析 `#[system]` 的 Model 参数，要求为必需的注册实例。
///
/// # 参数
/// - `name`: 参数标识符
/// - `type_role`: `model!(...)` 类型角色宏
///
/// # 返回值
/// 归一化后的 Model 绑定。
///
/// # 错误
/// 宏体语法非法，或绑定不是必需的注册型 Model 时返回 `Err`。
fn parse_system_model(name: Ident, type_role: syn::TypeMacro) -> syn::Result<BindingSpec> {
    let binding = parse_model_binding(name, type_role)?;
    if !matches!(
        &binding.source,
        BindingSource::Model(ModelSource::Registered { .. })
    ) || binding.cardinality != BindingCardinality::Required
    {
        return Err(syn::Error::new(
            binding.syntax.span(),
            "system model bindings are required registered instances; use `model!(T)`",
        ));
    }
    Ok(binding)
}

/// 解析 `model!(...)` 角色为注册模型或视图组件字段投影绑定。
///
/// # 参数
/// - `name`: 参数标识符
/// - `type_role`: 原始类型角色宏
///
/// # 返回值
/// 对应的 `BindingSpec`，读取权限，基数与观察选择器来自角色内容。
///
/// # 错误
/// `model!` 角色内容语法非法时返回 `Err`。
fn parse_model_binding(name: Ident, type_role: syn::TypeMacro) -> syn::Result<BindingSpec> {
    let parsed = type_role.mac.parse_body::<ModelRole>()?;
    let syntax = BindingSyntax::TypeRole(type_role);
    Ok(match parsed {
        ModelRole::Declared { ty, cardinality } => BindingSpec {
            name,
            syntax,
            logical_type: LogicalType::Explicit(Box::new(ty.clone())),
            source: BindingSource::Model(ModelSource::Registered { ty }),
            access: BindingAccess::Read,
            cardinality,
            watch_selectors: Vec::new(),
            invalidation: None,
        },
        ModelRole::ViewComponentField {
            field,
            cardinality,
            watch_selectors,
        } => BindingSpec {
            name,
            syntax,
            logical_type: LogicalType::SourceDefined,
            source: BindingSource::Model(ModelSource::ViewComponentField { field }),
            access: BindingAccess::Read,
            cardinality,
            watch_selectors,
            invalidation: None,
        },
    })
}

struct AnimateComponentRole {
    ty: Type,
    access: BindingAccess,
}

impl Parse for AnimateComponentRole {
    /// 解析 `component!(T)` 或 `component!(mut T)` 组件角色。
    ///
    /// # 参数
    /// - `input`: 角色宏圆括号内的词法流
    ///
    /// # 返回值
    /// 包含组件类型与读写访问权限的 `AnimateComponentRole`。
    ///
    /// # 错误
    /// 内容为空、带 `optional`、类型非法、为原始类型或尾部有多余词法单元时返回 `Err`。
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            return Err(input.error("`component!` expects a component type"));
        }
        if input.peek(keyword::optional) {
            let optional = input.parse::<keyword::optional>()?;
            return Err(syn::Error::new(
                optional.span(),
                "`#[animate]` component bindings are required",
            ));
        }
        let access = if input.peek(syn::Token![mut]) {
            input.parse::<syn::Token![mut]>()?;
            BindingAccess::Write
        } else {
            BindingAccess::Read
        };
        let ty = input.parse::<Type>()?;
        reject_primitive_component_type(&ty)?;
        if !input.is_empty() {
            return Err(input.error("`component!` expects exactly one component type"));
        }
        Ok(Self { ty, access })
    }
}

/// 拒绝把 Rust 原始标量类型用作动画组件。
///
/// # 参数
/// - `ty`: 待检查的组件类型
///
/// # 返回值
/// 类型不是原始标量时返回 `Ok(())`。
///
/// # 错误
/// 类型为无路径限定、无泛型参数的原始标量时返回 `Err`。
fn reject_primitive_component_type(ty: &Type) -> syn::Result<()> {
    let Type::Path(path) = ty else {
        return Ok(());
    };
    if path.qself.is_some() || path.path.segments.len() != 1 {
        return Ok(());
    }
    let segment = &path.path.segments[0];
    let primitive = matches!(
        segment.ident.to_string().as_str(),
        "bool"
            | "char"
            | "str"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
    );
    if primitive && segment.arguments.is_empty() {
        return Err(syn::Error::new_spanned(
            ty,
            format!(
                "`{}` is a primitive type and cannot be used as an animated component",
                segment.ident
            ),
        ));
    }
    Ok(())
}

/// 解析动画组件绑定为必需的组件访问。
///
/// # 参数
/// - `name`: 参数标识符
/// - `type_role`: `component!(...)` 类型角色宏
///
/// # 返回值
/// 带组件类型与读写访问权限的必需绑定。
///
/// # 错误
/// 角色宏内容不符合组件语法时返回 `Err`。
fn parse_animate_component(name: Ident, type_role: syn::TypeMacro) -> syn::Result<BindingSpec> {
    let parsed = type_role.mac.parse_body::<AnimateComponentRole>()?;
    Ok(BindingSpec {
        name,
        syntax: BindingSyntax::TypeRole(type_role),
        logical_type: LogicalType::Explicit(Box::new(parsed.ty.clone())),
        source: BindingSource::Component(ComponentSource { ty: parsed.ty }),
        access: parsed.access,
        cardinality: BindingCardinality::Required,
        watch_selectors: Vec::new(),
        invalidation: None,
    })
}

/// 解析动画能力参数为内建能力绑定。
///
/// # 参数
/// - `name`: 参数标识符
/// - `type_role`: 能力角色宏
/// - `capability`: 目标内建能力
///
/// # 返回值
/// 必需的 `BindingSpec`；`Commands` 使用命令访问，其余使用读取访问。
///
/// # 错误
/// 角色宏圆括号内非空时返回 `Err`。
fn parse_animate_capability(
    name: Ident,
    type_role: syn::TypeMacro,
    capability: BindingCapability,
) -> syn::Result<BindingSpec> {
    if !type_role.mac.tokens.is_empty() {
        return Err(syn::Error::new_spanned(
            &type_role.mac.tokens,
            format!(
                "`{}!()` does not accept arguments",
                capability_name(capability)
            ),
        ));
    }
    let access = if capability == BindingCapability::Commands {
        BindingAccess::Command
    } else {
        BindingAccess::Read
    };
    Ok(BindingSpec {
        name,
        syntax: BindingSyntax::TypeRole(type_role),
        logical_type: LogicalType::SourceDefined,
        source: BindingSource::Capability(capability),
        access,
        cardinality: BindingCardinality::Required,
        watch_selectors: Vec::new(),
        invalidation: None,
    })
}

/// 返回内建能力对应的宏名。
///
/// # 参数
/// - `capability`: 待命名能力
///
/// # 返回值
/// 小写静态字符串，如 `commands`。
fn capability_name(capability: BindingCapability) -> &'static str {
    match capability {
        BindingCapability::Commands => "commands",
        BindingCapability::Entity => "entity",
        BindingCapability::Paint => "paint",
        BindingCapability::Motion => "motion",
    }
}

/// 解析 `res!(...)` 资源角色为资源绑定。
///
/// # 参数
/// - `name`: 参数标识符
/// - `type_role`: 资源类型角色宏
///
/// # 返回值
/// 包含资源类型、访问权限与基数的 `BindingSpec`。
///
/// # 错误
/// 资源角色语法非法时返回 `Err`。
pub(crate) fn parse_resource_role(
    name: Ident,
    type_role: syn::TypeMacro,
) -> syn::Result<BindingSpec> {
    let parsed = type_role.mac.parse_body::<ResourceRole>()?;
    Ok(resource_binding(
        name,
        BindingSyntax::TypeRole(type_role),
        parsed,
    ))
}

/// 用已解析的资源角色内容组装资源绑定。
///
/// # 参数
/// - `name`: 参数标识符
/// - `syntax`: 保留的原始角色语法
/// - `parsed`: 资源角色的类型、访问与基数
///
/// # 返回值
/// 对应的资源 `BindingSpec`。
fn resource_binding(name: Ident, syntax: BindingSyntax, parsed: ResourceRole) -> BindingSpec {
    BindingSpec {
        name,
        syntax,
        logical_type: LogicalType::Explicit(Box::new(parsed.ty.clone())),
        source: BindingSource::Resource(ResourceSource { ty: parsed.ty }),
        access: parsed.access,
        cardinality: parsed.cardinality,
        watch_selectors: Vec::new(),
        invalidation: None,
    }
}

/// 解析 `query!(...)` 角色为查询绑定。
///
/// # 参数
/// - `name`: 参数标识符
/// - `type_role`: 查询类型角色宏
///
/// # 返回值
/// 基数固定为多值、任何组件项含写访问时整体为写访问的查询绑定。
///
/// # 错误
/// 查询角色内容语法非法时返回 `Err`。
pub(crate) fn parse_query_role(name: Ident, type_role: syn::TypeMacro) -> syn::Result<BindingSpec> {
    let query = type_role.mac.parse_body::<QuerySpec>()?;
    let access = if query.items.iter().any(|item| {
        matches!(
            item,
            QueryItemSpec::Component {
                access: BindingAccess::Write,
                ..
            }
        )
    }) {
        BindingAccess::Write
    } else {
        BindingAccess::Read
    };
    Ok(BindingSpec {
        name,
        syntax: BindingSyntax::TypeRole(type_role),
        logical_type: LogicalType::SourceDefined,
        source: BindingSource::Query(query),
        access,
        cardinality: BindingCardinality::Many,
        watch_selectors: Vec::new(),
        invalidation: None,
    })
}

/// 解析系统命令参数，要求 `commands!()` 不带参数。
///
/// # 参数
/// - `name`: 参数标识符
/// - `type_role`: `commands!()` 角色宏
///
/// # 返回值
/// 使用命令访问的命令能力必需绑定。
///
/// # 错误
/// 角色宏带参数时返回 `Err`。
fn parse_system_commands(name: Ident, type_role: syn::TypeMacro) -> syn::Result<BindingSpec> {
    type_role.mac.parse_body::<EmptyCommandsRole>()?;
    Ok(BindingSpec {
        name,
        syntax: BindingSyntax::TypeRole(type_role),
        logical_type: LogicalType::SourceDefined,
        source: BindingSource::Capability(BindingCapability::Commands),
        access: BindingAccess::Command,
        cardinality: BindingCardinality::Required,
        watch_selectors: Vec::new(),
        invalidation: None,
    })
}

/// 校验绑定角色宏使用圆括号分隔符。
///
/// # 参数
/// - `role`: 待检查的角色宏
///
/// # 返回值
/// 使用圆括号时返回 `Ok(())`。
///
/// # 错误
/// 使用方括号或花括号时返回 `Err`。
fn require_parentheses(role: &Macro) -> syn::Result<()> {
    if matches!(role.delimiter, syn::MacroDelimiter::Paren(_)) {
        return Ok(());
    }
    Err(syn::Error::new(
        role.delimiter.span().open(),
        "binding roles use parentheses, for example `res!(Time)`",
    ))
}

enum ModelRole {
    Declared {
        ty: Type,
        cardinality: BindingCardinality,
    },
    ViewComponentField {
        field: Member,
        cardinality: BindingCardinality,
        watch_selectors: Vec<Ident>,
    },
}

impl Parse for ModelRole {
    /// 解析 `model!` 角色内容为注册模型声明或组件字段投影。
    ///
    /// # 参数
    /// - `input`: 角色宏圆括号内的词法流
    ///
    /// # 返回值
    /// 含类型、基数及可选观察选择器的 `ModelRole`。
    ///
    /// # 错误
    /// 内容为空、`optional mut` 组合不合法、尾部多余或投影语法非法时返回 `Err`。
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            return Err(input.error("`model!` expects a model type or component field projection"));
        }
        if input.peek(keyword::optional) {
            input.parse::<keyword::optional>()?;
            if input.peek(syn::Token![mut]) {
                let mutable = input.parse::<syn::Token![mut]>()?;
                return Err(syn::Error::new(
                    mutable.span,
                    "optional mutable model bindings are not supported",
                ));
            }
            if is_projection(input) {
                return parse_model_projection(input, BindingCardinality::Optional);
            }
            let ty = input.parse::<Type>()?;
            if !input.is_empty() {
                return Err(input.error("`model!` expects exactly one model type"));
            }
            return Ok(Self::Declared {
                ty,
                cardinality: BindingCardinality::Optional,
            });
        }

        if is_projection(input) {
            return parse_model_projection(input, BindingCardinality::Required);
        }

        let ty = input.parse::<Type>()?;
        if !input.is_empty() {
            return Err(input.error("`model!` expects exactly one model type"));
        }
        Ok(Self::Declared {
            ty,
            cardinality: BindingCardinality::Required,
        })
    }
}

/// 判断输入是否以 `标识符.` 形式开始，即组件字段投影。
///
/// # 参数
/// - `input`: 待查看的解析流
///
/// # 返回值
/// 能解析一个标识符且其后紧跟 `.` 时返回 `true`。
fn is_projection(input: ParseStream<'_>) -> bool {
    let projection = input.fork();
    projection.parse::<Ident>().is_ok() && projection.peek(syn::Token![.])
}

/// 解析 `model!(component.field[, watch(...)])` 形式的字段投影。
///
/// # 参数
/// - `input`: 投影角色内容的解析流
/// - `cardinality`: 投影绑定的基数
///
/// # 返回值
/// 包含字段、基数与去重后观察选择器的 `ModelRole::ViewComponentField`。
///
/// # 错误
/// 来源不是 `component`、`watch` 语法非法、选择器为空或重复、或尾部有多余词法单元时返回 `Err`。
fn parse_model_projection(
    input: ParseStream<'_>,
    cardinality: BindingCardinality,
) -> syn::Result<ModelRole> {
    let binding = input.parse::<Ident>()?;
    if binding != "component" {
        return Err(syn::Error::new(
            binding.span(),
            "`model!` field projections use the reserved source `component.field`",
        ));
    }
    input.parse::<syn::Token![.]>()?;
    let field = Member::Named(input.parse::<Ident>()?);
    let mut watch_selectors = Vec::new();
    if input.peek(syn::Token![,]) {
        input.parse::<syn::Token![,]>()?;
        let watch = input.parse::<Ident>()?;
        if watch != "watch" {
            return Err(syn::Error::new(
                watch.span(),
                "model field projections only accept `watch(...)` after the field",
            ));
        }
        let content;
        syn::parenthesized!(content in input);
        let selectors = content.parse_terminated(Ident::parse, syn::Token![,])?;
        if selectors.is_empty() {
            return Err(content.error("`watch(...)` requires at least one getter"));
        }
        for selector in selectors {
            if watch_selectors.iter().any(|current| current == &selector) {
                return Err(syn::Error::new(selector.span(), "duplicate watch selector"));
            }
            watch_selectors.push(selector);
        }
    }
    if !input.is_empty() {
        return Err(input.error("unexpected tokens after model field projection"));
    }
    Ok(ModelRole::ViewComponentField {
        field,
        cardinality,
        watch_selectors,
    })
}

struct EmptyCommandsRole;

impl Parse for EmptyCommandsRole {
    /// 解析空参数 `commands!()` 角色。
    ///
    /// # 参数
    /// - `input`: 角色宏圆括号内的词法流
    ///
    /// # 返回值
    /// 输入为空时返回 `EmptyCommandsRole`。
    ///
    /// # 错误
    /// 输入含任意词法单元时返回 `Err`。
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            Ok(Self)
        } else {
            Err(input.error("`commands!` does not accept arguments; use `commands!()`"))
        }
    }
}

struct ResourceRole {
    ty: Type,
    access: BindingAccess,
    cardinality: BindingCardinality,
}

impl Parse for ResourceRole {
    /// 解析 `res!` 资源角色内容，支持 `optional` 与 `mut`。
    ///
    /// # 参数
    /// - `input`: 角色宏圆括号内的词法流
    ///
    /// # 返回值
    /// 含资源类型、访问权限与基数的 `ResourceRole`。
    ///
    /// # 错误
    /// 内容为空、同时使用 `optional` 与 `mut`、或尾部有多余词法单元时返回 `Err`。
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            return Err(input.error("`res!` expects a resource type"));
        }
        let (access, cardinality) = if input.peek(keyword::optional) {
            input.parse::<keyword::optional>()?;
            if input.peek(syn::Token![mut]) {
                let mutable = input.parse::<syn::Token![mut]>()?;
                return Err(syn::Error::new(
                    mutable.span,
                    "optional mutable resources are not supported; use `res!(optional T)` or `res!(mut T)`",
                ));
            }
            (BindingAccess::Read, BindingCardinality::Optional)
        } else if input.peek(syn::Token![mut]) {
            let mutable = input.parse::<syn::Token![mut]>()?;
            if input.peek(keyword::optional) {
                return Err(syn::Error::new(
                    mutable.span,
                    "optional mutable resources are not supported; use `res!(optional T)` or `res!(mut T)`",
                ));
            }
            (BindingAccess::Write, BindingCardinality::Required)
        } else {
            (BindingAccess::Read, BindingCardinality::Required)
        };
        let ty = input.parse::<Type>()?;
        if !input.is_empty() {
            return Err(input.error("`res!` expects exactly one resource type"));
        }
        Ok(Self {
            ty,
            access,
            cardinality,
        })
    }
}

impl Parse for QuerySpec {
    /// 解析 `query!` 的返回项与 `with`/`without` 过滤条件，并推导迭代驱动项。
    ///
    /// # 参数
    /// - `input`: `query!` 宏圆括号内的词法流
    ///
    /// # 返回值
    /// 含查询项、过滤器及驱动项的 `QuerySpec`。
    ///
    /// # 错误
    /// 没有返回项、超过最大项数或过滤数、`Entity` 重复、过滤器语法非法或重复/冲突、或缺少必需组件项与 `with` 过滤器作为驱动时返回 `Err`。
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut items = Vec::new();
        let mut entity_seen = false;
        while !input.is_empty() && !input.peek(syn::Token![;]) {
            let item = parse_query_item(input)?;
            if items.len() == MAX_QUERY_ARITY {
                return Err(syn::Error::new(
                    query_item_span(&item),
                    format!("`query!` supports at most {MAX_QUERY_ARITY} returned items"),
                ));
            }
            if let QueryItemSpec::Entity(entity) = &item {
                if entity_seen {
                    return Err(syn::Error::new(
                        entity.span(),
                        "`Entity` may appear at most once in a query",
                    ));
                }
                entity_seen = true;
            }
            items.push(item);

            if input.is_empty() || input.peek(syn::Token![;]) {
                break;
            }
            input.parse::<syn::Token![,]>()?;
        }

        if items.is_empty() {
            return Err(input.error("`query!` requires at least one returned item"));
        }

        let mut filters = Vec::new();
        if input.peek(syn::Token![;]) {
            input.parse::<syn::Token![;]>()?;
        }
        while !input.is_empty() {
            let (kind, keyword_span) = if input.peek(keyword::with) {
                let keyword = input.parse::<keyword::with>()?;
                (QueryFilterKind::With, keyword.span)
            } else if input.peek(keyword::without) {
                let keyword = input.parse::<keyword::without>()?;
                (QueryFilterKind::Without, keyword.span)
            } else {
                return Err(syn::Error::new(
                    input.span(),
                    "unknown query filter; expected `with T;` or `without T;`",
                ));
            };
            let ty = input.parse::<Type>().map_err(|error| {
                syn::Error::new(
                    error.span(),
                    "query filters require a component type after `with` or `without`",
                )
            })?;
            if filters.len() == MAX_QUERY_ARITY {
                return Err(syn::Error::new(
                    keyword_span,
                    format!("`query!` supports at most {MAX_QUERY_ARITY} filters"),
                ));
            }
            reject_duplicate_filter(&filters, kind, &ty)?;
            filters.push(QueryFilterSpec { kind, ty });
            if !input.peek(syn::Token![;]) {
                return Err(input.error("query filters must end with `;`"));
            }
            input.parse::<syn::Token![;]>()?;
        }

        let driver = items
            .iter()
            .enumerate()
            .find_map(|(index, item)| match item {
                QueryItemSpec::Component {
                    cardinality: BindingCardinality::Required,
                    ..
                } => Some(QueryDriver::Item(index)),
                _ => None,
            })
            .or_else(|| {
                filters
                    .iter()
                    .enumerate()
                    .find_map(|(index, filter)| {
                        (filter.kind == QueryFilterKind::With)
                            .then_some(QueryDriver::WithFilter(index))
                    })
            })
            .ok_or_else(|| {
                syn::Error::new(
                    query_items_span(&items),
                    "`query!` needs a required component item or `with` filter to drive iteration; `Entity`, optional items, and `without` filters cannot drive a query",
                )
            })?;
        Ok(Self {
            items,
            filters,
            driver,
        })
    }
}

/// 解析单个查询返回项，识别 `Entity` 与组件项及其访问权限和基数。
///
/// # 参数
/// - `input`: 查询项位置的解析流
///
/// # 返回值
/// `Entity` 查询项或带类型、访问权限与基数的组件项。
///
/// # 错误
/// 同时使用 `optional` 与 `mut`、`Entity` 被标记为 `mut`/`optional`、或类型语法非法时返回 `Err`。
fn parse_query_item(input: ParseStream<'_>) -> syn::Result<QueryItemSpec> {
    let (access, cardinality) = if input.peek(keyword::optional) {
        input.parse::<keyword::optional>()?;
        if input.peek(syn::Token![mut]) {
            let mutable = input.parse::<syn::Token![mut]>()?;
            return Err(syn::Error::new(
                mutable.span,
                "optional mutable query items are not supported; use `optional T` or `mut T`",
            ));
        }
        (BindingAccess::Read, BindingCardinality::Optional)
    } else if input.peek(syn::Token![mut]) {
        let mutable = input.parse::<syn::Token![mut]>()?;
        if input.peek(keyword::optional) {
            return Err(syn::Error::new(
                mutable.span,
                "optional mutable query items are not supported; use `optional T` or `mut T`",
            ));
        }
        (BindingAccess::Write, BindingCardinality::Required)
    } else {
        (BindingAccess::Read, BindingCardinality::Required)
    };
    let ty = input.parse::<Type>()?;
    if let Some(entity) = entity_ident(&ty) {
        if access != BindingAccess::Read || cardinality != BindingCardinality::Required {
            return Err(syn::Error::new_spanned(
                ty,
                "`Entity` cannot be `mut` or `optional` in a query",
            ));
        }
        Ok(QueryItemSpec::Entity(entity.clone()))
    } else {
        Ok(QueryItemSpec::Component {
            ty: Box::new(ty),
            access,
            cardinality,
        })
    }
}

/// 若类型是无限定、无泛型参数的 `Entity` 路径则返回其标识符。
///
/// # 参数
/// - `ty`: 待识别的类型
///
/// # 返回值
/// 匹配 `Entity` 时返回 `Some`，否则返回 `None`。
fn entity_ident(ty: &Type) -> Option<&Ident> {
    let Type::Path(path) = ty else {
        return None;
    };
    if path.qself.is_some() || path.path.leading_colon.is_some() || path.path.segments.len() != 1 {
        return None;
    }
    let segment = path.path.segments.first()?;
    matches!(segment.arguments, syn::PathArguments::None)
        .then_some(&segment.ident)
        .filter(|ident| *ident == "Entity")
}

/// 拒绝查询中重复或同时 `with`/`without` 同一组件的过滤条件。
///
/// # 参数
/// - `filters`: 已解析的过滤器列表
/// - `kind`: 新过滤器的种类
/// - `ty`: 新过滤器的组件类型
///
/// # 返回值
/// 未发现相同组件类型的已有过滤器时返回 `Ok(())`。
///
/// # 错误
/// 存在重复同类过滤器或同一组件同时出现在 `with` 与 `without` 中时返回 `Err`。
fn reject_duplicate_filter(
    filters: &[QueryFilterSpec],
    kind: QueryFilterKind,
    ty: &Type,
) -> syn::Result<()> {
    let key = ty.to_token_stream().to_string();
    let Some(previous) = filters
        .iter()
        .find(|filter| filter.ty.to_token_stream().to_string() == key)
    else {
        return Ok(());
    };

    let message = if previous.kind == kind {
        let keyword = match kind {
            QueryFilterKind::With => "with",
            QueryFilterKind::Without => "without",
        };
        format!("duplicate `{keyword}` filter for `{key}`")
    } else {
        format!("query component `{key}` cannot appear in both `with` and `without` filters")
    };
    Err(syn::Error::new_spanned(ty, message))
}

/// 返回查询项在源码中的诊断位置。
///
/// # 参数
/// - `item`: 查询项
///
/// # 返回值
/// `Entity` 标识符或组件类型的位置。
fn query_item_span(item: &QueryItemSpec) -> Span {
    match item {
        QueryItemSpec::Entity(entity) => entity.span(),
        QueryItemSpec::Component { ty, .. } => ty.span(),
    }
}

/// 返回首个查询项的位置；列表为空时回退到调用点位置。
///
/// # 参数
/// - `items`: 查询项切片
///
/// # 返回值
/// 首个查询项的 `Span` 或 `Span::call_site()`。
fn query_items_span(items: &[QueryItemSpec]) -> Span {
    items
        .first()
        .map(query_item_span)
        .unwrap_or_else(Span::call_site)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把参数列表源码包装成 `fn system(...)` 并解析为函数形参列表。
    ///
    /// # 参数
    /// - `source`: 逗号分隔的参数源码
    ///
    /// # 返回值
    /// 解析得到的标点分隔 `FnArg` 列表。
    ///
    /// # Panic
    /// 生成的函数签名不是合法 Rust 语法时 panic。
    fn parameters(source: &str) -> Punctuated<FnArg, syn::Token![,]> {
        syn::parse_str::<syn::ItemFn>(&format!("fn system({source}) {{}}"))
            .unwrap_or_else(|error| panic!("invalid test parameters `{source}`: {error}"))
            .sig
            .inputs
    }

    /// 解析单个参数源码并返回首个 `FnArg`。
    ///
    /// # 参数
    /// - `source`: 单个参数的源码
    ///
    /// # 返回值
    /// 解析出的第一个参数。
    ///
    /// # Panic
    /// 参数源码非法时 panic。
    fn parameter(source: &str) -> FnArg {
        parameters(source).into_iter().next().unwrap()
    }

    /// 用 `#[system]` 参数解析器解析单个参数源码。
    ///
    /// # 参数
    /// - `source`: 单个参数源码
    ///
    /// # 返回值
    /// 解析得到的 `BindingSpec`。
    ///
    /// # Panic
    /// 参数源码解析失败时 panic。
    fn parse(source: &str) -> BindingSpec {
        BindingSpec::parse_system_parameter(&parameter(source))
            .unwrap_or_else(|error| panic!("failed to parse `{source}`: {error}"))
    }

    /// 用 `#[animate]` 参数解析器解析完整参数列表源码。
    ///
    /// # 参数
    /// - `source`: 逗号分隔的参数列表源码
    ///
    /// # 返回值
    /// 归一化后的绑定列表。
    ///
    /// # Panic
    /// 解析失败时 panic。
    fn animate(source: &str) -> Vec<BindingSpec> {
        BindingSpec::parse_animate_parameters(&parameters(source))
            .unwrap_or_else(|error| panic!("failed to parse animate bindings `{source}`: {error}"))
    }

    /// 解析动画参数并返回其失败诊断文本。
    ///
    /// # 参数
    /// - `source`: 参数列表源码
    ///
    /// # 返回值
    /// 解析错误格式化后的字符串。
    ///
    /// # Panic
    /// 解析意外成功时 panic。
    fn animate_error(source: &str) -> String {
        match BindingSpec::parse_animate_parameters(&parameters(source)) {
            Ok(_) => panic!("expected animate bindings `{source}` to fail"),
            Err(error) => error.to_string(),
        }
    }

    /// 解析系统参数并返回其 `syn::Error`。
    ///
    /// # 参数
    /// - `source`: 单个参数源码
    ///
    /// # 返回值
    /// 解析失败产生的错误。
    ///
    /// # Panic
    /// 解析意外成功时 panic。
    fn diagnostic(source: &str) -> syn::Error {
        match BindingSpec::parse_system_parameter(&parameter(source)) {
            Ok(_) => panic!("expected `{source}` to fail"),
            Err(error) => error,
        }
    }

    /// 解析系统参数并返回其失败诊断文本。
    ///
    /// # 参数
    /// - `source`: 单个参数源码
    ///
    /// # 返回值
    /// 错误格式化后的字符串。
    ///
    /// # Panic
    /// 解析意外成功时 panic。
    fn error(source: &str) -> String {
        diagnostic(source).to_string()
    }

    /// 将实现了 `ToTokens` 的值序列化为去空白 Token 文本。
    ///
    /// # 类型参数
    /// - `T`: 可转换为词法流的值类型
    ///
    /// # 参数
    /// - `value`: 待序列化的值
    ///
    /// # 返回值
    /// `value` 的 `TokenStream` 字符串表示。
    fn tokens<T: ToTokens>(value: &T) -> String {
        value.to_token_stream().to_string()
    }

    /// 返回该绑定语法在源码中的词法文本表示。
    ///
    /// # 参数
    /// - `syntax`: 类型角色或表达式角色语法
    ///
    /// # 返回值
    /// 原始宏语法序列化后的字符串。
    fn syntax_tokens(syntax: &BindingSyntax) -> String {
        match syntax {
            BindingSyntax::TypeRole(role) => tokens(role),
            BindingSyntax::ExprRole(role) => tokens(role),
        }
    }

    /// 将源码解析为表达式并交给 Compose 资源表达式解析器处理。
    ///
    /// # 参数
    /// - `source`: 单个表达式源码
    ///
    /// # 返回值
    /// 表达式解析或角色解析产生的 `Result`。
    ///
    /// # Panic
    /// 源码解析出的不是宏表达式时 panic。
    fn compose_resource(source: &str) -> syn::Result<Option<ComposeResourceExpression>> {
        let syn::Expr::Macro(expression) = syn::parse_str::<syn::Expr>(source)? else {
            panic!("expected resource role expression");
        };
        BindingSpec::parse_compose_resource_expression(expression)
    }

    /// 断言带类型的 Compose 资源表达式与参数资源角色生成相同的类型、访问权限和基数 IR。
    #[test]
    fn compose_resource_expressions_share_parameter_resource_ir() {
        for role in ["res!(Time)", "res!(optional Time)", "res!(mut Time)"] {
            let parameter = parse(&format!("value: {role}"));
            let Some(ComposeResourceExpression::Resource(expression)) =
                compose_resource(role).unwrap()
            else {
                panic!("expected typed Compose resource");
            };
            let (BindingSource::Resource(parameter_source), BindingSource::Resource(source)) =
                (&parameter.source, &expression.source)
            else {
                panic!("expected common resource sources");
            };
            assert_eq!(tokens(&parameter_source.ty), tokens(&source.ty));
            assert_eq!(parameter.access, expression.access);
            assert_eq!(parameter.cardinality, expression.cardinality);
            assert!(matches!(&expression.syntax, BindingSyntax::ExprRole(_)));
            assert_eq!(syntax_tokens(&expression.syntax), role.replace('!', " ! "));
            assert!(matches!(
                &expression.logical_type,
                LogicalType::Explicit(ty) if tokens(ty) == "Time"
            ));
        }
    }

    /// 断言空 `res!()` 被视为 Compose 资源网关，并仍会被参数角色解析器拒绝。
    #[test]
    fn empty_compose_resource_is_a_gateway_not_a_parameter_role() {
        let Some(ComposeResourceExpression::Gateway(expression)) =
            compose_resource("res!()").unwrap()
        else {
            panic!("expected empty Compose resource gateway");
        };
        assert_eq!(tokens(&expression), "res ! ()");
        assert!(error("value: res!()").contains("expects a resource type"));
    }

    /// 断言 Compose 资源表达式校验复用既有资源语法，并对非法分隔符与外来路径错误保持一致。
    #[test]
    fn compose_resource_expression_validation_uses_existing_resource_grammar() {
        for role in [
            "res!(optional mut Time)",
            "res!(mut optional Time)",
            "res!(Time, Other)",
        ] {
            let expression_error = match compose_resource(role) {
                Err(error) => error.to_string(),
                Ok(_) => panic!("expected malformed Compose resource to fail"),
            };
            assert_eq!(expression_error, error(&format!("value: {role}")));
        }
        assert!(compose_resource("res![Time]").is_err());
        assert!(compose_resource("res!{}").is_err());
        assert!(compose_resource("foreign::res!(Time)").unwrap().is_none());
    }

    /// 断言所有 `#[system]` 角色都能解析到共享绑定 IR，并保留各自的访问权限与基数。
    #[test]
    fn parses_all_system_roles_into_shared_ir() {
        let model = parse("game: model!(GameModel)");
        assert_eq!(model.name, "game");
        assert!(matches!(
            &model.source,
            BindingSource::Model(ModelSource::Registered { ty }) if tokens(ty) == "GameModel"
        ));
        assert!(matches!(
            model.logical_type,
            LogicalType::Explicit(ref ty) if tokens(ty) == "GameModel"
        ));
        assert_eq!(model.access, BindingAccess::Read);
        assert_eq!(model.cardinality, BindingCardinality::Required);
        assert_eq!(syntax_tokens(&model.syntax), "model ! (GameModel)");
        assert!(model.watch_selectors.is_empty());
        assert_eq!(model.invalidation, None);

        let read = parse("time: res!(Time)");
        assert!(matches!(
            &read.source,
            BindingSource::Resource(ResourceSource { ty }) if tokens(ty) == "Time"
        ));
        assert_eq!(read.access, BindingAccess::Read);
        assert_eq!(read.cardinality, BindingCardinality::Required);

        let write = parse("settings: res!(mut Settings)");
        assert_eq!(write.access, BindingAccess::Write);
        assert_eq!(write.cardinality, BindingCardinality::Required);

        let optional = parse("metrics: res!(optional Metrics)");
        assert_eq!(optional.access, BindingAccess::Read);
        assert_eq!(optional.cardinality, BindingCardinality::Optional);

        let commands = parse("commands: commands!()");
        assert!(matches!(
            commands.source,
            BindingSource::Capability(BindingCapability::Commands)
        ));
        assert!(matches!(commands.logical_type, LogicalType::SourceDefined));
        assert_eq!(commands.access, BindingAccess::Command);
    }

    /// 断言所有 `#[animate]` 角色都能解析到共享绑定 IR，且组件访问权限按 `mut` 区分。
    #[test]
    fn parses_all_animate_roles_into_shared_ir() {
        let bindings = animate(
            "game: model!(Game), entity: entity!(), value: motion!(), style: component!(mut Style), marker: component!(Marker), commands: commands!()",
        );
        assert!(matches!(
            bindings[0].source,
            BindingSource::Model(ModelSource::Registered { .. })
        ));
        assert!(matches!(
            bindings[1].source,
            BindingSource::Capability(BindingCapability::Entity)
        ));
        assert!(matches!(
            bindings[2].source,
            BindingSource::Capability(BindingCapability::Motion)
        ));
        assert!(matches!(bindings[3].source, BindingSource::Component(_)));
        assert_eq!(bindings[3].access, BindingAccess::Write);
        assert!(matches!(bindings[4].source, BindingSource::Component(_)));
        assert_eq!(bindings[4].access, BindingAccess::Read);
        assert!(matches!(
            bindings[5].source,
            BindingSource::Capability(BindingCapability::Commands)
        ));
    }

    /// 断言 `#[animate]` 会拒绝重复的能力参数、重复组件以及不支持或不完整的绑定。
    #[test]
    fn animate_roles_reject_ambiguous_or_unsupported_access() {
        assert!(
            animate_error("first: motion!(), second: motion!()")
                .contains("at most one `motion!()`")
        );
        assert!(
            animate_error("first: component!(Style), second: component!(Style)")
                .contains("can only be bound once")
        );
        assert!(
            animate_error("style: component!(optional Style)")
                .contains("component bindings are required")
        );
        assert!(animate_error("game: model!(optional Game)").contains("use `model!(T)`"));
        assert!(animate_error("time: res!(Time)").contains("not available in `#[animate]`"));
    }

    /// 断言 Model 投影会分别保留组件字段来源、观察选择器与脏标记策略。
    #[test]
    fn model_ir_preserves_projection_watches_and_invalidation_separately() {
        let ty =
            syn::parse_str::<Type>("model!(component.game, watch(positions, selection))").unwrap();
        let Type::Macro(type_role) = ty else {
            panic!("expected role macro");
        };
        let mut binding =
            parse_model_binding(Ident::new("game", Span::call_site()), type_role).unwrap();
        binding.invalidation = Some(BindingInvalidation::Layout);

        assert!(matches!(binding.logical_type, LogicalType::SourceDefined));
        assert!(matches!(
            &binding.source,
            BindingSource::Model(ModelSource::ViewComponentField {
                field: Member::Named(field),
            }) if field == "game"
        ));
        assert_eq!(
            binding
                .watch_selectors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["positions", "selection"]
        );
        assert_eq!(binding.invalidation, Some(BindingInvalidation::Layout));
    }

    /// 断言 `query!` 能解析必需的 `Entity`、组件项、可选/可写项及过滤条件，并选出首个驱动项。
    #[test]
    fn parses_query_items_filters_and_driver() {
        let binding = parse(
            "bars: query!(Entity, Transform, mut BouncingBar, optional Velocity; with Active; without Hidden;)",
        );
        assert_eq!(binding.access, BindingAccess::Write);
        assert_eq!(binding.cardinality, BindingCardinality::Many);
        let BindingSource::Query(query) = binding.source else {
            panic!("expected query source");
        };
        assert_eq!(query.items.len(), 4);
        assert_eq!(query.filters.len(), 2);
        assert_eq!(query.driver, QueryDriver::Item(1));
        assert!(matches!(query.items[0], QueryItemSpec::Entity(_)));
        assert!(matches!(
            &query.items[1],
            QueryItemSpec::Component {
                ty,
                access: BindingAccess::Read,
                cardinality: BindingCardinality::Required,
            } if tokens(ty) == "Transform"
        ));
        assert!(matches!(
            &query.items[2],
            QueryItemSpec::Component {
                ty,
                access: BindingAccess::Write,
                cardinality: BindingCardinality::Required,
            } if tokens(ty) == "BouncingBar"
        ));
        assert!(matches!(
            &query.items[3],
            QueryItemSpec::Component {
                ty,
                access: BindingAccess::Read,
                cardinality: BindingCardinality::Optional,
            } if tokens(ty) == "Velocity"
        ));
        assert_eq!(query.filters[0].kind, QueryFilterKind::With);
        assert_eq!(tokens(&query.filters[0].ty), "Active");
        assert_eq!(query.filters[1].kind, QueryFilterKind::Without);
        assert_eq!(tokens(&query.filters[1].ty), "Hidden");
    }

    /// 断言仅带 `Entity`、可选项与 `with` 过滤器的查询由该 `with` 过滤器驱动迭代。
    #[test]
    fn with_filter_can_drive_entity_and_optional_items() {
        let binding = parse("rows: query!(Entity, optional Label; with Active;)");
        let BindingSource::Query(query) = binding.source else {
            panic!("expected query source");
        };
        assert_eq!(query.driver, QueryDriver::WithFilter(0));
        assert_eq!(query.items.len(), 2);
    }

    /// 断言只有一个返回项的查询也保留正确的项类型、访问权限与基数。
    #[test]
    fn preserves_a_single_query_item() {
        let binding = parse("positions: query!(Position)");
        let BindingSource::Query(query) = binding.source else {
            panic!("expected query source");
        };
        assert_eq!(query.items.len(), 1);
        assert!(matches!(
            &query.items[0],
            QueryItemSpec::Component {
                ty,
                access: BindingAccess::Read,
                cardinality: BindingCardinality::Required,
            } if tokens(ty) == "Position"
        ));
    }

    /// 断言缺少必需组件项或 `with` 过滤器的查询会返回驱动项错误。
    #[test]
    fn rejects_query_without_positive_driver() {
        let message = error("rows: query!(optional Label)");
        assert!(message.contains("needs a required component item or `with` filter"));
    }

    /// 断言重复的同类过滤器与同一组件同时出现在 `with`/`without` 中都会被拒绝。
    #[test]
    fn rejects_duplicate_and_conflicting_filters() {
        let duplicate = error("rows: query!(Entity; with Active; with Active;)");
        assert!(duplicate.contains("duplicate `with` filter for `Active`"));

        let conflict = error("rows: query!(Entity; with Active; without Active;)");
        assert!(conflict.contains("cannot appear in both `with` and `without`"));
    }

    /// 断言 `optional` 与 `mut` 组合在资源、查询和参数模式中都会被拒绝。
    #[test]
    fn rejects_optional_mut_access() {
        let resource = error("value: res!(optional mut Value)");
        assert!(resource.contains("optional mutable resources are not supported"));
        let reverse_resource = error("value: res!(mut optional Value)");
        assert!(reverse_resource.contains("optional mutable resources are not supported"));

        let query = error("rows: query!(optional mut Value; with Active;)");
        assert!(query.contains("optional mutable query items are not supported"));
        let reverse_query = error("rows: query!(mut optional Value; with Active;)");
        assert!(reverse_query.contains("optional mutable query items are not supported"));

        let pattern = error("mut value: res!(mut Value)");
        assert!(pattern.contains("binding parameters must use a plain identifier"));
    }

    /// 断言查询项数或过滤条件数超过 8 个时返回基数上限错误。
    #[test]
    fn rejects_query_item_and_filter_arity_above_eight() {
        let items = error("rows: query!(A, B, C, D, E, F, G, H, I)");
        assert!(items.contains("supports at most 8 returned items"));

        let filters = error(
            "rows: query!(Entity; with A; with B; with C; with D; with E; with F; with G; with H; with I;)",
        );
        assert!(filters.contains("supports at most 8 filters"));
    }

    /// 断言空查询与重复 `Entity` 查询项会被拒绝。
    #[test]
    fn rejects_empty_or_duplicate_entity_query_items() {
        assert!(error("rows: query!()").contains("requires at least one returned item"));
        assert!(
            error("rows: query!(Entity, Entity; with Active;)").contains("may appear at most once")
        );
    }

    /// 断言未知角色、当前上下文不可用角色、带路径限定角色及被普通类型包装的角色都会被拒绝。
    #[test]
    fn rejects_unknown_or_context_invalid_roles() {
        let unknown = error("value: mystery!(Value)");
        assert!(unknown.contains("unknown binding role `mystery!` in `#[system]`"));

        let context = error("value: component!(Value)");
        assert!(context.contains("binding role `component!` is not available in `#[system]`"));

        let qualified = error("value: crate::res!(Value)");
        assert!(qualified.contains("unknown binding role `crate :: res!` in `#[system]`"));

        let wrapped = error("value: Option<model!(Value)>");
        assert!(wrapped.contains("system parameters must use"));
    }

    /// 断言嵌套的 `Option` 模型类型保持原始编写形态，不会被归一化。
    #[test]
    fn preserves_nested_authored_types_without_normalizing_option() {
        let binding = parse("game: model!(Option<Option<GameModel>>)");
        assert_eq!(
            syntax_tokens(&binding.syntax),
            "model ! (Option < Option < GameModel >>)"
        );
        assert!(matches!(
            binding.logical_type,
            LogicalType::Explicit(ref ty) if tokens(ty) == "Option < Option < GameModel > >"
        ));
    }

    /// 断言 `commands!` 拒绝参数且绑定角色必须使用圆括号分隔符。
    #[test]
    fn commands_rejects_arguments_and_roles_require_parentheses() {
        let arguments = error("commands: commands!(World)");
        assert!(arguments.contains("does not accept arguments"));

        let delimiters = error("time: res![Time]");
        assert!(delimiters.contains("binding roles use parentheses"));
    }

    /// 断言系统参数集合限制资源/查询参数总数与命令绑定唯一性，并保留模型参数。
    #[test]
    fn system_parameter_set_enforces_runtime_tuple_boundaries() {
        let too_many = parameters(
            "a: res!(A), b: res!(B), c: res!(C), d: res!(D), e: res!(E), f: res!(F), g: res!(G), h: res!(H), i: res!(I)",
        );
        let error = match BindingSpec::parse_system_parameters(&too_many) {
            Ok(_) => panic!("expected system fetch arity to fail"),
            Err(error) => error,
        };
        assert!(
            error
                .to_string()
                .contains("at most 8 resource/query parameters")
        );

        let duplicate_commands = parameters("a: commands!(), b: commands!()");
        let error = match BindingSpec::parse_system_parameters(&duplicate_commands) {
            Ok(_) => panic!("expected duplicate commands binding to fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("at most one `commands!()`"));

        let valid = parameters(
            "game: model!(Game), a: res!(A), b: res!(B), c: res!(C), d: res!(D), e: res!(E), f: res!(F), g: res!(G), h: query!(H), commands: commands!()",
        );
        assert_eq!(
            BindingSpec::parse_system_parameters(&valid).unwrap().len(),
            10
        );
    }

    /// 断言诊断位置指向触发错误的解析器词法单元；无源码位置时仍保留编译错误输出。
    #[test]
    fn diagnostics_point_at_the_offending_parser_token() {
        let cases = [
            ("value: mystery!(Value)", "mystery"),
            ("value: res!(optional mut Value)", "mut"),
            ("rows: query!(Entity; with Active; with Active;)", "Active"),
            ("rows: query!(A, B, C, D, E, F, G, H, I)", "I"),
        ];
        for (source, expected) in cases {
            let error = diagnostic(source);
            if let Some(actual) = error.span().source_text() {
                assert_eq!(actual, expected, "wrong diagnostic span for `{source}`");
            } else {
                // proc-macro2 除非启用可选的 span-locations 特性，否则会省略源码位置。
                // 生成的诊断仍必须保留解析器选定的 Span。
                assert!(
                    error
                        .to_compile_error()
                        .into_iter()
                        .all(|token| token.span().source_text().is_none())
                );
            }
        }
    }
}
