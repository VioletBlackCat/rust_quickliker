//! egui 界面。
//!
//! eframe 0.37 的 `App` 分两段：`logic()` 每帧先跑（可以做窗口动作、改状态），
//! `ui()` 再画。窗口隐藏时只跑 `logic()`，所以"从托盘呼出"能立刻生效。

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::config::{ButtonKind, Config};
use crate::shared::{Shared, key_name};
use crate::tray::TrayNotifier;

const COLOR_RUN: egui::Color32 = egui::Color32::from_rgb(46, 204, 113);
const COLOR_STOP: egui::Color32 = egui::Color32::from_rgb(130, 138, 148);
const COLOR_WARN: egui::Color32 = egui::Color32::from_rgb(255, 138, 101);

pub struct App {
    shared: Arc<Shared>,
    cfg: Config,
    tray: Option<TrayNotifier>,
    exiting: bool,
    min_latched: bool,
    last_running: bool,
    last_topmost: bool,
    last_count: u64,
    last_sample: Instant,
    cps: f32,
    error: Option<String>,
    dirty: bool,
    last_save: Instant,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        shared: Arc<Shared>,
        cfg: Config,
        tray: Option<TrayNotifier>,
    ) -> Self {
        install_cjk_font(&cc.egui_ctx);
        cfg.apply(&shared);
        Self {
            shared,
            last_topmost: cfg.always_on_top,
            cfg,
            tray,
            exiting: false,
            min_latched: false,
            last_running: false,
            last_count: 0,
            last_sample: Instant::now(),
            cps: 0.0,
            error: None,
            dirty: false,
            last_save: Instant::now(),
        }
    }

    fn on_change(&mut self) {
        self.cfg.interval_ms = self.cfg.interval_ms.clamp(0.2, 3_600_000.0);
        self.cfg.press_ms = self.cfg.press_ms.clamp(0.0, 3_600_000.0);
        self.cfg.stop_on_move_px = self.cfg.stop_on_move_px.clamp(1, 20_000);
        self.cfg.apply(&self.shared);
        self.dirty = true;
    }

    fn start(&mut self) {
        self.error = None;
        self.last_count = 0;
        self.last_sample = Instant::now();
        self.cps = 0.0;
        self.cfg.apply(&self.shared);
        self.shared.count.store(0, Ordering::Relaxed);
        self.shared.running.store(true, Ordering::Release);
        if let Some(tray) = self.tray {
            tray.state_changed();
        }
    }

    fn stop(&mut self) {
        self.shared.running.store(false, Ordering::Release);
        self.cps = 0.0;
        if let Some(tray) = self.tray {
            tray.state_changed();
        }
    }

    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        self.shared.window_visible.store(false, Ordering::Relaxed);
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let running = self.shared.running.load(Ordering::Relaxed);
        let count = self.shared.count.load(Ordering::Relaxed);
        // 显示"真正注册成功"的键，而不是配置里写的（可能被别的软件占用后退让过）
        let toggle_key = key_name(self.shared.hotkey_toggle_vk.load(Ordering::Relaxed));
        let stop_key = key_name(self.shared.hotkey_stop_vk.load(Ordering::Relaxed));

        // —— 顶栏：状态 + 热键提示
        ui.horizontal(|ui| {
            let (color, text) = if running {
                (COLOR_RUN, "运行中")
            } else {
                (COLOR_STOP, "已停止")
            };
            ui.colored_label(color, "●");
            ui.label(egui::RichText::new(text).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak(format!("{toggle_key} 启停 · {stop_key} 停止"));
            });
        });

        // —— 大数字：CPS + 累计
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("{:>5.1}", self.cps))
                    .size(28.0)
                    .strong()
                    .monospace(),
            );
            ui.weak("CPS");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak("次");
                ui.label(egui::RichText::new(count.to_string()).size(18.0).monospace());
            });
        });

        ui.separator();

        // —— 参数
        egui::Grid::new("settings")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label("间隔");
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.cfg.interval_ms)
                                .range(0.2..=60_000.0)
                                .speed(0.5)
                                .suffix(" ms"),
                        )
                        .changed()
                    {
                        self.on_change();
                    }
                    let cps = 1000.0 / self.cfg.interval_ms.max(0.2);
                    ui.weak(format!("≈ {cps:.0} CPS"));
                });
                ui.end_row();

                ui.label("按键");
                ui.horizontal(|ui| {
                    for (kind, label) in [
                        (ButtonKind::Left, "左键"),
                        (ButtonKind::Right, "右键"),
                        (ButtonKind::Middle, "中键"),
                    ] {
                        if ui
                            .selectable_value(&mut self.cfg.button, kind, label)
                            .changed()
                        {
                            self.on_change();
                        }
                    }
                });
                ui.end_row();

                ui.label("按压");
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.cfg.press_ms)
                                .range(0.0..=1000.0)
                                .speed(0.5)
                                .suffix(" ms"),
                        )
                        .changed()
                    {
                        self.on_change();
                    }
                    ui.weak("0 = 瞬时；游戏里试 10–20");
                });
                ui.end_row();

                ui.label("上限");
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.cfg.max_clicks)
                                .range(0..=100_000_000u32)
                                .speed(1.0),
                        )
                        .changed()
                    {
                        self.on_change();
                    }
                    ui.weak("次（0 = 无限）");
                });
                ui.end_row();
            });

        if ui
            .add(
                egui::Slider::new(&mut self.cfg.interval_ms, 0.2..=1000.0)
                    .logarithmic(true)
                    .show_value(false),
            )
            .changed()
        {
            self.on_change();
        }

        ui.add_space(6.0);

        // —— 开始 / 停止
        ui.horizontal(|ui| {
            let width = ((ui.available_width() - 8.0) / 2.0).max(80.0);
            let start = egui::Button::new(egui::RichText::new(format!("开始 ({toggle_key})")).size(15.0))
                .min_size(egui::vec2(width, 36.0));
            if ui.add_enabled(!running, start).clicked() {
                self.start();
            }
            let stop = egui::Button::new(egui::RichText::new(format!("停止 ({stop_key})")).size(15.0))
                .min_size(egui::vec2(width, 36.0));
            if ui.add_enabled(running, stop).clicked() {
                self.stop();
            }
        });

        ui.add_space(4.0);

        // —— 选项
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut self.cfg.always_on_top, "窗口置顶")
                .changed()
            {
                self.on_change();
            }
            if ui
                .checkbox(&mut self.cfg.stop_on_move, "移动即停")
                .changed()
            {
                self.on_change();
            }
            if self.cfg.stop_on_move
                && ui
                    .add(
                        egui::DragValue::new(&mut self.cfg.stop_on_move_px)
                            .range(5..=2000u32)
                            .suffix(" px"),
                    )
                    .changed()
            {
                self.on_change();
            }
        });

        // —— 错误提示
        if let Some(err) = self.error.clone() {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.colored_label(COLOR_WARN, format!("⚠ {err}"));
                if ui.small_button("×").clicked() {
                    self.error = None;
                }
            });
        }

        ui.add_space(2.0);
        ui.weak("关窗 = 收进托盘，托盘右键可退出");
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 托盘里点了"退出"
        if self.shared.quit.load(Ordering::Relaxed) && !self.exiting {
            self.exiting = true;
            self.cfg.save();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // 点关闭按钮 → 收进托盘（不退程序）
        if ctx.input(|i| i.viewport().close_requested()) && !self.exiting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_to_tray(ctx);
        }

        // 点最小化 → 收进托盘
        if !self.exiting {
            match ctx.input(|i| i.viewport().minimized) {
                Some(true)
                    if !self.min_latched
                        && self.shared.window_visible.load(Ordering::Relaxed) =>
                {
                    self.min_latched = true;
                    self.hide_to_tray(ctx);
                }
                Some(false) => self.min_latched = false,
                _ => {}
            }
        }

        // 置顶跟随勾选
        if self.cfg.always_on_top != self.last_topmost {
            self.last_topmost = self.cfg.always_on_top;
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.cfg.always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
        }

        // 运行状态变了 → 换托盘图标
        let running = self.shared.running.load(Ordering::Relaxed);
        if running != self.last_running {
            self.last_running = running;
            if !running {
                self.cps = 0.0;
            }
            if let Some(tray) = self.tray {
                tray.state_changed();
            }
        }

        // 连点线程报的错
        if let Some(err) = self.shared.take_error() {
            self.error = Some(err);
            if let Some(tray) = self.tray {
                tray.state_changed();
            }
        }

        // CPS 采样
        let count = self.shared.count.load(Ordering::Relaxed);
        let now = Instant::now();
        let dt = now.duration_since(self.last_sample);
        if dt >= Duration::from_millis(200) {
            if running {
                self.cps = count.saturating_sub(self.last_count) as f32 / dt.as_secs_f32();
            }
            self.last_count = count;
            self.last_sample = now;
        }

        // 参数改了，隔一会儿落盘
        if self.dirty && now.duration_since(self.last_save) >= Duration::from_millis(600) {
            self.dirty = false;
            self.last_save = now;
            self.cfg.save();
        }

        if running {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| self.body(ui));
        });
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if self.dirty {
            self.cfg.save();
        }
    }
}

/// 中文字体：优先微软雅黑（ttc 也能解析），没有就退黑体。
fn install_cjk_font(ctx: &egui::Context) {
    const CANDIDATES: [&str; 3] = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\msyh.ttf",
    ];
    for path in CANDIDATES {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let mut fonts = egui::FontDefinitions::default();
        fonts
            .font_data
            .insert("cjk".to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            if let Some(list) = fonts.families.get_mut(&family) {
                list.insert(0, "cjk".to_owned());
            }
        }
        ctx.set_fonts(fonts);
        return;
    }
    eprintln!("没找到中文字体，界面可能显示方块");
}
