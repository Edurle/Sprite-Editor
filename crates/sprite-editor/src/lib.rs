//! The sprite editor's application code; `main.rs` only starts it.

pub mod app;
pub mod args;
pub mod canvas;
pub mod i18n;
pub mod keys;
pub mod pack;
pub mod parts;
pub mod panels;
pub mod settings;
pub mod studio;
#[cfg(target_os = "linux")]
pub mod shot;
pub mod slice;
