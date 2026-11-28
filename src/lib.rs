//! 简易连点器 —— 库入口。
//!
//! - 界面在 `main.rs`
//! - 连点注入在 [`win::input`]
//! - 独立技术验证在 `examples/spike.rs`

pub mod app;
pub mod config;
pub mod shared;
pub mod tray;
pub mod win;
pub mod worker;
