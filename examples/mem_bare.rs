//! 内存对照实验：最小 eframe 窗口。
//!
//! - `NO_SYSFONT=1` 关掉系统字体回退（eframe 默认开，会构建 fontique 字体集合）
//! - `LABEL=ascii|cn` 控制是否用中文触发缺字回退
//!
//! 用法：
//! ```text
//! $env:NO_SYSFONT=1; cargo run --release --example mem_bare
//! ```

use eframe::egui;

struct App {
    label: &'static str,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.label(self.label);
    }
}

fn main() -> eframe::Result {
    let no_sys = std::env::var("NO_SYSFONT").is_ok();
    let label = if std::env::var("LABEL").as_deref() == Ok("cn") {
        "连点器 开始 停止 间隔"
    } else {
        "hello clicker"
    };
    println!("NO_SYSFONT={no_sys} LABEL={label}");

    let renderer = if std::env::var("CLICKER_BACKEND").as_deref() == Ok("wgpu") {
        eframe::Renderer::Wgpu
    } else {
        eframe::Renderer::Glow
    };
    println!("renderer={renderer:?}");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("mem_bare")
            .with_inner_size([360.0, 200.0]),
        system_font_fallback: !no_sys,
        renderer,
        ..Default::default()
    };
    eframe::run_native(
        "mem_bare",
        options,
        Box::new(move |_cc| Ok(Box::new(App { label }))),
    )
}
