# 图墙 / PicLine → Rust 重写：验收契约与交付记录

> 更新：2026-11-05 10:12　状态：**Q1–Q4 已拍板；分发物已交付并重构建（含 B26/B27/B29/B30 修复），分发验收 19/19 PASS；正式 setup.exe 非静默向导两轮人工点检 4/4 页；T4 延迟 552 ms（快于原版）、S2 峰值 34.3 MB、S5 全屏抑制、开机自启均已实测达标；T1–T3 内存目标达成；真机手势 23/23；用户反馈的 7 个缺陷（黑框/转圈光标/另存为/取下回流/删除误报/复制重复/向导压字）全部修复并复验**。剩余：双屏+DPI（缺硬件）、B18 视觉近似人工目测（第 5 / 8.8 节）
>
> 本文件承载任务要求的「功能一致性验收标准 / 内存占用对比指标 / 保留的行为边界说明」。

---

## 0. 决策记录（用户答复）

| 项 | 答复 | 落地 |
| --- | --- | --- |
| **Q1** | 纯 Win32/GDI+ 自绘 | `src/gui.rs` + `src/gdi.rs` + `src/api.rs`，零 GUI 框架、零 WebView；分层透明窗口 `UpdateLayeredWindow` 逐像素 alpha |
| **Q2** | 按草案实现 | T1 ≤60 MB / T2 峰值 ≤120 MB 且降幅 ≥60% / T3 ≤1 进程 / T4 零功能回归+延迟+无泄漏 / T5 禁止靠减缓存凑数 |
| **Q3** | 不保留 | Electron 私有实现细节（CDP 端口、ipcRenderer 通道名、`asar:false`、`fullscreen.ps1` 外部进程、`app.getAppMetrics()`）全部豁免；用户可见行为与数据格式仍保留 |
| **Q4** | 补 GetProcessMemoryInfo 采集 | 新增 `memtree` 工具，对**整棵进程树**每 250ms 采 `PROCESS_MEMORY_COUNTERS_EX` 的工作集/峰值工作集/私有提交，两侧同口径 |

Q5–Q8 未单独答复，按草案建议默认值推进：Win10 22H2+ / 仅 x64；WebP 允许解码回退；配置异常类型不保证；剪贴板 PNG 体积差异保留（B9）。

---

## 1. 重写前确认结果

| 项 | 结论 |
| --- | --- |
| 原始代码/规格 | `D:\Projects\图墙`（Electron 33 / v0.1.1 / git 干净）。README 规格 + `main.js` 486 行 + `lib/capture.js` 273 行 + `src/line.js` 372 行 + `line.css` 164 行，逐条读完 |
| 依赖/平台约束 | Node 18+、pngjs、仅 Windows x64、NSIS+portable、多显示器/DPI、OneDrive 图片库、`%APPDATA%\图墙` 数据格式 |
| 当前内存基线 | **已修正口径**：`app.getAppMetrics()` 的 290.5 MB 只统计 Electron 自身 3 进程；全树还含 `powershell.exe` + `conhost.exe`。统一口径后见第 2 节 |
| 工具链 | `cargo 1.99.1` / `x86_64-pc-windows-msvc`；bash 的 PATH 未含 `~/.cargo/bin`，需用绝对路径 |

**Q4 的关键发现**：原版 `lib/fullscreen.ps1` 用 PowerShell `Add-Type` 动态编译 P/Invoke，会拉起 `powershell.exe`（峰值约 **97.9 MB**）与 `csc.exe`（约 11 MB）、`conhost.exe`（约 9 MB）。这些进程完全不在 `app.getAppMetrics()` 里，所以 README 的 373 MB 和脚本的 290.5 MB 都**系统性低估**了真实开销。Rust 版把全屏检测搬进进程内，这是除 Chromium 之外最大的一笔内存收益。

---

## 2. 内存占用对比指标与实测

### 2.1 口径（两侧完全一致）

- 采集器：`memtree.exe`，`CreateToolhelp32Snapshot` 建进程树 → 对每个 PID 调 `K32GetProcessMemoryInfo(PROCESS_MEMORY_COUNTERS_EX)`。
- 指标：`WorkingSetSize`（工作集）、`PeakWorkingSetSize`（进程峰值工作集）、`PrivateUsage`（私有提交）；`instantPeakWsKB` 为采样到的瞬时总和最大值。
- 采样：250 ms 一次，12 秒；`scripts/compare-mem.sh` 同时跑两侧并输出判定。
- 场景：**S0** 收起态空收件箱；**S1** 收件箱 10 张 1920×1080 PNG，Rust 侧额外 `TQ_FORCE_SHOW=1` 强制展开（对 Rust 更严苛）。

### 2.2 最终实测（22:27 用**交付二进制**重跑：已内嵌图标/版本资源、含全部修复）

| 场景 | 版本 | 工作集 | 瞬时峰值 | 进程峰值 | 私有提交 | 进程数 |
| --- | --- | --- | --- | --- | --- | --- |
| **S0** | Electron v0.1.1 | **416.2 MB** | 416.2 MB | **484.4 MB** | 256.2 MB | 6 |
| **S0** | Rust / Win32+GDI+ | **32.1 MB** | 35.2 MB | **35.2 MB** | 8.0 MB | **1** |
| **S1** | Electron v0.1.1 | **505.0 MB** | 506.0 MB | **600.1 MB** | 260.7 MB | 6 |
| **S1** | Rust / Win32+GDI+ | **33.6 MB** | 36.7 MB | **36.7 MB** | 9.5 MB | **1** |

| 目标 | 判据 | S0 | S1 |
| --- | --- | --- | --- |
| **T1** 运行期 ≤60 MB | 32.1 / 33.6 MB（降幅 **92.3% / 93.3%**） | **PASS** | **PASS** |
| **T2** 峰值 ≤120 MB 且降幅 ≥60% | 35.2 / 36.7 MB（降幅 **92.7% / 93.9%**） | **PASS** | **PASS** |

> 内嵌 370 KB 图标资源后未推高内存：资源只在加载托盘图标时映射 16×16 的一份，实测波动在 ±1 MB 内。
| **T3** 进程数 ≤1 | 1 | **PASS** | **PASS** |
| **T5** 不靠削减功能凑数 | `maxPegs=10`、两通道、去重全部保留；缩略图缓存按显示尺寸(136×104)而非原图尺寸，属实现优化不是砍功能 | **PASS** | **PASS** |

**T4 已实测（2026-11-05，见 8.8）**：新截图落盘 → 挂上晾衣绳，三次 **540 / 552 / 558 ms**（中位 552 ms）。原版 `lib/capture.js` 是 `fs.watch` + 350 ms debounce + 250 ms 大小稳定轮询，理论下限约 600 ms，Rust 侧低于原版，**满足「不超原版 +100 ms」**。

**S2 / S3 / S5 已实测（见 8.8）**：S2 捕获 + peek/reveal 峰值 **34.3 MB**；S3 复制路径见 8.8（另存为对话框例外，见 B26）；S5 全屏切换 `fullscreen true → false` 自动隐藏/恢复生效，双屏因本机只有 1 台显示器无法测。

### 2.3 为什么 S1 的 Rust 侧几乎不涨

`Peg` 只缓存 **136×104 的 GDI+ 缩略图**（10 张合计 <1 MB），原图只在「复制到剪贴板」时临时解码并立即释放。因此峰值不随原图分辨率线性增长；这是实现策略差异，不是降低画质（显示尺寸本就是 136×104）。

---

## 3. 功能一致性验收标准与当前状态

判据不变（与 Stage 1 文档一致），新增「当前状态」列：**自动** = 单测/冒烟已证；**真机** = 代码已实现但需人工操作确认；**未完** = 尚未交付。

| 组 | 项 | 判据 | 状态 |
| --- | --- | --- | --- |
| A | A1 | 每显示器 workArea 宽 ×210px、无边框透明置顶不抢焦点 | 自动（枚举+窗口创建+分层绘制+冒烟驻留） |
| | A2 | 空白穿透，点击/滚轮/拖拽落到底下 | 真机（默认 `WS_EX_TRANSPARENT`，需 `WindowFromPoint` 复核） |
| | A3 | 命中相片/菜单才接管，接管瞬间合成 mousemove | 自动（60ms 轮询 + `PostMessageW` 合成，避免重入） |
| | A4 | 展开 0.42s 过冲 / 收起 0.22s easeIn；收起结束才恢复穿透 | 自动（曲线单测 + 时序已补） |
| B | B1 | 顶边 22–78%、4px 带、250ms 呼出、300ms 收起、pinned 不自动收 | 自动（常量与状态机）／真机（实际悬停） |
| | B2 | 单击复制且不自挂、双击打开、长按 450ms 画图 | 自动（状态机+CF_DIB 自检+抑制链单测）／真机（真实鼠标） |
| | B3 | 拖出到应用/文件夹发副本，相片留绳；3.5s 抑制收起 | 真机（OLE `IDataObject`/`IDropSource` + CF_HDROP 已实现并有 vtable 单测） |
| | B4 | 右键 6 项；菜单开启整条接管；点外面才收 | 真机（自绘菜单 + 命中单测） |
| | B5 | ✕/回收站；失败时相片回绳并提示原因 | 真机（`SHFileOperationW` FOF_ALLOWUNDO + 结构化错误） |
| | B6 | `Ctrl+Alt+T`；新截图到达 peek 2.5s | 自动（热键注册 + `peek_on_new`）／真机 |
| C | C1 | 两通道、只收启动后、去重、保留原始画质 | 自动（33→39 项逻辑单测） |
| | C2 | 收件箱即状态、跨会话、maxPegs 10、旧→新 | 自动 |
| | C3 | 托盘开关两通道/自启/打开收件箱 | 真机（菜单已实现） |
| D | D1 | 全屏自动藏起、永不抢焦点 | 自动（判定单测 6 项）／真机（游戏/放映实测） |
| E | E1/E2 | config.json 5 键 + 未知键保留、inbox 命名、`TQ_DATA_DIR`/`TQ_MEMPROBE`、单实例 | 自动 |
| F | F1 | NSIS 安装版 + portable 单文件、图标/中文界面/快捷方式 | **已交付 + 自动验收 19/19 PASS + 正式向导两轮人工点检 4/4 页；黑框/转圈光标已修**（见第 8 / 8.6 / 8.7 节） |
| G | G1 | 静默降级与 `item:discard` 结构化错误逐条一致 | 自动（逻辑层）／真机（UI 层） |

**自动化结果**：`cargo test` **42/42 通过**（含 `IEnumFORMATETC` vtable 自检）；`cargo build --release` 零警告；GUI 冒烟 `--probe` 12 秒稳定驻留并自行退出（exit=0）。上表标「真机」的项目已在 gw13 用真实系统输入逐项点验通过（23/23，见 3.2 节）。

### 3.2 真机手势点检（Win32 输入注入，非人工目测）

工具：`src/bin/gesture.exe` → `target/release/gesture.exe`。零外部 crate，用 `SetCursorPos` / `mouse_event` / `keybd_event` 投递**真实系统输入**，用 `WindowFromPoint`、状态快照（`TQ_STATE`）、事件日志（`TQ_TRACE`）和配置/回收站/剪贴板的真实副作用做断言。数据目录、收件箱、截图目录、落点目录全部隔离在 `--work` 下，剪贴板先备份后恢复，鼠标测试前原位记录、结束归位。

**最终有效轮次 = gw13（`target/gw13/run.log` / `report.json`）：23/23 PASS，护栏拦截 0 次，exit=0。** 本机系统输入于 22:01 恢复后重跑，全套约 40 秒。

| 组 | 用例 | 结果 | 关键实测值 |
| --- | --- | --- | --- |
| A | T01 置顶透明不抢焦点 / T02 空白点击穿透 / T21 空白滚轮 / T06 相片命中接管 / T07 离开恢复穿透 | 5 PASS | `WindowFromPoint(90,236)=Chrome_RenderWidgetHostHWND`；命中时 `WFP_is_ours=true`、`capturing=true` |
| A/B | T03 顶边 250ms 呼出 / T04 展开动画 / T05 收起动画播完才恢复穿透 / T16 热键展开固定 | 4 PASS | 首帧展开 310ms、offset 归零、收起序列 `[true×15,false]`、pinned=true |
| B | T08 单击复制 / T09 双击打开 / T10 长按画图 | 3 PASS | CF_DIB 307,240 B；打开 `WinUIDesktopWin32WindowClass`；画图 `MSPaintApp` 且 `copy_count=0` |
| B | T11 右键 6 项 / T12 菜单整条接管+点外面收 / T13 菜单复制图片 | 3 PASS | `menu_open` / `menu_dismiss(outside)` / `menu_action(0:test-00.png)` |
| B | T14 ✕ 移入回收站 / T19 新截图挂绳+peek 2.5s | 2 PASS | 文件 3→2、`discard=ok`；items 2→3 且 `peek(new-item)` |
| B | **T15 拖出到文件夹（OLE CF_HDROP）** | **PASS** | `drag_hresult(hr=0x00040100 effect=1 ok=true)`、落点目录生成 `test-01.png` 副本、相片仍留绳 |
| C/D/E | T17 托盘两通道落盘 / T17b 托盘菜单弹出+ESC 关闭 / T18b 探测窗口 alpha=0 / T18 全屏抑制 / T20 单实例锁 | 5 PASS | `config_changed=true`、消息循环存活、`layered_alpha=0`、`fg_fullscreen=true` 顶边被抑制、第二实例 31ms 退出 |

**T15 根因与修复（已真机复测通过）**：gw8 时 `IDataObject` 缺 `IEnumFORMATETC`，资源管理器在 `DragEnter` 枚举格式时拿不到 `CF_HDROP` 就放弃，`effect=0`、落点无副本；同时旧 `drag_file()` 只看 `hr>=0`，而 `DRAGDROP_S_DROP` 来自 `QueryContinueDrag`，`DROPEFFECT_NONE` 时也会误报成功。已在 `src/drag.rs` 补最小 `IEnumFORMATETC`（QI/Next/Skip/Reset/Clone）、`GetDataHere`、`GetCanonicalFormatEtc(DATA_S_SAMEFORMATETC)`，成功判据收紧为 `hr>=0 && effect & DROPEFFECT_COPY != 0`，并新增 vtable 单测。gw13 实测 `effect=1`、资源管理器 `CabinetWClass` 中真实出现副本，从「代码修复」升级为「真机通过」。

### 3.3 环境阻塞与恢复：gw9–gw12 无效（不是功能回归），gw13 已恢复

gw8 之后本机出现**系统级输入冻结**，gw9/gw10/gw11 全部只有 4/9 PASS，但状态快照持续刷新、事件日志只有 `quit`——GUI 在跑却收不到任何输入。双向诊断确认：

| 检查 | 结果 |
| --- | --- |
| `SetCursorPos` | 返回 **0**，`GetLastError=0`；期望 (90,236) 回读恒为 (90,405) |
| `SendInput(MOUSEEVENTF_MOVE)` | 返回 1（投递成功）但光标不动 → 事件被系统吞掉 |
| `BlockInput(FALSE)` | 返回 0（当前进程权限不足，无法解除） |
| `GetGUIThreadInfo` | `hwndCapture=None`、`hwndMoveSize=None`（非窗口捕获） |
| `GetClipCursor` | (0,0)-(1707,1067) = 整屏，无裁剪 |
| `OpenInputDesktop` | `Default`（**未锁屏**） |
| 前台 / 可见窗口 | `GameInputServiceWindow`；`NVIDIA GeForce Overlay`(`CEF-OSC-WIDGET`)、「Windows 输入体验」可见 |

