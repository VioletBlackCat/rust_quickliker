//! 三个线程（界面 / 连点 / 托盘）共享的状态。
//!
//! 全部走原子量，不引入互斥锁：F7 急停必须无条件立即生效，
//! 不能因为界面线程正持有某个锁而卡住。

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

use crate::win::input::Button;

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
    /// 最近一次注入失败的原因，界面负责取走并显示。
    error: Mutex<Option<String>>,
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
            error: Mutex::new(None),
        }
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
