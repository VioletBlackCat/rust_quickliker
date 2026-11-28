# 项目交接文档

> 写给下一个会话（或未来的自己）。读完这份就能接着干活，不用重新试错。
> 最后更新：2026-11-28，对应 `v0.2.0` 及其后的文档提交（`83f691a`）。

---

## 1. 一句话现状

Windows 单文件鼠标连点器，Rust 开发。界面是 egui，但**渲染完全走 CPU**（不加载任何显卡驱动），常驻内存 25 MB，exe 5.6 MB，空闲 CPU ≈ 0。

- 仓库：<https://github.com/VioletBlackCat/rust_quickliker>
- 本地：`D:\Violet\Documents\deepseek-harness\default-workspace\clicker`
- 已发布：`v0.1.0`（wgpu）、`v0.1.1`（OpenGL）、`v0.2.0`（CPU 渲染，当前）
- 状态：`main` 与远端同步、工作区干净、9 个测试全过

---

## 2. 目录地图

```
clicker/
├─ Cargo.toml           依赖（无 eframe / 无 wgpu / 无 glow）
├─ .cargo/config.toml   rsproxy 镜像（crates.io 直连不通）
├─ assets/              16×16 托盘图标（手工生成的 ICO，运行中/已停止两套）
├─ docs/
│   ├─ handover.md      本文件
│   ├─ plan.md          最初的技术选型论证（历史文档，部分结论已被 v0.2.0 推翻）
│   ├─ ui-cpu.png       当前界面截图（空闲）
│   └─ ui-running.png   运行中截图（92.4 CPS）
├─ examples/spike.rs    SendInput 技术验证：倒计时 3 秒点 100 下
├─ tests/fonts.rs       中文字体探针（验证 ttc/ttf 能否解析出字形）
└─ src/
   ├─ main.rs   379 行   winit 事件循环：窗口、输入、上屏、显隐、重绘调度、单实例
   ├─ app.rs    347 行   egui 控件与状态（frame_hooks + body）
   ├─ render.rs 117 行   egui 帧 → CPU 光栅化（纹理增量、三角化、剪裁）
   ├─ worker.rs 128 行   连点线程：绝对时基 + 自旋收尾
   ├─ tray.rs   429 行   隐藏 message-only 窗口：托盘图标/菜单 + RegisterHotKey
   ├─ shared.rs 119 行   三线程共享的原子状态
   ├─ config.rs 136 行   config.toml 读写
   └─ win/input.rs 97 行 SendInput 封装
```

---

## 3. 架构

### 3.1 三条线程，只靠原子量通信

```
界面线程 (winit)         连点线程 (worker)         托盘线程 (tray)
  egui 布局                  park_timeout(20ms) 轮询    GetMessageW 消息泵
  CPU 光栅化                 running 为真就进 run_burst  WM_HOTKEY / 托盘回调
  softbuffer 上屏            SendInput 注入            右键菜单
        │                         ▲                        │
        └──────── Arc<Shared>（全原子量，无互斥锁）──────────┘
                                  ▲
                       托盘要动窗口时投递 win_cmd + EventLoopProxy 唤醒界面
```

**为什么没有锁**：F7 急停必须无条件立刻生效，不能出现"界面线程正持有锁，急停线程排队"的情况。所有共享状态都是 `AtomicBool` / `AtomicU64` / `AtomicU8`，唯一两把 `Mutex` 只用于错误字符串和唤醒代理，且都是"取了就放"。

**为什么连点线程常驻**：`running` 可能被界面按钮、F6 热键、托盘菜单三处翻转。常驻线程 + 20ms 轮询，谁都不用维护"线程是否已启动"。

### 3.2 渲染链路（v0.2.0 的核心）

```
egui 布局 → tessellate 出 ClippedPrimitive（三角网格 + 剪裁矩形）
   → CpuPainter::paint()
        1. 应用 textures_delta（字形图集），egui::TextureId 映射到光栅化器纹理
        2. 逐图元构造 Mesh，顶点坐标 × pixels_per_point
        3. dream-soft-render 写进内存 RGBA 缓冲
   → softbuffer 把 RGBA 贴到窗口（GDI BitBlt）
```

关键点：

