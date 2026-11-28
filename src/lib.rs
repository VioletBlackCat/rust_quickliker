//! 简易连点器 —— 库入口。
//!
//! - 界面在 `main.rs`（winit 事件循环）+ [`app`]（egui 控件）
//! - 渲染在 [`render`]（纯 CPU 光栅化）
//! - 连点注入在 [`win::input`]
//! - 独立技术验证在 `examples/spike.rs`

pub mod app;
pub mod config;
pub mod render;
pub mod shared;
pub mod tray;
pub mod win;
pub mod worker;

/// 让集成测试也能用 egui（测试 crate 拿不到普通依赖）。
pub use egui;
