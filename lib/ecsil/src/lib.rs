//! Shared `syn` frontend and normalized intermediate language
//! for `ecsui-macros` (AOT Rust code generation) and `mircc` (bytecode compilation).
//!
//! Deliberately depends only on `proc_macro2`, `syn`, `quote`, and
//! `ecsui-schema` — never on `proc_macro` — so compilers, linters, and build
//! tools can invoke the exact same parser outside procedural macros.

pub mod anim;
pub mod attr;
pub mod compose;
pub mod layout;
pub mod model;
pub mod module;
pub mod style;
pub mod visit_id;
