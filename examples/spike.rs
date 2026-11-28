//! M0 技术验证：3 秒倒计时后，在当前光标位置连点 100 下。
//!
//! 这是整个项目唯一真正的未知数（`SendInput` 在**你的机器 + 你的目标程序**上到底行不行），
//! 所以先于界面验证掉。
//!
//! 用法：
//! ```text
//! cargo run --example spike
//! ```
//! 然后把光标放到目标上，等倒计时结束。

use std::thread;
use std::time::{Duration, Instant};

use clicker::win::input::{self, Button};

const CLICKS: u32 = 100;
const INTERVAL: Duration = Duration::from_millis(50);

fn main() {
    println!("== SendInput 连点验证 ==");
    println!(
        "3 秒后在当前位置连点 {CLICKS} 下，每 {:?}。现在把光标放到目标上。",
        INTERVAL
    );
    if let Some((x, y)) = input::cursor_position() {
        println!("当前光标: ({x}, {y})   虚拟桌面: {:?}", input::virtual_desktop());
    }
    for i in (1..=3).rev() {
        println!("{i}…");
        thread::sleep(Duration::from_secs(1));
    }

    let mut ok = 0u32;
    let mut first_err: Option<std::io::Error> = None;
    let start = Instant::now();
    for _ in 0..CLICKS {
        match input::click(Button::Left) {
            Ok(()) => ok += 1,
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
        thread::sleep(INTERVAL);
    }
    let elapsed = start.elapsed();

    println!(
        "完成: 成功 {ok} / {CLICKS}，用时 {:.2?}，平均 {:.1} CPS",
        elapsed,
        ok as f64 / elapsed.as_secs_f64()
    );
    if let Some(e) = first_err {
        println!("失败原因: {e}");
        if e.raw_os_error() == Some(5) {
            println!("   错误 5 = 拒绝访问，目标程序是管理员权限，请右键「以管理员身份运行」本程序。");
        }
    }
    println!("若目标程序自己没有反应，但这里显示成功，说明该程序不认 SendInput。");
}
