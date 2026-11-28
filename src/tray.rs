//! 系统托盘 + 全局热键。
//!
//! 一条专用线程跑一个隐藏的 message-only 窗口，同时承担三件事：
//! 托盘回调、右键菜单、`RegisterHotKey`。不引第三方库。

use std::mem::size_of;
use std::ptr;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use eframe::egui;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, HWND_MESSAGE,
    IDC_ARROW, LoadCursorW, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_HOTKEY,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
};

use crate::shared::Shared;

/// 托盘图标回调用。
const WM_TRAY: u32 = WM_APP + 1;
/// 界面/热键改变运行状态后，请托盘线程换图标。
const WM_TRAY_STATE: u32 = WM_APP + 2;

const HOTKEY_TOGGLE: i32 = 1;
const HOTKEY_STOP: i32 = 2;
const TRAY_UID: u32 = 1;

const MENU_SHOW: usize = 1;
const MENU_TOGGLE: usize = 2;
const MENU_QUIT: usize = 3;

const ICON_RUN: &[u8] = include_bytes!("../assets/tray-run.ico");
const ICON_STOP: &[u8] = include_bytes!("../assets/tray-stop.ico");

struct Ctx {
    shared: Arc<Shared>,
    egui: Arc<OnceLock<egui::Context>>,
    hwnd: AtomicIsize,
    icon_run: AtomicIsize,
    icon_stop: AtomicIsize,
    taskbar_created: AtomicU32,
}

static CTX: OnceLock<Arc<Ctx>> = OnceLock::new();

/// 主线程持有，负责退出时把托盘线程收干净。
pub struct TrayHandle {
    hwnd: HWND,
    join: Option<thread::JoinHandle<()>>,
}

impl TrayHandle {
    pub fn shutdown(&mut self) {
        if !self.hwnd.is_null() {
            unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) };
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// 可以安全地在线程间传（只是一个窗口句柄）。
#[derive(Clone, Copy)]
pub struct TrayNotifier {
    hwnd: isize,
}

impl TrayNotifier {
    pub fn state_changed(&self) {
        if self.hwnd != 0 {
            unsafe { PostMessageW(self.hwnd as HWND, WM_TRAY_STATE, 0, 0) };
        }
    }
}

pub fn spawn(
    shared: Arc<Shared>,
    egui: Arc<OnceLock<egui::Context>>,
    hotkeys: (u32, u32),
) -> Option<(TrayHandle, TrayNotifier)> {
    let ctx = Arc::new(Ctx {
        shared,
        egui,
        hwnd: AtomicIsize::new(0),
        icon_run: AtomicIsize::new(0),
        icon_stop: AtomicIsize::new(0),
        taskbar_created: AtomicU32::new(0),
    });
    if CTX.set(Arc::clone(&ctx)).is_err() {
        return None;
    }

    let (tx, rx) = std::sync::mpsc::channel::<isize>();
    let join = thread::Builder::new()
        .name("clicker-tray".to_owned())
        .spawn(move || {
            let hwnd = unsafe { create_hidden_window() };
            let _ = tx.send(hwnd as isize);
            if hwnd.is_null() {
                return;
            }
            ctx.hwnd.store(hwnd as isize, Ordering::Release);
            ctx.icon_run
                .store(load_icon(ICON_RUN) as isize, Ordering::Release);
            ctx.icon_stop
                .store(load_icon(ICON_STOP) as isize, Ordering::Release);
            ctx.taskbar_created.store(
                unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
                Ordering::Release,
            );

            // 首选键可能被别的软件占了（这台机器上 F7 就被占了），自动退到 F9–F12
            let mut used = Vec::new();
            let toggle = try_hotkey(hwnd, HOTKEY_TOGGLE, hotkeys.0, &mut used);
            let stop = try_hotkey(hwnd, HOTKEY_STOP, hotkeys.1, &mut used);
            ctx.shared
                .hotkey_toggle_vk
                .store(toggle, Ordering::Release);
            ctx.shared.hotkey_stop_vk.store(stop, Ordering::Release);

            let mut notes = Vec::new();
            if toggle == 0 {
                notes.push("启停热键注册失败，请改 config.toml 里的 hotkey_toggle".to_owned());
            } else if toggle != hotkeys.0 {
                notes.push(format!(
                    "{} 被占用 → 启停改用 {}",
                    crate::shared::key_name(hotkeys.0),
                    crate::shared::key_name(toggle)
                ));
            }
            if stop == 0 {
                notes.push("急停热键注册失败，请改 config.toml 里的 hotkey_stop".to_owned());
            } else if stop != hotkeys.1 {
                notes.push(format!(
                    "{} 被占用 → 急停改用 {}",
                    crate::shared::key_name(hotkeys.1),
                    crate::shared::key_name(stop)
                ));
            }
            if !notes.is_empty() {
                ctx.shared.set_error(notes.join("；"));
            }

            add_icon(&ctx, false);
            message_loop();
        })
        .ok()?;

    let hwnd = rx.recv_timeout(Duration::from_secs(5)).unwrap_or(0) as HWND;
    Some((
        TrayHandle {
            hwnd,
            join: Some(join),
        },
        TrayNotifier {
            hwnd: hwnd as isize,
        },
    ))
}

unsafe fn create_hidden_window() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(ptr::null());
        let class = wide("ClickerTrayWindow");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: ptr::null_mut(),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);

        let title = wide("clicker-tray");
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            ptr::null_mut(),
            hinst,
            ptr::null(),
        )
    }
}

