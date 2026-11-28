//! 简易连点器入口：winit 事件循环 + 纯 CPU 渲染（不碰 GPU）。
//!
//! release 下不弹控制台窗口；debug 下保留，方便看 eprintln 日志。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use clicker::config::Config;
use clicker::render::CpuPainter;
use clicker::shared::{Shared, UserEvent, WIN_CMD_HIDE, WIN_CMD_NONE, WIN_CMD_SHOW};
use clicker::{app, tray, worker};

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId, WindowLevel};

const LOGICAL_W: f64 = 360.0;
const LOGICAL_H: f64 = 388.0;

/// 单实例：抢一个命名互斥体，抢不到说明已经有一个在跑，
/// 把那个实例的窗口叫到前台然后自己退出。
fn already_running() -> bool {
    unsafe {
        let name = wide(r"Local\ClickerSingleInstance");
        let handle = windows_sys::Win32::System::Threading::CreateMutexW(
            std::ptr::null(),
            0,
            name.as_ptr(),
        );
        // 必须紧跟 CreateMutexW 读错误码，中间不能夹别的 Win32 调用
        let already = std::io::Error::last_os_error().raw_os_error() == Some(183); // ERROR_ALREADY_EXISTS
        if !already || handle.is_null() {
            // 互斥体句柄故意不关闭：进程退出时由系统回收
            return false;
        }
        let hwnd = windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(
            std::ptr::null(),
            wide("连点器").as_ptr(),
        );
        if !hwnd.is_null() {
            windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::SW_RESTORE,
            );
            windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd);
        }
        true
    }
}

struct Gui {
    shared: Arc<Shared>,
    app: app::App,
    ctx: egui::Context,
    window: Option<Arc<Window>>,
    surface: Option<softbuffer::Surface<Arc<Window>, Arc<Window>>>,
    state: Option<egui_winit::State>,
    painter: CpuPainter,
    /// 窗口客户区的物理像素尺寸
    size: (u32, u32),
    next_repaint: Option<Instant>,
    topmost: bool,
    /// egui 那一帧是否需要重跑。Windows 会持续发 WM_PAINT（60Hz），
    /// 但内容没变时只需要把已有像素再贴一次，不必重新布局 + 光栅化。
    needs_render: bool,
}

impl Gui {
    fn new(shared: Arc<Shared>, cfg: Config, notifier: Option<tray::TrayNotifier>) -> Self {
        let ctx = egui::Context::default();
        let app = app::App::new(&ctx, Arc::clone(&shared), cfg, notifier);
        Self {
            shared,
            app,
            ctx,
            window: None,
            surface: None,
            state: None,
            painter: CpuPainter::new(),
            size: (360, 388),
            next_repaint: None,
            topmost: false,
            needs_render: true,
        }
    }

    fn present(&mut self) {
        if let Some(surface) = self.surface.as_mut()
            && let Ok(mut buffer) = surface.buffer_mut()
        {
            let pixels = self.painter.pixels();
            for (dst, src) in buffer.iter_mut().zip(pixels.chunks_exact(4)) {
                // 光栅化器输出预乘 RGBA8，softbuffer 要 0x00RRGGBB
                *dst = (u32::from(src[0]) << 16) | (u32::from(src[1]) << 8) | u32::from(src[2]);
            }
            let _ = buffer.present();
        }
    }

    fn redraw(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };

        if !self.needs_render {
            // 只是系统要求重画（WM_PAINT），把上一帧的像素再贴一次就行
            self.present();
            return;
        }

        // 1. 状态同步（CPS 采样、错误、存盘、退出判定）
        self.app.frame_hooks(&self.ctx);