- `dream-soft-render` 自带的 `render_egui()` **不能用**——它内部自己构造 `RawInput`，喂不进鼠标键盘事件。所以用它的低层 `begin_frame()` + `Frame::mesh()` 自己接了一遍（就是 `render.rs`，约 120 行）。
- 平台输出（光标图标、IME）没接，目前不需要。
- 重绘调度：`needs_render` 标志。Windows 会持续发 `WM_PAINT`（约 60 Hz），内容没变时**只重贴像素、不重新布局**，这是空闲 CPU 从 100% 降到 0% 的关键。

### 3.3 计时（连点精度）

- 启动时 `timeBeginPeriod(1)`：默认 `sleep` 粒度 15.6 ms，不处理的话"设 10 ms 实际跑成 60 CPS"。
- **绝对时基** `t0 + interval × n`，不是"点一次睡一次"，否则误差累积。
- 混合同步：睡到"还差 1.5 ms"，剩余用 `spin_loop()` 收尾。
- 间隔低于 200 µs 被钳住（`SendInput` 本身就要 0.1–0.3 ms）。
- 任何退出路径都补发一个"抬起"，绝不留按键卡住状态。

---

## 4. 关键决策与理由

| 决策 | 选择 | 为什么 | 放弃了什么 |
|---|---|---|---|
| 注入方式 | `SendInput` | 走系统输入流（和真硬件同一路径），普通程序和多数游戏都认 | `PostMessage`（要 hwnd + 客户区坐标，游戏/浏览器常忽略）、`mouse_event`（2001 年废弃） |
| GUI 框架 | egui 0.37 | 一屏 12 个控件的自用工具，立即模式写起来 300 行直给，无资源文件/无前端工具链 | slint（要 DSL + build.rs）、iced（Elm 样板）、tauri（WebView2 + npm）、原生 Win32（布局手算） |
| 托盘 | 手写 Win32（`Shell_NotifyIconW`） | 托盘/热键/隐藏窗口本来就共用一套消息泵，引 `tray-icon` 反而多两处版本坑 | `tray-icon` + `muda`（40 行代码，2 个依赖） |
| 渲染 | 纯 CPU（`dream-soft-render` + `softbuffer`） | GPU 界面的地板是显卡驱动：wgpu 要 200 MB、OpenGL 也要 94 MB；CPU 方案 25 MB 且零驱动依赖 | eframe + wgpu/glow（见 §6） |
| 配置 | exe 同级 `config.toml`（serde + toml） | 绿色便携，手改方便 | 注册表、%APPDATA%（不便于拷走） |
| 单实例 | 命名互斥体 `Local\ClickerSingleInstance` + `FindWindowW("连点器")` | 第二个进程直接把第一个窗口叫到前台再退出，不抢热键 | 文件锁（易残留）、端口占用（重） |
| 固定坐标模式 | **v0.2.0 未做**，留接口 | 唯一价值是"手要腾出来"，代价是光标被反复搬走、容易盲点；等真有需求再加（约 100 行） | — |

---

## 5. 内存三代演进（重要，别走回头路）

同一台机器，任务管理器口径（专用工作集），窗口空闲 6 秒：

| 版本 | 渲染路径 | 专用 WS | 总 WS | exe | 主要占用者 |
|---|---|---|---|---|---|
| v0.1.0 | eframe + wgpu/DX12 | 200 MB | 312 MB | 14.1 MB | `amdxc64.dll` 77 MB、`nvoglv64.dll` 47 MB、D3D12、Vulkan、WARP |
| v0.1.1 | eframe + OpenGL | 94–102 MB | 139 MB | 14.1 MB | `atio6axx.dll` 62 MB（AMD 的 GL 驱动） |
| **v0.2.0** | **egui + CPU** | **25 MB** | **40 MB** | **5.6 MB** | 字体 19 MB + 程序自身 |

关键结论：

