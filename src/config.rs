//! 配置读写：exe 同级的 `config.toml`，丢了/坏了就回默认值，绝不 panic。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};

use crate::shared::Shared;
use crate::win::input::Button;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ButtonKind {
    Left,
    Right,
    Middle,
}

impl ButtonKind {
    pub fn to_button(self) -> Button {
        match self {
            ButtonKind::Left => Button::Left,
            ButtonKind::Right => Button::Right,
            ButtonKind::Middle => Button::Middle,
        }
    }

    pub fn from_button(b: Button) -> Self {
        match b {
            Button::Left => ButtonKind::Left,
            Button::Right => ButtonKind::Right,
            Button::Middle => ButtonKind::Middle,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 点击间隔（毫秒）。
    pub interval_ms: f32,
    pub button: ButtonKind,
    /// 按下时长（毫秒），0 = 一次提交。
    pub press_ms: f32,
    /// 0 = 无限。
    pub max_clicks: u32,
    pub always_on_top: bool,
    pub stop_on_move: bool,
    pub stop_on_move_px: u32,
    /// 全局热键的虚拟键码，默认 F6 / F7。
    pub hotkey_toggle: u32,
    pub hotkey_stop: u32,
    /// 上次关闭时的窗口位置（逻辑坐标）。
    pub window_pos: Option<[f32; 2]>,
    /// 上次关闭时的窗口大小（逻辑点）。
    pub window_size: Option<[f32; 2]>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            interval_ms: 50.0,
            button: ButtonKind::Left,
            press_ms: 0.0,
            max_clicks: 0,
            always_on_top: false,
            stop_on_move: false,
            stop_on_move_px: 50,
            hotkey_toggle: 0x75, // VK_F6
            hotkey_stop: 0x76,   // VK_F7
            window_pos: None,
            window_size: None,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|err| {
                eprintln!("config.toml 解析失败，用默认值: {err}");
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        match toml::to_string_pretty(self) {
            Ok(text) => {
                if let Err(err) = std::fs::write(Self::path(), text) {
                    eprintln!("写 config.toml 失败: {err}");
                }
            }
            Err(err) => eprintln!("序列化配置失败: {err}"),
        }
    }

    /// 把界面上的值同步到共享状态，连点线程下一拍就能看到。
    pub fn apply(&self, shared: &Arc<Shared>) {
        shared
            .interval_us
            .store(ms_to_us(self.interval_ms).clamp(200, 3_600_000_000), Ordering::Relaxed);
        shared.press_us.store(ms_to_us(self.press_ms), Ordering::Relaxed);
        shared.set_button(self.button.to_button());
        shared.max_clicks.store(u64::from(self.max_clicks), Ordering::Relaxed);
        shared.stop_on_move.store(self.stop_on_move, Ordering::Relaxed);
        shared
            .stop_on_move_px
            .store(u64::from(self.stop_on_move_px), Ordering::Relaxed);
    }
}

pub fn ms_to_us(ms: f32) -> u64 {
    if !ms.is_finite() || ms <= 0.0 {
        0
    } else {
        (f64::from(ms) * 1000.0).round() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip() {
        let cfg = Config::default();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.interval_ms, cfg.interval_ms);
        assert_eq!(back.button, cfg.button);
        assert_eq!(back.hotkey_toggle, 0x75);
        assert_eq!(back.hotkey_stop, 0x76);
    }

    #[test]
    fn partial_config_uses_defaults() {
        let cfg: Config = toml::from_str("interval_ms = 12.5").unwrap();
        assert_eq!(cfg.interval_ms, 12.5);
        assert_eq!(cfg.button, ButtonKind::Left);
    }

    #[test]
    fn ms_to_us_clamps() {
        assert_eq!(ms_to_us(0.0), 0);
        assert_eq!(ms_to_us(-5.0), 0);
        assert_eq!(ms_to_us(50.0), 50_000);
        assert_eq!(ms_to_us(f32::NAN), 0);
    }
}