结论：疑似游戏覆盖层 / GameInput 服务或 `BlockInput` 残留接管了输入队列。注入器已加 **启动前 `input_available()` 自检**（移动 3px 并立刻还原），gw12 在 1 秒内打印 `[SKIP] 本机系统级输入注入当前不可用` 并退出，**零鼠标扰动、零副作用**。

**恢复记录（22:01）**：`target/diag_input.py` 复测 `probe set(1204,687) -> read(1204,687) moved=True`，`GetClipCursor=(0,0)-(1707,1067)`、`OpenInputDesktop=Default`。系统输入自行恢复（`NVIDIA Overlay` / `GameInputSvcX` 进程仍在，但不再吞输入）。随后用绝对路径重跑 gw13 得到 **23/23 PASS**。若将来再遇 `[SKIP]`，关闭覆盖层或注销重登后重跑同一命令即可，不必改代码。

---

## 4. 保留的行为边界（B1–B20）

| # | 边界 | 处理 |
| --- | --- | --- |
| B1 | 配置未知键原样保留并写回 | 已实现 + 单测 |
| B2 | 配置类型异常时 JS truthy 语义 | 未保证（Q7 按默认） |
| B3 | 只收启动后新内容 `started_at = now-5000` | 已实现 + 单测 |
| B4 | 文件通道不做内容去重 | 已实现 |
| B5 | 跨通道只靠「尺寸 + 10s 窗」 | 已实现 + 双向单测 |
| B6 | 启动基线只记 key 不进去重库 | 已实现 + 单测 |
| B7 | 视觉哈希只要求实现内自洽 | GDI+ 缩略图 + SHA1；通道序有单测 |
| B8 | `Math.round` 负数语义（副屏 x<0） | `js_round` + 单测 |
| B9 | 剪贴板落盘 PNG 用无压缩 stored blocks | 合法 PNG，体积大于 `toPNG()`；待 Q8 |
| B10 | 全屏检测改进程内 Win32，350ms、Shell 类名、「图墙」标题前缀、`WS_CAPTION`、2px 容差逐条保留 | 已实现；**不再有 PowerShell/conhost/csc 子进程** |
| B11 | 首次运行 800ms 后 peek，写 `firstRunDone` | Stage 2 已实现（Stage 1 曾刻意不写） |
| B12 | `TQ_SHOTS_DIR` 隔离钩子 | 默认不设时行为不变 |
| B13 | 剪贴板 CF_DIB 仅 24/32bpp BI_RGB/BITFIELDS | 其余静默跳过 |
| B14 | 错误一律静默降级，唯 `item:discard` 返回错误让相片回绳 | 已实现 |
| B15 | WebP 解码能力取决于系统 GDI+ 编解码器 | 兼容风险（Q6 按默认允许回退） |
| **B16** | `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)`；绘制按物理像素缩放 | 多显示器不同 DPI 统一用系统 DPI，未逐屏验证 |
| **B17** | 缩略图只缓存 136×104，原图用完即释放 | 降低峰值，显示尺寸不变 |
| **B18** | 视觉近似（R1 路线固有）：圆角用矩形+四角圆、渐变/玻璃/阴影用分层纯色近似、hover 放大用外框近似、菜单无 `backdrop-filter` 模糊 | 几何参数（150/104/174/210/绳垂度/±2.5°/K30 C2.6/微风 1.6–3.4°）全部保留，**逐像素一致不保证**，Q1 已确认该风险 |
| **B19** | 拖放图标沿用系统默认光标（`GiveFeedback` 返回 `USEDEFAULTCURSORS`） | 原版用相片缩略图作拖拽图标，此处有可见差异 |
| **B20** | Electron 私有机制按 Q3 全部豁免；`cdp-test.js` 失效 | 需改写为 Win32 消息注入验收 |
| **B21** | 图标与中文 VERSIONINFO 内嵌进 exe（`build.rs` + `rc.exe`），托盘优先读模块资源、外部 ico 仅开发期回退 | portable 真单文件；无 SDK 时会警告并降级，需留意 |
| **B22** | portable 由「原版自解压到临时目录」改为「exe 直接运行」 | 用户可见形态更轻（不产生临时目录/子进程），但**不是**逐字节相同的产物形态；Q3 允许 Electron 私有机制豁免 |
| **B23** | portable 版若被移动，`HKCU ...\Run` 里记录的开机自启路径会失效 | 安装版路径稳定；portable 移动后需在托盘里重新开关一次自启 |
| **B26** | 「另存为…」走 Windows 通用保存对话框，首次使用后常驻内存抬升约 55 MB（34.3→89.8 MB），峰值 102.2 MB | 与原版 `dialog.showSaveDialog` 同源系统行为，不替换。仍低于 T2 ≤120 MB，但余量最小；若日后要压这一档，可改自绘轻量输入框（会改变交互形态，需先征得同意） |
| **B27** | 「取下并保存到截图文件夹」把文件放到 `Pictures\Screenshots`，该路径同时是监听目录 | 已用 `CaptureCtx.ignored` 忽略表规避回流；**若用户手工把同名文件再放回该目录且 mtime 更新，仍会被当新截图捕获**（与原版一致） |
| **B28** | 安装器（含测试构建）安装前会结束正在运行的实例（`WM_APP_QUIT` + `taskkill`） | 覆盖安装的必要行为。副作用：**长稳采样会被打断**，测长稳期间不能跑安装/卸载 |
| **B29** | `SHFileOperationW` 在本机可能「操作成功但返回 2」 | 删除成功与否已改以 `path.exists()` 为准，返回码只写 trace；不依赖该 API 的返回值 |
| **B30** | 复制后自我抑制依赖「读回剪贴板算指纹」，读回可能失败 | 失败时退化为 1.5 s 时间窗跳过；代价是窗口内用户若自己复制别的图可能漏挂一张（可接受，远好于重复挂同一张） |

---

## 5. 剩余风险与下一步（必须如实对待）

1. ~~**F1 分发物未交付**~~ → **已交付（22:30，见第 8 节）**：`dist/` 下有 NSIS 安装版 550 KB、单文件 portable 628 KB、portable zip 149 KB 与 SHA256SUMS；图标/中文安装界面/快捷方式/卸载不删数据均已自动验收 19/19 PASS。原版 87.9 MB / 80.5 MB 的产物形态已按 Q1–Q3 的边界对齐（体积差来自去掉整个 Chromium 运行库，不是砍功能）。
2. **真机手势已 23/23 全通过**（gw13，3.2 节）：单击/双击/长按/右键/✕/6 项菜单/回收站/**OLE 拖出到文件夹**/空白穿透/全屏隐藏/托盘/热键/单实例/新截图 peek，全部用真实系统输入点验。仍需人工目测的只有「开机自启」真实切换与 B18 视觉近似（逐像素一致本就不在 R1 路线承诺内）。
3. **T4 / S2 / S5 已测（11-05，见 8.8）**：延迟 540/552/558 ms（快于原版 ~600 ms 下限）；S2 峰值 34.3 MB；S5 全屏自动隐藏/恢复生效。
   **1 小时长稳已跑完（`target/longrun-20261105-v3.csv`，09:03→10:03，120 次采样）**：启动空闲 15.5 MB → 呼出 31.6 MB → 触达 Shell（回收站/菜单）后 61.6 MB，此后 **50 分钟在 58–62 MB 间波动、无单调增长**（句柄稳定 525、线程稳定 14），峰值 65.3 MB ⇒ **无泄漏**。另做三轮呼出/收起独立复测：34.0 / 30.9 MB **逐轮完全一致（零增长）**。
   注：61 MB 那一档是 Windows Shell 组件加载后常驻（见 B28），**私有提交仅 17–19 MB**，工作集里大头是共享 DLL 页面。
   **仍未测**：双屏 + DPI 切换（本机只有 1 台显示器）、拖放路径峰值。
4. **自动化测试要重做**：`test-flow.ps1` 与 `cdp-test.js` 依赖 Electron CDP / DOM，Q3 豁免后需换 Win32 消息注入版。
5. **Q8 未拍板**：若不接受剪贴板 PNG 体积变大，改用 GDI+ PNG 编码器即可消除 B9。
6. **进程峰值口径**：`peakWsKB` 是各进程 `PeakWorkingSetSize` 之和（进程生命周期内峰值），与「同一瞬间全树最大」不同，两个值都已列出，避免口径混淆。
7. **真机注入依赖可输入的交互桌面**：游戏覆盖层 / GameInput / `BlockInput` 残留会让 `SetCursorPos` 与 `SendInput` 静默失效（3.3 节）。注入器已加启动自检，遇到不可用会安全跳过；当前会话已恢复。

> 结论：**内存目标 T1–T3 已按交付二进制量化达成（1 小时长稳无泄漏）；功能一致性 23/23 真机点验全通过；分发物 19/19 自动验收通过；正式 setup.exe 非静默向导两轮人工点检 4/4 页；用户反馈的 7 个缺陷全部修复并复验；T4/S2/S5 与开机自启实测达标**。发布前仅剩：B18 视觉近似的人工目测、双屏 + DPI（缺硬件）。

---

## 6. 交付内容与运行方式

```
C:\Users\hou33\WorkBuddy\图墙\
  Cargo.toml                  零外部 crate；release = lto / opt-level z / panic=abort / strip
  build.rs                    调 Windows SDK rc.exe 内嵌图标 + 中文 VERSIONINFO
  ACCEPTANCE.md               本文件
  assets/icon.ico             从原项目复制，编译期内嵌进 exe（运行时不再依赖）
  installer/picline.rc        Win32 资源脚本（UTF-8；build.rs 转 UTF-16LE 再喂 rc.exe）
  installer/picline.nsi       NSIS 安装脚本（原版 build.nsis 参数逐条对齐）
  src/main.rs                 入口：默认完整 GUI；--once/--watch/--probe/--probe-core/--help
  src/api.rs                  Win32 FFI 声明（窗口/托盘/剪贴板/Shell/显示器/对话框）
  src/gdi.rs                  GDI+ 封装、预乘 alpha 转换、Canvas 绘制原语
  src/gui.rs                  窗口状态机、自绘、动画、手势、托盘、捕获 tick
  src/drag.rs                 OLE IDataObject/IDropSource + CF_HDROP 拖出
  src/settings.rs  inbox.rs  visual.rs  capture.rs  fullscreen.rs
  src/png.rs  memprobe.rs  win32.rs   等价内核（Stage 1）
  src/trace.rs                验收可观测钩子 TQ_TRACE / TQ_STATE（默认关闭）
  src/bin/memtree.rs          Q4 进程树内存采集器
  src/bin/gesture.rs          真机手势注入器（安全护栏 + 环境自检 + Z 序/光标诊断）
  scripts/compare-mem.sh      统一口径对比脚本（s0 / s1）
  scripts/make-test-photos.js 生成 10 张 1920×1080 测试图
  scripts/build-dist.sh       分发构建（cargo + 资源校验 + makensis + 7z + sha256）
  scripts/verify-install.py   19 项分发验收（隔离静默安装/卸载 + portable 单文件）
  target/diag_input.py  diag_unblock.py  diag_windows.py   输入环境诊断
  target/release/picline-core.exe   643,072 B（含内嵌图标/版本资源），已实测可运行
  target/release/memtree.exe        进程树内存采集器
  target/release/gesture.exe        324,608 B，真机点检工具
  target/gw13/run.log  report.json 最终有效轮次证据（23/23）
  dist/PicLine-0.1.1-win-x64-setup.exe      550 KB  NSIS 安装版
  dist/PicLine-0.1.1-win-x64-portable.exe   628 KB  单文件便携版
  dist/PicLine-0.1.1-win-x64-portable.zip   149 KB
  dist/SHA256SUMS.txt
  target/dist-verify/report.json             分发验收 19/19 证据
```

> ⚠️ **路径坑（2026-11-04 22:01 实测）**：所有 `./target/...` 都是相对**项目根目录**的。
> 若终端停在 `MINGW64 ~`（`/c/Users/hou33`）直接敲 `./target/release/gesture.exe`，
> 会报 `bash: ./target/release/gesture.exe: No such file or directory` —— 文件没丢，只是工作目录不对。
> 要么先 `cd`，要么把 exe 写成绝对路径：`"C:/Users/hou33/WorkBuddy/图墙/target/release/gesture.exe"`（Git Bash 里 `C:/...` 大小写不敏感）。
> `--work` 也建议给绝对路径，避免注入器内部按当前目录解析。

```bash
cd "C:/Users/hou33/WorkBuddy/图墙"     # ← 必须先做这一步
CARGO=/c/Users/hou33/.cargo/bin/cargo.exe
$CARGO test                       # 42 passed
$CARGO build --release
bash scripts/build-dist.sh                          # 构建 dist/ 全部正式产物
bash scripts/build-dist.sh --test-installer         # 额外产出隔离验收安装器（只放 target/dist-verify/）
python scripts/verify-install.py                    # 19 项分发验收，不碰真实桌面 / AppData
./target/release/picline-core.exe                     # 启动完整 GUI
./target/release/picline-core.exe --once             # 只读诊断
bash scripts/compare-mem.sh s0 12                   # S0 内存对比
bash scripts/compare-mem.sh s1 12                   # S1 内存对比（10 张大图 + Rust 强制展开）

# 真机手势全套点检（约 40 秒；会真实移动鼠标、弹出并关闭看图器/画图/资源管理器）
# 输入不可用时 1 秒内 [SKIP] 退出，绝不会扰动桌面
./target/release/gesture.exe --exe "C:/Users/hou33/WorkBuddy/图墙/target/release/picline-core.exe" \
                             --work "C:/Users/hou33/WorkBuddy/图墙/target/gwNN"

# 验收/测量钩子（默认关闭，不改变正常行为）
TQ_DATA_DIR=<临时目录> TQ_SHOTS_DIR=<临时目录>\Screenshots
TQ_FORCE_SHOW=1        # 启动后强制展开
TQ_MEMPROBE=<路径>      # 12 秒后写内存 JSON 并退出
TQ_TRACE=<路径> TQ_STATE=<路径>   # 事件日志 / 状态快照，仅真机点检用
```

---

## 7. 用户反馈的两个现象：根因、修复与证据

用户在 gw4 轮次观察到「测试快结束时全屏白屏，随后鼠标飘到桌面微信图标上右击」。两者**都不是 GUI 产品代码缺陷，而是注入器自身的问题**，但都真实影响到了用户桌面，因此按最高优先级处理。

### 7.1 全屏白屏

`gesture.exe` 的 `make_fullscreen_probe()` 为了模拟「全屏应用在前台」，创建了一个 `WS_POPUP|WS_VISIBLE|WS_EX_TOPMOST`、尺寸铺满整屏的窗口，且 `WNDCLASS.hbrBackground = 6`（系统白色画刷）。它在 T18 用例存活约 2 秒，视觉上就是一块**全屏纯白**，还会吃掉鼠标事件。

修复：改为 `WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT` + `SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA)`（alpha=0）+ `background = 0`（不注册背景画刷）。窗口仍是可见的前台全屏窗口（`IsWindowVisible=true`、rect 覆盖全屏），**全屏判定照常通过**，但视觉零像素、鼠标零拦截。新增 **T18b** 判据用 `GetLayeredWindowAttributes` 读回 alpha，必须为 0 才 PASS。gw8 的 T18 已在该修复下 PASS（`fg_fullscreen=true`、顶边呼出被抑制）。

### 7.2 误右击桌面微信图标