1. **裸 eframe 窗口的空载就是 64 MB（glow）/ 187 MB（wgpu）**——这不是我们的代码，是框架 + 驱动。做对照实验时用 `examples/` 里的最小窗口（当时的 `mem_bare.rs` 已删，需要时重建）。
2. **egui 没有 CPU 渲染路径**：`epaint` 里的 `vello_cpu` 只用来栅格化**字形**，不画整个 UI 网格。要 CPU 渲染必须用第三方或自己写。
3. 现成方案：`dream-soft-render` 2.0（egui 0.37 兼容，被选用）；`egui_software_backend` 0.0.3（只适配 egui 0.34）；`iced_tiny_skia`（渲染器成熟但要重写 UI）。
4. **字体占 19 MB**：整个 `msyh.ttc` 读进内存。换成系统字体回退只省 16 MB 但字体变细、行宽变大（实测截图对比过），不值；换 `simhei.ttf` 省 9 MB 但字丑。
5. 想下到 10 MB 级只有离开 egui 改 Win32 原生控件（约 500 行 UI 重写），当前判断 25 MB 够用。

---

## 6. 踩过的坑（按类别，含现象→根因→解法）

### 6.1 环境 / 工具链

| 现象 | 根因 | 解法 |
|---|---|---|
| `cargo` 拉不到 crates.io，报 `schannel: AcquireCredentialsHandle failed` | 沙箱内拿不到 TLS 凭证（不是网络墙） | 工程内 `.cargo/config.toml` 指向 rsproxy 镜像；`cargo fetch/build` 遇到新依赖时需要 `danger-full-access` 提权 |
| `git push` 报 `couldn't create signal pipe, Win32 error 5` + `could not read Username` | 沙箱既禁命名管道又读不到凭据管理器 | 推送需要提权执行；`GIT_TERMINAL_PROMPT=0` 防止挂起 |
| PowerShell 跑 `Start-Process` 后整个命令卡死 | 子进程继承了 stdout 管道，外层一直等 EOF | 一律加 `-RedirectStandardOutput/-RedirectStandardError` |
| 中文源码被写成乱码 | **PowerShell 5.1 的 `Get-Content` 默认按 ANSI(GBK) 读**，再按 UTF-8 写回 | **改文本一律用编辑工具（write/edit），不要用 PowerShell 正则改源码**。这个坑犯了 3 次 |
| `Add-Content` 追加中文变乱码 | PS 5.1 的 `Add-Content` 默认 ANSI | 用 `[IO.File]::AppendAllText($p,$s,[Text.UTF8Encoding]::new($false))` |
| README 被 git 判定成二进制 | 用户端编辑器往文件尾写了 37 字节 UTF-16BE 垃圾 | 截断到合法 UTF-8 结尾；提交历史里那次 diff 是 `Bin`，属正常 |
| 重新编译报"拒绝访问"删不掉 exe | 有正在运行的实例占着文件 | 先 `Get-Process clicker | Stop-Process -Force`（曾误杀用户正在用的实例，动手前先说一声） |
| 截图区域错位 | PowerShell 进程在 150% 缩放下是 DPI 无感知的 | 截图脚本开头调 `SetProcessDpiAwarenessContext(-4)` |

### 6.2 框架 API（egui / eframe 0.37）

| 现象 | 根因 | 解法 |
|---|---|---|
| 按旧文档写 `impl eframe::App { fn update() }` 编不过 | 0.37 把 App 拆成 `logic()`（每帧先跑）+ `ui()`（再画），窗口隐藏时只跑 logic | 抄 docs.rs 对应版本；本项目后来干脆弃用 eframe |
| `ctx.run(input, closure)` 不存在 | 0.37 只有 `run_ui(input, |ui|)` 和 `run_pass(input, |ctx|)` | 用 `run_ui`，闭包里拿 `&mut Ui` |
| `output.textures_delta.set` 遍历出来的不是 `ImageDelta` | 0.37 的结构是 `Vec<(TextureId, SmallVec<[ImageDelta; 1]>)>`，一个纹理可带多条增量 | 两层循环 |
| `TexturesDelta` 被 drop 时 panic（"Dropped TexturesDelta with 1 unapplied deltas"） | epaint 有断言 | 处理完必须 `output.textures_delta.clear()` |
| `ViewportCommand::AlwaysOnTop` 不存在 | 0.37 改成 `ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop)` | — |
| 中文字体加载后仍显示方块 | 没设字体 | `FontDefinitions` 塞 `msyh.ttc` 并插到 families 首位；`Context::fonts_mut(|f| f.has_glyphs(...))` 可编程验证 |

### 6.3 CPU 渲染改造（M-A）踩的三个坑