        // 2. 跑一帧 egui
        let raw_input = match self.state.as_mut() {
            Some(state) => state.take_egui_input(window.as_ref()),
            None => return,
        };
        let app = &mut self.app;
        let mut output = self.ctx.run_ui(raw_input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| app.body(ui));
            });
        });

        // 3. 置顶跟随勾选
        if self.app.always_on_top() != self.topmost {
            self.topmost = self.app.always_on_top();
            window.set_window_level(if self.topmost {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            });
        }

        // 4. CPU 光栅化（pixels_per_point 以 egui 自己的为准）
        let (w, h) = self.size;
        let ppp = self.ctx.pixels_per_point();
        if let Err(err) = self
            .painter
            .paint(&self.ctx, &mut output, w as usize, h as usize, ppp)
        {
            eprintln!("渲染失败: {err}");
        }

        // 5. 上屏
        self.present();
        self.needs_render = false;

        // 6. 下一次重绘时机
        let delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |v| v.repaint_delay);
        if delay.is_zero() {
            self.next_repaint = None;
            self.needs_render = true;
            window.request_redraw();
        } else if delay < Duration::MAX {
            self.next_repaint = Some(Instant::now() + delay);
        } else {
            self.next_repaint = None;
        }
    }

    fn apply_window_cmd(&mut self) {
        let cmd = self.shared.win_cmd.swap(WIN_CMD_NONE, Ordering::AcqRel);
        if cmd == WIN_CMD_NONE {
            return;
        }
        let Some(window) = self.window.clone() else {
            return;
        };
        match cmd {
            WIN_CMD_SHOW => {
                window.set_minimized(false);
                window.set_visible(true);
                window.focus_window();
                self.shared.window_visible.store(true, Ordering::Relaxed);
            }
            WIN_CMD_HIDE => {
                window.set_visible(false);
                self.shared.window_visible.store(false, Ordering::Relaxed);
            }
            _ => return,
        }
        self.needs_render = true;
        window.request_redraw();
    }
}

impl ApplicationHandler<UserEvent> for Gui {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (saved_pos, saved_size) = self.app.window_geometry();
        let attrs = Window::default_attributes()
            .with_title("连点器")
            .with_resizable(true)
            .with_min_inner_size(LogicalSize::new(320.0, 320.0))
            .with_inner_size(match saved_size {
                Some([w, h]) => LogicalSize::new(f64::from(w), f64::from(h)),
                None => LogicalSize::new(LOGICAL_W, LOGICAL_H),
            });

        let window = match event_loop.create_window(attrs) {
            Ok(window) => Arc::new(window),
            Err(err) => {
                eprintln!("创建窗口失败: {err}");
                event_loop.exit();
                return;
            }
        };

        // 恢复上次位置；没存过、或存的位置已经在屏幕外（拔了副屏），就居中
        let (vl, vt, vw, vh) = clicker::win::input::virtual_desktop();
        let usable = saved_pos.filter(|[x, y]| {
            *x > (vl - 100) as f32
                && *y > (vt - 100) as f32
                && *x < (vl + vw) as f32
                && *y < (vt + vh) as f32
        });
        match usable {
            Some([x, y]) => {
                window.set_outer_position(LogicalPosition::new(f64::from(x), f64::from(y)));
            }
            None => {
                if let Some(monitor) = event_loop.primary_monitor() {
                    let msize = monitor.size();
                    let mpos = monitor.position();
                    let wsize = window.outer_size();
                    window.set_outer_position(PhysicalPosition::new(
                        mpos.x + (msize.width as i32 - wsize.width as i32) / 2,
                        mpos.y + (msize.height as i32 - wsize.height as i32) / 2,
                    ));
                }
            }
        }

        let size = window.inner_size();
        self.size = (size.width.max(1), size.height.max(1));
        // 注意：不要调 ctx.set_pixels_per_point()，那会把 1.5 当成 zoom，
        // 实际 ppp 变成 2.25，egui 会以为屏幕只有 240x258 点。
        let native_ppp = window.scale_factor() as f32;
        self.state = Some(egui_winit::State::new(
            self.ctx.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(native_ppp),
            None,
            Some(2048),
        ));

        let display = match softbuffer::Context::new(window.clone()) {
            Ok(display) => display,
            Err(err) => {
                eprintln!("softbuffer 初始化失败: {err}");
                event_loop.exit();
                return;
            }
        };
        let mut surface = match softbuffer::Surface::new(&display, window.clone()) {
            Ok(surface) => surface,
            Err(err) => {
                eprintln!("softbuffer 表面创建失败: {err}");
                event_loop.exit();
                return;
            }
        };
        let _ = surface.resize(
            NonZeroU32::new(self.size.0).unwrap(),
            NonZeroU32::new(self.size.1).unwrap(),
        );