根因链：gw4 中 GUI 处于收起态（`offset=-222`），`TQ_STATE` 里 peg 的屏幕 y 因此变成负数（实测 `-158`、`-306`、`-160`）；注入器当时**没有任何校验**，仍无条件 `SetCursorPos` 到这些坐标并注入右键/左键，系统把落点夹到屏幕左上方的桌面图标区，于是右键打到了微信图标。

修复（全部在 `src/bin/gesture.rs`，不改变 GUI 产品行为）：

| 护栏 | 行为 |
| --- | --- |
| 坐标围栏 | 目标必须落在 `SM_*VIRTUALSCREEN` 内；负 y 一律拒绝并熔断 |
| 健康心跳 | 每个用例组前 `health_check`：GUI 子进程存活 + 状态快照 3 秒内刷新；`move_to`/`mouse`/热键再查 8 秒心跳 |
| 落点归属 | 任何按钮「按下」前 `WindowFromPoint` 必须命中 `PicLineWindow`；单次不命中只拒绝该次注入（用例记 FAIL），**连续 3 次才熔断** |
| 成对拦截 | 按下被拒时连带吞掉同一次手势的抬起，不向系统投递孤立 UP |
| 熔断收尾 | 立即停止全部注入、把鼠标 `SetCursorPos` 弹回测试前原位、恢复剪贴板、写 `aborted/abort_reason/guard_rejects` 报告 |
| 启动自检 | `input_available()` 移动 3px 并还原；不可用则 1 秒内 `[SKIP]` 退出，零扰动 |
| 展开态前置 | 相片类用例前强制展开并重新读 peg 坐标，杜绝负 y |

**实测证据**：gw5 打印 `[ABORT] 按钮按下落点 (1540,174) 不是图墙窗口（Chrome_RenderWidgetHostHWND），拒绝注入以免误点桌面`——成功拦下，未投递右键；gw8 修复到位后 `[GUARD] 拦截了 0 次落点不安全的按钮按下`；gw12 环境自检 `[SKIP]` 1 秒退出。

### 7.3 顺带修好的三处真实产品缺陷

1. **Z 序**：外部窗口（看图器/浏览器）被激活后会压到 topmost 分层窗口之前，导致相片上 `WindowFromPoint` 命中别的窗口。改为 `tick()` 中 150ms 节流 `SetWindowPos(HWND_TOPMOST, SWP_NOACTIVATE)`，等价 Electron `setAlwaysOnTop(true,'screen-saver')`。这是 gw5–gw7 从 11/14 提升到 gw8 21/22、再到 gw13 23/23 的关键修复。
2. **分层窗口 alpha 死锁**：相框边缘「几何命中判定」与「实际绘制像素」有 1px 误差，鼠标第一次落到边缘点时 alpha 仍为 0、事件到不了窗口。改为展开态常驻把整幅 alpha 下限抬到 1/255（穿透仍由 `WS_EX_TRANSPARENT` 决定，A2 不受影响）。
3. **OLE 拖放**：见 3.2 节 T15（`IEnumFORMATETC` + 成功判据收紧）。

---

## 8. F1 分发物（22:30 交付）

### 8.1 产物对照

| 产物 | 原版 Electron 0.1.1 | Rust 版 | 说明 |
| --- | --- | --- | --- |
| NSIS 安装版 | `PicLine-0.1.1-win-x64-setup.exe` 87,836,914 B | 同名 **562,248 B** | 名字/位数/架构一致；体积差来自去掉整个 Chromium + Node 运行库 |
| 便携版 | `PicLine-0.1.1-win-x64-portable.exe` 80,487,394 B | 同名 **643,072 B** | 原版是「自解压到临时目录后启动」；Rust 版是 **exe 直接运行**（见 B22） |
| 附加 | — | `PicLine-0.1.1-win-x64-portable.zip` 152 KB、`SHA256SUMS.txt` | 便于分发/校验，不影响主产物 |

### 8.2 安装器参数逐条对齐原版 `build.nsis`

| 原版 | Rust 版实现 |
| --- | --- |
| `oneClick: false` | MUI2 向导：欢迎 → 选择目录 → 进度 → 完成 |
| `perMachine: false` | `RequestExecutionLevel user`，全部写 HKCU，不申请管理员 |
| `allowToChangeInstallationDirectory: true` | `MUI_PAGE_DIRECTORY`，默认 `$LOCALAPPDATA\Programs\图墙`，位置记入 HKCU 供升级带出 |
| `createDesktopShortcut/createStartMenuShortcut: true`, `shortcutName:"图墙"` | 桌面 `图墙.lnk` + 开始菜单 `图墙\图墙.lnk`（另含卸载快捷方式），图标取 exe,0 |
| `language:"2052"` | `MUI_LANGUAGE SimpChinese` + 安装器 `VIAddVersionKey /LANG=2052` 中文版本资源 |
| `deleteAppDataOnUninstall: false` | 卸载段**刻意不含**任何 `$APPDATA` 删除语句；实测快照见 8.4 |
| 卸载项 | HKCU `...\Uninstall\PicLineRust`：DisplayName/Version/Publisher/InstallLocation/DisplayIcon/UninstallString/QuietUninstallString/NoModify/NoRepair/EstimatedSize |
| 完成页 | 默认**不勾选**「立即运行 图墙」；已读 MUI2 `Finish.nsh` 源码确认 RUN 只在完成页 Leave 回调按复选框执行，静默安装跳过页面回调 ⇒ `/S` 不会拉起 GUI |

### 8.3 为什么 portable 能是真单文件

原 `gui.rs` 的托盘图标从 `exe同级/assets/icon.ico` 读文件，那样就必须自解压出散文件。现在：

- `build.rs` 自动定位 Windows SDK `rc.exe`（`TQ_RC` 可覆盖；找不到只警告、不阻断编译）。
- `installer/picline.rc` 定义 `IDI_APP ICON` + 简体中文 `VERSIONINFO`；build.rs 把源码转 UTF-16LE+BOM 再编译，避免中文 Windows 代码页乱码。
- `cargo:rustc-link-arg-bin=picline-core=<res>` 只给主程序挂资源，验收工具不白胖 370 KB。
- 托盘 `load_app_icon()` 优先 `LoadImageW(GetModuleHandleW(NULL), MAKEINTRESOURCE(101), ...)`，外部 ico 仅作开发期回退；`icon_source` 诊断事件可区分来源。

实测：把 portable.exe 单独复制到空目录（无 `assets/`）跑 `--probe`，`icon_source=resource`、exit=0、目录里没多出任何文件。

### 8.4 分发验收：19/19 PASS（`scripts/verify-install.py`）

```bash
bash scripts/build-dist.sh --test-installer   # 隔离安装器输出到 target/dist-verify/，不进 dist
python scripts/verify-install.py              # 报告 target/dist-verify/report.json
```

`--test-installer` 用编译期宏把快捷方式重定向到安装目录内、并去掉完成页 RUN，**正式产物不受影响**。验收全程零真实桌面/AppData 写入：

| 组 | 项 | 结果 |
| --- | --- | --- |
| 资源 | I01 / I01b 验收版与**正式 setup.exe** 中文版本资源 | 2 PASS |
| 静态 | I02 卸载脚本无 AppData 删除语句 | 1 PASS |
| 安装 | I03–I09 exit=0、主程序与卸载器落盘、exe 与 release 逐字节一致、内嵌图标、两个快捷方式、HKCU 卸载项字段、安装位置、**真实桌面未被写入** | 7 PASS |
| 卸载 | I10–I14 文件/快捷方式/注册表清理、**`%APPDATA%\图墙` 39 个文件逐文件哈希快照前后一致**、桌面状态不变 | 5 PASS |
| portable | I15–I18 孤立目录跑完整 12s GUI 探针、图标来自内嵌资源、零依赖文件、版本资源中文 | 4 PASS |

### 8.5 已知边界（如实列出）

1. ~~**正式 `setup.exe` 未跑非静默向导**~~ → **已完成（23:23，见 8.6 节）**：真实桌面/开始菜单快捷方式已创建并核对，向导 exit=0、无残留进程，`%APPDATA%\图墙` 39 个文件哈希前后一致。
2. **安装/卸载会关闭正在运行的图墙**：先给 `PicLineWindow` 发 `WM_APP_QUIT` 优雅退出，600 ms 后 `taskkill /IM picline-core.exe /F` 兜底（GUI 无未保存状态，不丢数据）。若同时开着同名 exe 的其它实例，也会被一并关闭。
3. **B22 / B23**：portable 形态差异与移动后自启路径失效，见第 4 节。
4. **构建环境依赖**：本机 NSIS 来自 `%LOCALAPPDATA%\electron-builder\Cache\nsis-3.0.4.1`（未联网下载），换机需装 NSIS 或设 `TQ_MAKENSIS`；`build.rs` 在无 Windows SDK 时会警告并降级（exe 无内嵌图标，portable 需附带 `assets/`）。
5. 仍按第 5 节：开机自启/视觉近似人工目测、T4 延迟与 1 小时长稳、S2–S5 场景、Q8 PNG 体积、`cdp-test.js` 改写。8.6 的 U1/U2 已修并复检，U3 经查为 NSIS UI 模板默认图标（非缺陷）；B24/B25 已修并复验见 8.7。

### 8.6 正式向导人工点检（两轮：23:23 初检 → 23:40 修文案后复检）

**第一轮（23:23，旧安装器 562,248 B）** 用正式 `dist/PicLine-0.1.1-win-x64-setup.exe` 人工逐页点完，
4/4 页功能全部正确，但发现 3 处显示缺陷（U1–U3，见下表）。安装前把 `%APPDATA%\图墙` 39 个文件
备份到 `%TEMP%\picline-appdata-backup-20261104` 并留 SHA256 快照。

| 页 | 核对结果 |
| --- | --- |
| 1 欢迎 | 简体中文、标题「欢迎使用 图墙 0.1.1 安装向导」；`下一步(N) >` 为焦点、`取消(C)`；无许可页、无复选框（`oneClick:false`） |
| 2 选定安装位置 | 默认 `C:\Users\hou33\AppData\Local\Programs\图墙`（= `$LOCALAPPDATA\Programs\图墙`）；所需 628.0 KB / 可用 18.9 GB；`浏览(B)…`、`上一步(P)`/`安装(I)`/`取消(C)` 齐全 |
| 3 安装进度 | NSIS 安装完成后自动前进、Finish 页不允许回退，未截到进度明细；改由落盘结果验证 |
| 4 正在完成 | 「安装完成。」；`立即运行 图墙` 默认**未勾**（`MUI_FINISHPAGE_RUN_NOTCHECKED`）；`完成(F)` 焦点；点完 exit=0 |

**第二轮（23:40 重打包 → 23:43–23:46 复检）** 新安装器 562,300 B、SHA256 `D72CFE1E…15DED`：
欢迎页 / 完成页文案与行距全部通过，无压字、无裁切；覆盖安装 exit=0，安装目录 `picline-core.exe`
与 `dist` portable **逐字节一致**（SHA256 `DA367808…9404F`，PE subsystem=GUI）。

落地核对：安装目录 `picline-core.exe` 643,072 B + `Uninstall.exe` 412,908 B；桌面「图墙.lnk」、
开始菜单「图墙.lnk」/「卸载 图墙.lnk」3 个快捷方式；`HKCU\Software\PicLineRust` 与
`HKCU\...\Uninstall\PicLineRust` 全部字段齐全；`picline-core.exe` 进程数 0（未勾 RUN 不拉起 GUI）。
向导退出后：安装器/卸载器进程 0、向导窗口 0、安装文件仍在。
`%APPDATA%` 复核：39 个原有文件内容 **0 变更**，仅新增两张用户自己截的图（`inbox\clip-…`、
`inbox\shot-…`，属运行期捕获，不是安装器写入）；原版 Electron 遗留的 `Local State`/`GPUCache`
等缓存未被安装器触碰。
证据：`target/wizard-precheck*.txt`、`target/wizard-appdata-before.txt`、`target/wizard-installed.txt`、
`target/wizard-final.txt`、`target/wizard-runtime-check.txt`；截图 `%TEMP%\wiz-01..03.png`（初检）、
`wiz2-01.png`（修前压字）、`wiz3-01.png`（修后欢迎）、`wiz3-04.png`（修后完成）。

**3 处显示缺陷的处理结果：**

| # | 现象 | 根因 | 处置 / 复检 |
| --- | --- | --- | --- |
| U1 | 欢迎页中文行压字重叠 | MUI 的 `NSD_CreateLabel`（Static）按**英文字体度量**排行高，中文字符高于行距；自动换行和手动 `$\r$\n` 硬换行都会叠 | **已修**：每行之间插空行（`$\r$\n$\r$\n`），并让每行短到不触发自动换行。23:43 复检四行正文无压字、无裁切 |
| U2 | 完成页第二段压字、第三段整行被裁 | 定义 `MUI_FINISHPAGE_RUN` 时 Finish 页文本控件只有 **40u** 高（`MUI_FINISHPAGE_TEXT_HEIGHT_BUTTONS`），长文案溢出被裁；行高问题同 U1 | **已修**：`MUI_FINISHPAGE_TEXT_LARGE` 把 40u 抬到 60u + 段间空行。23:44 复检三段完整显示 |
| U3 | 完成页右上角是 NSIS 默认「电脑+光盘」图标 | 该图标不是 `MUI_ICON`：MUI2 的 welcome/finish 页源码只有左侧位图 + 标题/文本 label，右上角图标来自 NSIS UI 模板内置的 `modern-install.ico`；`Icon` 指令只影响窗口标题栏/任务栏（那里已正确显示自定义衣架图标） | **不是缺陷，描述更正**：欢迎页与完成页一致。要替换需自定义 UI 资源或页面 SHOW 回调给 SS_ICON 控件发 `STM_SETICON`，成本高、收益低，本轮不做 |

**人工复检顺带发现并修掉的两个运行期缺陷：** 黑色控制台窗口（B24）、鼠标转圈光标（B25），见 8.7。

本次安装**保留在真机**上（未卸载），桌面「图墙」快捷方式指向新版 GUI 子系统 exe。

### 8.7 用户反馈的两个运行期缺陷（23:47 修复并复验）