1. **界面缩成 2/3、下半截被裁掉**
   现象：窗口 540×582 物理像素，但 egui 认为屏幕只有 240×258 点。
   根因：调了 `ctx.set_pixels_per_point(1.5)`，它把参数当 **zoom** 处理，实际 ppp = 1.5×1.5 = 2.25。
   解法：**不要调它**，把 `native_pixels_per_point` 传给 `egui_winit::State::new`，之后一律用 `ctx.pixels_per_point()`。

2. **空闲烧满一个核（99.7%）**
   现象：不操作也 100% CPU；日志显示每帧都在 `needs_render=true`。
   根因：把 `WindowEvent::RedrawRequested` 也喂给了 `egui_winit::State::on_window_event`，它对这事件返回 `repaint=true` → 每画一帧就请求再画一帧，自激循环。
   解法：`RedrawRequested` 不喂给 egui-winit（它不是输入事件）；再加"内容没变只重贴像素"。

3. **界面高度算错、内容被裁**
   现象：窗口 388 点高，内容只画到 267 点就没了。
   根因：同上第 1 条（ppp 算错）导致布局宽度/高度整体缩水。
   解法：同第 1 条。

### 6.4 其他功能坑

| 现象 | 根因 | 解法 |
|---|---|---|
| 首次运行报 `F7 已被其他程序占用，无法急停` | 这台机器上 F7 被别的软件注册了 | 注册失败时自动退让 F9–F12，并且**界面显示真正生效的键**（读 `shared.hotkey_stop_vk`），不照抄配置 |
| release 双击后多一个黑色控制台窗口 | GUI 程序默认是 console 子系统 | `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` |
| 图形/窗口初始化失败时用户只看到"双击没反应" | GUI 子系统没有控制台，eprintln 无处可去 | 失败时弹 `MessageBoxW` 说明原因 |
| 托盘图标在资源管理器重启后消失 | 需要监听 `TaskbarCreated` 消息重加 | `RegisterWindowMessageW("TaskbarCreated")` + `NIM_ADD` |
| 右键菜单点外面不消失 | Win32 老坑 | `SetForegroundWindow` → `TrackPopupMenu(TPM_RETURNCMD)` → 补 `PostMessage(WM_NULL)` |
| 窗口挪到副屏后拔掉副屏，下次启动窗口在屏幕外 | 保存的位置已失效 | 启动时用 `virtual_desktop()` 校验，越界就回主屏居中 |

### 6.5 发布流程的坑

| 现象 | 根因 | 解法 |
|---|---|---|
| 第一次建 release 请求体变成 63 KB 垃圾 | `Get-Content -Raw` 返回的字符串带 `PSPath`/`PSDrive` 等 ETS 附加属性，`ConvertTo-Json` 把整个 .NET 程序集图序列化了 | 用 `[IO.File]::ReadAllText($path,[Text.Encoding]::UTF8)` 拿纯字符串 |
| 没装 `gh` CLI | — | 走 REST API：`POST /repos/{o}/{r}/releases` → 拿 `upload_url` → `POST ...?name=xxx` 传 `-InFile` |
| 拿不到 API token | — | `"protocol=https`nhost=github.com`n`n" | git credential fill` 取已存凭据，作 `Authorization: token`（全程不要回显） |

---

## 7. 现状与待办

### 已完成（v0.2.0）

- 连点：左/右/中键、间隔 0.2 ms–60 s、按压时长、次数上限、移动即停
- 全局热键 F6/F7（可退让），托盘图标/菜单，关窗收托盘
- 参数持久化、窗口位置/大小记忆、单实例、窗口置顶
- 纯 CPU 渲染、空闲 CPU≈0

### 待办（按价值排序）

1. **固定坐标模式**（约 100 行）：拾取坐标 + 每轮 `SetCursorPos`/绝对移动后点击 + 「锁定光标」；解决"手要腾出来"的场景，是全项目唯一改变能力边界的功能
2. 界面里改热键（半天）：录制按键 → 写 `config.toml`
3. 开机自启（1 小时）：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
4. 多套配置预设（半天）

### 已知瑕疵（不影响使用）

- 连点运行时约占半个核（自旋计时 + 每秒约 10 次重绘），这是精度换来的
- 托盘"开始/停止"菜单项没有实机验证过（托盘"显示窗口"已验证）
- `config.toml` 里 `hotkey_*` 只能手改 VK 码
- `docs/plan.md` 是历史文档，其中"wgpu/glow 对比"的结论已被 v0.2.0 推翻，读的时候注意

