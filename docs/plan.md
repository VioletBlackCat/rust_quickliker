# 简易连点器 · 开发路线与交付记录

> 环境：`rustc 1.98.1` / `cargo 1.98.1` / `stable-x86_64-pc-windows-msvc` / Windows 11 (10.0.26300)，显示缩放 150%
> 状态：**v0.1 已完成并验证**（M1+M2+M3 全部落地，release 13.7 MB，7 个测试通过，UI 实机渲染正常）。

## 0. 已定决策

| # | 决策 | 结论 | 状态 |
|---|---|---|---|
| 1 | 依赖源 | crates.io 直连不通 → **rsproxy 镜像**（工程内 `.cargo/config.toml`） | ✅ 已验证 |
| 2 | GUI | **egui / eframe 0.37** | ✅ 已实现 |
| 3 | 点击注入 | **`SendInput`**（windows-sys 0.61） | ✅ 已实现 |
| 4 | 功能范围 | 只做**鼠标左/右/中键**连点，不做键盘连发 | ✅ 已实现 |
| 5 | 窗口形态 | **普通小窗 360×388 + 系统托盘**（用户选 B） | ✅ 已实现 |
| 6 | 固定坐标模式 | v1 **不做**，留接口（§4） | ✅ 按计划推迟 |

---

## 1. 目标与边界

**做**：单 exe 的 Windows 连点器。设间隔持续点击鼠标键，全局热键启停，窗口小而简洁，可丢进托盘，配置记住，绿色免安装。

**不做（第一期）**：键盘连发、固定坐标点击、宏录制、脚本、多配置、跨平台。

**架构**：3 个线程 + 原子量，无锁、无 async。

```
        ┌──────────────┐   atomics(running/interval/count)
        │ egui 主线程   │◄──────────────┐
        └──────┬───────┘               │
               │ 按钮触发               │
        ┌──────▼───────┐        ┌──────┴────────┐
        │ 隐藏窗口线程  │        │ 连点工作线程   │──► SendInput ──► 目标程序
        │ 托盘+热键     │        └──────▲────────┘
        └──────────────┘  PostMessage ──┘
```

---

## 2. 交付清单（v0.1）

| 文件 | 作用 | 行数 |
|---|---|---|
| `src/main.rs` | 入口：`timeBeginPeriod(1)`、起托盘/连点线程、eframe、收尾 | ~70 |
| `src/app.rs` | egui 界面 + 显示/归档逻辑 | ~400 |
| `src/worker.rs` | 连点线程：常驻循环 + 绝对时基 + 自旋收尾 | ~150 |
| `src/tray.rs` | 隐藏 message-only 窗口：托盘图标/菜单、`RegisterHotKey` | ~470 |
| `src/win/input.rs` | `SendInput` 封装（click/press/release/move_to） | ~140 |
| `src/shared.rs` | 三线程共享的原子状态 | ~130 |
| `src/config.rs` | `config.toml` 读写 + 单测 | ~130 |
| `examples/spike.rs` | M0 技术验证（倒计时 3 秒点 100 下） | ~60 |
| `tests/fonts.rs` | 中文字体探针（雅黑 ttc / 黑体 ttf 都能解析） | ~40 |

**已验证**：

- ✅ `cargo build` 零警告；`cargo build --release` = **13.7 MB** 单文件
- ✅ `cargo test` 7 个测试全过：字体探针 2、配置 3、ICO 解析 1、计时精度 1（20×5ms = 100ms，实测未漂移）
- ✅ 实机启动：窗口 562×638 物理像素（150% 缩放）、中文正常、托盘图标加载成功、stderr 干净
- ✅ UI 渲染截图：`clicker/docs/ui-first-render.png`

**过程中发现并解决的两件事**：

1. **F7 在这台机器上被别的软件占用**（首次运行界面直接报错）。已改为自动退让：首选键注册失败时依次试 F9–F12，并把**实际生效的键**显示在界面右上角和按钮上，而不是照抄配置。
2. GUI 以控制台子系统构建会多一个黑框 → `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`，release 版无控制台。

---

## 3. 连点怎么实现

Windows 模拟点击四条路，只有 `SendInput` 值得选：往系统输入流插事件，和真实硬件同一套路径（RIT），普通程序和多数游戏都吃。`mouse_event` 是它 2001 年的废弃别名；`PostMessage` 要 hwnd + 客户区坐标且常被忽略。

```rust
// 一次提交 DOWN+UP，中间不会被别的输入插队
pub fn click(button: Button) -> std::io::Result<()> {
    let (down, up) = button.flags();
    send(&[mouse_input(0, 0, down), mouse_input(0, 0, up)])
}
```

`SendInput` 返回值 < 请求数即失败，用 `io::Error::last_os_error()` 取错误码；**错误码 5 必须显示到界面上**，否则用户只会觉得"这破软件不工作"。