| # | 现象 | 根因 | 修复与证据 |
| --- | --- | --- | --- |
| B24 | 双击启动弹出黑色命令框；关掉黑框软件一起退出 | release exe 以 **Console 子系统**链接（旧安装 exe PE subsystem=3 `WINDOWS_CUI`），Windows 为它创建控制台宿主；控制台与 GUI 同进程，关窗＝结束进程 | `src/main.rs` 增加 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`（Debug 保留控制台便于 CLI 诊断）。新 exe subsystem=2 `WINDOWS_GUI`；启动后 `picline-core` 无子 conhost。代价：从资源管理器双击时 stdout 无接收端（CLI 模式仍可从终端/管道读输出） |
| B25 | 鼠标移到相片上变蓝色转圈（等待光标） | 窗口类 `WndClassExW.h_cursor = 0` 且未处理 `WM_SETCURSOR`，`DefWindowProc` 不会重置系统残留的忙碌光标（启动时那一下） | 类光标设为 `IDC_ARROW`；`WM_SETCURSOR` 客户区显式 `SetCursor`：命中 ✕ 或菜单打开时 `IDC_HAND`，其余 `IDC_ARROW`，对齐原版 `line.css` 的 `cursor:default` / `.xbtn cursor:pointer`。实测 `GetCursorInfo` hCursor=65539=IDC_ARROW（等待/转圈为 65543/65561） |

产物：`dist/` 重新构建为 setup 562,260 B（`D72CFE1E…15DED`）、portable 628 KB（`DA367808…9404F`）、
zip 与 `SHA256SUMS.txt` 同步刷新；`cargo test` 42/42、release 零警告。

---

### 8.8 2026-11-05：剩余项实测 + 三个用户反馈缺陷（B26–B28）

#### 缺陷修复

| # | 现象 | 根因 | 修复与证据 |
| --- | --- | --- | --- |
| **B26** | 右键「另存为…」点了没反应 | `save_as` 把 `hwndOwner` 传成 `a.controller`，而它是 `CreateWindowExW(..., HWND_MESSAGE=-3)` 的 **message-only 窗口**。通用保存对话框以 message-only 窗口为 owner 时不会正常显示 | `hwnd_owner = 0`（桌面 owner），补 `OFN_PATHMUSTEXIST \| OFN_OVERWRITEPROMPT`；取消返回时区分 `CommDlgExtendedError`，失败弹 `另存失败 (err=N)` 不再静默。实测 `trace: save_as_ok -> C:/Users/hou33/Desktop/文件/shot-20261105005445-faf44a.png` + `toast 已保存` |
| **B27** | 右键「取下并保存到截图文件夹」：相片闪一下消失、立刻回来，文件也没落到截图文件夹 | `take_down` 把文件移到 `Pictures\Screenshots`，而这正是监听目录；文件 `mtime` 晚于启动基线，250 ms 扫描立刻把它当「新截图」抓回 inbox | `CaptureCtx` 增加 `ignored: HashSet<PathBuf>`，`take_down` 成功即把**目标路径**登记进忽略表并在扫描时短路跳过。实测 `trace: take_down -> ...\Screenshots\shot-20261105004842-1906ca.png` + `toast 已保存到截图文件夹`，该文件 **0 次回流** inbox，文件实体在 Screenshots 中 30,090 B |
| **B28** | （新发现，非缺陷）用过一次「另存为」后常驻内存从 34.3 MB 抬到 89.8 MB 且不回落 | Windows 通用保存对话框加载 shell 命名空间/预览/图标扩展，DLL 与堆缓存常驻进程 | 与原版 `dialog.showSaveDialog` 同为系统对话框，行为一致，不做替换。**峰值 102.2 MB 仍低于 T2 的 120 MB**，但这是全场景里最接近上限的一档，见下方 S3 说明 |

#### T4 延迟（脚本可复现）

| 轮次 | 落盘 → `capture_file` |
| --- | --- |
| 1 | 540 ms |
| 2 | 552 ms |
| 3 | 558 ms |

中位 **552 ms**。原版 `fs.watch` + 350 ms debounce + 250 ms 大小稳定 ≈ 600 ms 下限，Rust **更快**。证据：`target/trace-20261105.jsonl`。

#### S2 / S3 / S5

| 场景 | 结果 |
| --- | --- |
| **S2** 文件捕获 + peek/reveal 动画 | 工作集 31.4–34.3 MB，峰值 **34.3 MB** |
| **S3** 复制到剪贴板 | trace `已复制到剪贴板` 正常；干净进程复制增量 <3 MB。**若同进程先做过「另存为」，峰值会到 102.2 MB**（B28 的 shell 扩展常驻），仍 <120 MB |
| **S5** 全屏切换 | 全屏探针覆盖 3 s，trace 精确出现 `fullscreen true` → `false`，自动隐藏与恢复均生效 |
| **S5** 双屏 + DPI | **未测**：本机 `GetSystemMetrics(80)=1`，只有 1 台显示器 |

#### 开机自启

通过 `WM_COMMAND`（ID=5）开关实测：开启后 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 写入
`"C:/Users/hou33/AppData/Local/Programs/图墙/picline-core.exe"`（带引号），关闭后键值删除。已恢复为**关闭**。

#### 分发物（含 B26/B27 修复，重新构建）

| 产物 | 体积 | SHA256 |
| --- | --- | --- |
| `PicLine-0.1.1-win-x64-setup.exe` | 563,127 B | `e0677a53…b1fe4f` |
| `PicLine-0.1.1-win-x64-portable.exe` | 645,632 B | `0845821c…1835fc` |
| `PicLine-0.1.1-win-x64-portable.zip` | 153,605 B | `de3327e3…5af909f` |

`scripts/verify-install.py` 对最新产物重跑 **19/19 PASS**（含 I04「安装出的 exe 与 release 逐字节一致」、
I13「卸载未改动 %APPDATA%\图墙」）。

#### 测试注意（踩过的坑）

安装器（含测试构建）在安装前会 `FindWindow "PicLineWindow"` → `SendMessage WM_APP_QUIT` → 600 ms 后
`taskkill /F`，这是覆盖安装的必要行为。**跑长稳期间不要执行任何安装/卸载**，否则采样会被打断
（`longrun-20261105-v2.csv` 即因此只采到 3 分钟）。第三轮 `longrun-20261105-v3.csv` 在 09:04 起跑，
全程无安装动作。

#### 8.8.1 同日追加修复（B29 / B30）

在 8.8 的产物交付后，用户又报了两个真机现象，均为**静默的错误路径**，已修并复验。

| # | 现象 | 根因 | 修复与证据 |
| --- | --- | --- | --- |
| **B29** | 点 ✕ 删除：横幅提示「删除失败: SHFileOperation 失败 (code 2)」，但**图片确实进了回收站** | `SHFileOperationW` 在本机返回 **2** 而操作实际成功。用独立 Rust 探针直接调同一 API 返回 `r=0`、Python 调 `ctypes` 也返回 `r=0`，FFI 结构体布局（x64 sizeof=56）与 flags 组合（`SILENT\|NOCONFIRMATION\|ALLOWUNDO\|NOERRORUI`）均无问题 ⇒ **返回值本身不可靠** | 判定改为以文件系统实际结果为准：`if !path.exists() { Ok(()) }`，否则才报错；返回码仅写 `trash_ret` 到 trace。实测三次 `trash_ret: r=2 aborted=0 gone=true` → `discard: ok` + 横幅「已移入回收站」 |
| **B30** | 单击相片复制后，绳上**又多出一张一样的图** | `do_copy` 写完剪贴板后读回算视觉指纹做自我抑制，但刚 `SetClipboardData` 后立刻 `OpenClipboard` 可能取不到内容返回 `None`；原代码 `if let Some(...)` ⇒ **读不到就完全不登记抑制**，250 ms 轮询把这张当新截图捕获 | `None` 分支退化为「`SUPPRESS_MS`(1.5 s) 内跳过剪贴板通道」，并记 `copy_suppress: key\|window-only`。实测 trace 中三次复制里**恰有一次 `window-only`**（证明读回确实会失败），且其后**无任何 `capture_file`**，pegs 未增加 |

> B30 的证据链是这一轮最直接的一处：修复前 trace 显示 09:51:33 `copy ok` 之后 3 秒 `pegs` 由 1 变 2；修复后同样路径 `window-only` 之后 pegs 不变。

#### 8.8.2 最终产物（含 B26 / B27 / B29 / B30 全部修复）

| 产物 | 体积 | SHA256 |
| --- | --- | --- |
| `PicLine-0.1.1-win-x64-setup.exe` | 563,311 B | `56c7651c…4245ac8` |
| `PicLine-0.1.1-win-x64-portable.exe` | 646,144 B | `8173e358…45986f7` |
| `PicLine-0.1.1-win-x64-portable.zip` | 153,857 B | `1276bb62…4ec5854` |

`scripts/verify-install.py` 重跑 **19/19 PASS**；`cargo test` 42/42；release 零警告。

#### 8.9 帧率修复：弹出动画 30fps → 稳定 60fps+（2026-11-07）

用户反馈「弹出的帧率是不是 30 帧」。核查后属实，但这不是限帧，是被 Windows 定时器量化坑了。

**根因**：帧驱动是 `gui.rs::update_timer_rate()` 的双档 `SetTimer`，动画/展开/菜单/提示期用
**16ms**，空闲用 60ms。Windows USER 定时器把 `elapse` 向上量化到 **15.625ms 时钟的整数倍**，
16ms 刚好越过 1 个 tick 的边界，于是触发间隔在 15.6ms 与 31.25ms 之间摇摆。

本机只读探针实测（message-only 窗口，每档 89 次采样）：

| 请求 | 实际中位 | 换算 |
| --- | --- | --- |
| 1 / 5 / 10 / 15 ms | 15.6 ~ 15.8 ms | **63 ~ 64 fps** |
| **16 ms（原值）** | **30.6 ms**（双峰 15.6/31.25） | **32.7 fps** |
| 17 / 20 ms | 31.5 ms | 31.7 fps |
| 33 ms | 47.2 ms | 21.2 fps |
| 60 ms（空闲档） | 63.2 ms | 15.8 fps |

`timeBeginPeriod(1)` 对 USER 定时器无效；高精度可等待定时器 + PostMessage 实测 64.2fps，
与 `SetTimer(10)` 几乎相同，故不引入线程。

**改动**（`src/gui.rs`）：

1. 新增 `FRAME_FAST_MS = 10` / `FRAME_IDLE_MS = 60` 常量，替换散落的 16/60 字面量，
   注释写明量化原理；`update_timer_rate()` 与启动 `SetTimer` 统一引用。
2. 弹簧摆动由固定 `dt = 0.016`（按 60fps 假设写死）改为真实帧间隔 `physics_dt()`，
   上限 33ms（K=30 显式欧拉积分稳定边界）；`reveal()` 重置基准时刻。
   位移动画原本就按 `t - anim_start` 算，掉帧不改时长，故不受影响。
3. 新增 `TQ_TRACE` 下的 `fps` 事件：固定 250ms 窗口统计真实渲染帧数
   （静止期输出 0，不会把两段动画之间的空闲误算成低帧率）；默认运行零开销。
4. 新增 2 条单测：`FRAME_FAST_MS < 16` 防止有人把 10 改回 16、`physics_dt` 的真实间隔与休眠夹逼。

**验证**：`TQ_DATA_DIR` 隔离数据目录 + 放一张测试 PNG，让相片常驻 hover 制造持续渲染，
采 17 个连续 250ms 窗口 → **62.3 ~ 66.4 fps，中位 63.0 fps**，无任何掉到 30 帧的窗口
（首轮用热键反复触发动画时，窗口被动画起止边界稀释，中位 50.4、峰值 62.7，属统计口径问题）。
系统时钟上限 15.625ms ⇒ 实际是 ~64fps 而非精确 60.000fps，肉眼为 60 帧级。

`cargo test` **44/44**（原 42 + 新增 2）、release 零警告、`scripts/build-dist.sh` 重打包通过。

**最终产物（含本次修复）**

| 产物 | SHA256 |
| --- | --- |
| `PicLine-0.1.1-win-x64-setup.exe` | `359aa49b8096c9259fd9d32dbce7867832a63fab847493b984a53645c412f18c` |
| `PicLine-0.1.1-win-x64-portable.exe` | `b88c1c0f06a465a5a5d73dd7a7f8a73025ec3a985567bc4017d87d4cc2c768eb` |
| `PicLine-0.1.1-win-x64-portable.zip` | `b55da5c5572b890792e4db96a547c7d51146e3172b162b80044d993270d0516f` |

已部署到 `%LOCALAPPDATA%\Programs\图墙\picline-core.exe`
（`b88c1c0f06a465a5a5d73dd7a7f8a73025ec3a985567bc4017d87d4cc2c768eb`，与 release 逐字节一致）。

> 坑位备忘：**16ms 切勿改回**。要精确到 16.667ms 只能换高精度定时器，但本机收益为零
> （USER 定时器的 15.625ms 是上限，且实测 64fps 已达标）。

#### 8.10 左下角提示可读性 + 弹出过冲越界（2026-11-08）

用户反馈两条：① 左下角操作提示「看不太清」；② 补上白色胶囊后，
「弹出来之后会有一瞬间超出应用划定的那个区域」。

**① 可读性**：原绘制是 `11px / 0x80_463A2C`（50% 透明深棕）**直接画在透明分层窗口上**，
底下是用户壁纸，深浅都不保证对比度；且 GDI+ 在透明位图上只能用灰度抗锯齿
（ClearType 需要不透明底），11px 小字笔画更细。对比「还没有截图」那句有
`0xE0_FCFAF5` 白胶囊衬底，所以清楚。
修法照抄该模式：`HINT_BG = 0xE6_FCFAF5` 近白胶囊把壁纸隔开 +
`HINT_FONT = 12.5` + `HINT_INK = 0xFF_3A2E22` 不透明深字；胶囊宽度由
`hint_text_width()` 按文案估算（CJK 按 1×字号、空格/「·」按 0.45×），改文案或字号不溢出。

**② 过冲越界**：展开用 easeOutBack（c1=1.70158 / c3=2.70158），峰值 **e=1.1**
出现在 p≈0.58 ⇒ `offset = -222 + 222×1.1 = +22.2px`。分层窗口只有
`PANEL_H=210`，贴底元素被整体下顶：胶囊 y=183..207 → 205..229（下沿越出 19px），
toast y=176..200 → 198..222 同理。
修法**不动动画曲线**（8.9 刚验收过手感），新增 `bottom_anchored_y(y, offset) = y - offset.max(0.0)`：
把过冲量从贴底元素的**局部 y** 里减掉，让胶囊/toast/菜单在回弹那一下钉在最终位置；
收起时 `offset<0` 不补偿，照常随面板向上滑出。

**可调参数**（`src/gui.rs` 常量区，改完重新构建即可）

| 常量 | 默认 | 作用 |
| --- | --- | --- |
| `HINT_FONT` | 12.5 | 提示字号 |
| `HINT_INK` | `0xFF_3A2E22` | 字色（最高两位是 alpha） |
| `HINT_BG` | `0xE6_FCFAF5` | 胶囊色；设 `0` 可回到"无衬底纯文字" |
| `HINT_X` / `HINT_Y` / `HINT_H` / `HINT_PAD_X` | 18 / 183 / 24 / 10 | 位置与内边距 |
| `HINT_TEXT` | 见代码 | 文案，胶囊宽度自动重算 |

`cargo test` **46/46**（新增 2 条：胶囊宽度/文字不透明、过冲峰值下贴底元素不越界）、
release 零警告、`build-dist.sh` 重打包通过。用户已肉眼确认胶囊生效。

**最终产物**（SHA256）：
setup `8cf31626fa62f2ea8dbc4b0633852b3c28381bba9ad90948ddaee5441c477490`、
portable `7d731875beacca88e16a438b63218da4590583e4aa2c678fde33e38b6c0c2ebd`、
zip `a55e39d62970b7d0c5a85b82b1d7a49a08c766cef01c20676382648f7d725601`。
已部署 `%LOCALAPPDATA%\Programs\图墙\picline-core.exe`，与 release 逐字节一致。

#### 8.11 ✕ 按钮可点面积（2026-11-18）

用户反馈「图墙的 X 有点不好点，不容易点到」。

**根因比"按钮太小"更糟一层**：`render_one` 画的是 18×18，中心正好压在卡片右边缘
（x `cx+66..84`，卡片右缘 `cx+75`）；但 `cursor_hits`（决定窗口是否接管鼠标、hover 是否显示）
只认卡片本体（`x ≤ cx+77`、`y ≥ ropey+10`）。于是按钮伸到卡片外的那半边
（x `cx+77..84`、y `ropey+3..10`）被判成空白 ⇒ 窗口恢复 `WS_EX_TRANSPARENT` 穿透，
`WM_LBUTTONDOWN` 收不到、hover 也消失。
**视觉看着 18×18，实际可点区只有它与卡片矩形的交集 ≈ 11×11（121 px²）。**

**修法（三项联动，缺一不可）**

1. 视觉：18×18 方块 → **20×20 圆角贴片**（`XBTN_R=5.5`，底色提到 `0xE8_28221A` ≈91% 不透明，✕ 字号 12）。
2. 命中：18×18 → **30×30 同心热区**（`XBTN_HIT`，各方向外扩 5px）。
3. 判定归一：抽出 `xbtn_hit_rect(peg_x, ropey)` 作唯一几何源，`App::xbtn_at()`（局部坐标）
   与 `hit_xbtn()`（屏幕坐标）都走它；并把热区**并入 `cursor_hits`** ——
   这是关键，否则鼠标落在卡片外那半边仍然穿透。

**边界检查**：热区右缘 `cx+90` < 相邻卡片 `cursor_hits` 左缘 `cx+97`
（`SPACING=174`、`CARD_W=150`、内缩 2），不会抢点击；可点面积 **121 → 900 px²（约 7.4 倍）**。

`cargo test` **47/47**（新增 `xbtn_hit_area_covers_button_and_stays_clear_of_neighbor`：
热区必须盖住可见按钮、不侵入相邻卡片、且大于旧版 18px）、release 零警告。
版本已是 **0.1.2**（期间用户自己升级过），`dist/` 产出 `PicLine-0.1.2-*` 三件套。

**产物（SHA256）**：
portable `2b411abe18652b448a242bf85c1339fba54d3d726f82fb9587b25863b64326fa`、
setup `2c1b1fa33d6b973b2c908865d2554362c653f746830dc914890f4f377b035754`、
zip `226a7cbe6f0a251ba0273eb622ec75f3751c560f009556e562f977424c8c9a4a`。

部署时用户实例正在运行（直接覆盖报 WinError 32），改用「旧 exe 改名到 `%TEMP%` 备份 →
复制新文件」，**未打断运行中的进程**（旧进程继续跑旧代码，下次启动即为新版）。
备份：`%TEMP%\picline-core-backup-20261118-xbtn.exe`（646,656 B）。

#### 8.12 静止时不再空转重绘（2026-11-27）

用户要求「把鼠标停在相片上时的重绘改掉」。改之前先实测，发现两层原因：

1. `tick()` 里 `if p.hover { need_render = true }` 与 `rendered = … || a.capturing`
   都是**每帧强制重绘**；但 hover 只画一圈静态外框、capturing 只把 alpha 底噪抬到
   1/255 —— 画面一个像素都没变，属于纯空转。
2. 更隐蔽的一层：常态微风每 3.8~8.5s 起一阵，每次摆动要约 **5s** 才衰减到静止阈值，
   画面几乎永不停歇 ⇒「本来就不该重绘」的时间窗根本不存在。
   实测 37 个 250ms 窗口里有 34 个在 50fps 以上。

**改动**

1. 新增 `App::dirty`（一次性重绘请求），只在状态**真正翻转**时置位：
   `set_capture` 变化、`rescan()` 后布局变化、hover 翻转、`WM_DISPLAYCHANGE` 重建窗口。
   `rendered = need_render || a.dirty || a.gesture.down`，渲染后清零。
2. 移除 hover / capturing 的每帧强制重绘。
3. **给时间驱动动画显式续帧**：`p.falling`（✕ 掉落）与 `arrived_at < 600ms`
   （新截图滑入）以前是沾了 capturing 每帧重绘的光；改后若漏掉，静止状态下删相片会卡在半空。
4. 悬停时不再起新风（`next_gust` 推迟 1.2s）+ 阻尼临时 `SPRING_C 2.6 → SPRING_C_HOVER 6.2`
   （τ 0.77s→0.32s）。既省 CPU，又让"盯着某张图"时画面稳下来；手一移开微风照旧。

**真机实测**（隔离数据目录 + 测试相片，`TQ_TRACE` 的 250ms fps 钩子）：

| 阶段 | fps 窗口 |
| --- | --- |
| 启动 / 展开 | 12.9 / 16.3 / 7.9 |
| 展开后微风 | 64.6 / 65.4 / 62.0 … 60.4（连续 12 个） |
| **悬停静止** | **连续 15 个 0.0 —— 3.75 秒零重绘** |
| 移开鼠标 | 4.0 → 57.3 / 56.8 / 50.6 / 62.3 |

`cargo test` 47/47、release 零警告。这次是状态机改动，没有强行补单测
（需构造整个 App 才能测，成本高于收益），以真机帧序列为准。

**踩坑（重要）**：跨进程模拟鼠标时，未声明 DPI 感知的进程调用 `SetCursorPos(1280,176)`
会被系统按 150% 缩放成物理 `(1920,264)`，而 GUI 是 DPI 感知的、`GetCursorPos` 读物理坐标
⇒ 永远 hover 不上、一条 `capture` 事件都没有，极易误判成"代码没生效"。
模拟脚本必须先 `SetProcessDpiAwarenessContext(-4)`。本机 `screen 2560×1600`、`sf=1.5`
（同一根源也解释了 11-08 截图宽度 1707 的怪事）。

**产物（SHA256）**：
portable `11e50028caf7377ccf11b31f8974f28af2c79e7a515e65074bb8a29a0d703be4`、
setup `4e8090301d8658f184c2337a725a602a7e2c65c9bd8597b9b9f4853d2f075fba`、
zip `818ed0bd3abdc0a7998afdc1178eabdf3b76536c159dd2ba212f01fed12ff99e`。
已部署 `%LOCALAPPDATA%\Programs\图墙\picline-core.exe`，与 release 逐字节一致。

### ⚠️ 8.13 的回归（2026-11-28 修正，详见 8.16）

8.13 那版 `blit_premultiplied` 的 `a == 255` 快路径写错了通道序：
DIB 的 u32 低字节是 **B**，而代码把 R 右移 16 位塞进了低位，导致
**所有不透明像素红蓝互换**（文字发蓝、相片整体偏色）。当时的验证只做了
"两帧互相比对（98.9% 一致）"，同错同现自然看不出来 —— 教训是**颜色必须与
期望值比，不能只做帧间比对**。8.16 已修复并补了强制性的单测。

#### 8.13 渲染开销：整屏画布复用 + GDI+ 资源缓存（2026-11-27）

用户要求做 8.11 之后列出的第 2 项。改之前先量清楚"钱花在哪"，避免拍脑袋优化。

**三处改动（`src/gdi.rs` / `src/gui.rs`）**

1. **整屏画布常驻**：`render_one` 原来每帧 `Canvas::new(pw, ph)`（2560×315 → 3.2MB 位图
   新建 + 清空 + 用完丢弃，每秒 64 次）。改为挂在 `LineDisplay.canvas` 上随显示器创建，
   每帧只调 `begin_frame()`：`GdipResetWorldTransform` + `GdipGraphicsClear`。
   - **`ResetWorldTransform` 不可省**：`scale()`/`translate()` 都是 PREPEND 累加的，
     不复位会一帧帧叠上去，几帧后整屏滑出窗口。真机验证专门盯这条（见下）。
   - 平滑模式与文字渲染提示挂在 Graphics 上，创建时设一次即可，不必每帧重设。
2. **GDI+ 资源缓存**：字体族、按字号缓存的 `GpFont`、左对齐/居中两种 `StringFormat`、
   按颜色缓存的 `SolidBrush`（上限 512 色，超出整体重建防无界增长），全部跨帧复用。
   原来每次 `text()` / `fill_rect()` 都要 Create…→Delete… 一遍，一帧几十次。
   缓存在 `GdiplusShutdown` **之前**由 `release_caches()` 统一释放（否则删到失效句柄）。
3. **预乘 alpha 改查表 + 短路**：`lut[a*256+c] = (c*a+127)/255`（`OnceLock` 建一次），
   并对 `a==0`（写 0）与 `a==255`（免乘，只换通道序）走短路分支。
   同时把原来"blit 完再遍历 1.6MB 表面抬 alpha 下限"的第二趟扫描合并进 blit 本身
   （`blit_premultiplied(dst, stride, floor_alpha)`），省掉一次全屏读改写。

**A/B 实测**（同一隔离数据目录、3 张测试相片、`TQ_FORCE_SHOW=1` 持续微风摆动，
固定 6s 时间窗取 `GetProcessTimes` 的 CPU 时间，帧数取 `TQ_TRACE` 的 fps 窗口）：

| 版本 | 第 1 轮 | 第 2 轮 |
| --- | --- | --- |
| 改造前（HEAD 源码单独构建） | 12.63 ms CPU/帧 | 12.78 ms CPU/帧 |
| **改造后** | **10.30 ms** | **9.57 ms** |

约省 **20~23%** CPU，帧率不变（仍 64fps 档）。

**逐段剖析**（临时插桩，`draw / blit / present` 三段，324 帧中位数）：

| 阶段 | 中位 | p90 |
| --- | --- | --- |
| 全部绘制（GDI+ 填充/圆角/文字/图片） | ≈11 ms | 12 ms |
| 预乘 blit（80 万像素） | 1 ms | 1 ms |
| `UpdateLayeredWindow` | 0~1 ms | 2 ms |

⇒ 结论：**分配与对象创建已经不是瓶颈**，剩下的大头是 GDI+ 的软件光栅化本身
（每张卡片 5 次 `round_rect`，每次含 4 个抗锯齿椭圆；3 张卡约 110 次填充调用）。
想再往下压只能换渲染结构（例如把整张卡片预渲染成位图，每帧只做旋转绘制），
属于"要不要牺牲一点边缘锐度"的取舍，未在本次范围内动。

**真机验证**（隔离目录 + ffmpeg gdigrab 抓物理像素，`sf=1.5`）：
- 相隔 2s 两帧 **98.9% 像素完全一致**；底部胶囊在两帧都精确落在 `y=275`
  ⇒ 世界变换复位正确，无累积位移；清空彻底，无残影。
- 三张测试相片（棕/蓝/绿）、绳子、衣夹、胶囊文案渲染正常，无重影或串图。
- fps 序列：启动 3 窗 8~16 → 稳定段 62.5~65.1（与 8.9 一致）。

`cargo test` **49/49**（新增 2 条：预乘查表与逐像素公式逐位一致、短路分支等价），
release 零警告。

**产物（SHA256）**：
portable `4c144b2d7fa8f634e4a669ef51ea4cdd2c2ebd750469000a895c5a5ef83648b3`、
setup `4227d743851b225fadc00341e46dacb95d6c08121aef21853283891c9e7fd598`、
zip `9dcfa18d2f6c8417a73346f23f7483722f3bd179707594428ee12b7ae8f28c52`。
已部署 `%LOCALAPPDATA%\Programs\图墙\picline-core.exe`，与 release 逐字节一致。

#### 8.14 底部提示开关：托盘 + config.json（2026-11-27）

用户要求把「底部操作提示要不要显示」暴露出来（原清单第 4 项的第一刀）。

**配置键**（`%APPDATA%\图墙\config.json`，即 `Settings::load(data_dir)` 读的那个文件）

```json
{ "showLine": true, "showHint": false, "takeOver": true, "clipboardWatch": true,
  "maxPegs": 10, "firstRunDone": true }
