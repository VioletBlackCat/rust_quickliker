//! 连点线程：一个常驻线程，被 `running` 唤醒/挂起。
//!
//! 常驻而不是每次开始都 spawn：托盘、界面、热键谁都能改 `running`，
//! 不需要再维护"线程是否已启动"的状态。

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
};

use crate::shared::Shared;
use crate::win::input;

/// 低于 0.2ms 的间隔没有意义，`SendInput` 本身就要 0.1–0.3ms。
const MIN_INTERVAL: Duration = Duration::from_micros(200);
/// 留出这么多余量再用自旋补齐，避免 sleep 粒度（1ms）冲过截止时间。
const SPIN_GUARD: Duration = Duration::from_micros(1500);

pub fn spawn(shared: Arc<Shared>) -> JoinHandle<()> {
    thread::Builder::new()
        .name("clicker-worker".to_owned())
        .spawn(move || {
            // 稍微提权，减少被系统调度磨掉的抖动
            unsafe {
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
            }
            loop {
                if shared.quit.load(Ordering::Acquire) {
                    break;
                }
                if !shared.running.load(Ordering::Acquire) {
                    thread::park_timeout(Duration::from_millis(20));
                    continue;
                }
                run_burst(&shared);
            }
        })
        .expect("无法创建连点线程")
}

fn run_burst(shared: &Shared) {
    let mut button = shared.button();
    let mut interval = shared.interval().max(MIN_INTERVAL);
    let max_clicks = shared.max_clicks.load(Ordering::Relaxed);
    let stop_on_move = shared.stop_on_move.load(Ordering::Relaxed);
    let move_limit = shared.stop_on_move_px.load(Ordering::Relaxed) as f64;
    let origin = input::cursor_position();

    shared.count.store(0, Ordering::Release);

    let mut total: u64 = 0;
    let mut anchor = Instant::now();
    let mut step: u64 = 0;

    while shared.running.load(Ordering::Acquire) {
        // 参数可以边跑边改；间隔一变就重新对时基，避免新旧间隔混着算漂移
        let next_interval = shared.interval().max(MIN_INTERVAL);
        if next_interval != interval {
            interval = next_interval;
            anchor = Instant::now();
            step = 0;
        }
        let press = shared.press();
        button = shared.button();
        sleep_until(anchor + interval.mul_f64(step as f64));
        step += 1;

        if !shared.running.load(Ordering::Acquire) {
            break;
        }

        if stop_on_move
            && let (Some(from), Some(now)) = (origin, input::cursor_position())
        {
            let dx = f64::from(now.0 - from.0);
            let dy = f64::from(now.1 - from.1);
            if (dx * dx + dy * dy).sqrt() > move_limit {
                shared.set_error("光标移动超过阈值，已自动停止");
                shared.running.store(false, Ordering::Release);
                break;
            }
        }

        let result = if press.is_zero() {
            input::click(button)
        } else {
            input::press(button).and_then(|()| {
                thread::sleep(press);
                input::release(button)
            })
        };

        if let Err(err) = result {
            let hint = if err.raw_os_error() == Some(5) {
                "（目标程序以管理员身份运行，本工具也需要以管理员身份运行）"
            } else {
                ""
            };
            shared.set_error(format!("SendInput 失败: {err}{hint}"));
            shared.running.store(false, Ordering::Release);
            break;
        }

        total += 1;
        shared.count.store(total, Ordering::Release);

        if max_clicks != 0 && total >= max_clicks {
            shared.running.store(false, Ordering::Release);
            break;
        }
    }

    // 任何退出路径都补一个抬起，绝不留"按键卡在按下"的状态
    let _ = input::release(button);
}

/// 混合同步：先睡到"还差 1.5ms"，剩下用自旋收尾。
fn sleep_until(deadline: Instant) {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        let left = deadline - now;
        if left > SPIN_GUARD {
            thread::sleep(left - SPIN_GUARD);
        } else {
            std::hint::spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 计时核心验证：20 个 5ms 的节拍总耗时应接近 100ms。
    /// 如果没把系统定时器粒度提到 1ms，sleep 粒度是 15.6ms，这里会跑到 300ms 左右。
    #[test]
    fn pacing_has_no_gross_drift() {
        unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) };
        let t0 = Instant::now();
        for i in 1..=20u32 {
            sleep_until(t0 + Duration::from_millis(u64::from(i) * 5));
        }
        let elapsed = t0.elapsed();
        unsafe { windows_sys::Win32::Media::timeEndPeriod(1) };
        assert!(
            elapsed >= Duration::from_millis(95) && elapsed < Duration::from_millis(160),
            "20 x 5ms 实际耗时 {elapsed:?}，计时核有问题"
        );
    }
}