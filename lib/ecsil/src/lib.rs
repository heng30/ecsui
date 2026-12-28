//! `ecsui-macros`（AOT Rust 代码生成）与 `mircc`（字节码编译）共用的
//! `syn` 前端与归一化中间语言。
//!
//! 刻意只依赖 `proc_macro2`、`syn`、`quote` 和 `ecsui-schema`，绝不依赖
//! `proc_macro`，以便编译器、linter 与构建工具能在过程宏之外
//! 调用完全相同的解析器。

pub mod anim;
pub mod attr;
pub mod compose;
pub mod layout;
pub mod model;
pub mod module;
pub mod style;
pub mod visit_id;
