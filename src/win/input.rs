//! `SendInput` 封装：把"点一下鼠标"变成几次系统级输入事件。
//!
//! 设计要点：
//! - 一次 DOWN+UP 用**同一次** `SendInput` 提交，中间不会被别的输入插队；
//! - 需要"按住时长"时（按帧采样输入的游戏）用 [`press`] / [`release`] 分开提交；
//! - 所有函数返回 `Err(io::Error)` 而不是静默失败，错误码 5（拒绝访问）几乎总是
//!   UIPI 拦截 —— 目标程序以管理员身份运行，本工具也必须提权。

use std::mem::size_of;

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT, SendInput, INPUT, INPUT_0, INPUT_MOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

/// 要连点的鼠标键。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

impl Button {
    /// (按下标志, 抬起标志)
    pub fn flags(self) -> (u32, u32) {
        match self {
            Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
            Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
            Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Button::Left => "左键",
            Button::Right => "右键",
            Button::Middle => "中键",
        }
    }
}

fn mouse_input(dx: i32, dy: i32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send(events: &[INPUT]) -> std::io::Result<()> {
    let sent = unsafe { SendInput(events.len() as u32, events.as_ptr(), size_of::<INPUT>() as i32) };
    if sent as usize == events.len() {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// 在当前光标位置点一下（不动光标）。
pub fn click(button: Button) -> std::io::Result<()> {
    let (down, up) = button.flags();
    send(&[mouse_input(0, 0, down), mouse_input(0, 0, up)])
}

/// 按下不抬（配套 [`release`] 才能用，别单独调用）。
pub fn press(button: Button) -> std::io::Result<()> {
    let (down, _) = button.flags();
    send(&[mouse_input(0, 0, down)])
}

/// 抬起。
pub fn release(button: Button) -> std::io::Result<()> {
    let (_, up) = button.flags();
    send(&[mouse_input(0, 0, up)])
}

/// 当前光标位置（物理像素）。
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut p = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

/// 虚拟桌面范围 `(left, top, width, height)`，多屏时用于坐标归一化。
pub fn virtual_desktop() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// 把光标移到物理像素坐标 `(x, y)`（固定坐标模式用，v2）。
pub fn move_to(x: i32, y: i32) -> std::io::Result<()> {
    let (left, top, width, height) = virtual_desktop();
    // 绝对坐标的取值域是 0..=65535，映射到整个虚拟桌面；-1 是"边界"惯例。
    let nx = ((x - left) as f64 * 65535.0 / (width - 1).max(1) as f64).round() as i32;
    let ny = ((y - top) as f64 * 65535.0 / (height - 1).max(1) as f64).round() as i32;
    send(&[mouse_input(
        nx,
        ny,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    )])
}