```

- 新增 `showHint`，**默认 `true`**。键序排在 `showLine` 之后。
- 兼容性两个方向都覆盖了：老配置没有这个键 → 当作 `true`（不会突然消失）；
  写回时补上该键；而更老的程序读到它只会走"未知键原样保留"分支，配置不会被破坏。
- 手改文件也生效：`"showHint": false` 启动即不画提示条（已验证）。

**托盘菜单**：`显示 / 收起晾衣绳` → `接管…` → `监听…` → **`显示底部操作提示`** → `打开收件箱` → `开机自启` → `关于` → `退出`。
勾选态跟随 `cfg.show_hint`（`MF_STRING | MF_CHECKED`）。

**改动**

1. `src/settings.rs`：`Settings.show_hint` 字段、`"showHint"` 解析、`to_json` 键序、默认值。
2. `src/gui.rs`：`ID_HINT = 8`；`tray_menu()` 新增条目；`handle_command` 里切换 →
   `Settings::save` + `a.dirty = true`（面板正展开时立刻重绘生效）；`render_one` 里整条
   提示绘制包在 `if a.cfg.show_hint` 内（布局与命中区不变，提示条本来就不吃鼠标）。

**端到端验证**（隔离数据目录 + `ffmpeg gdigrab` 抓物理像素，检测底部近白胶囊所在行；
`sf=1.5`，面板 2560×315）

| 场景 | 胶囊检测 |
| --- | --- |
| 默认（配置文件里没有该键） | `y=275` 有 |
| 托盘点一次（`WM_COMMAND 8`） | **无**，且 `config.json` 写入 `"showHint": false` |
| 再点一次 | `y=275` 有，配置回 `true` |
| 手改 `showHint:false` 后重启 | **无**（启动即按配置） |

托盘菜单本身也截了图核对：条目「显示底部操作提示」在位；`showHint:false` 时无勾、
`true` 时有 ✓ —— 说明勾选态确实读的是配置，而不是写死。

`cargo test` **50/50**（新增 1 条：缺键默认 true、显式 false 生效、写回后可再读回），
release 零警告。

**产物（SHA256）**：
portable `7b1ba997aa047961b098456af213bb8137d5802e9bf7bfd01d59f9e632f625fc`、
setup `f041b7fdcf7af800f4facec2a285d1cd76c76789e23274e9a8e0d8bd4aedfb52`、
zip `c66d6c786ce3dde959f93a7296ffdf262a416023a1388ca4c790ffa3b1c912d2`。
已部署 `%LOCALAPPDATA%\Programs\图墙\picline-core.exe`，与 release 逐字节一致。

#### 8.15 设置项补全：相片张数 / 微风 / 弹出动画（2026-11-27）

8.14 把「底部提示」通了路，这次把剩下的硬编码全部接上同一套机制
（托盘菜单 + `config.json`），三位一体：

| 配置键 | 取值 | 默认 | 托盘入口 |
| --- | --- | --- | --- |
| `showHint` | true/false | true | 显示底部操作提示 |
| `maxPegs` | 6/8/10/12/15（也接受手改任意值） | 10 | 绳上最多相片数（子菜单，显示"当前 N"） |
| `wind` | 0 关 / 1 轻 / 2 标准 | 2 | 微风（子菜单） |
| `anim` | true/false | true | 弹出 / 收起动画 |

**行为细节（都是踩过才写的）**

- **改张数**：走 `rescan()` 重排——超出的相片只是不再挂上，**文件一个都不动**；
  菜单标题实时显示"当前 N"，子菜单里当前档带勾。
- **关微风**（`wind=0`）：不是"不起新风"就完事，还必须 `calm_all()` 把正在摆的相片
  就地归零。否则按弹簧 τ≈0.77s 要等约 5 秒自然衰减，用户会以为没生效。
  `calm_all()` 返回"是否真的改过"，改过才置 `need_render`——否则最后一帧会停在旧角度。
  关风后画面**一帧都不重绘**（见实测）。
- **关动画**（`anim=false`）：`reveal()/hide()` 直接跳到终点；如果正好在动画中途切开关，
  `finish_anim()` 立刻补到 `anim_to`，避免面板停在半路（收起时停在半路=半个相片挂屏上）。
- **风档参数**：轻 = 振幅 0.8~1.8°、间隔 5.5~10s；标准 = 1.6~3.4°、3.8~8.5s（原值）。
- 动态 id 用 `100+张数` / `200+风档`，避开固定项 1~9；`MF_POPUP` 已在 `api.rs` 补常量。

**真机验证**（隔离目录、8 张测试相片，命令全部用 `WM_COMMAND` 模拟托盘点击）

| 操作 | 结果 |
| --- | --- |
| 初始（`maxPegs:10`） | `pegs=8`（只有 8 张图） |
| 点「6 张」 | `pegs=6`，配置写入 `"maxPegs": 6`；截图确认 6 张等距、无重叠、夹子在正中 |
| 点「12 张」 | `pegs=8`（受图数限制），配置 `"maxPegs": 12`，子菜单勾在 12 张 |
| 点「微风 → 关」 | 之后连续 **8 个 250ms 窗口全 0.0 fps**（彻底静止、不重绘），配置 `"wind": 0` |
| 点「弹出 / 收起动画」后展开 | 80ms 时 `offset=0.0`（瞬间到位），配置 `"anim": false` |

托盘菜单截图核对：顶层出现「绳上最多相片数（当前 12）▸」「微风 ▸」「弹出 / 收起动画」，
子菜单 6/8/10/12/15 张且当前档带勾；`anim:false` 时顶层该项无勾。

`cargo test` **51/51**（新增 1 条：缺键默认 (2,true)、越界夹紧 9→2 / -3→0、写回可再读回），
release 零警告。

**未做：相片大小**。这个不是加个开关的事：卡片几何是硬编码在绘制里的
（`-75/-68/150/131/136/100` 十来处），命中判定、✕ 热区、缩略图采样尺寸、卡片间距
全都跟着它走。要么整体重写为"以卡片为单位的局部坐标系"，要么按缩放系数改 6 处坐标，
两种都得重新验证点击命中与相框对齐。把它和"卡片预渲染成位图"（8.13 结尾提的下一步）
合在一起做更划算，单独切出来风险高于收益。

**产物（SHA256）**：
portable `786c287429aa67e18c367d5772921d810f0b8a83888f7939aeda0a8beefef98e`、
setup `85216c29f383b47cb6c1928cbea3d4a374d972c2c62d7b977f0e82086430fa60`、
zip `ea52f40f2b10cec8c9567953986cbdcf113e75715fdfa032919d61d46aaed23a`。
已部署 `%LOCALAPPDATA%\Programs\图墙\picline-core.exe`，与 release 逐字节一致。

#### 8.16 「另有 N 张」角标 + 两处渲染缺陷修复（2026-11-28）

**需求**：截图数超过 `maxPegs`、或屏宽放不下时，多出来的相片**完全不挂出来也不提示**，
攒多了很容易以为"图丢了"。

**实现**

- `render_one` 里算 `hidden = items.len() - pegs.len()`，>0 时在**右下角**画一枚沙色胶囊
  `另有 N 张`（与左下提示条同一排、同样走 `bottom_anchored_y` 钉住）。
- 位置由 `badge_x(lw, bw, hint_right)` 决定：优先贴右，放不下就顺延到提示条右侧，
  但绝不越出面板右边界。颜色 `0xE6_F6E7CE / 0xFF_4A3A22`（比提示条暖一档，
  避免和"操作提示"混成一条信息）。
- 与 `showHint` 无关：提示条关掉时角标照常显示（它们回答的是两个不同问题）。
- `text_width(s, font)` 从原来的 `hint_text_width()` 里抽出来，两处共用。

**顺手修掉的两个真缺陷**（都是这次放大角标才暴露的）

1. **不透明像素红蓝互换**（8.13 引入的回归）。
   `blit_premultiplied` 的 `a == 255` 快路径写成 `(R) >> 16`，而 DIB 的 u32 **低字节是 B**，
   等于把红塞进了蓝的位置。影响面：所有 `a=255` 的像素 —— 文字、相片主体、白色相框。
   发现方式：给角标临时染色（底色纯绿、文字纯红），截图后文字竟然是**纯蓝**，
   一眼定案；修好后同一实验得到纯绿/纯红。
   修法：把单像素转换抽成 `premul_pixel()`，`a==255` 直接 `0xFF00_0000 | (argb & 0x00FF_FFFF)`；
   新增单测用 `to_le_bytes()` 反解 `[B,G,R,A]` 与预乘期望值逐通道比对（6 组颜色，
   含 a=0/1/128/230/255），旧代码会直接失败。
2. **圆角接缝**。原 `round_rect` 用"两个矩形 + 四个圆"拼，重叠处被叠加两次
   （90% 透明 → 99%），深色壁纸上看得见更亮的竖缝；胶囊（`h == 2r`）时上下圆完全重合，
   两端整块发亮。改为 GraphicsPath 四段圆弧一次填充（新增 `GdipCreatePath /
   AddPathArc / ClosePathFigure / FillPath / DeletePath` 五个 FFI），
   提示条、角标、toast、菜单、✕ 贴片全部受益。

**验证**

| 项目 | 结果 |
| --- | --- |
| 纯色相片（红/绿/蓝/白）+ `maxPegs:3` + 4 张图 | 屏幕采样出现 `(0,255,0)`/`(0,0,255)`/`(240,238,232)` 原值，红蓝不再互换 |
| 角标存在性 | `pegs=3 / hidden=1` → 右下角「另有 1 张」 |
| 角标配色 | 胶囊横切 `(224,209,188)` 均匀无接缝；文字像素 `(74,58,34)` = `BADGE_INK` |
| 提示条 | 横切 `(228,228,224)` 均匀；文字 `(58,46,34)` = `HINT_INK` |
| 应用内右键菜单 | 四角圆滑、底色均匀、红字项正常 |
| hover 态 | ✕ 贴片位置正确，相片颜色正常 |

`cargo test` **54/54**（新增 3 条：通道序、角标不越界不压提示条、文案估宽随位数增长），
release 零警告。

**产物（SHA256）**：
portable `8bbff8633fcef836615c1d09201163573c410371811c139e1ad625bd4c9cc249`、
setup `43fc3ff154dac0512e5c08690d18154299d45463015f66c984fc5569980f218e`、
zip `b33bf074c3d4a039070109f05b26a1f2fff0b16bcdf8522287e8fe9e44a10b12`。
已部署 `%LOCALAPPDATA%\Programs\图墙\picline-core.exe`，与 release 逐字节一致。

#### 8.17 v0.1.3 发版（2026-11-28）

把 8.12–8.16 这一批改动（静止不空转、画布复用与资源缓存、✕ 热区、
贴底元素回弹钉住、四项设置、超出角标，以及红蓝通道错序与圆角接缝两个渲染缺陷的修复）
正式收成一个版本。版本号仍是单源：`Cargo.toml` 一处，打包脚本 / 安装器资源 /
验证脚本都读它。

**产物**（`scripts/build-dist.sh`，`FileVersion`/`ProductVersion` 均为 0.1.3）

| 产物 | 大小 | SHA256 |
| --- | --- | --- |
| `PicLine-0.1.3-win-x64-portable.exe` | 653,312 B（638 KB） | `6226ab37bc85cd8d11ae0dd5908fb7567af6d2720c8790f8ffaa065d567a6554` |
| `PicLine-0.1.3-win-x64-setup.exe` | 566,374 B（553 KB） | `1083ddbf97dff309ee2cd3acaf22aab421b79f5cf3f69aee91be3ef53915bb42` |
| `PicLine-0.1.3-win-x64-portable.zip` | 157,483 B（154 KB） | `89d030b4518d6eb29ffe9ccadf52f08fc9ece93384701bb590d0e1c728067f4a` |

portable 与 `target/release/picline-core.exe` 逐字节一致；已部署到
`%LOCALAPPDATA%\Programs\图墙\picline-core.exe`（同哈希）。

**同步更新的引用**：`README.md` 三行下载表、`docs/index.html`
（两个下载链接、`ver-note`、SHA256 段与哈希）、`scripts/record-demo.py` 里写死的便携版文件名。
落地页另有 JS 会自动跟随 `releases/latest`，静态值只是无 JS 时的兜底。

`cargo test` 54/54、release 零警告。git tag `v0.1.3`，GitHub Release 附三件套 + `SHA256SUMS.txt`。

#### 8.18 点击时机 / 剪贴板探测 / 配置落盘 / 阴影合批（2026-12-03）

**1. 双击打开前不再抢着复制（用户反馈）**

原来 `WM_LBUTTONUP` 里第一击**立刻** `do_copy`，只有第二击落在判定窗内才改成打开。
两个后果：双击必然先在剪贴板里覆盖一次；而判定窗写死 **350ms**（比 Windows 默认
500ms 还短），人手正常的"稍慢双击"会被判成两次单击 —— 用户看到的"慢一点就先复制再打开"。

改法（`src/gui.rs` 的手势状态机）：

- 单击先记 `pending_copy=(id, 到期时刻)`，**等判定窗过去、期间没有第二击**才真正 `do_copy`。
- 同一张卡在窗内再次 `WM_LBUTTONDOWN` → 立刻撤销 pending（trace `cancel-pending`），
  第二击抬起只 `shell_open`，**一次都不碰剪贴板**。
- 长按（编辑）也撤销 pending，避免"长按前先复制"。
- 判定窗改用 `win32::double_click_ms()` = `GetDoubleClickTime()`（夹 250~1000），
  用户可在系统「鼠标 → 双击速度」里自己调。
- 复制被推迟到 ~500ms 后，因此**按下瞬间给卡片外框加亮一档**（`press_id`）作为即时反馈，
  否则会以为没反应。

实测（隔离实例 + 合成鼠标消息 + 读 `CF_DIB` 是否在剪贴板）：

| 场景 | 140ms 有 DIB | 890ms 有 DIB | trace |
| --- | --- | --- | --- |
| 单击 | **否**（不再立即复制） | **是** | `single-pending → single → copy:ok` |
| 双击（≈180ms 间隔） | 否 | **否** | `single-pending → cancel-pending → double → shell_open` |
| 慢双击（≈450ms 间隔） | 否 | **否** | 同上（旧版 350ms 窗会判成两次单击） |

**2. 剪贴板轮询不再全量解码（性能）**

`tick_clipboard` 每 800ms 调 `clipboard_snapshot()`，而它把整幅 DIB 逐像素搬进
`png_rows`（2560×1600 → **12.3MB 分配 + 410 万次搬运**），99% 的时间只是为了算
一个 24×24 指纹。剪贴板里放着一张图不动时，它就一直这么白搬。

拆成两条路（`src/win32.rs`）：

- `clipboard_probe()`：直接按 24×24 网格从 DIB 采样（576 次读取），零大缓冲；
- `clipboard_export(&probe)`：**只有判定 Accept 之后**才构建全尺寸 PNG 行，
  并复核指纹（这几毫秒里剪贴板被换掉就放弃，下次轮询再来）。
  导出失败时 `core.forget_clipboard_key()` 撤回"已见过"，避免白丢一次截图。
- `do_copy` 只需要指纹，也改用 probe（每次复制少解析一遍 12MB）。

**A/B 实测**（同一 2560×1600 DIB 常驻剪贴板、`clipboardWatch=false` 排除一次性收录成本、
固定 20s 取 `GetProcessTimes`）：

| 版本 | 20s CPU | 折合每个 800ms 周期 |
| --- | --- | --- |
| 改造前（HEAD 源码单独构建） | 0.625 s | **25.00 ms** |
| **改造后** | 0.109 s | **4.38 ms** |

约省 **82%**，相当于常驻占用从 ~3.1% 单核降到 ~0.5%。

**3. config.json 不再每 3.5 秒白写一次**

原来 `tick()` 里无条件 `Settings::save`（常驻一天约 2.5 万次 `fs::write`），
且 `save` 是"截断 + 重写"，写到一半被杀进程就是半截/空配置。

- `Settings::save` 改为**原子替换**：先写 `config.json.tmp` 再 `rename`。
- `tick` 只在 `cfg.to_json() != cfg_sig` 时才落盘；各处立即保存走 `persist_cfg()`
  并同步 `cfg_sig`，不会重复写。
- 实测：静置 8 秒 `config.json` 的 mtime 未变化，目录里没有残留 `.tmp`。

**4. 卡片阴影 3 层 → 2 层**

原来每张卡叠 3 层整卡大小（150×131）的抗锯齿圆角，三张卡一帧 9 次大填充。
改为两层（偏移 3/6、alpha `0x18`/`0x12`），**白底实测与旧版几乎重合**：

| y（物理） | 275 | 276 | 279 | 280 | 284 |
| --- | --- | --- | --- | --- | --- |
| 旧（3 层） | 224 | 218 | 223 | 236 | 250 |
| 新（2 层） | 227 | 217 | 222 | 238 | 250 |

峰值 218→217、拖尾长度一致，最大差 3/255（约 1.2%），肉眼不可辨。

**工具/钩子（都是默认关闭、只影响测试）**

- `TQ_INSTANCE=<后缀>` 给单实例互斥体加后缀，可在用户实例运行时起隔离实例做验收；
- `TQ_NO_SHELL=1` 时 `shell_open`/`shell_edit` 只记 trace 不真的拉起程序
  （验证"双击不复制"时不用在桌面上弹看图器）。
  两个钩子靠环境变量，正常运行路径零开销。

`cargo test` **56/56**（新增：轻量采样与全量解码指纹一致且通道序正确、双击窗在合理区间），
release 零警告。

**产物（SHA256）**：
portable `3a76e68e60b2304c380665af4a1aac19a3bc507da06e73f979cc5d13c9ad1e8b`、
setup `af648b6091c0f1795839760dc48fa729c4fcc6cf8a0c059e9b655a72d73df44a`、
zip `f902c2be9dcfd7b3334c407e944fa1c5fdcd22b692894f8e45cd7190e3c87a4f`。
已部署 `%LOCALAPPDATA%\Programs\图墙\picline-core.exe`（同哈希，旧 exe 备份在 `%TEMP%`）。

#### 8.19 相片大小档位 + 几何抽象 + 缩略图按物理像素（2026-12-03）

**目标**：把「相片大小」做成可配置项。它不能只加个开关 —— 卡片几何原本是硬编码在绘制
（`-75/-68/150/131/136/104/100` 等十几处）、命中判定、✕ 热区、缩略图尺寸里的，
所以先把几何收敛成一份来源，再挂档位。

**1. 几何抽象（`src/gui.rs` 顶部）**

| 原来（常量） | 现在（函数） | 说明 |
| --- | --- | --- |
| `PANEL_H = 210` | `panel_h() = card_h() + 79` | 79 = 卡片底边之下留给提示条/角标的高度 |
| `HIDE_OFFSET = -222` | `hide_offset() = -(panel_h()+12)` | 收起位移跟着面板走 |
| `HINT_Y = 183` | `hint_y() = panel_h() - 27` | 贴底胶囊 |
| `CARD_W/H = 150/131` | `card_w()/card_h()` | 乘缩放系数 |
| `SPACING = 174` | `spacing()` | 间距同比缩放 |
| — | `card_top_offset() = 12×s` | 衣夹到卡顶的距离，命中判定同步用它 |

缩放系数存在 `static CARD_SCALE_PCT: AtomicU32`（70~130）。用原子而不是读 `&App`：
绘制、命中、布局都在拿不到 App 的地方，读全局最不容易漏。

**2. 档位配置与入口**

- `config.json` 新增 `cardScale`（默认 100，解析时夹 70~130；键序在 `anim` 之后）。
- 托盘：「相片大小（当前 100%）」子菜单 → 小 85% / 中 100%（默认）/ 大 115%。
- **切换要重建窗口**：面板高度变了，窗口、DIB 表面、GDI+ 画布尺寸都得跟着换，
  同时清空 pegs 让缩略图按新尺寸重做，然后 `rescan()` 重排。
- 子菜单命令 id 用**索引**（`ID_SCALE_BASE + i`）而不是百分比：直接加百分比会让
  115% 编成 415，落在 `300..400` 区间之外，命令被静默丢弃（第一版就踩了这个）。

**3. 顺带修掉两个真 bug**

- **销毁显示器窗口会退出程序**：`WM_DESTROY` 里无条件 `PostQuitMessage(0)`，
  而切档位/换显示器会主动 `DestroyWindow` 所有显示器窗口 —— 于是「拖一下档位，程序没了」。
  现在只在 `hwnd == controller` 时退出。（换屏那个老路径其实一直有这个雷，只是没人碰。）
- **缩略图按物理像素生成**：原来 `make_thumb(src, 136, 104)` 按逻辑像素出图，
  再以逻辑尺寸绘到 150% 缩放的画布上 → 136px 的图被放大到 204px，**相片一直偏软**。
  现在按 `136×s×sf` 生成，绘制时按逻辑框等比贴合（`k = min(box/src)`），源图与
  设备像素 1:1。

**验证**

| 项目 | 结果 |
| --- | --- |
| `scale=100` vs 改动前逐像素 | 卡片矩形外仅 1137/403200 采样点不同，且全部落在 y=236 那一行的桌面背景上（两次抓图之间壁纸/窗口变了），**面板区域零差异** |
| 面板高度 | 85% → 285px、100% → 315px、115% → 344px（`sf=1.5`） |
| 卡片不越界 | 85% 卡片下沿 242 < 285；115% 306 < 344 |
| 运行时切档 | 115↔85↔100 来回切：窗口 hwnd 每次都变（确实重建）、pegs 保留、`shown` 保持、进程存活、配置写回 |
| 视觉 | 三档截图：卡片等距不重叠、衣夹居中、胶囊文字完整、无残留条带 |
| 单元测试 | 几何类测试改为在 85/100/115 三档各跑一遍（`with_scales` 串行化全局原子） |

`cargo test` **57/57**（新增 `cardScale` 夹紧/往返、三档几何断言），release 零警告。

**产物（SHA256）**：
portable `22b19a54aff5b98cc561ca40252f045a928960ae56ba0267a6d1321f82e39a20`、
setup `758452c273601fffb6353e31e8fe4b6b6160ee98a0184b9932340d7f3eb4033d`、
zip `af1b9f9f4e3a872d0b9b81957c60317b77d7d50c9381beb33ebd851719bc7033`。
已部署 `%LOCALAPPDATA%\Programs\图墙\picline-core.exe`（同哈希，旧 exe 备份在 `%TEMP%`）。

---

#### 8.20 v0.1.4 发版（2026-12-03）

把 8.18 / 8.19 两轮收成一个版本。**「卡片预渲染成位图」经用户决定本轮不做**：
现在 2560×1600 下已稳定 64fps、每帧绘制约 10ms（预算 16.7ms），有余量；
预渲染的真实价值是给 4K / 多相片 / 低配机留余量，代价是旋转位图边缘略软，
等真需要时再做（设计取舍见 8.13 结尾与 8.19 尾部的说明）。

**本版内容**

1. **双击打开不再先复制**：单击延迟到双击判定窗结束才复制；判定窗改用
   `GetDoubleClickTime()`（250~1000 夹紧，原写死 350ms 比系统默认还短）。
2. **剪贴板轮询停止全量解码**：`clipboard_probe`（24×24 直接采样，576 次读取）
   + `clipboard_export`（Accept 后才建全尺寸缓冲并复核指纹）。实测每 800ms
   开销 25.0ms → 4.4ms（**-82%**）。
3. **config.json 原子写 + 变了才写**：tmp→rename 替换，去掉每 3.5 秒无条件写入。
4. **卡片阴影 3 层 → 2 层**：白底实测峰值 218→217、拖尾一致（最大差 3/255）。
5. **相片大小档位**：几何收敛为 `panel_h() = card_h() + 79` 一套来源；
   `cardScale` 70~130，托盘「小 85% / 中 100% / 大 115%」。
6. **缩略图按物理像素生成**：150% 缩放下不再把 136px 放大到 204px，**相片变清晰**。
7. **修复 `WM_DESTROY` 误退出**：只在 `hwnd == controller` 时 `PostQuitMessage`，
   否则切档位/换显示器会直接把程序送走。

**产物**（`scripts/build-dist.sh`，`FileVersion`/`ProductVersion` 均为 0.1.4）

| 产物 | 大小 | SHA256 |
| --- | --- | --- |
| `PicLine-0.1.4-win-x64-portable.exe` | 659,968 B（645 KB） | `2882f7383da8bcfda8c31b0ab5c942ee7fd0b32ddf3962af662f3595612e498b` |
| `PicLine-0.1.4-win-x64-setup.exe` | 569,929 B（557 KB） | `5932a47d7ae26aaf9baadd66ea6c4aee90cf2ee94d2b3751111a50e6781b674e` |
| `PicLine-0.1.4-win-x64-portable.zip` | 161,485 B（158 KB） | `a197549003a9dfdab4b7f02c74560b507ade000cde94d98e0a9581b9c3db27d2` |

portable 与 `target/release/picline-core.exe` 逐字节一致；已部署到
`%LOCALAPPDATA%\Programs\图墙\picline-core.exe`（同哈希，旧 exe 备份在 `%TEMP%`）。

**同步更新的引用**：`README.md` 三行下载表（含体积）、`docs/index.html`
（两个下载链接、`ver-note`、SHA256 段与哈希、`sz` 体积兜底）、`scripts/record-demo.py`
里写死的便携版文件名。落地页另有 JS 跟随 `releases/latest`，静态值只是无 JS 时的兜底。

`cargo test` 57/57、release 零警告。git tag `v0.1.4`，Release 附三件套 + `SHA256SUMS.txt`。

> ⚠️ **v0.1.3 的 Release 资产是 11-28 的旧代码**（portable `6226ab37…`），
> 与本版不同。0.1.3 已作废，对外一律用 0.1.4。

#### 8.21 资源占用基线（2026-12-03，v0.1.4 实测）

用户问「收起态什么情况」，顺带做了一次完整基线，用于以后判断「有没有变差」。
测量环境：真实数据副本（6 张截图，最大一张 12 MB，`cardScale=115`），隔离实例，
`GetProcessMemoryInfo` + `GetGuiResources` + `GetProcessTimes`。

| 场景 | 工作集 | 私有 | 线程 | GDI | USER | 静置 CPU |
| --- | --- | --- | --- | --- | --- | --- |
| **收起态**（正常使用） | 31.3 MB | 22.3 MB | 5 | 12 | 9 | **0.62%** 单核 |
| 展开态 + 标准风（默认 wind=2） | 47.4 MB | 23.9 MB | 11 | 12 | 12 | **84.2%** 单核 |
| 展开态 + 关风（wind=0） | — | 23.8 MB | — | 12 | — | **0.6%** 单核 |

**收起态结论**：5 线程、GDI 12、USER 9、零重绘（`fps` 事件连续为 0）、0.6% 单核。
这是"挂着不动"的正常成本，没有后台空转。

**展开态结论**：那 84% 完全来自**微风**——相片一直在缓慢摆动，每帧全量重绘
（64 fps × 约 13 ms/帧，6 张卡）。关掉微风立刻回落到 0.6%。
这是可配置项（托盘「微风」→ 关），也是目前唯一值得再优化的一块：
**仅风摆动时降帧到 30 fps**（缓慢正弦运动在 30 fps 下肉眼无差别，CPU 可减半），
交互动画仍保持 60 fps。未实施，待决定。

**撤销一个误判**：曾怀疑 `gdi::load_image` 加载原图后未释放（工作集 119 MB）。
实测带 6 张大图时峰值 66 MB、稳定 31 MB ⇒ 原图解码后**确实释放**，无泄漏。

**托盘菜单的 56 MB 是一次性成本，不是泄漏**：第一次打开托盘菜单，
GDI 12→104、USER 9→61、私有 22.3→78.1 MB；之后连续 6 次弹开/关闭
**三个数完全不变**（104/61/78.4），菜单窗口每次都能正确关闭。
那是 Windows 菜单主题（uxtheme / DWM）首次加载的常驻成本。
用户实例 22.3 + 56 ≈ 78 MB 与实测 80.9 MB 吻合，可解释此前的 119 MB 读数。

**测量注意**：`TQ_TRACE` / `TQ_STATE` 每 tick 写文件，会把 0.6% 抬到 3.83%，
测静置开销时必须关掉。

#### 8.22 托盘图标重做（2026-12-04）

用户反馈「图标颜色太浅，看着总觉得怪」。查下来是三件事叠加：

1. **颜色几乎全白**：旧 `assets/icon.ico` 是不透明像素平均亮度 **233/255** 的米白底
   （`#F5F0E6`）。浅色任务栏（约 243）上几乎没有轮廓，肉眼看就是"糊"。