---

## 4. 两种落点模式（v1 只做 A）

差别只有一句：**点击的落点由谁决定**。

```
模式 A 当前位置（不碰光标）
   光标在 (1200,700) → SendInput(DOWN,UP) → 点在 (1200,700)
   程序不知道坐标，也不移动鼠标。

模式 B 固定坐标（程序替你搬光标）
   配置 (960,540) → 每轮 MOVE→(960,540) → DOWN → UP
   光标会"跳"过去点一下。
```

**B 唯一的价值**：目标是屏幕上位置固定的按钮，而你**想把鼠标腾出来**（游戏点领取按钮同时拖视角、多开挂机时人在别的窗口干活）。A 做不到，因为 A 点的是"手所在的地方"，手一移就点错。

**B 的代价**：光标被反复搬走，没法同时用鼠标，游戏可能把"移动"当成视角转动/取消技能；坐标上盖了新窗口就盲点过去；多屏+缩放要处理物理像素与虚拟桌面归一化；约 100 行 + 双屏测试。

**结论**：v1 不做，代码里留 `enum Mode { AtCursor }`，以后加 `FixedPoint` 不返工。真遇到"手要腾出来"的场景再加。

---

## 5. 计时与精度

`thread::sleep(10ms)` 实际睡 15.6ms —— 这是"设 10ms 跑成 60 CPS"的元凶。三层解决：

1. 启动时 `timeBeginPeriod(1)`，退出时 `timeEndPeriod(1)`（winmm）。
2. **绝对时基** `t0 + interval * n`，而不是"点一次睡一次"（否则越跑越慢）。
3. 尾部自旋：`sleep(left - 1.5ms)` → `spin_loop()` 收尾。

```rust
fn sleep_until(t: Instant) {
    const GUARD: Duration = Duration::from_micros(1500);
    loop {
        let now = Instant::now();
        if now >= t { return; }
        let left = t - now;
        if left > GUARD { thread::sleep(left - GUARD); } else { std::hint::spin_loop(); }
    }
}
```

现实上限：`SendInput` 一次 0.1–0.3ms，超过 ~200 CPS 纯属刷数字。界面同时显示间隔 ms 和 CPS。

停止时**必须补一个 UP**，否则可能留下"按键卡住"。

---

## 6. 窗口形态：紧凑悬浮条 + 托盘

```
常态（220×64，无边框、置顶、可拖动）
┌──────────────────────────────┐
│ [▶] 50.0ms · 23.4CPS  1284 [⚙][✕] │
└──────────────────────────────┘
   ⚙ → 展开完整面板 340×420（再点收起）
   ✕ → 隐藏到托盘（不是退出）

托盘
   左键 → 显示/隐藏窗口
   右键 → 显示窗口 / 开始·停止 / 退出
   图标 → 灰=停止，绿=运行中
```

**实现（零第三方依赖，约 180 行）**：

- 一条专用线程跑**隐藏的 message-only 窗口**（`CreateWindowExW(…, HWND_MESSAGE, …)`），同时承担三件事：托盘回调、右键菜单、全局热键。热键从"线程消息"升级为"窗口消息"，更规整。
- 托盘：`Shell_NotifyIconW(NIM_ADD, NIF_ICON|NIF_MESSAGE|NIF_TIP)`，`uCallbackMessage = WM_APP+1`；图标用内嵌 `.ico` 字节 + `CreateIconFromResourceEx`，不用画图。
- 右键菜单：`SetForegroundWindow(hwnd)` → `TrackPopupMenu(TPM_RETURNCMD)` → 按返回值分发；**结束前 `PostMessage(hwnd, WM_NULL, 0, 0)`**（不补这句菜单会赖着不消失，Win32 老坑）。
- 托盘线程要显示/隐藏窗口时，把 `egui::Context` 存进 `OnceLock`，`ctx.send_viewport_cmd(ViewportCommand::Visible(..))` + `request_repaint()`，eframe 会执行。
- 拖动悬浮条：`ui.interact(...).drag_started()` → `ViewportCommand::StartDrag`。

备选：`tray-icon 0.21` + `muda`（40 行、2 个依赖），但托盘/热键/隐藏窗口本来就共用一套 Win32 消息泵，引库反而多两处版本坑，故手写。

---

## 7. 全局热键

`RegisterHotKey` 挂在隐藏窗口上（`WM_HOTKEY` 进同一套消息循环）：

- `F6` 启停、`F7` 停止（急停）。
- 返回 0 = 组合键被别的软件占了 → 界面提示并允许改键（VK 码存配置）。
- 运行中界面不响应点击依赖热键，所以 **F7 的停止路径不能阻塞在锁上**（全用 atomic）。
- 备选：`global-hotkey 0.10`（要跟 winit 事件循环配合，为省 60 行不值）；`WH_KEYBOARD_LL` 钩子（不吞键，但会被反作弊盯上）。