        self.topmost = self.app.always_on_top();
        window.set_window_level(if self.topmost {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });

        self.surface = Some(surface);
        self.window = Some(window.clone());
        self.shared.window_visible.store(true, Ordering::Relaxed);
        self.needs_render = true;
        window.request_redraw();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: UserEvent) {
        self.apply_window_cmd();
        self.needs_render = true;
        if let Some(window) = self.window.clone() {
            window.request_redraw();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };

        // RedrawRequested 不是输入事件，喂给 egui-winit 会让它回 repaint=true，
        // 变成"每画一帧就要求再画一帧"的死循环。
        if !matches!(event, WindowEvent::RedrawRequested)
            && let Some(state) = self.state.as_mut()
        {
            let response = state.on_window_event(window.as_ref(), &event);
            if response.repaint {
                self.needs_render = true;
                window.request_redraw();
            }
        }

        match event {
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::CloseRequested => {
                if self.app.wants_exit() {
                    event_loop.exit();
                } else {
                    // ✕ = 收进托盘，程序继续跑
                    window.set_visible(false);
                    self.shared.window_visible.store(false, Ordering::Relaxed);
                }
            }
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                self.size = (size.width, size.height);
                if let Some(surface) = self.surface.as_mut() {
                    let _ = surface.resize(
                        NonZeroU32::new(size.width).unwrap(),
                        NonZeroU32::new(size.height).unwrap(),
                    );
                }
                let scale = window.scale_factor();
                let logical = size.to_logical::<f32>(scale);
                self.app
                    .remember_geometry(None, Some([logical.width, logical.height]));
                self.needs_render = true;
                window.request_redraw();
            }
            WindowEvent::Moved(pos) => {
                let logical = pos.to_logical::<f32>(window.scale_factor());
                self.app
                    .remember_geometry(Some([logical.x, logical.y]), None);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.app.wants_exit() {
            event_loop.exit();
            return;
        }
        match self.next_repaint {
            Some(deadline) if deadline <= Instant::now() => {
                self.next_repaint = None;
                self.needs_render = true;
                if let Some(window) = self.window.clone() {
                    window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 单实例：已经有一个在跑就把它的窗口叫出来，自己直接退出（不抢热键）
    if already_running() {
        return Ok(());
    }

    // 把系统定时器粒度提到 1ms：默认 15.6ms 的 sleep 会把连点节奏拖垮
    unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) };

    let cfg = Config::load();
    let shared = Arc::new(Shared::new());
    cfg.apply(&shared);

    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    shared.set_waker(event_loop.create_proxy());

    let tray_pair = tray::spawn(Arc::clone(&shared), (cfg.hotkey_toggle, cfg.hotkey_stop));
    let notifier = tray_pair.as_ref().map(|(_, n)| *n);
    let mut tray_handle = tray_pair.map(|(h, _)| h);

    let worker = worker::spawn(Arc::clone(&shared));

    let mut gui = Gui::new(Arc::clone(&shared), cfg, notifier);
    let result = event_loop.run_app(&mut gui);

    // 收尾：先让连点线程退出，再拆托盘，最后把定时器粒度还回去
    shared.running.store(false, Ordering::Release);
    shared.quit.store(true, Ordering::Release);
    worker.thread().unpark();
    let _ = worker.join();
    if let Some(handle) = tray_handle.as_mut() {
        handle.shutdown();
    }
    unsafe { windows_sys::Win32::Media::timeEndPeriod(1) };

    // GUI 子系统没有控制台，启动失败必须弹窗，否则用户只会看到"双击没反应"
    if let Err(err) = &result {
        let text = format!("窗口初始化失败：{err}");
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                std::ptr::null_mut(),
                wide(&text).as_ptr(),
                wide("连点器 · 启动失败").as_ptr(),
                windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR
                    | windows_sys::Win32::UI::WindowsAndMessaging::MB_OK,
            );
        }
    }

    result.map_err(Into::into)
}

/// UTF-16 字符串（含结尾 0）。
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