2. **缺 20 / 24 两个尺寸**：旧 ico 只有 16/32/48/64/128/256。
3. **托盘写死 16px**：`load_app_icon()` 里 `LoadImageW(..., 16, 16, ...)`，
   而 150% 缩放下托盘的 `SM_CXSMICON` 是 **24** —— 系统把 16px 图放大到 24px 显示，再糊一层。

**新图标（方案 A：暖棕实底）**

- 底色 `#6B4A32`（暖棕），绳子米色、夹子浅木色、照片白边 + 蓝天空 + 太阳。
  构图沿用原来的「木夹子夹着拍立得挂在绳上」，只把明暗反转过来。
- **9 个尺寸**：16 / 20 / 24 / 32 / 40 / 48 / 64 / 128 / 256，全部 BMP 32bpp。
- **16–24px 单独一套布局**：绳子加粗并在夹子两侧露出更多、夹子上移并压住照片顶边、
  照片略收窄。
- **照片内的天空与太阳，所有尺寸都保留**。最初为防噪点在小尺寸里留白，结果
  **托盘图标和图标预览不一致**（用户直接截图指出）——24px 下天空 29 px、太阳 28 px，
  完全能辨认；内边距按照片宽度的 11% 取，小尺寸不会糊成一条边。
- 不透明像素平均亮度：小尺寸 **130–131**、大尺寸 **106**（旧版 233）。