---

## 8. 界面框架对比（已选 egui）

| | egui 0.37 | slint | iced 0.14 | tauri | 原生 win32 |
|---|---|---|---|---|---|
| 写法 | 立即模式，UI 即 Rust | `.slint` + build.rs | Elm 样板 | HTML + npm | 手摆控件 |
| 体积 | ~5–8 MB | ~6–10 MB | ~6–9 MB | 10 MB+ | 几百 KB |
| 中文 | 需塞字体（3 行） | 需配字体 | 需塞字体 | 自带 | 自带 |
| 适合一屏小工具 | ✅ | 偏重 | 偏重 | 杀鸡用牛刀 | 只求极致体积 |

中文兜底：

```rust
let mut fonts = egui::FontDefinitions::default();
let bytes = std::fs::read(r"C:\Windows\Fonts\simhei.ttf")?; // 黑体是纯 ttf，比 msyh.ttc 省事
fonts.font_data.insert("cjk".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
fonts.families.get_mut(&egui::FontFamily::Proportional).unwrap().insert(0, "cjk".into());
ctx.set_fonts(fonts);
```

（eframe 0.37 自带 `system_fonts` 特性，中文有概率直接正常；成方块再用上面兜底。0.3x 间 `font_data` 的值在 `FontData`/`Arc<FontData>` 间变过，报类型错就去掉 `Arc::new`。）

---

## 9. 工程结构

```
clicker/
├─ .cargo/config.toml       # rsproxy 镜像（只影响本工程）
├─ Cargo.toml
├─ Cargo.lock               # 已生成
├─ config.toml              # 运行时生成，exe 同级
├─ examples/spike.rs        # ✅ M0 技术验证
└─ src/
   ├─ main.rs               # 入口：timeBeginPeriod、DPI、单实例、起 eframe
   ├─ lib.rs                # 暴露 win 模块
   ├─ app.rs                # egui 界面 + 状态（~250 行）
   ├─ worker.rs             # 连点线程 + sleep_until + 安全阀（~120 行）
   ├─ hotkey.rs / tray.rs   # 隐藏窗口线程：热键 + 托盘 + 菜单（~180 行）
   ├─ win/input.rs          # ✅ SendInput 封装
   └─ config.rs             # serde 配置读写兜底（~60 行）
```

目标 **700–800 行**。

```toml
eframe = "0.37"
windows-sys = { version = "0.61", features = [
    "Win32_Foundation", "Win32_UI_Input_KeyboardAndMouse", "Win32_UI_WindowsAndMessaging",
    "Win32_UI_Shell", "Win32_Graphics_Gdi", "Win32_System_Threading",
    "Win32_System_LibraryLoader", "Win32_Media",
] }
serde = { version = "1", features = ["derive"] }
toml = "0.9"
```

配置样例：

```toml
interval_ms = 50.0
button = "Left"        # Left / Right / Middle
press_ms = 0.0
max_clicks = 0         # 0 = 无限
topmost = true
compact = true         # 悬浮条 / 完整面板
stop_on_move = false
stop_on_move_px = 50
hotkey_toggle = 0x75   # VK_F6
hotkey_stop = 0x76     # VK_F7
```

---

## 10. 里程碑

| 阶段 | 交付 | 验收 | 估时 |
|---|---|---|---|
| **M0** | spike 二进制 | 画图里能看出 100 下，CPS 接近 20 | ✅ 已编译，待你运行 |
| **M1** 核心 | 窗口 + 开始/停止 + 间隔 + 实时计数 | 10ms 跑 5 秒得 480±20 次；100ms 得 50±1 次 | 2h |
| **M2** 热键 + 托盘 | F6/F7、悬浮条、托盘图标与菜单、隐藏/呼出 | 焦点在别处按 F6 能开始；✕ 后窗口消失但计数继续；托盘右键能停 | 2.5h |
| **M3** 打磨 | 配置持久化、置顶、单实例、移动即停 | 关掉重开参数还在；双击第二个实例只呼出原窗口 | 1.5h |
| **M4** 打包 | release + 体积 | exe < 8MB，双击即用 | 0.5h |

---

## 11. 风险

| 风险 | 处置 |
|---|---|
| 目标程序不认 `SendInput` | 切 `PostMessage` 后台模式（v2 备选）；内核反作弊则无解 |
| 中文方块 | §8 三行兜底 |
| 热键被占 | 启动检测 + 可改键 |
| 托盘图标不显示 | 资源管理器重启后需重发 `NIM_ADD`（监听 `TaskbarCreated` 消息）—— M2 一并处理 |
| egui 0.3x API 小变 | 抄 docs.rs 对应版本，别抄旧博客 |
| 忘了关导致乱点 | F7 急停 + 次数上限 + 可选"移动即停" |