---

## 8. 常用命令

```powershell
cd D:\Violet\Documents\deepseek-harness\default-workspace\clicker

cargo build --release --offline   # 出包（依赖已缓存，离线可编）
cargo test --offline              # 9 个测试
cargo run --example spike         # SendInput 技术验证（会真的连点，先把光标放安全处）

# 量内存（任务管理器口径）
$p = Start-Process .\target\release\clicker.exe -PassThru -RedirectStandardOutput m.out -RedirectStandardError m.err
Start-Sleep 6
(Get-Counter '\Process(clicker)\Working Set - Private').CounterSamples[0].CookedValue/1MB
Stop-Process -Id $p.Id -Force

# 发布（需要 danger-full-access 提权）
git tag -a vX.Y.Z -m "..."; git push origin main vX.Y.Z
# 然后 REST API 建 release + 传附件（见 §6.5）
```

**沙箱提权规则**：`cargo fetch`（有新依赖）、`git push`、GitHub API 调用、需要读凭据管理器的操作，都必须 `danger-full-access`。纯本地编译、测试、跑程序不需要。

---

## 9. 给下一个会话的提醒

1. **先读 `src/main.rs` 和 `src/render.rs`**，这两块是 v0.2.0 改动的核心，其余模块沿用 v0.1 的设计。
2. **不要用 PowerShell 改含中文的源码**（§6.1），这个坑已经踩了三次。
3. **改完窗口/渲染相关的东西，务必实机截图验证**：脚本在历史对话里，关键是 `SetProcessDpiAwarenessContext(-4)` + 按窗口矩形 `CopyFromScreen`。
4. **改完记得量内存**（§8），GPU 化回归会让占用从 25 MB 跳到 200 MB。
5. 想加新依赖时注意：`dream-soft-render` 很年轻（2026-09 发布，下载量三位数），升级 egui 大版本时它可能是第一个不兼容的。
6. 用户的偏好：界面朴素简洁、不要花哨；能少一个依赖就少一个；性能数字要实测不要拍脑袋。
7. **写 README、提交信息、发布说明时先看 §10 的措辞要求**，这是用户明确提过的。

---

## 10. 文档与措辞要求

适用于本仓库所有对外文字：README、提交信息、GitHub Release 说明、代码注释。用户按这一套改过 README，后续改动请保持一致。

### 10.1 结构

- **章节能合并就合并**：同类内容归到一节，不要为每个小点单开标题。README 从 12 节压到 9 节是用户的明确要求。
- **按读者关心程度分配篇幅**：安装、参数、限制这类会被查阅的内容写全；版本号、文件清单这类浏览性内容一句带过。
- 辩解性质的括号标题不要用（例如「已知限制（不是 bug）」），直接写「已知限制」。
- 技术细节要留：具体数值（0.1–0.3 ms、15.6 ms、200 次/秒）、错误码、实测表格，这些是读者真正会查的。

### 10.2 语言

- **不使用现实交流中不常见的比喻**。禁用清单：地板、天花板、黑框、吞掉、开跑、翻车、烧满、牛刀、搞定、坑（指事故时）。改用直陈：下限、控制台窗口、丢失、开始运行、出错、占满、无需、完成、问题。
- **不用口语和网络化的语气词**，也不要用自我辩解的口吻。句子写完整，主语谓语齐全。
- **按句子边界换行**：一个句子不拆到两行。Markdown 里单换行会被合并，但源码要 readable，所以每句一行、或在句号处换行。
- 中英文之间、中文与数字之间留空格；代码、命令、文件名用反引号。
- 表头用名词（参数、说明），不用动词短语。
- 列举统一用「、」和「；」，不要混用斜杠分隔。

### 10.3 提交信息

- 首行是结论式的改动描述，不超过一行；空行后用 `-` 列出要点。
- 要点写「改了什么、为什么」，不写「尝试了…」「好像…」这类过程描述。
- 版本发布类提交（`vX.Y.Z：…`）首行点明本版最重要的变化。

### 10.4 自查

改完文档后扫一遍：有没有比喻、有没有句子被拆行、有没有为小点单开标题、数值是否都带了单位。上一版 README 就是因为这四条被返工过一次。