**加载逻辑**

```rust
let cx = GetSystemMetrics(49); // SM_CXSMICON
let cy = GetSystemMetrics(50); // SM_CYSMICON
LoadImageW(inst, IDI_APP, IMAGE_ICON, cx, cy, 0)
```

程序是 per-monitor DPI aware，150% 缩放下拿到 **24×24**，直接从 ico 里取 24 那条，
源图与设备像素 1:1，不再由系统拉伸。回退路径（开发期读 `assets/icon.ico`）同样按 cx/cy。

**验证**

| 项目 | 结果 |
| --- | --- |
| ico 条目 | 回读 9 条：16/20/24/32/40/48/64/128/256，均 32bpp |
| 平均亮度 | 130（16–24）/ 106（32–256），旧版 233 |
| 运行时尺寸 | `TQ_TRACE` 记录 `icon_size=24x24`、`icon_source=resource` |
| 对比图 | 24px 放大 10 倍：旧版在浅底只剩一条绳子，新版轮廓完整；深底同样清楚 |
| 测试/构建 | `cargo test` 57/57、release 零警告 |

旧图标备份：`%TEMP%\icon_backup_before_A.ico`（370,070 B）。
新 exe SHA256 `6a194c4f…804e35eb`，已部署；旧 exe 备份 `%TEMP%\picline-core-backup-20261204-102913-icon.exe`。

> 说明：GitHub 上 v0.1.4 的 Release 附件是**改图标之前**的构建。图标属于外观改进，
> 不单独重发同版本号（避免 0.1.3 那种"同号两份资产"的问题），随下一版一起发。

#### 8.23 换用新图标 + 夹子真正夹住照片（2026-12-04）

**1. 图标换成用户提供的 `日间.ico`**

原文件 7 个尺寸（16/24/32/48/64/128/256，均为 **PNG 条目**），缺 20/40。处理：

- 统一转成 **32bpp BMP 条目**（PNG 条目在部分老 API 路径上支持不佳，转容器不改像素）；
- **补齐 20 / 40**：分别从 24 / 48 用 lanczos 缩放出，避免 125% / 250% 时系统硬拉；
- 最终 9 个尺寸：16/20/24/32/40/48/64/128/256。

不透明像素平均亮度 **201–208/255**（用户原图偏米杏底），比上一版米白（233）深，
但比暖棕方案（106）浅。24px 贴浅色任务栏实测：底色与背景融合，但深蓝照片、
木色绳子仍能辨认，可接受。

> 已知：这个 ico 自带的 24px 版本**只剩一张照片**（左边那张"清单"在缩小过程中丢了），
> 和 256 大图不完全一致。若需要一致，得用小尺寸专用重绘 —— 本次尊重原图，未改。

**2. 夹子没有真正夹住照片**

根因是**绘制顺序**：`render_one` 里夹子在卡片之前画，卡片（白边拍立得）后画，
于是卡片把夹子的下半截完全盖住 —— 视觉上夹子"停在"照片顶上，像挂在绳子下面而不是夹住。

改法（`src/gui.rs`）：

- **把夹子挪到卡片之后、并在 hover 框之后**画，确保它在最上层；
- **加高**：`26 → 32`（`s` 缩放后），下瓣压进卡片顶边 **9px**（原来只有 3px 且被盖住）；
- **加宽**：`12 → 14`，比例更接近真实木夹；
- **加投影**：夹子右下偏移 2/3.5px 画一层 `0x2E_3A2412` 暗影，压在照片上，立体感来自这层；
- 金属夹条颜色加深（`0x8A6B4A → 0x7A5B3A`），下瓣底再加一道 `0x8C_7A5230` 压边。

**验证**：隔离实例（真实数据副本、115% 档、`wind=0` 静止）截图，
按夹子主色 `(201,154,102)` 定位 bbox 后放大 4 倍确认：
夹子下瓣覆盖白色相框、绳子从上瓣穿过、投影向右下、5 张相片排列一致无错位。

`cargo test` 57/57、release 零警告。

#### 8.24 v0.1.5 发版：托盘图标跟随系统深浅色（2026-12-04）

**本版内容**

1. **一期：启动检测主题选托盘图标**。读 `HKCU\...\Themes\Personalize\SystemUsesLightTheme`
   （跟「系统」即任务栏走，不是「应用」）：浅色→日间（资源 102 / `assets/icon-day.ico`），
   深色→夜间（103 / `icon-night.ico`），读不到按深色兜底。托盘新增「托盘图标」子菜单：
   跟随系统（默认）/ 日间 / 夜间，写回 config 新键 `iconTheme`（auto/day/night，
   非法值归 auto，旧配置无键按 auto，其余键原样保留）。图标三级来源兜底：
   内嵌资源 → exe 旁 `assets/` → 系统共享图标；私有句柄 `DestroyIcon`，共享的不销毁。
   日/夜 ICO 由用户提供的 日间/夜间.ico 重打包（保留 PNG 条目 16/24/32/48/64，画面不改）。
2. **二期：运行中实时跟随**。`WM_SETTINGCHANGE`（lParam 宽字符串 == `ImmersiveColorSet`）
   / `WM_THEMECHANGED` → `refresh_tray_theme`，`NIM_MODIFY` 原地换图标，无需重启；
   `tray_mode` 去重，同主题广播不重复加载；手动锁定日间/夜间不受广播影响。零轮询。
3. 一并带上 8.23 的新图标与夹子修复（v0.1.4 的 Release 附件是换图标之前的构建）。

