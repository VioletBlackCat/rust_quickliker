//! 简易连点器入口。
//!
//! release 下不弹控制台窗口；debug 下保留，方便看 eprintln 日志。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use clicker::{app, config, shared, tray, worker};
use eframe::egui;
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

fn main() -> eframe::Result {
    // 把系统定时器粒度提到 1ms：默认 15.6ms 的 sleep 会把连点节奏拖垮
    unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) };

    let cfg = config::Config::load();
    let shared = Arc::new(shared::Shared::new());
    cfg.apply(&shared);

    let egui_ctx: Arc<OnceLock<egui::Context>> = Arc::new(OnceLock::new());
    let tray_pair = tray::spawn(
        Arc::clone(&shared),
        Arc::clone(&egui_ctx),
        (cfg.hotkey_toggle, cfg.hotkey_stop),
    );
    let notifier = tray_pair.as_ref().map(|(_, n)| *n);
    let mut tray_handle = tray_pair.map(|(h, _)| h);

    let worker = worker::spawn(Arc::clone(&shared));

    // 默认 OpenGL(glow)：wgpu/DX12 在这台机器上会加载 AMD DX 着色器编译器（77MB）、
    // NVIDIA 的 OpenGL 驱动（47MB）、Vulkan、WARP……一个空窗口就要 300MB 工作集。
    // 想要 DX12 就设环境变量 CLICKER_BACKEND=wgpu。
    let renderer = if std::env::var("CLICKER_BACKEND").as_deref() == Ok("wgpu") {
        eframe::Renderer::Wgpu
    } else {
        eframe::Renderer::Glow
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("连点器")
            .with_inner_size([360.0, 388.0])
            .with_min_inner_size([340.0, 340.0])
            .with_resizable(false),
        centered: true,
        renderer,
        ..Default::default()
    };

    let shared_for_app = Arc::clone(&shared);
    let result = eframe::run_native(
        "连点器",
        options,
        Box::new(move |cc| {
            let _ = egui_ctx.set(cc.egui_ctx.clone());
            Ok(Box::new(app::App::new(cc, shared_for_app, cfg, notifier)))
        }),
    );

    // 收尾：先让连点线程退出，再拆托盘，最后把定时器粒度还回去
    shared.running.store(false, Ordering::Release);
    shared.quit.store(true, Ordering::Release);
    worker.thread().unpark();
    let _ = worker.join();
    if let Some(handle) = tray_handle.as_mut() {
        handle.shutdown();
    }
    unsafe { windows_sys::Win32::Media::timeEndPeriod(1) };

    // GUI 子系统没有控制台，图形初始化失败必须弹窗，否则用户只会看到"双击没反应"
    if let Err(err) = &result {
        let text = format!(
            "图形初始化失败：{err}\n\n本程序默认用 OpenGL 渲染。\n试着设置环境变量 CLICKER_BACKEND=wgpu 后重新运行。"
        );
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                wide(&text).as_ptr(),
                wide("连点器 · 启动失败").as_ptr(),
                MB_ICONERROR | MB_OK,
            );
        }
    }

    result
}

/// UTF-16 字符串（含结尾 0）。
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
