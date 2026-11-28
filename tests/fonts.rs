//! 探针：验证某个系统字体文件能否被 egui 解析出中文字形。
//! 只在本机跑，用来决定 `app.rs` 里优先加载哪个字体。
//! 走 `eframe::egui` 复用已有依赖，不额外引 crate。

use std::sync::Arc;

use clicker::egui::{self, FontFamily};

fn glyphs_ok(path: &str) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        eprintln!("{path}: 读不到");
        return false;
    };
    let ctx = egui::Context::default();
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("probe".to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, "probe".to_owned());
    ctx.set_fonts(fonts);
    let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
    out.textures_delta.clear(); // 不上传纹理，直接丢掉
    let font_id = egui::FontId::proportional(14.0);
    let ok = ctx.fonts_mut(|f| f.has_glyphs(&font_id, "连点器 开始 停止 间隔"));
    eprintln!("{path}: {ok}");
    ok
}

#[test]
fn msyh_ttc() {
    assert!(glyphs_ok(r"C:\Windows\Fonts\msyh.ttc"));
}

#[test]
fn simhei_ttf() {
    assert!(glyphs_ok(r"C:\Windows\Fonts\simhei.ttf"));
}