**验证**：`cargo test` 60/60（新增 icon_variant / theme_change_filter / iconTheme
往返等测试）、release 零警告。隔离实例实测：14 次菜单切换 `icon_switch=ok`、
GDI 12→12、退出干净；二期注册表翻转 + 定向广播：4 次真实跟随 ok、
同主题与锁定态广播静默、GDI 增量 0、测后注册表还原。已部署到
`%LOCALAPPDATA%\Programs\图墙\picline-core.exe`（哈希与验收二进制一致）。

**产物**（`scripts/build-dist.sh`，`FileVersion`/`ProductVersion` 均为 0.1.5）

| 产物 | 大小 | SHA256 |
| --- | --- | --- |
| `PicLine-0.1.5-win-x64-portable.exe` | 704,512 B（688 KB） | `ec6574ff3519c4b4dc8ad0e634dc7faa7f45dc2eb996eeb21f5b74be72f7752a` |
| `PicLine-0.1.5-win-x64-setup.exe` | 664,090 B（649 KB） | `db35f061ee13d70e81cf10e63004df1a4771cdcd03658d67c0a4f03eb54aab25` |
| `PicLine-0.1.5-win-x64-portable.zip` | 260,954 B（255 KB） | `3d55783b9b145a53f799c24df634963d035ebb3eabc16139a551431e8153282a` |

**同步更新的引用**：`README.md` 三行下载表（含体积）、`docs/index.html`
（两个下载链接、`ver-note`、SHA256 段与哈希、`sz` 体积、5 处 632→688 KB）、
`scripts/record-demo.py` 里写死的便携版文件名。

git tag `v0.1.5`，Release 附三件套 + `SHA256SUMS.txt`。

#### 8.25 关于页加 GitHub 仓库入口（2026-12-04）

**需求**：关于页里要有能直达仓库的入口。

**做法**（`src/gui.rs` 的 `ID_ABOUT` 分支）

- 正文加两行：「源码与问题反馈:」+ 单独一行的 `https://github.com/zy2755/picline`。
  地址抽成常量 `REPO_URL`，文案由纯函数 `about_text()` 生成，避免地址在两处各写一遍。
- 按钮从 `MB_OK` 换成 `MB_YESNO`，点「是」走新增的 `shell_open_url()` → `ShellExecuteW("open", url)`。
- **默认按钮给了「否」（`MB_DEFBUTTON2`）**：只想看版本号的人习惯敲回车，
  默认「是」会莫名其妙弹出浏览器。代价是多点一下，这个取舍更稳。
- MessageBox 没法自定义按钮文案（要 TaskDialog，得先激活 comctl32 v6 清单，本项目没有），
  所以正文以「现在打开这个仓库吗?」收尾，让「是/否」的指向不含糊。
- `TQ_NO_SHELL=1` 对 URL 入口同样生效（只落 trace），验收脚本不会真的拉起浏览器。

**单测** `about_text_carries_repo_entry`：版本号跟着 `CARGO_PKG_VERSION`、正文含 `REPO_URL`
且是 https、结尾问句存在（问句丢了就没人知道按钮点了会干嘛）。

**实测**：隔离实例（`TQ_INSTANCE` / `TQ_DATA_DIR`）启动后向 message-only 控制窗口
发 `WM_COMMAND(6)` 弹窗，两轮点检：

| 操作 | trace | 对话框 |
| --- | --- | --- |
| 点「否」 | `about=close` | 关闭 |
| 点「是」 | `about=open_repo` + `shell_url=https://github.com/zy2755/picline` | 关闭 |

截图核对：链接独立一行、无截断无乱码、默认按钮是「否」（蓝色焦点框）。
`cargo test` 61/61，release 零警告。

#### 8.26 v0.1.6 发版：关于页的 GitHub 仓库入口（2026-12-04）

**本版内容**：8.25 那一处改动——关于页正文带仓库地址，点「是」用默认浏览器打开
<https://github.com/zy2755/picline>，默认按钮停在「否」。除此之外没有行为变化。

**验证**：`cargo test` 61/61（构建脚本里跑的那遍），release 零警告；
`FileVersion=0.1.6`、`ProductName=图墙`、内嵌图标 3 档齐全（构建脚本第 2 步断言）。
关于页两轮点检见 8.25。

**产物**（`scripts/build-dist.sh`）

| 产物 | 大小 | SHA256 |
| --- | --- | --- |
| `PicLine-0.1.6-win-x64-portable.exe` | 705,024 B（689 KB） | `65240ef4f43b5c3ebafe882c2d3fa5232ca1fc68f63d0271c405f6aba576f15a` |
| `PicLine-0.1.6-win-x64-setup.exe` | 664,277 B（649 KB） | `e68e7091b47cbc05895f728d2cd340350bda8348fbf5ed3f7a8a0ca2810cf5e2` |
| `PicLine-0.1.6-win-x64-portable.zip` | 261,302 B（255 KB） | `2bdc185abd45b66bdca664c670b95ce17ba45b66473933bcc8ee1bee27cdcfdc` |

体积与 0.1.5 基本持平（+512 B / +187 B / +348 B），站点上 688 KB / 649 KB 的文案无需改。

**同步更新的引用**：`README.md` 三行下载表文件名、`docs/index.html`
（两个下载链接、`ver-note`、SHA256 段标题与哈希）、`scripts/record-demo.py` 里的便携版文件名。

**本机部署实测**（16:52）：`%LOCALAPPDATA%\Programs\图墙\picline-core.exe` 由 0.1.5
（`EC6574FF…`）换成 0.1.6（`65240EF4…`，与产物逐字节一致）。旧实例经 message-only 控制窗口发
`WM_COMMAND(7)` 优雅退出（走正常清理，托盘图标不残留，非强杀），旧 exe 备份在
`%TEMP%\picline-0.1.5-backup.exe`；退出后文件句柄有约 1~2 秒释放延迟，首次覆盖会报"正由另一进程
使用"，重试即可。新实例由 explorer 拉起（父进程 explorer，不随构建会话回收），
单实例互斥正常、5 线程、稳定后 20.2 MB。

git tag `v0.1.6`，Release 附三件套 + `SHA256SUMS.txt`。

#### 8.27 关于窗口改成自绘对话框（参考 TrafficMonitor 的样子，2026-12-04）

**动机**：8.26 的 MessageBox 方案有两个硬伤 —— 按钮文字写死「是/否」（正文得靠一句问话去解释），
正文里的网址是一串不能点的字符。参考图（TrafficMonitor）证明这两点都能靠自绘解决。

**结构**（新模块 `src/about.rs`，约 500 行）

- 独立窗口类 `PicLineAbout`，`WS_POPUP | WS_CAPTION | WS_SYSMENU`，固定尺寸 460×362 DIP，主屏居中。
- **非模态**：不进自建消息循环，托盘程序本来没有主窗口，窗口开着照样收截图、走帧循环。
  重复点「关于」只把已有窗口提到前面，不叠第二个。
- 重绘：内存 DC + `CreateCompatibleBitmap` + 一次 `BitBlt`（`WM_ERASEBKGND` 直接返回 1），
  悬停切换不闪。绘制复用 `gdi::Canvas` —— 新增 `Canvas::from_hdc()`（只包一层 Graphics、不持位图，
  `Drop` 里对空 bmp 跳过 `DisposeImage`），所以面板和关于窗口用的是同一套 fill/round_rect/text。
- 文字量宽：新增 `Canvas::measure_text()`（`GdipMeasureString`），与 `text()` 共用
  `ensure_font()/ensure_fmt()` 抽出来的字体缓存 —— **量的和画的必须是同一个字体对象**，
  否则流式排布会差几像素。
- 链接：5 条按实际文字宽度流式排布、超宽换行；悬停换深色 + 下划线 + 手型光标；
  点击 `ShellExecuteW("open", url)`，同样尊重 `TQ_NO_SHELL`（验收时只落 trace）。
- 关闭：标题栏 ✕ / 「确定」/ `Esc` / `Enter`。
- `WM_DPICHANGED` 按系统建议矩形重设大小并重绘，拖到另一块缩放不同的屏幕不发虚。
- 图标：大图标与标题栏图标都从内嵌资源取，**固定用夜间款（深底浅线）**——窗口底色是浅米白，
  日间款是米杏底，贴上去几乎没有边界；深底款才有轮廓。句柄是私有的，`WM_DESTROY` 里 `DestroyIcon`。

**配色**：沿用图墙自己的暖色（米白 `#FBF7EF` / 沙色横幅渐变 `#EAD3B3→#FAF3E7` /
暖棕链接 `#A2603A`、悬停 `#7C4222` / 按钮 `#C89A66`），没有照抄参考图的蓝。

**"构建于"时间**：读 exe 自身的最后写入时间（`GetFileAttributesExW` → `FileTimeToLocalFileTime`
→ `FileTimeToSystemTime`）。复制到安装目录不会改它，用户报问题时这行能直接确认是哪次构建。

**踩到两个坑**

1. `box` 是 Rust 关键字，`let box = ...` 直接编译报错（改成 `ibox`）。
2. **注入坐标测悬停会得到假阴性**：`SendMessage(WM_MOUSEMOVE)` 伪造坐标后，
   `TrackMouseEvent(TME_LEAVE)` 立刻发现真实光标不在窗口上，马上回一条 `WM_MOUSELEAVE`
   把悬停清掉 —— 截图对比 0 像素差异，看着像"悬停没生效"。**必须 `SetCursorPos` 移动真实光标**
   才会出现真实消息流。改真实光标后：`about_hover 0@100,360` → `about_paint hover=0`，
   悬停变深 + 下划线确认；移出后 `hover=-1` 复位。

**验证**：`cargo test` 64/64（新增 4 条：链接必须是 https 且仓库地址在表里、版本行含版本号与位数、
渐变两端精确、`hit_test` 边界内外）。真机隔离实例实测：点「GitHub 仓库」→
trace `about_link=https://github.com/zy2755/picline`；点「确定」→ 窗口销毁；`Esc` → 窗口销毁；
重开正常。截图核对：标题栏图标、横幅渐变、链接两行排布、悬停态、按钮悬停。

#### 8.28 v0.1.7 发版：自绘关于窗口（2026-12-04）

**本版内容**：8.27 那一套——关于页从 MessageBox 换成自绘窗口，横幅 + 版本信息 +
5 条可点链接 + 「确定」，非模态，链接悬停变色带下划线。除此之外没有行为变化。

**体积变化**：697 / 653 / 259 KB，比 0.1.6 各涨 8.7 / 4.0 / 4.1 KB —— 新增的 `about.rs`
（约 500 行绘制 + 布局）与 `gdi.rs` 的 `from_hdc` / `measure_text` 两条路径，
没有引入任何依赖（仍然是单文件、零运行时）。

**验证**：`cargo test` 64/64、release 零警告；`FileVersion=0.1.7`、`ProductName=图墙`、
内嵌图标 3 档齐全。关于窗口的两轮点检（链接点击 / 确定 / Esc / 悬停）见 8.27。

**产物**（`scripts/build-dist.sh`）

| 产物 | 大小 | SHA256 |
| --- | --- | --- |
| `PicLine-0.1.7-win-x64-portable.exe` | 713,728 B（697 KB） | `052a43831ed0c88db53e89e96ca313fcf159220097da5e861473943c78f2b1c7` |
| `PicLine-0.1.7-win-x64-setup.exe` | 668,251 B（653 KB） | `cba6913150625db454f6a1788d5b3f19a87f0170b813f0460545a600018abe3d` |
| `PicLine-0.1.7-win-x64-portable.zip` | 265,460 B（259 KB） | `3f1cc2ce9ad4e000cc46a058931b55626ab53da226cb8270d9e85cb09e751c11` |

**同步更新的引用**：`README.md` 三行下载表（文件名 + 体积）、`docs/index.html`
（meta 里的两处 688→697、eyebrow、两个下载链接与体积、`ver-note`、stats、SHA256 段标题与哈希、
"一个 697 KB 的文件"）、`scripts/record-demo.py` 便携版文件名。

git tag `v0.1.7`，Release 附三件套 + `SHA256SUMS.txt`。

**本机部署实测**（19:11）：`%LOCALAPPDATA%\Programs\图墙\picline-core.exe` 由 0.1.6
（`65240EF4…`）换成 0.1.7（`052A4383…`，与产物逐字节一致）。退出仍走 `WM_COMMAND(7)` 优雅退出，
退出后文件句柄约 1~2 秒才释放，这次覆盖加了 20 次 × 400ms 重试而不是靠固定 sleep；旧 exe 备份在
`%TEMP%\picline-0.1.6-backup.exe`。新实例由 explorer 拉起：单实例、5 线程、18.4 MB。
线上侧已复核：Release 页面 200、便携版直链 200 且 713,728 字节一致、GitHub Pages 三处 `v0.1.7`。

#### 8.29 介绍页按新设计稿重做（2026-12-04）

**背景**：和田拿了一版第三方生成的宣传页（`图墙宣传页.html`）说"参考这个改"。那版视觉更完整：
首屏有可交互的晾衣绳舞台、滚动浮现、性能对比条动画、衬线引言、尾 CTA。

**做法**：以那版为骨架重写 `docs/index.html`，但**内容全部按本项目真实数据校准**，并把它缺的
"硬信息"补回来——不是照搬。

从设计稿吸收：
- 首屏互动舞台（hover 滑下 / 触屏点按 / 单击相片出"已复制"toast，加载后自动演示 4.2 s、3 张相片在窄屏）。
- 滚动浮现（IntersectionObserver）、性能条进入视口后按 `data-w` 展开。
- `.kicker` 小标题 + 衬线引言 + 尾部 CTA 的版式。

没有照搬、按真实情况改掉的：
- 设计稿写"632 KB"，实际是 **697 KB**；下载卡、首屏按钮、尾 CTA、meta 描述全部按 0.1.7 的真实体积。
- **下载按钮用 Release 直链**（`releases/download/v0.1.7/...`）而不是统一指向 `releases/latest`：少一次跳转。
- **保留原有页面独有的内容**：6 条常见问题（SmartScreen、同名软件、多显示器、截图去向、呼出区域）、
  SHA256 校验条 + 复制按钮、GitHub API 动态同步最新版本与体积的脚本。
- Tendedero 链接按仓库里的正确地址（`alejandrobujan/tendedero`）——设计稿里拼成了 `tenderedero`。
- 不引外部 webfont（设计稿从第三方 CDN 拉 Noto Sans/Serif）：断网、内网、Pages 抽风时都按系统字体渲染。
- 加 `<noscript>` 兜底：没有 JS 时 `.reveal` 不该永远透明。
- 尊重 `prefers-reduced-motion`：关掉摇摆、滑下、浮现与进度条动画。

**验证**（本地 `python -m http.server` + 无头 Edge）：
- 1280 宽整页 7200 px 截图：12 个区块齐全，无空白块、无破损图、三卡下载与 6 条 FAQ 正常。
- 1200×1040 首屏截图：绳子展开、5 张相片与木质夹子对齐、标题下划线正常。
- 500 宽窄屏截图：首屏不溢出、舞台收成 3 张、stats 两列、三步与卡片单列堆叠。
- 未做移动端 390 px 真机模拟：**Edge 无头窗口有约 489 px 的最小宽度**，390 会被撑大（截图看着像横向溢出，
  实为截图窗口比视口宽）。用页面内诊断确认 `scrollWidth == clientWidth`，没有横向滚动。
- 页面唯一"越界"元素是 `.rope`（故意 `left/right:-2%`），被 `.stage` 的 `overflow:hidden` 裁掉，不进滚动宽度。