fn message_loop() {
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// 注册热键；首选键被占用就依次退到 F9–F12，返回真正生效的虚拟键码（0 = 全失败）。
fn try_hotkey(hwnd: HWND, id: i32, preferred: u32, used: &mut Vec<u32>) -> u32 {
    const FALLBACKS: [u32; 4] = [0x78, 0x79, 0x7A, 0x7B]; // F9–F12
    let mut candidates = vec![preferred];
    for vk in FALLBACKS {
        if vk != preferred {
            candidates.push(vk);
        }
    }
    for vk in candidates {
        if used.contains(&vk) {
            continue;
        }
        if unsafe { RegisterHotKey(hwnd, id, 0, vk) } != 0 {
            used.push(vk);
            return vk;
        }
    }
    0
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(ctx) = CTX.get() else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };

    let taskbar = ctx.taskbar_created.load(Ordering::Relaxed);
    if taskbar != 0 && msg == taskbar {
        // 资源管理器重启后托盘图标会丢，重新加回去
        add_icon(ctx, ctx.shared.running.load(Ordering::Relaxed));
        return 0;
    }

    match msg {
        WM_TRAY => {
            match (lparam as usize & 0xFFFF) as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => toggle_window(ctx),
                WM_RBUTTONUP => show_menu(ctx, hwnd),
                _ => {}
            }
            0
        }
        WM_HOTKEY => {
            match wparam as i32 {
                HOTKEY_TOGGLE => toggle_running(ctx),
                HOTKEY_STOP => stop_running(ctx),
                _ => {}
            }
            0
        }
        WM_TRAY_STATE => {
            update_icon(ctx);
            0
        }
        WM_CLOSE => {
            remove_icon(ctx);
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn wake_ui(ctx: &Ctx) {
    if let Some(egui) = ctx.egui.get() {
        egui.request_repaint();
    }
}

fn show_window(ctx: &Ctx) {
    ctx.shared.window_visible.store(true, Ordering::Relaxed);
    if let Some(egui) = ctx.egui.get() {
        egui.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        egui.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        egui.send_viewport_cmd(egui::ViewportCommand::Focus);
        egui.request_repaint();
    }
}

fn hide_window(ctx: &Ctx) {
    ctx.shared.window_visible.store(false, Ordering::Relaxed);
    if let Some(egui) = ctx.egui.get() {
        egui.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        egui.request_repaint();
    }
}

fn toggle_window(ctx: &Ctx) {
    if ctx.shared.window_visible.load(Ordering::Relaxed) {
        hide_window(ctx);
    } else {
        show_window(ctx);
    }
}

fn toggle_running(ctx: &Ctx) {
    let next = !ctx.shared.running.load(Ordering::Relaxed);
    ctx.shared.running.store(next, Ordering::Release);
    update_icon(ctx);
    wake_ui(ctx);
}

fn stop_running(ctx: &Ctx) {
    ctx.shared.running.store(false, Ordering::Release);
    update_icon(ctx);
    wake_ui(ctx);
}

fn request_quit(ctx: &Ctx) {
    ctx.shared.running.store(false, Ordering::Release);
    ctx.shared.quit.store(true, Ordering::Release);
    wake_ui(ctx);
}

fn show_menu(ctx: &Ctx, hwnd: HWND) {
    let running = ctx.shared.running.load(Ordering::Relaxed);
    let show = wide("显示窗口");
    let toggle = if running {
        wide("停止连点 (F7)")
    } else {
        wide("开始连点 (F6)")
    };
    let quit = wide("退出");

    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(menu, MF_STRING, MENU_SHOW, show.as_ptr());
        AppendMenuW(menu, MF_STRING, MENU_TOGGLE, toggle.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        AppendMenuW(menu, MF_STRING, MENU_QUIT, quit.as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // 不先抢前台，菜单点外面不会自动消失（Win32 老规矩）
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match cmd as usize {
            MENU_SHOW => show_window(ctx),
            MENU_TOGGLE => toggle_running(ctx),
            MENU_QUIT => request_quit(ctx),
            _ => {}
        }
    }
}

fn notify_data(ctx: &Ctx, running: bool) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = ctx.hwnd.load(Ordering::Relaxed) as HWND;
    nid.uID = TRAY_UID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = icon(ctx, running);
    let tip = if running {
        "连点器 · 运行中（F6 停止）"
    } else {
        "连点器 · 已停止（F6 开始）"
    };
    copy_wide(tip, &mut nid.szTip);
    nid
}

fn icon(ctx: &Ctx, running: bool) -> *mut std::ffi::c_void {
    let raw = if running {
        ctx.icon_run.load(Ordering::Relaxed)
    } else {
        ctx.icon_stop.load(Ordering::Relaxed)
    };
    raw as *mut std::ffi::c_void
}

fn add_icon(ctx: &Ctx, running: bool) {
    let nid = notify_data(ctx, running);
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
}

fn update_icon(ctx: &Ctx) {
    let nid = notify_data(ctx, ctx.shared.running.load(Ordering::Relaxed));
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

fn remove_icon(ctx: &Ctx) {
    let nid = notify_data(ctx, false);
    unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
}

/// 从 `.ico` 文件里取出第一张图，做成 HICON。
fn load_icon(bytes: &[u8]) -> *mut std::ffi::c_void {
    if bytes.len() < 22 {
        return ptr::null_mut();
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]);
    if count == 0 {
        return ptr::null_mut();
    }
    let entry = 6;
    let size = u32::from_le_bytes([
        bytes[entry + 8],
        bytes[entry + 9],
        bytes[entry + 10],
        bytes[entry + 11],
    ]) as usize;
    let offset = u32::from_le_bytes([
        bytes[entry + 12],
        bytes[entry + 13],
        bytes[entry + 14],
        bytes[entry + 15],
    ]) as usize;
    if size == 0 || offset + size > bytes.len() {
        return ptr::null_mut();
    }
    unsafe {
        CreateIconFromResourceEx(
            bytes.as_ptr().add(offset),
            size as u32,
            1,           // fIcon
            0x0003_0000, // 图标资源版本 3.0
            0,
            0,
            0, // LR_DEFAULTCOLOR
        )
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_wide(s: &str, dest: &mut [u16]) {
    dest.fill(0);
    for (slot, ch) in dest.iter_mut().zip(s.encode_utf16()) {
        *slot = ch;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icons_load() {
        let run = load_icon(ICON_RUN);
        let stop = load_icon(ICON_STOP);
        assert!(!run.is_null(), "运行中图标解析失败");
        assert!(!stop.is_null(), "已停止图标解析失败");
    }

    #[test]
    fn wide_strings_are_terminated() {
        let w = wide("连点器");
        assert_eq!(w.len(), 4);
        assert_eq!(*w.last().unwrap(), 0);
    }

    #[test]
    fn tray_tip_fits() {
        let mut buf = [0u16; 128];
        copy_wide("连点器 · 运行中（F6 停止）", &mut buf);
        assert!(buf.contains(&0));
        assert_eq!(buf[0], '连' as u16);
    }
}