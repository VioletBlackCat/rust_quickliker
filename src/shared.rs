//! 三个线程（界面 / 连点 / 托盘）共享的状态。
//!
//! 全部走原子量，不引入互斥锁：F7 急停必须无条件立即生效，
//! 不能因为界面线程正持有某个锁而卡住。

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

use winit::event_loop::EventLoopProxy;

use crate::win::input::Button;

/// 托盘线程 → 界面线程的唤醒事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserEvent {
    Wake,
}

/// 界面线程要执行的窗口动作（托盘线程只写码，不碰窗口）。
pub const WIN_CMD_NONE: u8 = 0;
pub const WIN_CMD_SHOW: u8 = 1;
pub const WIN_CMD_HIDE: u8 = 2;

pub struct Shared {
    /// 是否正在连点。唯一真相，界面和托盘都改它。
    pub running: AtomicBool,
    /// 点击间隔（微秒）。
    pub interval_us: AtomicU64,
    /// 按下到抬起的时长（微秒），0 表示一次提交。
    pub press_us: AtomicU64,
    /// 0=左键 1=右键 2=中键。
    pub button: AtomicU8,
    /// 次数上限，0 = 无限。
    pub max_clicks: AtomicU64,
    /// 本轮已点击次数。
    pub count: AtomicU64,
    /// 光标偏移超过 `stop_on_move_px` 就自动停。
    pub stop_on_move: AtomicBool,
    pub stop_on_move_px: AtomicU64,
    /// 请求退出整个程序。
    pub quit: AtomicBool,
    /// 窗口当前是否可见（托盘左键切换用）。
    pub window_visible: AtomicBool,
    /// 实际注册成功的热键虚拟键码，0 = 没注册上（界面按这个显示，而不是照抄配置）。
    pub hotkey_toggle_vk: AtomicU32,
    pub hotkey_stop_vk: AtomicU32,
    /// 待执行的窗口动作，见 `WIN_CMD_*`。
    pub win_cmd: AtomicU8,
    /// 最近一次注入失败的原因，界面负责取走并显示。
    error: Mutex<Option<String>>,
    /// 唤醒界面线程用（winit 事件循环代理）。
    wake: Mutex<Option<EventLoopProxy<UserEvent>>>,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            running: AtomicBool::new(false),
            interval_us: AtomicU64::new(50_000),
            press_us: AtomicU64::new(0),
            button: AtomicU8::new(0),
            max_clicks: AtomicU64::new(0),
            count: AtomicU64::new(0),
            stop_on_move: AtomicBool::new(false),
            stop_on_move_px: AtomicU64::new(50),
            quit: AtomicBool::new(false),
            window_visible: AtomicBool::new(true),
            hotkey_toggle_vk: AtomicU32::new(0x75),
            hotkey_stop_vk: AtomicU32::new(0x76),
            win_cmd: AtomicU8::new(WIN_CMD_NONE),
            error: Mutex::new(None),
            wake: Mutex::new(None),
        }
    }

    /// 事件循环建好后把代理交给共享状态，其他线程就能叫醒界面。
    pub fn set_waker(&self, proxy: EventLoopProxy<UserEvent>) {
        *self.wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(proxy);
    }

    /// 叫醒界面线程（重绘一次）。
    pub fn request_wake(&self) {
        if let Some(proxy) = self
            .wake
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            let _ = proxy.send_event(UserEvent::Wake);
        }
    }

    /// 请求窗口动作（托盘线程用，真正执行在界面线程）。
    pub fn request_window(&self, cmd: u8) {
        self.win_cmd.store(cmd, Ordering::Release);
        self.request_wake();
    }

    pub fn button(&self) -> Button {
        match self.button.load(Ordering::Relaxed) {
            1 => Button::Right,
            2 => Button::Middle,
            _ => Button::Left,
        }
    }

    pub fn set_button(&self, button: Button) {
        self.button.store(
            match button {
                Button::Left => 0,
                Button::Right => 1,
                Button::Middle => 2,
            },
            Ordering::Relaxed,
        );
    }

    pub fn interval(&self) -> std::time::Duration {
        std::time::Duration::from_micros(self.interval_us.load(Ordering::Relaxed))
    }

    pub fn press(&self) -> std::time::Duration {
        std::time::Duration::from_micros(self.press_us.load(Ordering::Relaxed))
    }

    pub fn set_error(&self, message: impl Into<String>) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message.into());
    }

    pub fn take_error(&self) -> Option<String> {
        self.error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}

/// 虚拟键码 → 界面上的名字。
pub fn key_name(vk: u32) -> String {
    match vk {
        0 => "—".to_owned(),
        0x70..=0x7B => format!("F{}", vk - 0x6F),
        0x41..=0x5A => char::from(vk as u8).to_string(),
        0x30..=0x39 => char::from(vk as u8).to_string(),
        0x20 => "Space".to_owned(),
        0x0D => "Enter".to_owned(),
        0x1B => "Esc".to_owned(),
        0x09 => "Tab".to_owned(),
        _ => format!("VK{vk:02X}"),
    }
}
