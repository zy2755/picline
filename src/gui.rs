//! 纯 Win32 / GDI+ 自绘 GUI（Q1 路线）。
//!
//! 与 Electron 版的行为对齐点：
//!   - 每显示器一个 workArea 宽 × 210px 的透明分层窗口，不抢焦点、置顶
//!   - 默认 WS_EX_TRANSPARENT（空白穿透），命中相片/菜单才摘掉该位
//!   - 顶边中部 22%~78%、4px 触发带、停留 250ms 呼出；离开 300ms 收起
//!   - 单击复制 / 双击打开 / 长按 450ms 画图 / 右键菜单 / ✕ 回收站 / Ctrl+Alt+T
//!   - 阻尼弹簧 K=30 C=2.6、微风 1.6~3.4°、tilt ±2.5°、绳垂度 min(30, w*0.018)
//!   - peek 2.5s、收起 easeIn 0.22s、展开 easeOutBack 0.42s
//!   - 帧驱动：动画期 10ms SetTimer（实际 ~15.6ms ≈ 64fps）、空闲期 60ms；
//!     详见 FRAME_FAST_MS 注释。16ms 会被系统量化到 31.25ms，切勿改回。

#![allow(dead_code)]

use crate::api::*;
use crate::capture::{CaptureCore, ClipDecision};
use crate::fullscreen::{is_fullscreen as fg_is_fullscreen, Display as FgDisplay};
use crate::inbox::{list_inbox, Item};
use crate::memprobe::MemTracker;
use crate::settings::Settings;
use crate::{gdi, png, trace, visual, win32};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering};

// ---- 卡片几何（可缩放）----
// 基准尺寸对应缩放 100%。绘制与命中共用下面这组访问函数，换档位只改 CARD_SCALE_PCT。
// 面板高度不是独立常量：卡片底边 = 绳最高点(ROPE_TOP + SAG_MAX) + 夹子下沿 12 + 卡高，
// 再留 27px 给底部提示胶囊，于是 panel_h = card_h + 79（131 + 79 正是原来写死的 210）。
const CARD_W_BASE: f32 = 150.0;
const CARD_H_BASE: f32 = 131.0;
const SPACING_BASE: f32 = 174.0;
const ROPE_TOP: f32 = 10.0;
const EDGE_PAD: f32 = 24.0;
const SAG_MAX: f32 = 30.0;
/// 卡片底边之下预留给提示条 / 角标的高度（210 - 131）
const HINT_SLOT: f32 = 79.0;

/// 卡片缩放百分比（70~130）。用原子而不是读 App：
/// 绘制、命中、布局都在拿不到 `&mut App` 的地方，读全局最省事也最不容易漏。
static CARD_SCALE_PCT: AtomicU32 = AtomicU32::new(100);

fn card_scale() -> f32 {
    CARD_SCALE_PCT.load(Ordering::Relaxed) as f32 / 100.0
}
fn set_card_scale(pct: i64) {
    CARD_SCALE_PCT.store(pct.clamp(70, 130) as u32, Ordering::Relaxed);
}
fn card_w() -> f32 {
    CARD_W_BASE * card_scale()
}
fn card_h() -> f32 {
    CARD_H_BASE * card_scale()
}
fn spacing() -> f32 {
    SPACING_BASE * card_scale()
}
fn panel_h() -> f32 {
    card_h() + HINT_SLOT
}
fn hint_y() -> f32 {
    panel_h() - 27.0
}
fn hide_offset() -> f32 {
    -(panel_h() + 12.0)
}
/// 绳子挂点到卡片顶边的距离（衣夹伸出的部分），随卡片缩放
fn card_top_offset() -> f32 {
    12.0 * card_scale()
}

const REVEAL_DELAY_MS: i64 = 250;
const HIDE_DELAY_MS: i64 = 300;
const PEEK_MS: i64 = 2500;
const BAND_H: f32 = 4.0;
const HOLD_MS: i64 = 450;
const DRAG_PX: f32 = 7.0;
// 双击判定窗改用系统设置（win32::double_click_ms()，默认 500ms）。
// 原来写死 350ms，比系统默认还短：正常速度的双击会被判成两次单击，
// 表现为"先复制、再复制一次"，永远打不开图。
const TOAST_MS: i64 = 1200;
const CROSS_TTL: i64 = 10_000;

// 帧驱动：WM_TIMER 的 elapse 会被 Windows 向上量化到 15.625ms 时钟的整数倍。
// 实测（2026-11-07，本机）：请求 16ms 时一半帧落到 2 个 tick = 31.25ms，
// 中位仅 32.7fps；请求 1/5/10/15ms 都稳定落在 1 个 tick = 15.6ms ≈ 64fps。
// 取 10ms：既离 15.625 边界有余量，又不会在某些高精度时钟的机器上被当成逐毫秒轮询。
// 空闲档保留 60ms（实测 63ms），只驱动光标/剪贴板轮询，不重绘。
const FRAME_FAST_MS: u32 = 10;
const FRAME_IDLE_MS: u32 = 60;

// 弹簧阻尼（K=30 固定）：常态 2.6 保留微风摆动的余韵（τ≈0.77s）；
// 悬停时切 6.2（τ≈0.32s），让相片约半秒内平滑停住。
// 两者配合才有"鼠标停在相片上 → 画面静止 → 彻底不重绘"的效果。
const SPRING_C: f32 = 2.6;
const SPRING_C_HOVER: f32 = 6.2;

// 卡片投影：两层（近处稍深 + 远处更淡）模拟柔和阴影。
// 原来是**三层**同样 8% 不透明的整卡圆角叠加，三张卡一帧就是 9 次 150×131 的
// 抗锯齿路径填充。白底实测：三层峰值 218/255、拖尾约 7 逻辑像素；
// 两层这两组值分别取 0x18 / 0x12、偏移 3 / 6，峰值≈215、拖尾相当（见 ACCEPTANCE 8.18）。
const SHADOW_NEAR: u32 = 0x18_0F0C08;
const SHADOW_FAR: u32 = 0x12_0F0C08;
const SHADOW_NEAR_DX: i32 = 2;
const SHADOW_NEAR_DY: i32 = 3;
const SHADOW_FAR_DX: i32 = 4;
const SHADOW_FAR_DY: i32 = 6;

// ---- 左下角操作提示（可调外观，2026-11-08 加固可读性）----
// 原版是 11px / alpha 0x80 的深棕字**直接画在透明分层窗口上**，底下就是用户壁纸：
// 壁纸一深就吞字，一浅又失去边缘，且 GDI+ 在透明位图上只能用灰度抗锯齿
// （ClearType 需要不透明底），11px 小字笔画本就细，于是"看不太清"。
// 修法照抄空状态提示：先垫一层近白胶囊把壁纸隔开，再画不透明深字，字号 11→12.5。
//   · 想回到"无衬底纯文字"：HINT_BG 设 0（若壁纸偏深，把 HINT_INK 一起改浅）
//   · 嫌字大/小：改 HINT_FONT；嫌胶囊太实/太透：改 HINT_BG 的最高两位（0x00~0xFF）
//   · 改提示文案：只改 HINT_TEXT，胶囊宽度会按新文案自动重算
const HINT_TEXT: &str = "点击复制 · 双击打开 · 长按编辑 · 拖出保存 · 右键更多";
const HINT_FONT: f32 = 12.5;
const HINT_INK: u32 = 0xFF_3A2E22;  // ARGB：不透明深棕
const HINT_BG: u32 = 0xE6_FCFAF5;   // ARGB：90% 不透明近白胶囊
const HINT_X: f32 = 18.0;           // 文字起点；胶囊左缘 = 18 - HINT_PAD_X = 8px
// 纵向位置由面板高度推导（见 hint_y()）：缩放 100% 时正好是 210-27=183
const HINT_H: f32 = 24.0;
const HINT_PAD_X: f32 = 10.0;

// ---- 右下角「另有 N 张」角标（2026-11-27）----
// 截图数超过 maxPegs、或屏宽放不下时，多出来的相片**完全不会挂出来**，
// 以前没有任何提示，很容易以为"图丢了"。这里在右下角给个计数。
// 配色比提示条暖一档（沙色），避免和操作提示混成一条信息。
const BADGE_BG: u32 = 0xE6_F6E7CE;
const BADGE_INK: u32 = 0xFF_4A3A22;

// ---- 相片右上角 ✕（移入回收站）----
// 2026-11-18：原来是 18×18 视觉 + 18×18 命中，且中心正好压在卡片右边缘上。
// 但 cursor_hits 只认卡片本体（到 cx+77），按钮伸到卡片外的那半（cx+77~84）
// 会被判成"空白"→ 窗口恢复鼠标穿透、hover 也消失，实际可点区只剩
// 与卡片相交的 11×11 小角，非常难点。现在：视觉 20×20 圆角贴片 +
// 30×30 命中热区（同心，向外各扩 5px），并把热区并入 cursor_hits。
// 热区右缘 cx+90 仍在相邻卡片左缘（cx+99）之内，不会互相抢点击。
const XBTN_SIZE: f32 = 20.0; // 视觉边长
const XBTN_HIT: f32 = 30.0;  // 命中热区边长
const XBTN_R: f32 = 5.5;     // 圆角半径

const ID_TOGGLE: u16 = 1;
const ID_TAKEOVER: u16 = 2;
const ID_CLIPWATCH: u16 = 3;
const ID_INBOX: u16 = 4;
const ID_AUTOSTART: u16 = 5;
const ID_ABOUT: u16 = 6;
const ID_QUIT: u16 = 7;
const ID_HINT: u16 = 8;
const ID_ANIM: u16 = 9;
/// 子菜单动态 id：100 + 张数、200 + 风档，避开固定项占用的 1~99
const ID_MAX_BASE: u16 = 100;
const ID_WIND_BASE: u16 = 200;
const ID_SCALE_BASE: u16 = 300;
const ID_ICON_BASE: u16 = 400;
/// 托盘里可选的相片张数（还要再受屏宽能放下多少张的限制）
const MAX_PEG_CHOICES: [i64; 5] = [6, 8, 10, 12, 15];
/// 微风档位：(值, 菜单文案)
const WIND_CHOICES: [(i64, &str); 3] = [(0, "关（画面完全静止）"), (1, "轻"), (2, "标准")];
/// 相片大小（百分比）。只缩放卡片本身与面板高度，边距不动。
const SCALE_CHOICES: [(i64, &str); 3] = [(85, "小"), (100, "中（默认）"), (115, "大")];
/// 托盘图标主题：(config 值, 菜单文案)。auto = 启动时读系统深浅色决定
const ICON_CHOICES: [(&str, &str); 3] =
    [("auto", "跟随系统（默认）"), ("day", "日间"), ("night", "夜间")];

/// 真机验收专用：让注入器能干净地结束 GUI（不改变正常退出路径）
const WM_APP_QUIT: u32 = WM_APP + 2;

// 原版 line.css：html/body 是 cursor:default，只有 .xbtn 与菜单项是 cursor:pointer。
// 窗口类必须显式给光标，否则 hCursor=0 时 DefWindowProc 不会重置系统残留的忙碌光标，
// 鼠标移到相片上会一直显示转圈。
const IDC_ARROW: u16 = 32512;
const IDC_HAND: u16 = 32649;
const HTCLIENT: u32 = 1;
fn sys_cursor(id: u16) -> isize {
    // MAKEINTRESOURCE(id)：预定义光标用整数 ID 当资源名，instance 传 0。
    unsafe { LoadCursorW(0, id as usize as *const u16) }
}

const MENU_ITEMS: [&str; 7] = [
    "复制图片",
    "用画图编辑",
    "打开",
    "另存为…",
    "",
    "取下并保存到截图文件夹",
    "删除(移入回收站)",
];
const MENU_W: f32 = 196.0;
const MENU_ROW: f32 = 26.0;
const MENU_SEP: f32 = 9.0;
const MENU_PAD: f32 = 5.0;

struct Surface {
    hdc: isize,
    dib: isize,
    old: isize,
    bits: *mut u8,
    w: i32,
    h: i32,
}

struct LineDisplay {
    hwnd: isize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    sf: f32,
    surface: Surface,
    /// 整屏画布随显示器常驻，每帧只清空+复位变换（原来每帧新建 1.6~3.2MB 位图）
    canvas: Option<gdi::Canvas>,
}

struct Peg {
    id: String,
    file: PathBuf,
    mtime: f64,
    thumb: *mut c_void,
    tw: i32,
    th: i32,
    x: f32,
    ropey: f32,
    tilt: f32,
    a: f32,
    v: f32,
    hover: bool,
    falling: bool,
    arrived_at: i64,
}

impl Drop for Peg {
    fn drop(&mut self) {
        if !self.thumb.is_null() {
            unsafe { gdi::GdipDisposeImage(self.thumb) };
        }
    }
}

#[derive(Default)]
struct Gesture {
    down: bool,
    down_x: i32,
    down_y: i32,
    down_at: i64,
    held: bool,
    dragging: bool,
    id: String,
    last_click_at: i64,
    last_click_id: String,
    /// 单击已"记账"但还没真正复制：等双击判定窗过去、确认不是双击才落剪贴板。
    /// (item id, 到期时刻) —— 原来按下即复制，导致双击打开前必然先复制一遍。
    pending_copy: Option<(String, i64)>,
    /// 当前按住的卡片 id（画视觉反馈用），松手即清
    press_id: String,
}

struct App {
    cfg: Settings,
    data_dir: PathBuf,
    inbox_dir: PathBuf,
    screenshots: PathBuf,
    pictures: PathBuf,
    displays: Vec<LineDisplay>,
    controller: isize,
    tray_added: bool,
    /// 当前托盘图标句柄 + 是否私有（LoadImageW 非共享）。
    /// 换图标时 NIM_MODIFY 成功后才 DestroyIcon 旧的，退出时 likewise，
    /// 否则每切一次泄漏一个 GDI 句柄；共享系统图标则不能销毁
    tray_icon: isize,
    tray_icon_owned: bool,
    /// 当前托盘实际挂着的变体（day/night）。系统主题广播来时先比它，
    /// 没变就不重新加载图标，避免每次 WM_SETTINGCHANGE 都白换一遍
    tray_mode: String,
    items: Vec<Item>,
    pegs: Vec<Peg>,
    core: CaptureCore,
    tracker: MemTracker,
    shown: bool,
    pinned: bool,
    offset: f32,
    anim_from: f32,
    anim_to: f32,
    anim_start: i64,
    anim_ms: i64,
    animating: bool,
    since_in_band: i64,
    hide_at: i64,
    peek_until: i64,
    capturing: bool,
    /// 一次性重绘请求：只有状态**真正变化**时置位，tick 末尾消费后清零。
    /// hover / capturing 这类"可能长期静止"的状态不能靠每帧强制重绘
    /// （鼠标停在相片上不动时画面并没有变化，却会以 60fps 全量重绘整屏）。
    dirty: bool,
    dragging_until: i64,
    gesture: Gesture,
    menu_open: bool,
    menu_id: String,
    menu_x: f32,
    menu_y: f32,
    toast: String,
    toast_until: i64,
    fg_fullscreen: bool,
    pending: HashMap<PathBuf, (u64, u8)>,
    last_tick: [i64; 6],
    next_gust: i64,
    gusts: Vec<(i64, usize, f32)>,
    rng: u64,
    timer_ms: u32,
    /// 弹簧积分用的上一帧时刻（真实时间增量，避免掉帧时摆动变慢）
    last_physics_ms: i64,
    /// 帧率可观测钩子：只在 TQ_TRACE 存在时累计，默认运行零开销
    fps_frames: u32,
    fps_since: i64,
    last_items_sig: String,
    /// 上次落盘时的配置 JSON。tick 里比对它决定要不要写 ——
    /// 原来每 3.5 秒无条件写一次（约 2.5 万次/天），全是无谓写盘。
    cfg_sig: String,
    probe_out: Option<PathBuf>,
    probe_start: std::time::Instant,
    first_run_show_at: i64,
    /// 测试钩子：TQ_FORCE_SHOW=1 时启动后强制展开并保持，用于 S1 峰值场景
    force_show: bool,
    last_mem: String,
}

static mut APP: Option<App> = None;
/// 消息循环单线程；用裸指针打破跨函数借用链（窗口过程会回调多个子系统）。
#[allow(static_mut_refs)]
fn app() -> &'static mut App {
    unsafe {
        match APP.as_mut() {
            Some(a) => &mut *(a as *mut App),
            None => panic!("App 未初始化"),
        }
    }
}

static RNG: AtomicU64 = AtomicU64::new(8_812_726_314_123_252);
fn rand01() -> f32 {
    let n = RNG
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |x| {
            Some(x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1))
        })
        .unwrap_or(1);
    ((n >> 33) as f32) / (u32::MAX as f32)
}
fn rand_range(lo: f32, hi: f32) -> f32 {
    lo + rand01() * (hi - lo)
}

/// 弹簧积分用的真实帧间隔（秒）。上限 33ms 是 K=30 显式欧拉积分的稳定边界：
/// 偶发掉帧或系统休眠唤醒后不会因巨大的 dt 把相片甩飞。
fn physics_dt(prev_ms: i64, now_ms: i64) -> f32 {
    (((now_ms - prev_ms) as f32) / 1000.0).clamp(0.0, 0.033)
}

/// 估算提示文字宽度：CJK/全角按 1 个字号，ASCII 空格与「·」按 0.45 个字号。
/// 不引入字体度量 API，够用来给胶囊定宽（宁可略宽一点，内边距更舒服）。
/// 粗略估算一行文案的宽度：全角按字号、半角按 0.45 字号。
/// GDI+ 的 MeasureString 要建字体+Graphics，为一句提示不值当，估宽再留余量就够。
fn text_width(s: &str, font: f32) -> f32 {
    s.chars()
        .map(|c| if (c as u32) >= 0x2E80 { font } else { font * 0.45 })
        .sum()
}

fn hint_text_width() -> f32 {
    text_width(HINT_TEXT, HINT_FONT)
}

/// 「另有 N 张」角标的左缘。优先贴右；若右边放不下（窄屏）就顺延到提示条右侧，
/// 但绝不越过面板右边界 —— 宁可跟提示条挨紧一点，也不能画到窗口外被裁掉。
fn badge_x(lw: f32, bw: f32, hint_right: f32) -> f32 {
    let right_aligned = lw - HINT_PAD_X - 6.0 - bw;
    if right_aligned >= hint_right + 8.0 {
        right_aligned
    } else {
        (hint_right + 8.0).min(lw - bw - 2.0).max(2.0)
    }
}

/// 展开动画用 easeOutBack（c1=1.70158 / c3=2.70158），峰值 e=1.1 出现在 p≈0.58，
/// 于是 offset 会从 -222 过冲到 **+22.2px**。分层窗口只有 PANEL_H=210 高，
/// 贴底元素（操作提示胶囊 y=183..207、toast y=176..200）会被下沿裁掉，
/// 看起来就是「弹出收尾那一瞬间跑出面板」。
/// 这里把过冲量从贴底元素的**局部 y** 里减掉，让它们在回弹期间钉在最终位置；
/// 收起时 offset<0 不补偿，仍正常跟随面板向上滑出。曲线手感完全不动。
fn bottom_anchored_y(y: f32, offset: f32) -> f32 {
    y - offset.max(0.0)
}

fn now() -> i64 {
    crate::capture::now_ms()
}

/// 真机验收状态快照（仅 TQ_STATE 存在时写）。坐标同时给逻辑值与屏幕物理值，
/// 注入器据此换算 SendInput 落点，避免在测试脚本里重复实现布局公式。
static LAST_STATE: AtomicI64 = AtomicI64::new(0);
fn write_state(a: &App) {
    if !trace::enabled() {
        return;
    }
    let t = now();
    // 40ms：真机验收要在 220ms 的收起动画里采到中间帧（仅测试钩子开启时生效）
    if t - LAST_STATE.load(Ordering::Relaxed) < 40 {
        return;
    }
    LAST_STATE.store(t, Ordering::Relaxed);
    let (cpx, cpy) = win32::cursor_pos(); // 真机诊断：GUI 实际读到的光标
    let mut s = format!(
        concat!(
            "{{\"t\":{},\"shown\":{},\"pinned\":{},\"offset\":{:.2},\"animating\":{},",
            "\"capturing\":{},\"menu_open\":{},\"menu_x\":{:.1},\"menu_y\":{:.1},",
            "\"fg_fullscreen\":{},\"item_count\":{},\"toast\":\"{}\",\"controller\":{},",
            "\"cx\":{},\"cy\":{},\"displays\":["
        ),
        t, a.shown, a.pinned, a.offset, a.animating, a.capturing,
        a.menu_open, a.menu_x, a.menu_y, a.fg_fullscreen,
        a.items.len(), trace::esc(&a.toast), a.controller, cpx, cpy
    );
    for (i, d) in a.displays.iter().enumerate() {
        let ex = unsafe { GetWindowLongW(d.hwnd, GWL_EXSTYLE) as u32 };
        if i > 0 { s.push(','); }
        s.push_str(&format!(
            "{{\"hwnd\":{},\"x\":{},\"y\":{},\"w\":{},\"h\":{},\"sf\":{:.3},\"exstyle\":{},\"transparent\":{}}}",
            d.hwnd, d.x, d.y, d.w, d.h, d.sf, ex, ex & WS_EX_TRANSPARENT != 0
        ));
    }
    s.push_str("],\"pegs\":[");
    let d = a.displays.first();
    for (i, p) in a.pegs.iter().enumerate() {
        if i > 0 { s.push(','); }
        let (sx, sy, bx, by) = match d {
            Some(d) => (
                d.x + (p.x * d.sf) as i32,
                d.y + ((p.ropey + card_top_offset() + card_h() / 2.0 + a.offset) * d.sf) as i32,
                d.x + ((p.x + 75.0) * d.sf) as i32,
                d.y + ((p.ropey + card_top_offset() + a.offset) * d.sf) as i32,
            ),
            None => (0, 0, 0, 0),
        };
        s.push_str(&format!(
            "{{\"id\":\"{}\",\"x\":{:.1},\"ropey\":{:.1},\"sx\":{},\"sy\":{},\"bx\":{},\"by\":{}}}",
            trace::esc(&p.id), p.x, p.ropey, sx, sy, bx, by
        ));
    }
    s.push_str("]}");
    trace::snapshot(&s);
}

impl App {
    fn toast(&mut self, s: &str) {
        self.toast = s.to_string();
        self.toast_until = now() + TOAST_MS;
        trace::ev("toast", s);
    }

    fn visible_count(&self, w: f32) -> usize {
        let fit = ((w - EDGE_PAD * 2.0) / spacing()).floor().max(3.0) as usize;
        self.items.len().min(self.cfg.max_pegs.max(0) as usize).min(fit)
    }

    fn layout(&mut self, w: f32) {
        let n = self.visible_count(w);
        let start = self.items.len().saturating_sub(n);
        let spacing = if n > 1 {
            spacing().min((w - EDGE_PAD * 2.0 - card_w()) / (n as f32 - 1.0))
        } else {
            0.0
        };
        let sag = (30.0_f32).min(w * 0.018);
        let cx = w / 2.0;
        let mut keep: Vec<(&str, &PathBuf, f64)> = Vec::new();
        for it in self.items.iter().skip(start) {
            keep.push((&it.id, &it.file, it.mtime_ms));
        }
        // 删除不在可见集合里的 peg
        self.pegs.retain(|p| keep.iter().any(|(id, _, _)| *id == p.id));
        for (i, (id, file, mtime)) in keep.into_iter().enumerate() {
            let x = if n > 1 {
                cx + (i as f32 - (n - 1) as f32 / 2.0) * spacing
            } else {
                cx
            };
            let f = if w > 0.0 { x / w } else { 0.0 };
            let ropey = ROPE_TOP + 4.0 * sag * f * (1.0 - f);
            if let Some(p) = self.pegs.iter_mut().find(|p| p.id == *id) {
                p.x = x;
                p.ropey = ropey;
                continue;
            }
            let src = gdi::load_image(file);
            // 按物理像素生成：150% 缩放下 136px 的图会被放大到 204px，相片发虚
            let sf = self.displays.first().map(|d| d.sf).unwrap_or(1.0);
            let tw_px = (136.0 * card_scale() * sf).round().max(1.0) as i32;
            let th_px = (104.0 * card_scale() * sf).round().max(1.0) as i32;
            let thumb = gdi::make_thumb(src, tw_px, th_px);
            let (tw, th) = if thumb.is_null() {
                (0, 0)
            } else {
                let mut a = 0u32;
                let mut b = 0u32;
                unsafe {
                    gdi::GdipGetImageWidth(thumb, &mut a);
                    gdi::GdipGetImageHeight(thumb, &mut b);
                }
                (a as i32, b as i32)
            };
            if !src.is_null() {
                unsafe { gdi::GdipDisposeImage(src) };
            }
            let tilt = rand_range(-2.5, 2.5);
            let v = rand_range(14.0, 22.0);
            self.pegs.push(Peg {
                id: id.to_string(),
                file: file.clone(),
                mtime,
                thumb,
                tw,
                th,
                x,
                ropey,
                tilt,
                a: 0.0,
                v,
                hover: false,
                falling: false,
                arrived_at: now(),
            });
        }
        self.pegs.sort_by(|a, b| a.mtime.partial_cmp(&b.mtime).unwrap_or(std::cmp::Ordering::Equal));
    }

    fn rescan(&mut self) {
        self.items = list_inbox(&self.inbox_dir);
        let w = self.displays.first().map(|d| d.w as f32 / d.sf).unwrap_or(1920.0);
        self.layout(w);
        let sig = crate::inbox::items_to_json(&self.items);
        self.last_items_sig = sig;
        // 新截图到达 / 相片被删除后布局变了，即使此刻没有任何动画也要重绘一次，
        // 否则静止状态下（无 hover、无 capturing）画面会一直停在旧内容。
        self.dirty = true;
    }

    fn reveal(&mut self, pinned: bool, peek: bool) {
        if !self.cfg.show_line {
            return;
        }
        self.shown = true;
        self.pinned = pinned;
        self.hide_at = 0;
        self.peek_until = if peek { now() + PEEK_MS } else { 0 };
        // 动画可关（config 的 anim）：关掉时直接到位，省掉 420ms 的过冲摆动
        if self.cfg.anim {
            self.start_anim(hide_offset().max(self.offset), 0.0, 420);
        } else {
            self.offset = 0.0;
            self.animating = false;
        }
        self.dirty = true;
        self.last_physics_ms = now(); // 弹簧从展开这一刻起按真实帧间隔积分
        self.set_capture(false);
        self.next_gust = now() + 300;
        trace::ev("reveal", &format!("pinned={} peek={}", pinned, peek));
    }

    fn hide(&mut self) {
        if !self.shown {
            return;
        }
        self.shown = false;
        self.pinned = false;
        self.peek_until = 0;
        self.menu_open = false;
        if self.cfg.anim {
            self.start_anim(self.offset, hide_offset(), 220);
        } else {
            self.offset = hide_offset();
            self.animating = false;
        }
        self.dirty = true;
        // 等价 hideLine()：等收起动画播完（260ms）再恢复完全穿透，
        // 期间保持接管，避免收起过程中点击落空
        for p in &mut self.pegs {
            p.a = 0.0;
            p.v = 0.0;
        }
        trace::ev("hide", "");
    }

    fn start_anim(&mut self, from: f32, to: f32, ms: i64) {
        self.anim_from = from;
        self.anim_to = to;
        self.offset = from;
        self.anim_start = now();
        self.anim_ms = ms;
        self.animating = true;
    }

    /// 直接跳到当前动画的终点（关掉动画、或动画中途切设置时用），
    /// 否则面板会停在半路 —— 收起时停在半路尤其难看（半个相片挂在屏幕上）。
    fn finish_anim(&mut self) {
        if !self.animating {
            return;
        }
        self.offset = self.anim_to;
        self.animating = false;
        self.dirty = true;
    }

    /// 把所有相片的摆动就地归零，并推迟下一阵风。
    /// 关微风时用它：否则要等振幅自然衰减到阈值（约 5 秒）画面才真正静下来。
    /// 返回是否真的改动过状态 —— 改了就得重绘一次，否则最后一帧仍停在旧角度上。
    fn calm_all(&mut self) -> bool {
        let mut changed = false;
        for p in &mut self.pegs {
            if p.a != 0.0 || p.v != 0.0 {
                p.a = 0.0;
                p.v = 0.0;
                changed = true;
            }
        }
        if !self.gusts.is_empty() {
            self.gusts.clear();
            changed = true;
        }
        self.next_gust = now() + 60_000;
        changed
    }

    fn set_capture(&mut self, on: bool) {
        if self.capturing == on {
            return;
        }
        self.capturing = on;
        // alpha 底噪（接管期间抬到 1/255）是画在表面上的，必须立刻重绘一次同步，
        // 但之后保持同一状态就不需要再画了 —— 交给 dirty 而不是每帧强制。
        self.dirty = true;
        trace::ev("capture", if on { "on" } else { "off" });
        // 真机验收诊断：记录判定时刻的光标与状态，用于定位"相片上却放开穿透"的误判。
        // 仅在 TQ_TRACE 存在时写，默认运行零开销。
        let (cpx, cpy) = win32::cursor_pos();
        trace::ev("capture_diag", &format!(
            "on={} px={} py={} shown={} off={:.1} drag={} pegs={}",
            on, cpx, cpy, self.shown, self.offset,
            now() < self.dragging_until, self.pegs.len()));
        for d in &self.displays {
            unsafe {
                let ex = GetWindowLongW(d.hwnd, GWL_EXSTYLE) as u32;
                let v = if on { ex & !WS_EX_TRANSPARENT } else { ex | WS_EX_TRANSPARENT };
                SetWindowLongW(d.hwnd, GWL_EXSTYLE, v as i32);
            }
        }
        if on {
            // 外部窗口（看图器/浏览器）被激活后可能压到分层窗口之前。
            // 等价 Electron alwaysOnTop('screen-saver')：接管瞬间重新钉回最顶层，
            // 且 NOACTIVATE 不抢焦点、不改 A1「不抢焦点」判据。
            for d in &self.displays {
                unsafe {
                    SetWindowPos(d.hwnd, HWND_TOPMOST, 0, 0, 0, 0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
            // 接管瞬间合成一次 mousemove，否则"移进相片后停住"没有 hover
            let (px, py) = unsafe {
                let mut p = Point { x: 0, y: 0 };
                GetCursorPos(&mut p);
                (p.x, p.y)
            };
            if let Some(d) = self.displays.first() {
                unsafe {
                    // 异步派发，避免窗口过程重入造成状态别名
                    PostMessageW(
                        d.hwnd,
                        WM_MOUSEMOVE,
                        0,
                        makelparam(px - d.x, py - d.y),
                    );
                }
            }
        }
    }

    fn cursor_hits(&self, px: i32, py: i32) -> Option<usize> {
        if !self.shown || now() < self.dragging_until {
            return if now() < self.dragging_until { Some(usize::MAX) } else { None };
        }
        let d = self.displays.iter().find(|d| {
            px >= d.x && px <= d.x + d.w && py >= d.y && py <= d.y + d.h
        })?;
        let s = d.sf;
        let lx = (px - d.x) as f32 / s;
        let ly = (py - d.y) as f32 / s - self.offset;
        if self.menu_open {
            // 等价 line.js: hitsPeg() 的 `if (!els.menu.hidden) return true`
            // 菜单开启时整条接管，否则鼠标一移到菜单外的空白区就恢复穿透，
            // "点在菜单外面才收起"的 mousedown 会落到底下窗口，菜单永远关不掉。
            return Some(usize::MAX);
        }
        // ✕ 热区优先于卡片本体：按钮有一半伸在卡片外，不并入这里的话，
        // 那半边的鼠标事件会被 WS_EX_TRANSPARENT 穿透掉，hover 也随之消失。
        if let Some(i) = self.xbtn_at(lx, ly) {
            return Some(i);
        }
        for (i, p) in self.pegs.iter().enumerate() {
            let left = p.x - card_w() / 2.0 - 2.0;
            let top = p.ropey + card_top_offset() - 2.0;
            if lx >= left && lx <= left + card_w() + 4.0 && ly >= top && ly <= top + card_h() + 4.0 {
                return Some(i);
            }
        }
        None
    }

    /// 局部坐标下命中的 ✕ 热区（不含 menu_open 等前置条件，供 cursor_hits 与
    /// 窗口过程的点击判定共用，避免两套坐标判定漂移）。
    /// 热区中心 = 卡片右上角：x = cx + card_w()/2，y = 卡片顶（ropey + 12，与绘制同源）。
    fn xbtn_at(&self, lx: f32, ly: f32) -> Option<usize> {
        let hit = xbtn_hit_size();
        self.pegs.iter().position(|p| {
            let (left, top) = xbtn_hit_rect(p.x, p.ropey);
            lx >= left && lx <= left + hit && ly >= top && ly <= top + hit
        })
    }

    fn hit_peg_id(&self, px: i32, py: i32) -> Option<String> {
        match self.cursor_hits(px, py) {
            Some(i) if i != usize::MAX => self.pegs.get(i).map(|p| p.id.clone()),
            _ => None,
        }
    }

    fn item_path(&self, id: &str) -> Option<PathBuf> {
        self.items.iter().find(|i| i.id == id).map(|i| i.file.clone())
    }

    fn remove_peg(&mut self, id: &str) {
        self.pegs.retain(|p| p.id != id);
    }
}

fn menu_index(mx: f32, my: f32, lx: f32, ly: f32) -> Option<usize> {
    if lx < mx || lx > mx + MENU_W {
        return None;
    }
    let mut yy = my + MENU_PAD;
    for (i, label) in MENU_ITEMS.iter().enumerate() {
        let h = if label.is_empty() { MENU_SEP } else { MENU_ROW };
        if ly >= yy && ly <= yy + h {
            return if label.is_empty() { None } else { Some(i) };
        }
        yy += h;
    }
    None
}

fn menu_height() -> f32 {
    MENU_PAD * 2.0 + MENU_SEP + MENU_ROW * 6.0
}

// ---------------- 绘制 ----------------

fn render_all() {
    let n = app().displays.len();
    for i in 0..n {
        render_one(i);
    }
}

fn render_one(idx: usize) {
    let a = app();
    if !a.shown && a.offset <= hide_offset() + 0.5 {
        let hwnd = a.displays[idx].hwnd;
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        return;
    }
    let (hwnd, pw, ph, x, y, sf, bits, hdc) = {
        let d = &a.displays[idx];
        (d.hwnd, d.w, d.h, d.x, d.y, d.sf, d.surface.bits, d.surface.hdc)
    };
    if bits.is_null() {
        return;
    }
    let lw = pw as f32 / sf;
    let offset = a.offset;
    // 复用常驻画布：清空 + 复位变换即可开新帧（尺寸随显示器创建，不会中途变）
    let canvas = match a.displays[idx].canvas.as_ref() {
        Some(c) => c,
        None => return,
    };
    canvas.begin_frame();
    canvas.scale(sf);
    canvas.translate(0.0, offset);

    let sag = 30.0_f32.min(lw * 0.018);
    // 绳：浅色偏移 + 深色主线
    canvas.quad(0, (ROPE_TOP + 1.6) as i32, (lw / 2.0) as i32, (ROPE_TOP + 1.6 + 2.0 * sag) as i32, lw as i32, (ROPE_TOP + 1.6) as i32, 0x48_FFF_CF4, 1.1);
    canvas.quad(0, ROPE_TOP as i32, (lw / 2.0) as i32, (ROPE_TOP + 2.0 * sag) as i32, lw as i32, ROPE_TOP as i32, 0xFF_3E342A, 2.4);

    let press_id = a.gesture.press_id.clone();
    let pegs: Vec<(f32, f32, f32, f32, f32, i32, i32, *mut c_void, bool, bool, f32, bool)> = a
        .pegs
        .iter()
        .map(|p| (p.x, p.ropey, p.tilt, p.a, p.v, p.tw, p.th, p.thumb, p.hover, p.falling, (now() - p.arrived_at) as f32, p.id == press_id))
        .collect();
    let shown = a.shown;
    // 卡片几何：所有尺寸都从缩放系数来，换档位不用碰绘制代码
    let s = card_scale();
    let cw = card_w();
    let ch = card_h();
    let top_gap = card_top_offset();
    for (x, ropey, tilt, ang, _v, tw, th, thumb, hover, falling, age, pressed) in pegs {
        let state = canvas.save();
        let drop = if falling { (age / 300.0).min(1.0) * 130.0 } else { 0.0 };
        let arrive = if age < 460.0 { (1.0 - age / 460.0) * -34.0 } else { 0.0 };
        if drop > 0.0 {
            canvas.translate(0.0, drop);
        }
        if arrive != 0.0 {
            canvas.translate(0.0, arrive);
        }
        canvas.rotate_around(x, ropey, tilt + ang);
        let cx = x as i32;
        let cy = ropey as i32;
        // 相框阴影：两层近似柔和投影（原为三层同色叠加，白底实测峰值与拖尾见文件头常量注释）
        let top = cy + top_gap as i32;
        canvas.round_rect(cx - (cw / 2.0) as i32 + (SHADOW_NEAR_DX as f32 * s) as i32,
                          top + (SHADOW_NEAR_DY as f32 * s) as i32,
                          cw as i32, ch as i32, (9.0 * s) as i32, SHADOW_NEAR);
        canvas.round_rect(cx - (cw / 2.0) as i32 + (SHADOW_FAR_DX as f32 * s) as i32,
                          top + (SHADOW_FAR_DY as f32 * s) as i32,
                          cw as i32, ch as i32, (9.0 * s) as i32, SHADOW_FAR);
        // 白边拍立得
        canvas.round_rect(cx - (cw / 2.0) as i32, top, cw as i32, ch as i32, (9.0 * s) as i32, 0xFF_FFFE_FB);
        canvas.fill_rect(cx - (68.0 * s) as i32, top + (20.0 * s) as i32,
                         (136.0 * s) as i32, (100.0 * s) as i32, 0xFF_F6F2E9);
        // 照片：源图是物理像素（见 layout 的 make_thumb），这里按逻辑框等比贴合。
        // 原实现把 tw/th 当逻辑尺寸画，150% 缩放下 136px 的图被放大到 204px，相片发虚。
        if !thumb.is_null() && tw > 0 && th > 0 {
            let (sw, sh) = (tw as f32, th as f32);
            let box_w = 136.0 * s;
            let box_h = 104.0 * s;
            let k = (box_w / sw).min(box_h / sh);
            let (dw, dh) = (sw * k, sh * k);
            let px = x - dw / 2.0;
            let py = top as f32 + 7.0 * s + (box_h - dh) / 2.0;
            canvas.image(thumb, px as i32, py as i32, dw as i32, dh as i32);
        }
        // 玻璃斜光
        canvas.fill_rect(cx - (68.0 * s) as i32, top + (7.0 * s) as i32,
                         (136.0 * s) as i32, (12.0 * s) as i32, 0x24_FFFFFF);
        // hover / 按下：卡片微放大用外框近似；✕ 按钮
        // 按下时外框更亮一档 —— 复制要等双击窗过去（默认 ~500ms），
        // 这圈高亮是"点到了"的即时反馈，不然会以为没反应。
        if (hover || pressed) && shown {
            let ring = if pressed { 0x3C_FFFFFF } else { 0x22_FFFFFF };
            canvas.round_rect(cx - (cw / 2.0) as i32 - 1, top - 1,
                              cw as i32 + 2, ch as i32 + 2, (10.0 * s) as i32, ring);
            canvas.fill_rect(cx - (68.0 * s) as i32 + (136.0 * s) as i32 - (12.0 * s) as i32,
                             top + (7.0 * s) as i32,
                             (26.0 * s) as i32, ((4.0 * s) as i32).max(1), 0x14_FFFFFF);
            // ✕：圆角贴片，中心落在卡片右上角；命中热区见 xbtn_hit_size()
            let bs = xbtn_size();
            let bx = (cx as f32 + cw / 2.0 - bs / 2.0) as i32;
            let by = (top as f32 - bs / 2.0) as i32;
            canvas.round_rect(bx, by, bs as i32, bs as i32, xbtn_radius() as i32, 0xE8_28221A);
            canvas.text("✕", bx as f32, by as f32, bs, bs, 12.0 * s, 0xFF_F4EFE6, true);
        }
        // 衣夹：必须画在照片之后。原来先画夹子再画卡片，照片把夹子下半截盖住，
        // 看着像"照片挂在夹子下面"而不是"被夹住"。这里把夹子加高到压进卡顶 9px、
        // 略加宽到 14px，并在最上层重画 —— 上瓣夹绳、下瓣压住照片边缘。
        let clip_w = (14.0 * s) as i32;
        let clip_h = (32.0 * s) as i32;
        let clip_x = cx - clip_w / 2;
        let clip_y = (cy as f32 - 11.0 * s) as i32;
        // 夹子投在照片上的影子：压住纸片的立体感全靠这一层，没有它看起来是"贴上去的"
        canvas.round_rect(clip_x + (2.0 * s) as i32, clip_y + (3.5 * s) as i32,
                          clip_w, clip_h, (4.0 * s) as i32, 0x2E_3A2412);
        canvas.round_rect(clip_x, clip_y, clip_w, clip_h, (4.0 * s) as i32, 0xFF_C99A66);
        // 左侧高光
        canvas.fill_rect(clip_x + (2.0 * s) as i32, clip_y + (2.0 * s) as i32,
                         ((3.0 * s) as i32).max(1), clip_h - (4.0 * s) as i32, 0xFF_E3B981);
        // 中间金属夹：把上下两瓣分开，正好落在绳子与照片顶边之间
        canvas.fill_rect(cx - (9.0 * s) as i32, (cy as f32 - 5.0 * s) as i32,
                         (18.0 * s) as i32, ((7.0 * s) as i32).max(1), 0xFF_7A5B3A);
        // 下瓣压在照片上的那一道，略深一点，强化"夹住"的层次
        canvas.fill_rect(clip_x + (1.0 * s) as i32, clip_y + clip_h - (3.0 * s) as i32,
                         clip_w - (2.0 * s) as i32, ((3.0 * s) as i32).max(1), 0x8C_7A5230);
        canvas.restore(state);
    }

    // 空状态 / 提示 / toast / 菜单
    if a.items.is_empty() {
        canvas.round_rect((lw / 2.0 - 150.0) as i32, 96, 300, 30, 15, 0xE0_FCFAF5);
        canvas.text("还没有截图 · 按 Win+Shift+S 拍一张", lw / 2.0 - 150.0, 96.0, 300.0, 30.0, 12.5, 0xFF_6B5C48, true);
    }
    // 底部操作提示：先垫胶囊把不确定的壁纸颜色隔开，再画不透明深字。
    // 胶囊宽度按文案自动估算，改 HINT_TEXT / HINT_FONT 不会溢出。
    // 开关见 config.json 的 showHint（托盘「显示底部操作提示」）；关掉后整条不画，
    // 面板下方留空，布局与命中区不受影响（提示条本来就不接收鼠标）。
    let hint_tw = hint_text_width();
    let hint_bg_x = HINT_X - HINT_PAD_X;
    let hint_bg_w = hint_tw + 2.0 * HINT_PAD_X;
    // 展开回弹（offset>0）时把贴底元素钉住，否则会被窗口下沿裁掉。
    // 纵向位置随面板高度走（缩放档位会改面板高度），见 hint_y()。
    let hy = bottom_anchored_y(hint_y(), offset);
    if a.cfg.show_hint {
        if HINT_BG != 0 {
            canvas.round_rect(
                hint_bg_x as i32, hy as i32, hint_bg_w as i32, HINT_H as i32,
                (HINT_H / 2.0) as i32, HINT_BG,
            );
        }
        // w 多给 8px 余量：GDI+ 在矩形恰好等宽时可能把最后一个字折到第二行
        canvas.text(HINT_TEXT, HINT_X, hy, hint_tw + 8.0, HINT_H, HINT_FONT, HINT_INK, false);
    }
    // 超出上限的相片没有挂出来：右下角给个计数（与提示条同一排、同样被钉住）。
    let hidden = a.items.len().saturating_sub(a.pegs.len());
    if hidden > 0 {
        let label = format!("另有 {} 张", hidden);
        let tw = text_width(&label, HINT_FONT);
        let bw = tw + 2.0 * HINT_PAD_X;
        let bx = badge_x(lw, bw, hint_bg_x + hint_bg_w);
        canvas.round_rect(
            bx as i32, hy as i32, bw as i32, HINT_H as i32,
            (HINT_H / 2.0) as i32, BADGE_BG,
        );
        canvas.text(&label, bx + HINT_PAD_X, hy, tw + 8.0, HINT_H, HINT_FONT, BADGE_INK, false);
    }
    if a.menu_open {
        draw_menu(canvas, a.menu_x, bottom_anchored_y(a.menu_y, offset), lw);
    }
    if now() < a.toast_until && !a.toast.is_empty() {
        let ty = bottom_anchored_y(panel_h() - 34.0, offset);
        let tw = a.toast.chars().count() as f32 * 12.0 + 28.0;
        canvas.round_rect((lw / 2.0 - tw / 2.0) as i32, ty as i32, tw as i32, 24, 12, 0xD9_201C16);
        canvas.text(&a.toast, lw / 2.0 - tw / 2.0, ty, tw, 24.0, 12.0, 0xFF_F7F3EA, true);
    }

    // UpdateLayeredWindow 的命中测试按逐像素 alpha：alpha=0 的空白区鼠标会直接穿透，
    // 哪怕 WS_EX_TRANSPARENT 已经摘掉。接管期间把整幅表面的 alpha 下限抬到 1
    // （1/255 的暗化肉眼不可见），这样"菜单整条接管 / 点外面才收起"和
    // "拖出时 mousemove 不断流"才有物理基础，等价 Electron 的 setIgnoreMouseEvents(false)。
    // 展开态常驻抬升：几何命中判定（cursor_hits）与"实际绘制像素"在相框边缘
    // 会有 1px 级误差，若只在 capturing 时抬升，鼠标第一次落到边缘点时
    // alpha 仍为 0、事件根本到不了窗口，形成"永远接管不上"的死锁。
    // 穿透与否由 WS_EX_TRANSPARENT 决定，抬到 1/255 不影响 A2 空白穿透。
    // 抬升直接合并进 blit 的那一趟扫描（原来写完再遍历 1.6MB 表面一次）。
    let floor_alpha = a.shown || a.capturing || a.menu_open || a.gesture.down;
    canvas.blit_premultiplied(bits, pw * 4, floor_alpha);
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let blend = BlendFunction {
            blend_op: AC_SRC_OVER,
            blend_flags: 0,
            source_constant_alpha: 255,
            alpha_format: AC_SRC_ALPHA,
        };
        let dst = Point { x, y };
        let size = Size { cx: pw, cy: ph };
        let src = Point { x: 0, y: 0 };
        UpdateLayeredWindow(hwnd, 0, &dst, &size, hdc, &src, 0, &blend, ULW_ALPHA);
    }
}

fn draw_menu(c: &gdi::Canvas, mx: f32, my: f32, lw: f32) {
    let x = mx.min(lw - MENU_W - 6.0);
    let y = my.min(panel_h() - menu_height() - 6.0);
    c.round_rect(x as i32, y as i32, MENU_W as i32, menu_height() as i32, 10, 0xDB_24201A);
    let mut yy = y + MENU_PAD;
    for (i, label) in MENU_ITEMS.iter().enumerate() {
        if label.is_empty() {
            c.fill_rect((x + 8.0) as i32, (yy + 4.0) as i32, (MENU_W - 16.0) as i32, 1, 0x21_FFFFFF);
            yy += MENU_SEP;
        } else {
            let color = if i == 6 { 0xFF_FF9D8F } else { 0xFF_F2EDE3 };
            c.text(label, x + 12.0, yy, MENU_W - 24.0, MENU_ROW, 12.5, color, false);
            yy += MENU_ROW;
        }
    }
}

// ---------------- 系统操作 ----------------

fn copy_to_clipboard(path: &PathBuf) -> bool {
    unsafe {
        let img = gdi::load_image(path);
        if img.is_null() {
            return false;
        }
        let mut w = 0u32;
        let mut h = 0u32;
        gdi::GdipGetImageWidth(img, &mut w);
        gdi::GdipGetImageHeight(img, &mut h);
        if w == 0 || h == 0 {
            gdi::GdipDisposeImage(img);
            return false;
        }
        let (wi, hi) = (w as i32, h as i32);
        let mut bmp: *mut c_void = std::ptr::null_mut();
        if gdi::GdipCreateBitmapFromScan0(wi, hi, 0, gdi::PIXEL_ARGB, std::ptr::null_mut(), &mut bmp) != 0 {
            gdi::GdipDisposeImage(img);
            return false;
        }
        let mut g: *mut c_void = std::ptr::null_mut();
        gdi::GdipGetImageGraphicsContext(bmp, &mut g);
        gdi::GdipDrawImageRectI(g, img, 0, 0, wi, hi);
        gdi::GdipDeleteGraphics(g);
        let mut data: gdi::BitmapData = std::mem::zeroed();
        let rect = gdi::GpRect { x: 0, y: 0, w: wi, h: hi };
        let ok = gdi::GdipBitmapLockBits(bmp, &rect, 1, gdi::PIXEL_ARGB, &mut data) == 0 && !data.scan0.is_null();
        let mut result = false;
        if ok {
            let stride = ((wi * 32 + 31) / 32) * 4;
            let total = 40 + stride * hi;
            let hg = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total as usize);
            if hg != 0 {
                let p = GlobalLock(hg) as *mut u8;
                if !p.is_null() {
                    let hdr = p as *mut BitmapInfoHeader;
                    *hdr = BitmapInfoHeader {
                        bi_size: 40,
                        bi_width: wi,
                        bi_height: hi,
                        bi_planes: 1,
                        bi_bit_count: 32,
                        bi_compression: 0,
                        bi_size_image: (stride * hi) as u32,
                        bi_x_pels_per_meter: 0,
                        bi_y_pels_per_meter: 0,
                        bi_clr_used: 0,
                        bi_clr_important: 0,
                    };
                    // CF_DIB 自下而上，ARGB 位图自上而下
                    for yy in 0..hi as usize {
                        let srow = data.scan0.add(yy * data.stride as usize);
                        let drow = p.add(40 + (hi as usize - 1 - yy) * stride as usize);
                        for xx in 0..wi as usize {
                            let argb = std::ptr::read_unaligned(srow.add(xx * 4) as *const u32);
                            let o = xx * 4;
                            *drow.add(o) = (argb & 0xFF) as u8;
                            *drow.add(o + 1) = ((argb >> 8) & 0xFF) as u8;
                            *drow.add(o + 2) = ((argb >> 16) & 0xFF) as u8;
                            *drow.add(o + 3) = 255;
                        }
                    }
                    GlobalUnlock(hg);
                    if win32_open_clipboard() {
                        win32_empty_clipboard();
                        win32_set_clipboard(hg);
                        win32_close_clipboard();
                        result = true;
                    } else {
                        GlobalFree(hg);
                    }
                } else {
                    GlobalUnlock(hg);
                    GlobalFree(hg);
                }
            }
            gdi::GdipBitmapUnlockBits(bmp, &mut data);
        }
        gdi::GdipDisposeImage(bmp);
        gdi::GdipDisposeImage(img);
        result
    }
}

#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(h: isize) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(fmt: u32, h: isize) -> isize;
    fn CloseClipboard() -> i32;
    fn PostMessageW(h: isize, msg: u32, wp: usize, lp: isize) -> i32;
}
fn win32_open_clipboard() -> bool { unsafe { OpenClipboard(0) != 0 } }
fn win32_empty_clipboard() { unsafe { EmptyClipboard(); } }
fn win32_set_clipboard(h: isize) { unsafe { SetClipboardData(CF_DIB, h); } }
fn win32_close_clipboard() { unsafe { CloseClipboard(); } }

/// 自动化验证钩子：TQ_NO_SHELL=1 时只记 trace、不真的拉起外部程序。
/// （双击用例要验证"没有复制"，但不想在桌面上弹出看图器窗口。）
fn shell_disabled() -> bool {
    std::env::var_os("TQ_NO_SHELL").is_some()
}

fn shell_open(path: &PathBuf) {
    trace::ev("shell_open", &path.to_string_lossy());
    if shell_disabled() {
        return;
    }
    let f = wide(&path.to_string_lossy());
    let op = wide("open");
    unsafe { ShellExecuteW(0, op.as_ptr(), f.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
}

fn shell_edit(path: &PathBuf) {
    trace::ev("shell_edit", &path.to_string_lossy());
    if shell_disabled() {
        return;
    }
    let exe = wide("mspaint.exe");
    let f = wide(&path.to_string_lossy());
    let op = wide("open");
    unsafe { ShellExecuteW(0, op.as_ptr(), exe.as_ptr(), f.as_ptr(), std::ptr::null(), SW_SHOWNORMAL) };
}

/// 打开网址（关于页的仓库入口走这里）。
/// 和 shell_open 一样尊重 TQ_NO_SHELL：验收脚本里只留 trace，不真的拉起浏览器。
fn shell_open_url(url: &str) {
    trace::ev("shell_url", url);
    if shell_disabled() {
        return;
    }
    let f = wide(url);
    let op = wide("open");
    unsafe { ShellExecuteW(0, op.as_ptr(), f.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
}

/// 项目主页。关于页里的入口与文案都用这一份，别在两处各写一遍。
const REPO_URL: &str = "https://github.com/zy2755/picline";

/// 关于页正文。抽成纯函数是为了能单测：仓库地址必须真的出现在文案里，
/// 且结尾那句问话要和 MB_YESNO 的「是」对上，不然用户不知道点了会发生什么。
fn about_text() -> String {
    format!(
        "图墙 v{}\n\n\
         截图,晾起来。\n\n\
         灵感来自 Alejandro Buján 的 Tendedero(macOS)。\n\
         本作品为其 Windows 移植,代码以 MIT 许可发布。\n\n\
         源码与问题反馈:\n\
         {}\n\n\
         现在打开这个仓库吗?",
        env!("CARGO_PKG_VERSION"),
        REPO_URL
    )
}

fn trash(path: &PathBuf) -> Result<(), String> {
    let from = wide_double(&path.to_string_lossy());
    let mut op = ShFileOpStructW {
        hwnd: 0,
        w_func: FO_DELETE,
        p_from: from.as_ptr(),
        p_to: std::ptr::null(),
        f_flags: FOF_SILENT | FOF_NOCONFIRMATION | FOF_ALLOWUNDO | FOF_NOERRORUI,
        f_any_operations_aborted: 0,
        h_name_mappings: std::ptr::null_mut(),
        lpsz_progress_title: std::ptr::null(),
    };
    let r = unsafe { SHFileOperationW(&mut op) };
    // SHFileOperationW 的返回值在本机实测不可靠：文件确实进了回收站，却返回 2。
    // 因此以文件系统实际结果为准（删不掉才是失败），返回值只写入 trace 供诊断。
    if r != 0 {
        trace::ev(
            "trash_ret",
            &format!("r={} aborted={} gone={}", r, op.f_any_operations_aborted, !path.exists()),
        );
    }
    if !path.exists() {
        return Ok(());
    }
    if r == 0 && op.f_any_operations_aborted == 0 {
        // 返回成功但文件还在：同样按失败处理
        return Err("文件仍存在".to_string());
    }
    Err(format!("SHFileOperation 失败 (code {})", r))
}

fn save_as(a: &mut App, id: &str) {
    let Some(path) = a.item_path(id) else { return };
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|| "png".into());
    let filter = wide(&format!(
        "图片 (*.{})\0*.{}\0所有文件\0*.*\0\0", ext, ext
    ));
    let mut buf = [0u16; 260];
    let name = wide(id);
    for (i, c) in name.iter().take(259).enumerate() {
        buf[i] = *c;
    }
    let title = wide("另存为");
    let def = wide(&ext);
    let mut ofn: OpenFileNameW = unsafe { std::mem::zeroed() };
    ofn.l_struct_size = std::mem::size_of::<OpenFileNameW>() as u32;
    // ⚠️ 不要用 a.controller：它是 parent=-3（HWND_MESSAGE）的 message-only 窗口，
    // 通用对话框以它为 owner 时不会正常显示（表现为点「另存为」毫无反应）。
    // 传 0 = 无 owner，对话框独立居中；要贴在图墙上可改传 displays[0].hwnd。
    ofn.hwnd_owner = 0;
    ofn.lpstr_filter = filter.as_ptr();
    ofn.lpstr_file = buf.as_mut_ptr();
    ofn.n_max_file = 260;
    ofn.lpstr_title = title.as_ptr();
    ofn.lpstr_def_ext = def.as_ptr();
    // OVERWRITEPROMPT | HIDEREADONLY | NOCHANGEDIR | PATHMUSTEXIST
    ofn.flags = 0x0000_0002 | 0x0000_0004 | 0x0000_0008 | 0x0000_0800;
    let ok = unsafe { GetSaveFileNameW(&mut ofn) };
    if ok == 0 {
        // 区分「用户取消」和「对话框本身失败」：后者必须让用户看见，不能静默。
        let err = unsafe { CommDlgExtendedError() };
        trace::ev("save_as_abort", &format!("commdlg_err=0x{:X}", err));
        if err != 0 {
            a.toast(&format!("保存对话框失败 0x{:X}", err));
        }
        return;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let dest = String::from_utf16_lossy(&buf[..len]);
    match fs::copy(&path, &dest) {
        Ok(_) => {
            trace::ev("save_as_ok", &dest);
            a.toast("已保存");
        }
        Err(e) => {
            trace::ev("save_as_err", &format!("{}: {}", dest, e));
            a.toast("保存失败");
        }
    }
}

fn take_down(a: &mut App, id: &str) {
    let Some(path) = a.item_path(id) else { return };
    let dest_dir = a.pictures.join("Screenshots");
    let _ = fs::create_dir_all(&dest_dir);
    let dest = dest_dir.join(id);
    let ok = fs::rename(&path, &dest).is_ok()
        || (fs::copy(&path, &dest).is_ok() && fs::remove_file(&path).is_ok());
    if ok {
        // 目标就在截图目录里，必须立刻登记忽略，否则下一轮 250ms 扫描
        // 会把它当新截图移回收件箱（用户看到的就是"闪一下又回来"）。
        a.core.ignore_path(&dest);
        trace::ev("take_down", &dest.to_string_lossy());
        a.toast("已保存到截图文件夹");
        a.rescan();
    } else {
        trace::ev("take_down_fail", &path.to_string_lossy());
        a.toast("取下失败");
    }
}

fn discard(a: &mut App, id: &str) {
    let Some(path) = a.item_path(id) else {
        a.rescan();
        return;
    };
    if !path.is_absolute() {
        a.toast("删除失败: 路径无效");
        return;
    }
    if !path.exists() {
        a.rescan();
        return;
    }
    match trash(&path) {
        Ok(()) => {
            trace::ev("discard", &format!("ok:{}", path.display()));
            a.remove_peg(id);
            a.rescan();
            a.toast("已移入回收站");
        }
        Err(e) => {
            trace::ev("discard", &format!("fail:{}", e));
            a.rescan();
            a.toast(&format!("删除失败: {}", e));
        }
    }
}

fn do_copy(a: &mut App, id: &str) {
    let Some(path) = a.item_path(id) else {
        trace::ev("copy", "fail:no-item");
        return;
    };
    let ok = copy_to_clipboard(&path);
    trace::ev("copy", if ok { "ok" } else { "fail:clipboard" });
    if ok {
        // 抑制轮询把自己刚写进剪贴板的图当新截图再挂一次。
        // 首选按视觉 key 精确抑制（读回剪贴板量化后比对）；但刚 SetClipboardData
        // 之后立刻 OpenClipboard 可能拿不到内容（owner 正在渲染），此时退化为
        // 「时间窗内一律跳过剪贴板通道」，否则就会多挂一张一模一样的图。
        let t = now();
        // 只要指纹，不需要落盘用的全尺寸行数据 —— 用轻量探测
        match win32::clipboard_probe() {
            Some(probe) => {
                let key = visual::visual_key(&probe.quantized, probe.width, probe.height);
                trace::ev("copy_suppress", "key");
                a.core.suppress_copy(&key, t);
            }
            None => {
                trace::ev("copy_suppress", "window-only");
                a.core.suppress_until = t + crate::capture::SUPPRESS_MS;
                a.core.last_clipboard_key = None;
            }
        }
        a.toast("已复制到剪贴板");
    }
}

fn autostart_enabled() -> bool {
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = wide("图墙");
    let mut hk: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_QUERY_VALUE, &mut hk) != 0 {
            return false;
        }
        let mut len = 0u32;
        let mut kind = 0u32;
        let r = RegQueryValueExW(hk, name.as_ptr(), std::ptr::null_mut(), &mut kind, std::ptr::null_mut(), &mut len);
        RegCloseKey(hk);
        r == 0 && len > 0
    }
}

fn set_autostart(on: bool) {
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = wide("图墙");
    let mut hk: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_SET_VALUE | KEY_QUERY_VALUE, &mut hk) != 0 {
            return;
        }
        if on {
            if let Ok(exe) = std::env::current_exe() {
                let v = wide(&format!("\"{}\"", exe.to_string_lossy()));
                let bytes: Vec<u8> = v.iter().flat_map(|c| c.to_le_bytes()).collect();
                RegSetValueExW(hk, name.as_ptr(), 0, REG_SZ, bytes.as_ptr(), bytes.len() as u32);
            }
        } else {
            RegDeleteValueW(hk, name.as_ptr());
        }
        RegCloseKey(hk);
    }
}

// ---------------- 托盘 / 窗口 ----------------

fn tray_menu() -> isize {
    let a = app();
    unsafe {
        let m = CreatePopupMenu();
        let t = wide("显示 / 收起晾衣绳\tCtrl+Alt+T");
        AppendMenuW(m, MF_STRING, ID_TOGGLE as usize, t.as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());

        // 绳上最多几张：现在是个动态子菜单，点了立刻重排（原来只能改代码）
        let sub_max = CreatePopupMenu();
        for n in MAX_PEG_CHOICES {
            let f = if a.cfg.max_pegs == n { MF_STRING | MF_CHECKED } else { MF_STRING };
            let t = wide(&format!("{} 张", n));
            AppendMenuW(sub_max, f, ID_MAX_BASE as usize + n as usize, t.as_ptr());
        }
        let t = wide(&format!("绳上最多相片数（当前 {}）", a.cfg.max_pegs));
        AppendMenuW(m, MF_POPUP, sub_max as usize, t.as_ptr());

        // 微风：关掉之后画面真正静止（连重绘都不发生），适合投影/省电
        let sub_wind = CreatePopupMenu();
        for (v, label) in WIND_CHOICES {
            let f = if a.cfg.wind == v { MF_STRING | MF_CHECKED } else { MF_STRING };
            let t = wide(label);
            AppendMenuW(sub_wind, f, ID_WIND_BASE as usize + v as usize, t.as_ptr());
        }
        let t = wide("微风");
        AppendMenuW(m, MF_POPUP, sub_wind as usize, t.as_ptr());

        let f_anim = if a.cfg.anim { MF_STRING | MF_CHECKED } else { MF_STRING };
        let t = wide("弹出 / 收起动画");
        AppendMenuW(m, f_anim, ID_ANIM as usize, t.as_ptr());

        // 相片大小：切换会重建窗口（面板高度变了）并重做缩略图
        let sub_scale = CreatePopupMenu();
        for (i, (pct, label)) in SCALE_CHOICES.iter().enumerate() {
            let (pct, label) = (*pct, *label);
            let f = if a.cfg.card_scale == pct { MF_STRING | MF_CHECKED } else { MF_STRING };
            let t = wide(&format!("{}  {}%", label, pct));
            AppendMenuW(sub_scale, f, ID_SCALE_BASE as usize + i, t.as_ptr());
        }
        let t = wide(&format!("相片大小（当前 {}%）", a.cfg.card_scale));
        AppendMenuW(m, MF_POPUP, sub_scale as usize, t.as_ptr());

        // 托盘图标：跟随系统 / 日间 / 夜间。切换立刻 NIM_MODIFY 换图标并写回配置
        let sub_icon = CreatePopupMenu();
        for (i, (v, label)) in ICON_CHOICES.iter().enumerate() {
            let f = if a.cfg.icon_theme == *v { MF_STRING | MF_CHECKED } else { MF_STRING };
            let t = wide(label);
            AppendMenuW(sub_icon, f, ID_ICON_BASE as usize + i, t.as_ptr());
        }
        let cur = ICON_CHOICES.iter().find(|(v, _)| *v == a.cfg.icon_theme).map(|(_, l)| *l).unwrap_or("跟随系统（默认）");
        let t = wide(&format!("托盘图标（当前 {}）", cur));
        AppendMenuW(m, MF_POPUP, sub_icon as usize, t.as_ptr());

        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        let f1 = if a.cfg.take_over { MF_STRING | MF_CHECKED } else { MF_STRING };
        let t = wide("接管截图文件夹(新截图移入收件箱)");
        AppendMenuW(m, f1, ID_TAKEOVER as usize, t.as_ptr());
        let f2 = if a.cfg.clipboard_watch { MF_STRING | MF_CHECKED } else { MF_STRING };
        let t = wide("监听剪贴板截图(Win+Shift+S 未落盘时)");
        AppendMenuW(m, f2, ID_CLIPWATCH as usize, t.as_ptr());
        // 底部提示：壁纸花或面板想更干净时可以关掉，选择写回 config.json 的 showHint
        let f4 = if a.cfg.show_hint { MF_STRING | MF_CHECKED } else { MF_STRING };
        let t = wide("显示底部操作提示");
        AppendMenuW(m, f4, ID_HINT as usize, t.as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        let t = wide("打开收件箱");
        AppendMenuW(m, MF_STRING, ID_INBOX as usize, t.as_ptr());
        let f3 = if autostart_enabled() { MF_STRING | MF_CHECKED } else { MF_STRING };
        let t = wide("开机自启");
        AppendMenuW(m, f3, ID_AUTOSTART as usize, t.as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        let t = wide("关于 图墙");
        AppendMenuW(m, MF_STRING, ID_ABOUT as usize, t.as_ptr());
        let t = wide("退出");
        AppendMenuW(m, MF_STRING, ID_QUIT as usize, t.as_ptr());
        m
    }
}

fn add_tray(hwnd: isize) {
    let a = app();
    let (res, file, mode) = tray_icon_spec(&a.cfg.icon_theme);
    let (h, owned) = load_tray_icon(res, file);
    a.tray_icon = h;
    a.tray_icon_owned = owned;
    a.tray_mode = mode.into();
    trace::ev("icon_mode", mode);
    unsafe {
        let mut n: NotifyIconDataW = std::mem::zeroed();
        n.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
        n.h_wnd = hwnd;
        n.u_id = 1;
        n.u_flags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        n.u_callback_message = WM_APP_TRAY;
        n.h_icon = h;
        let tip = wide("图墙 —— 截图,晾起来");
        for (i, c) in tip.iter().take(127).enumerate() {
            n.sz_tip[i] = *c;
        }
        Shell_NotifyIconW(NIM_ADD, &mut n);
    }
}

/// 托盘子菜单改主题后即时换图标：NIM_MODIFY 只动 NIF_ICON，提示语等保持不变。
/// 成功才替换句柄并销毁旧私有图标；失败则销毁新加载的，维持原状。
fn update_tray_icon() {
    let a = app();
    let (res, file, mode) = tray_icon_spec(&a.cfg.icon_theme);
    let (h, owned) = load_tray_icon(res, file);
    if h == 0 {
        return;
    }
    let ok = unsafe {
        let mut n: NotifyIconDataW = std::mem::zeroed();
        n.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
        n.h_wnd = a.controller;
        n.u_id = 1;
        n.u_flags = NIF_ICON;
        n.h_icon = h;
        Shell_NotifyIconW(NIM_MODIFY, &mut n) != 0
    };
    if ok {
        let (old, old_owned) = (a.tray_icon, a.tray_icon_owned);
        a.tray_icon = h;
        a.tray_icon_owned = owned;
        a.tray_mode = mode.into();
        if old_owned && old != 0 {
            unsafe { DestroyIcon(old) };
        }
        trace::ev("icon_mode", mode);
        trace::ev("icon_switch", "ok");
    } else {
        if owned {
            unsafe { DestroyIcon(h) };
        }
        trace::ev("icon_switch", "fail");
    }
}

/// 与 installer/picline.rc 中的 `#define IDI_APP 101` 保持一致。
/// `MAKEINTRESOURCE(101)` 在 Win32 里就是「把整数当字符串指针传」。
const IDI_APP: u16 = 101;
const IDI_APP_DAY: u16 = 102;
const IDI_APP_NIGHT: u16 = 103;

/// 读系统「任务栏/Shell 深浅色」：Personalize\SystemUsesLightTheme（DWORD，1=浅）。
/// 托盘坐在任务栏上，所以跟 System 而不是 Apps 走。读不到（老系统/键缺失）
/// 按深色处理 —— 与改造前的默认观感一致，静默回落不报错。
fn system_light() -> bool {
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let name = wide("SystemUsesLightTheme");
    let mut hk: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_QUERY_VALUE, &mut hk) != 0 {
            return false;
        }
        let mut buf = [0u8; 4];
        let mut len = buf.len() as u32;
        let mut kind = 0u32;
        let r = RegQueryValueExW(hk, name.as_ptr(), std::ptr::null_mut(), &mut kind, buf.as_mut_ptr(), &mut len);
        RegCloseKey(hk);
        r == 0 && kind == 4 /* REG_DWORD */ && len == 4 && u32::from_le_bytes(buf) != 0
    }
}

/// 纯函数：配置档 + 系统深浅色 -> 最终变体。auto 以外一律锁定，便于单测。
fn icon_variant(setting: &str, light: bool) -> &'static str {
    match setting {
        "day" => "day",
        "night" => "night",
        _ => if light { "day" } else { "night" },
    }
}

/// 读消息 lParam 指向的宽字符串（WM_SETTINGCHANGE 的area名）。
/// 跨进程发送时系统会代为 marshaling，本进程内指针有效；限长防野指针跑飞。
fn lparam_wide_string(lp: isize) -> Option<String> {
    if lp == 0 {
        return None;
    }
    unsafe {
        let p = lp as *const u16;
        let mut v = Vec::new();
        for i in 0..128 {
            let c = *p.add(i);
            if c == 0 {
                break;
            }
            v.push(c);
        }
        String::from_utf16(&v).ok()
    }
}

/// 只认「深浅色真的可能变了」的广播：WM_SETTINGCHANGE 且 area 为
/// ImmersiveColorSet（Win10/11 切深浅色的 documented 信号），或经典 WM_THEMECHANGED。
/// 环境变量、SPI 其它设置等海量 WM_SETTINGCHANGE 一律忽略。
fn is_theme_change(msg: u32, lp: isize) -> bool {
    msg == WM_THEMECHANGED
        || (msg == WM_SETTINGCHANGE
            && lparam_wide_string(lp).as_deref() == Some("ImmersiveColorSet"))
}

/// 系统主题广播到达：仅 auto 档跟随；解析结果与当前挂着的一致就直接返回，
/// 不加载不 NIM_MODIFY。手动锁定 day/night 时系统怎么切都不动。
fn refresh_tray_theme() {
    let a = app();
    if a.cfg.icon_theme != "auto" {
        return;
    }
    let (_, _, mode) = tray_icon_spec("auto");
    if mode == a.tray_mode {
        return;
    }
    trace::ev("theme_follow", mode);
    update_tray_icon();
}

/// 变体 -> (内嵌资源 id, 开发期回退文件名, trace 标签)
fn tray_icon_spec(setting: &str) -> (u16, &'static str, &'static str) {
    match icon_variant(setting, system_light()) {
        "day" => (IDI_APP_DAY, "icon-day.ico", "day"),
        _ => (IDI_APP_NIGHT, "icon-night.ico", "night"),
    }
}

/// 加载托盘图标，返回 (句柄, 是否私有需 DestroyIcon)。
/// 三级回落与改造前一致：内嵌资源 -> exe 旁/上级 assets 文件 -> 系统默认图标。
fn load_tray_icon(res_id: u16, file: &str) -> (isize, bool) {
    // 托盘图标尺寸跟随系统 DPI：150% 缩放时 SM_CXSMICON = 24。
    // 之前写死 16，系统会把 16px 的图放大到 24px —— 边缘发虚，看着"糊"。
    // assets 下的 ico 备 16/24/32/48/64 多个尺寸，按需挑最接近的。
    let (cx, cy) = unsafe {
        let w = GetSystemMetrics(49); // SM_CXSMICON
        let h = GetSystemMetrics(50); // SM_CYSMICON
        if w > 0 && h > 0 { (w, h) } else { (16, 16) }
    };
    crate::trace::ev("icon_size", &format!("{}x{}", cx, cy));
    // 1) exe 内嵌资源（build.rs 用 rc.exe 编进去的）。
    //    portable 单文件不依赖任何旁边的 assets/ 目录，这是唯一来源。
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let h = LoadImageW(
            inst,
            res_id as usize as *const u16,
            IMAGE_ICON,
            cx,
            cy,
            0, // LR_DEFAULTCOLOR
        );
        if h != 0 {
            crate::trace::ev("icon_source", "resource");
            return (h, true);
        }
    }
    // 2) 开发期回退：还没编资源 / 从源码树直接跑时，读旁边或上级的 ico
    let candidates = [
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(format!("assets/{}", file)))),
        std::env::current_exe().ok().and_then(|p| p.parent().and_then(|d| d.parent()).and_then(|d| d.parent()).map(|d| d.join(format!("assets/{}", file)))),
    ];
    for c in candidates.into_iter().flatten() {
        if c.exists() {
            let p = wide(&c.to_string_lossy());
            let h = unsafe { LoadImageW(0, p.as_ptr(), IMAGE_ICON, cx, cy, 0x0010) }; // LR_LOADFROMFILE
            if h != 0 {
                crate::trace::ev("icon_source", "file");
                return (h, true);
            }
        }
    }
    crate::trace::ev("icon_source", "fallback");
    (unsafe { LoadIconW(0, IDI_APPLICATION as usize as *const u16) }, false)
}

fn monitor_enum(hmon: isize, _dc: isize, _rect: *mut Rect, data: isize) -> i32 {
    unsafe {
        let v = &mut *(data as *mut Vec<(i32, i32, i32, i32)>);
        let mut info: MonitorInfoExW = std::mem::zeroed();
        info.cb_size = std::mem::size_of::<MonitorInfoExW>() as u32;
        if GetMonitorInfoW(hmon, &mut info) != 0 {
            let r = info.rc_work;
            v.push((r.l, r.t, r.r - r.l, r.b - r.t));
        }
        1
    }
}

fn create_surface(_hwnd: isize, w: i32, h: i32) -> Surface {
    unsafe {
        let screen = GetDC(0);
        let hdc = CreateCompatibleDC(screen);
        ReleaseDC(0, screen);
        let bmi = BitmapInfo {
            header: BitmapInfoHeader {
                bi_size: 40,
                bi_width: w,
                bi_height: -h,
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0,
                bi_size_image: 0,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            colors: [0; 4],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(hdc, &bmi, 0, &mut bits, 0, 0);
        let old = SelectObject(hdc, dib);
        Surface { hdc, dib, old, bits: bits as *mut u8, w, h }
    }
}

fn destroy_surface(s: &Surface) {
    unsafe {
        SelectObject(s.hdc, s.old);
        DeleteObject(s.dib);
        DeleteDC(s.hdc);
    }
}

fn rebuild_displays(class: *const u16, instance: isize) {
    let a = app();
    for d in &a.displays {
        destroy_surface(&d.surface);
        unsafe { DestroyWindow(d.hwnd) };
    }
    a.displays.clear();
    let mut rects: Vec<(i32, i32, i32, i32)> = Vec::new();
    unsafe {
        EnumDisplayMonitors(0, std::ptr::null_mut(), monitor_enum as *const c_void, &mut rects as *mut _ as isize);
    }
    if rects.is_empty() {
        rects.push(unsafe { (0, 0, GetSystemMetrics(0), GetSystemMetrics(1)) });
    }
    let dpi = unsafe { GetDpiForSystem() };
    let sf = if dpi > 96 { dpi as f32 / 96.0 } else { 1.0 };
    let title = wide("图墙");
    for (x, y, w, _h) in rects {
        let ph = (panel_h() * sf) as i32;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                class,
                title.as_ptr(),
                WS_POPUP,
                x, y, w, ph,
                0, 0, instance, std::ptr::null_mut(),
            )
        };
        if hwnd == 0 {
            continue;
        }
        unsafe { SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        let surface = create_surface(hwnd, w, ph);
        let canvas = gdi::Canvas::new(w, ph);
        a.displays.push(LineDisplay { hwnd, x, y, w, h: ph, sf, surface, canvas });
    }
    let lw = a.displays.first().map(|d| d.w as f32 / d.sf).unwrap_or(1920.0);
    a.layout(lw);
}

/// 重建所有显示器窗口。DPI/显示器变化、相片大小档位切换都走这里。
/// 新窗口默认带 WS_EX_TRANSPARENT，若当前正在接管鼠标要重新摘掉，
/// 而 set_capture 在同一状态下是空操作，所以先把状态位清掉再调。
fn rebuild_windows() {
    let cls = wide("PicLineWindow");
    let inst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let a = app();
    let cap = a.capturing;
    a.capturing = false;
    rebuild_displays(cls.as_ptr(), inst);
    if cap {
        a.set_capture(true);
    }
    a.dirty = true;
}

// ---------------- 捕获管线 tick ----------------

fn tick_capture(a: &mut App, t: i64) {
    // 文件夹：250ms，连续两次大小稳定
    let rd = match fs::read_dir(&a.screenshots) {
        Ok(r) => r,
        Err(_) => {
            let _ = fs::create_dir_all(&a.screenshots);
            return;
        }
    };
    let mut ready = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !crate::inbox::is_image_name(&name) {
            continue;
        }
        let path = e.path();
        // 「取下并保存到截图文件夹」放回去的文件：跳过，别抓回来
        if a.core.is_ignored(&path) {
            continue;
        }
        let md = match e.metadata() {
            Ok(m) if m.is_file() => m,
            _ => continue,
        };
        let mt = md.modified()
            .ok()
            .and_then(|x| x.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        if !a.core.is_fresh(mt) {
            continue;
        }
        let size = md.len();
        if size == 0 {
            continue;
        }
        match a.pending.get_mut(&path) {
            Some((prev, n)) if *prev == size => {
                *n += 1;
                if *n >= 2 {
                    ready.push(path.clone());
                }
            }
            _ => {
                a.pending.insert(path, (size, 1));
            }
        }
    }
    for src in ready {
        a.pending.remove(&src);
        let ext = src.extension().map(|e| format!(".{}", e.to_string_lossy().to_ascii_lowercase())).unwrap_or_else(|| ".png".into());
        let img = gdi::load_image(&src);
        if img.is_null() {
            continue;
        }
        let mut w = 0u32;
        let mut h = 0u32;
        unsafe {
            gdi::GdipGetImageWidth(img, &mut w);
            gdi::GdipGetImageHeight(img, &mut h);
            gdi::GdipDisposeImage(img);
        }
        if !a.core.take_over {
            continue;
        }
        let dest = crate::capture::unique_name(&a.inbox_dir, "shot", &ext, t, &win32::random_hex3());
        if fs::rename(&src, &dest).is_ok() || (fs::copy(&src, &dest).is_ok() && fs::remove_file(&src).is_ok()) {
            if let Some(clip) = a.core.on_file_capture(&visual::dims(w, h), t) {
                let _ = fs::remove_file(clip);
            }
            trace::ev("capture_file", &dest.to_string_lossy());
            a.rescan();
            peek_on_new(a);
        }
    }
}

/// 新截图到达：线收着且没有全屏应用时，探头展示 2.5s（原版 peekFor）
fn peek_on_new(a: &mut App) {
    if !a.shown && !a.fg_fullscreen && a.cfg.show_line {
        trace::ev("peek", "new-item");
        a.reveal(false, true);
    }
}

fn tick_clipboard(a: &mut App, t: i64) {
    // 轻量探测：只取 24×24 指纹（576 次采样），不建全尺寸缓冲。
    // 原来这里每次都把整幅 DIB 逐像素搬进 png_rows（2560×1600 → 12.3MB），
    // 而剪贴板里放着一张图不动时，它每 800ms 白搬一次。
    let Some(probe) = win32::clipboard_probe() else { return };
    let key = visual::visual_key(&probe.quantized, probe.width, probe.height);
    let dims = visual::dims(probe.width, probe.height);
    if a.core.poll_clipboard(&key, &dims, t) == ClipDecision::Accept {
        // 确认要收下，才做全尺寸解码；并复核指纹，防止这几毫秒里剪贴板又变了
        let Some(snap) = win32::clipboard_export(&probe) else {
            a.core.forget_clipboard_key();
            return;
        };
        let bytes = png::encode_rows(snap.width, snap.height, &snap.png_rows);
        if bytes.is_empty() {
            return;
        }
        let dest = crate::capture::unique_name(&a.inbox_dir, "clip", ".png", t, &win32::random_hex3());
        if fs::write(&dest, bytes).is_ok() {
            trace::ev("capture_clip", &dest.to_string_lossy());
            a.core.on_clip_capture(&dims, dest, t);
            a.rescan();
            peek_on_new(a);
        }
    }
}

// ---------------- tick / 动画 ----------------

/// 持续钉在最顶层，等价 Electron `setAlwaysOnTop(true,'screen-saver')`。
/// 外部窗口（看图器、浏览器）被激活关闭后，Windows 会把前台窗口提到
/// topmost 组之前；只在「接管瞬间」置顶不够，因为那时 capturing 可能早已是
/// true，set_capture 是 no-op。150ms 节流 + NOACTIVATE：不抢焦点、不改尺寸。
static LAST_TOP: AtomicI64 = AtomicI64::new(0);
fn keep_on_top(a: &App) {
    let t = now();
    if t - LAST_TOP.load(Ordering::Relaxed) < 150 {
        return;
    }
    LAST_TOP.store(t, Ordering::Relaxed);
    for d in &a.displays {
        unsafe {
            SetWindowPos(d.hwnd, HWND_TOPMOST, 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

/// 立刻落盘并记下"已写入的内容"，免得 tick 里再重复写同一份配置。
fn persist_cfg(a: &mut App) {
    if Settings::save(&a.data_dir, &a.cfg).is_ok() {
        a.cfg_sig = a.cfg.to_json();
    }
}

fn tick() {
    // DoDragDrop 期间由 Windows 泵送消息，跳过以免重入窗口状态
    if crate::drag::DRAGGING.load(Ordering::Relaxed) {
        return;
    }
    let t = now();
    let a = app();
    keep_on_top(a);
    if t - a.last_tick[0] >= 60 {
        a.last_tick[0] = t;
        poll_cursor(t);
    }
    if t - a.last_tick[1] >= 250 {
        a.last_tick[1] = t;
        tick_capture(a, t);
        a.tracker.tick();
    }
    if t - a.last_tick[2] >= 350 {
        a.last_tick[2] = t;
        let d = a.displays.first().map(|d| FgDisplay {
            x: d.x, y: d.y, w: (d.w as f32 / d.sf) as i32, h: (d.h as f32 / d.sf) as i32,
            scale_factor: d.sf as f64,
        });
        let fs = d.map(|d| fg_is_fullscreen(win32::foreground_info().as_ref(), &d)).unwrap_or(false);
        if fs != a.fg_fullscreen {
            trace::ev("fullscreen", if fs { "true" } else { "false" });
        }
        a.fg_fullscreen = fs;
    }
    if t - a.last_tick[3] >= 800 {
        a.last_tick[3] = t;
        tick_clipboard(a, t);
    }
    if t - a.last_tick[4] >= 10_000 {
        a.last_tick[4] = t;
        a.core.prune(t);
        a.last_mem = a.tracker.report();
    }
    if t - a.last_tick[5] >= 3500 {
        a.last_tick[5] = t;
        // 只有配置真的变了才落盘。原来这里是无条件每 3.5 秒写一次
        // （常驻一天约 2.5 万次 fs::write），纯属白写盘。
        let json = a.cfg.to_json();
        if json != a.cfg_sig && Settings::save(&a.data_dir, &a.cfg).is_ok() {
            a.cfg_sig = json;
        }
    }

    // peek 到期 / 延迟收起
    if a.peek_until > 0 && t > a.peek_until {
        a.peek_until = 0;
        let (px, py) = unsafe {
            let mut p = Point { x: 0, y: 0 };
            GetCursorPos(&mut p);
            (p.x, p.y)
        };
        let inside = a.displays.iter().any(|d| px >= d.x && px <= d.x + d.w && py >= d.y && py <= d.y + d.h);
        if !inside {
            a.hide();
        }
    }
    if a.hide_at > 0 && t > a.hide_at && !a.pinned {
        a.hide();
    }
    // 首次运行引导：800ms 后 peek 展示
    if a.first_run_show_at > 0 && t >= a.first_run_show_at {
        a.first_run_show_at = 0;
        if a.force_show {
            a.reveal(true, false); // pinned，不自动收起
        } else {
            a.reveal(false, true);
        }
    }

    // 长按
    if a.gesture.down && !a.gesture.held && !a.gesture.dragging && t - a.gesture.down_at >= HOLD_MS {
        a.gesture.held = true;
        // 长按=编辑，跟"单击复制"互斥：把那次待复制撤掉
        a.gesture.pending_copy = None;
        a.gesture.press_id.clear();
        a.dirty = true;
        let id = a.gesture.id.clone();
        trace::ev("hold", &id);
        if let Some(p) = a.item_path(&id) {
            shell_edit(&p);
        }
    }

    // 单击延时落地：双击判定窗过去、期间没有第二击，才真正写剪贴板。
    // 原来按下即复制，双击打开前必然先复制一遍。
    if let Some((id, due)) = a.gesture.pending_copy.clone() {
        if t >= due {
            a.gesture.pending_copy = None;
            trace::ev("click", "single");
            do_copy(a, &id);
        }
    }

    // 滑入/收起动画
    let mut need_render = false;
    if a.animating {
        let p = ((t - a.anim_start) as f32 / a.anim_ms as f32).clamp(0.0, 1.0);
        let target = a.anim_to;
        let e = if a.anim_to == 0.0 {
            // easeOutBack（近似 cubic-bezier(.22,1.28,.36,1) 的过冲）
            let c1 = 1.70158f32;
            let c3 = c1 + 1.0;
            let u = p - 1.0;
            1.0 + c3 * u * u * u + c1 * u * u
        } else {
            p * p * p // easeInCubic
        };
        a.offset = a.anim_from + (target - a.anim_from) * e;
        if p >= 1.0 {
            a.offset = target;
            a.animating = false;
            if !a.shown {
                a.set_capture(false);
            }
        }
        need_render = true;
    }

    // 弹簧摆动（只在展开时）
    if a.shown {
        let mut gusts = std::mem::take(&mut a.gusts);
        for (at, idx, dv) in gusts.drain(..) {
            if at <= t {
                if let Some(p) = a.pegs.get_mut(idx) {
                    p.v += dv;
                }
                need_render = true;
            } else {
                a.gusts.push((at, idx, dv));
            }
        }
        if !gusts.is_empty() {
            // drain 已清空，剩余项已放回 a.gusts；避免重复插入
        }
        // 悬停时：不再起新的一阵风，并把阻尼临时加大，让正在摆的相片平滑停住。
        // 这条不只是省 CPU —— 常态微风每 3.8~8.5s 吹一次、每次要约 5s 才衰减到静止，
        // 画面几乎永不停歇，"停住不动就不重绘"的时刻根本不会出现；
        // 而对用户来说，鼠标停在某张图上时画面稳下来也更利于看清。
        // 手一移开，最多 1.2s 后微风照旧。
        let hover_any = a.pegs.iter().any(|p| p.hover);
        // 风档见 config 的 wind：0 关 / 1 轻 / 2 标准。
        // 关档不只是"不起新风"，还要把当前摆幅清掉，否则要等约 5 秒自然衰减才静止。
        if a.cfg.wind <= 0 {
            if a.calm_all() {
                need_render = true;
            }
        } else if t >= a.next_gust {
            if hover_any {
                a.next_gust = t + 1200;
            } else {
                let (lo, hi, gap_lo, gap_hi) = if a.cfg.wind == 1 {
                    (0.8, 1.8, 5500.0, 10_000.0)
                } else {
                    (1.6, 3.4, 3800.0, 8500.0)
                };
                let strength = rand_range(lo, hi);
                for i in 0..a.pegs.len() {
                    let sign = if rand01() < 0.5 { -1.0 } else { 1.0 };
                    a.gusts.push((t + (rand01() * 350.0) as i64, i, strength * 30.0_f32.sqrt() * sign));
                }
                a.next_gust = t + rand_range(gap_lo, gap_hi) as i64;
            }
        }
        // 真实帧间隔积分：偶发 31ms 抖动时摆动速度不减半，快帧也不会被加速。
        // 上限 33ms 是这套显式欧拉积分（K=30）的稳定边界；超出按 33ms 计。
        let dt = physics_dt(a.last_physics_ms, t);
        a.last_physics_ms = t;
        for p in &mut a.pegs {
            if p.a.abs() < 0.004 && p.v.abs() < 0.02 {
                p.a = 0.0;
                p.v = 0.0;
                continue;
            }
            let c = if hover_any { SPRING_C_HOVER } else { SPRING_C };
            p.v += (-30.0 * p.a - c * p.v) * dt;
            p.a += p.v * dt;
            need_render = true;
        }
        if !a.gusts.is_empty() {
            need_render = true;
        }
    }
    // 掉落（✕ 删除）与到达（新截图滑入）靠时间推进，必须持续续帧。
    // 以前这两个动画是沾了"capturing 每帧强制重绘"的光，改成 dirty 后必须显式续帧，
    // 否则静止状态下删相片会卡在半空、新相片不会滑进来。两段都短（300/460ms）。
    for p in &a.pegs {
        if p.falling || now() - p.arrived_at < 600 {
            need_render = true;
            break;
        }
    }
    if now() < a.toast_until || a.menu_open {
        need_render = true;
    }
    // hover / capturing 这类"可能长期静止"的状态改由 dirty 驱动（状态翻转时置位一次），
    // 不再每帧强制重绘；按住/拖动仍逐帧，因为期间位置一直在变。
    let rendered = need_render || a.dirty || a.gesture.down;
    if rendered {
        render_all();
        a.dirty = false;
    }
    // 验收钩子：固定 250ms 窗口统计「真实渲染帧数」。用固定窗口而不是"攒够一秒才写"，
    // 静止期（不重绘）也会如实输出 0，不会把两段动画之间的空闲误算成低帧率。
    // TQ_TRACE 未设置时只是一次 OnceLock 查询，不写文件、不 format。
    if trace::enabled() {
        if rendered {
            a.fps_frames += 1;
        }
        let span = t - a.fps_since;
        if span >= 250 {
            trace::ev("fps", &format!("{:.1}", a.fps_frames as f64 * 1000.0 / span as f64));
            a.fps_frames = 0;
            a.fps_since = t;
        }
    }
    write_state(a);
    update_timer_rate();
}

fn poll_cursor(_t: i64) {
    let (px, py) = unsafe {
        let mut p = Point { x: 0, y: 0 };
        GetCursorPos(&mut p);
        (p.x, p.y)
    };
    let a = app();
    let sf = a.displays.first().map(|d| d.sf).unwrap_or(1.0);
    let nearest = a.displays.iter().find(|d| px >= d.x && px <= d.x + d.w && py >= d.y && py <= d.y + d.h).map(|d| (d.x, d.y, d.w, d.h));
    let (dx, dy, dw, _dh) = nearest.unwrap_or((0, 0, 0, 0));
    let in_band = nearest.is_some()
        && (py - dy) as f32 <= BAND_H * sf
        && (px - dx) as f32 >= dw as f32 * 0.22
        && (px - dx) as f32 <= dw as f32 * 0.78;
    let in_strip = a.displays.iter().any(|d| {
        px >= d.x - 4 && px <= d.x + d.w + 4 && py >= d.y - 4 && py <= d.y + d.h
    });
    if a.shown {
        if in_strip {
            a.hide_at = 0;
        } else if !a.pinned && a.hide_at == 0 {
            a.hide_at = now() + HIDE_DELAY_MS;
        }
        a.since_in_band = 0;
    } else if in_band && !a.fg_fullscreen {
        if a.since_in_band == 0 {
            a.since_in_band = now();
        } else if now() - a.since_in_band >= REVEAL_DELAY_MS {
            trace::ev("band_reveal", "");
            a.reveal(false, false);
        }
    } else {
        a.since_in_band = 0;
    }
    let hit = a.cursor_hits(px, py).is_some();
    if now() < a.dragging_until || a.gesture.down {
        // 按住相片到抬起之间必须保持接管：拖出时鼠标会离开相片矩形，
        // 若此刻放开穿透，WM_MOUSEMOVE 就断流，7px 阈值永远触发不了。
        a.set_capture(true);
    } else if a.animating && !a.shown {
        // 等价 main.js hideLine() 的 setTimeout(260) hardIgnore：
        // 收起动画播完前保持接管，不能让 60ms 轮询提前把 WS_EX_TRANSPARENT 放回去。
        a.set_capture(true);
    } else {
        a.set_capture(hit);
    }
    // hover 状态：只在真正翻转时请求一次重绘。
    // 原来这里是"只要有任一张 hover 就每帧重绘"，鼠标停在相片上（最常见状态）
    // 会以 60fps 重绘整屏，而画面其实一个像素都没变。
    let hover_id = a.hit_peg_id(px, py);
    let mut hover_changed = false;
    for p in &mut a.pegs {
        let want = hover_id.as_deref() == Some(p.id.as_str());
        if p.hover != want {
            p.hover = want;
            hover_changed = true;
        }
    }
    if hover_changed {
        a.dirty = true;
    }
}

fn update_timer_rate() {
    let a = app();
    let fast = a.animating || a.shown || a.menu_open || now() < a.toast_until;
    let want = if fast { FRAME_FAST_MS } else { FRAME_IDLE_MS };
    if want != a.timer_ms {
        a.timer_ms = want;
        unsafe { SetTimer(a.controller, 1, want, std::ptr::null_mut()) };
    }
}

// ---------------- 窗口过程 ----------------

#[allow(static_mut_refs)]
extern "system" fn wnd_proc(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize {
    // CreateWindowExW 会同步派发 WM_NCCREATE/WM_CREATE，此时 APP 尚未安装；
    // 这些消息必须直接交给默认过程，否则启动即崩。
    if unsafe { APP.is_none() } {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let a = app();
    match msg {
        WM_SETCURSOR => {
            // 只接管客户区；非客户区交回系统默认处理。显式 SetCursor 是为了
            // 把启动时残留的忙碌蓝圈清掉，并复现原版 default / pointer 两种形状。
            if (lp as u32 & 0xFFFF) == HTCLIENT {
                let mut p = Point { x: 0, y: 0 };
                unsafe { GetCursorPos(&mut p) };
                let menu_open = a.menu_open;
                let hand = menu_open || hit_xbtn(p.x, p.y).is_some();
                unsafe { SetCursor(sys_cursor(if hand { IDC_HAND } else { IDC_ARROW })) };
                return 1;
            }
            return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
        }
        WM_TIMER => {
            tick();
            return 0;
        }
        WM_HOTKEY => {
            trace::ev("hotkey", "Ctrl+Alt+T");
            if a.shown && a.pinned {
                a.hide();
            } else {
                a.reveal(true, false);
            }
            return 0;
        }
        WM_DISPLAYCHANGE => {
            rebuild_windows();
            // 窗口/表面全部重建（新表面是纯透明），必须立刻重绘一次；
            // 以前靠 hover/capturing 的每帧强制重绘兜底，改成 dirty 后要显式请求。
            a.dirty = true;
            return 0;
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            // 二期：系统切深浅色时实时换托盘图标，不用重启。
            // 消息循环是 GetMessageW 阻塞泵，广播自然送达，无需轮询。
            if is_theme_change(msg, lp) {
                refresh_tray_theme();
            }
            return 0;
        }
        WM_DESTROY => {
            // 只有控制器窗口被销毁才退出。显示器窗口在 rebuild_displays()（切档位 / 换屏）
            // 里会被主动 DestroyWindow，若不分青红皂白就 PostQuit，切档位会直接把程序送走。
            if hwnd == a.controller {
                unsafe { PostQuitMessage(0) };
            }
            return 0;
        }
        WM_APP_TRAY => {
            let code = (lp as u32) & 0xFFFF;
            if code == WM_LBUTTONUP as u32 || code == WM_RBUTTONUP as u32 {
                trace::ev("tray_open", if code == WM_LBUTTONUP as u32 { "left" } else { "right" });
                let mut p = Point { x: 0, y: 0 };
                unsafe { GetCursorPos(&mut p) };
                let m = tray_menu();
                unsafe {
                    SetForegroundWindow(hwnd);
                    TrackPopupMenuEx(m, TPM_RIGHTBUTTON, p.x, p.y, hwnd, std::ptr::null_mut());
                    DestroyMenu(m);
                }
            }
            return 0;
        }
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as u16;
            handle_command(id);
            return 0;
        }
        WM_APP_QUIT => {
            trace::ev("quit", "WM_APP_QUIT");
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        WM_LBUTTONDOWN => {
            let (x, y) = (loword(lp), hiword(lp));
            let (px, py) = global_from(hwnd, x, y);
            // 菜单开启时先走菜单分支（等价原版 mousedown 捕获阶段的 onMenuOutside），
            // 否则点菜单项落到 ✕ 区域会顺手把相片删掉。
            if let Some(i) = if a.menu_open { None } else { hit_xbtn(px, py) } {
                trace::ev("down", &format!("xbtn:{}", i));
                let id = a.pegs.get(i).map(|p| p.id.clone());
                if let Some(id) = id {
                    if let Some(p) = a.pegs.get_mut(i) {
                        p.falling = true;
                    }
                    discard(a, &id);
                }
                return 0;
            }
            if a.menu_open {
                let (lx, ly) = local_from(hwnd, x, y);
                if let Some(mi) = menu_index(a.menu_x, a.menu_y, lx, ly - a.offset) {
                    let id = a.menu_id.clone();
                    a.menu_open = false;
                    run_menu_action(a, mi, &id);
                } else {
                    a.menu_open = false;
                    trace::ev("menu_dismiss", "outside");
                }
                render_all();
                return 0;
            }
            if let Some(id) = a.hit_peg_id(px, py) {
                trace::ev("down", &format!("peg:{}", id));
                a.gesture.down = true;
                a.gesture.down_x = px;
                a.gesture.down_y = py;
                a.gesture.down_at = now();
                a.gesture.held = false;
                a.gesture.dragging = false;
                // 同一张卡在双击窗口内再次按下 = 这多半是双击：立刻取消那次"待复制"，
                // 否则慢一点的双击会在"打开"之前先把图复制一遍。
                if a.gesture.pending_copy.as_ref().map(|(pid, _)| pid == &id).unwrap_or(false) {
                    a.gesture.pending_copy = None;
                    trace::ev("click", "cancel-pending");
                }
                a.gesture.id = id.clone();
                a.gesture.press_id = id;
                a.dirty = true; // 让按下高亮立刻出现（静止态本来不重绘）
            } else {
                trace::ev("down", "empty");
            }
            return 0;
        }
        WM_MOUSEMOVE => {
            let (x, y) = (loword(lp), hiword(lp));
            let (px, py) = global_from(hwnd, x, y);
            if a.gesture.down && !a.gesture.dragging {
                let d = ((px - a.gesture.down_x).pow(2) + (py - a.gesture.down_y).pow(2)) as f32;
                if d.sqrt() >= DRAG_PX {
                    trace::ev("drag_trigger", &format!("{:.1}px", d.sqrt()));
                    a.gesture.dragging = true;
                    a.gesture.held = false;
                    a.dragging_until = now() + 3500;
                    let id = a.gesture.id.clone();
                    start_drag(&id);
                }
            }
            return 0;
        }
        WM_LBUTTONUP => {
            if !a.gesture.down {
                return 0;
            }
            let g_held = a.gesture.held;
            let g_drag = a.gesture.dragging;
            let id = a.gesture.id.clone();
            let last_at = a.gesture.last_click_at;
            let last_id = a.gesture.last_click_id.clone();
            a.gesture.down = false;
            a.dragging_until = 0;
            if g_held || g_drag {
                a.gesture.pending_copy = None;
                a.gesture.press_id.clear();
                a.dirty = true;
                trace::ev("click", if g_held { "held" } else { "drag" });
                return 0;
            }
            let dbl = win32::double_click_ms();
            if now() - last_at < dbl && last_id == id {
                // 真双击：只打开，不碰剪贴板（那次待复制已在 DOWN 时取消）
                a.gesture.last_click_at = 0;
                a.gesture.pending_copy = None;
                a.gesture.press_id.clear();
                a.dirty = true;
                trace::ev("click", "double");
                if let Some(p) = a.item_path(&id) {
                    shell_open(&p);
                }
            } else {
                // 单击先记账，等判定窗过去再复制：给双击留出干净的时间窗
                a.gesture.last_click_at = now();
                a.gesture.last_click_id = id.clone();
                a.gesture.pending_copy = Some((id, now() + dbl));
                a.gesture.press_id.clear();
                a.dirty = true;
                trace::ev("click", "single-pending");
            }
            return 0;
        }
        WM_RBUTTONUP => {
            let (x, y) = (loword(lp), hiword(lp));
            let (px, py) = global_from(hwnd, x, y);
            if let Some(id) = a.hit_peg_id(px, py) {
                let (lx, ly) = local_from(hwnd, x, y);
                trace::ev("menu_open", &id);
                // 等价 line.js openMenu(): Math.min(x, innerWidth - mw - 6) / (mh 同理)
                // 不钳制时，在相片偏下位置右键会让菜单下半截落到 210px 窗口之外。
                let (lw, lh) = a.displays.iter().find(|d| d.hwnd == hwnd)
                    .map(|d| (d.w as f32 / d.sf, d.h as f32 / d.sf))
                    .unwrap_or((1920.0, panel_h()));
                a.menu_id = id;
                a.menu_x = lx.min(lw - MENU_W - 6.0).max(0.0);
                a.menu_y = (ly - a.offset).min(lh - menu_height() - 6.0).max(0.0);
                a.menu_open = true;
                a.set_capture(true);
                render_all();
            }
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn global_from(hwnd: isize, x: i32, y: i32) -> (i32, i32) {
    if let Some(d) = app().displays.iter().find(|d| d.hwnd == hwnd) {
        (d.x + x, d.y + y)
    } else {
        (x, y)
    }
}

fn local_from(hwnd: isize, x: i32, y: i32) -> (f32, f32) {
    let sf = app().displays.iter().find(|d| d.hwnd == hwnd).map(|d| d.sf).unwrap_or(1.0);
    (x as f32 / sf, y as f32 / sf)
}

/// ✕ 贴片视觉边长（随卡片缩放）
fn xbtn_size() -> f32 {
    XBTN_SIZE * card_scale()
}
fn xbtn_radius() -> f32 {
    XBTN_R * card_scale()
}
/// ✕ 命中边长：随卡片缩放，但保底 28px（Windows 建议的鼠标最小命中区约 24px，
/// 缩到 85% 档时 30×0.85=25.5 已经偏小，压到 28 更稳）。
fn xbtn_hit_size() -> f32 {
    (XBTN_HIT * card_scale()).max(28.0)
}

/// ✕ 热区左上角（局部坐标）。中心与卡片右上角重合：
/// x = peg.x + card_w()/2，y = 卡片顶 = ropey + 12（与 render_one 的 `top` 同源）。
fn xbtn_hit_rect(peg_x: f32, ropey: f32) -> (f32, f32) {
    let half = xbtn_hit_size() / 2.0;
    (peg_x + card_w() / 2.0 - half, ropey + card_top_offset() - half)
}

fn hit_xbtn(px: i32, py: i32) -> Option<usize> {
    let a = app();
    let d = a.displays.iter().find(|d| px >= d.x && px <= d.x + d.w && py >= d.y && py <= d.y + d.h)?;
    let lx = (px - d.x) as f32 / d.sf;
    let ly = (py - d.y) as f32 / d.sf - a.offset;
    a.xbtn_at(lx, ly)
}

fn run_menu_action(a: &mut App, mi: usize, id: &str) {
    trace::ev("menu_action", &format!("{}:{}", mi, id));
    match mi {
        0 => {
            do_copy(a, id);
        }
        1 => {
            if let Some(p) = a.item_path(id) {
                shell_edit(&p);
            }
        }
        2 => {
            if let Some(p) = a.item_path(id) {
                shell_open(&p);
            }
        }
        3 => save_as(a, id),
        5 => take_down(a, id),
        6 => discard(a, id),
        _ => {}
    }
}

fn handle_command(id: u16) {
    trace::ev("command", &id.to_string());
    let a = app();
    match id {
        ID_TOGGLE => {
            if a.shown && a.pinned {
                a.hide();
            } else {
                a.reveal(true, false);
            }
        }
        ID_TAKEOVER => {
            a.cfg.take_over = !a.cfg.take_over;
            a.core.set_options(Some(a.cfg.take_over), None);
            persist_cfg(a);
        }
        ID_CLIPWATCH => {
            a.cfg.clipboard_watch = !a.cfg.clipboard_watch;
            a.core.set_options(None, Some(a.cfg.clipboard_watch));
            persist_cfg(a);
        }
        ID_HINT => {
            // 只改绘制开关，不碰布局：胶囊在 render_one 里按 cfg 决定画不画，
            // 所以切换后请求一次重绘即可立即生效（面板没展开时改的则是下次展开生效）。
            a.cfg.show_hint = !a.cfg.show_hint;
            persist_cfg(a);
            a.dirty = true;
            trace::ev("hint", if a.cfg.show_hint { "on" } else { "off" });
        }
        ID_ANIM => {
            a.cfg.anim = !a.cfg.anim;
            persist_cfg(a);
            // 关掉时若正好在动画中途，直接跳到终点，别让面板停在半路
            if !a.cfg.anim {
                a.finish_anim();
            }
            a.dirty = true;
            trace::ev("anim", if a.cfg.anim { "on" } else { "off" });
        }
        ID_INBOX => {
            let p = a.inbox_dir.clone();
            shell_open(&p);
        }
        ID_AUTOSTART => set_autostart(!autostart_enabled()),
        ID_ABOUT => {
            let text = wide(&about_text());
            let cap = wide("关于 图墙");
            // 关于页兼作仓库入口：点「是」打开 REPO_URL，点「否」/Esc 关闭。
            // 默认按钮给了「否」，避免只为看版本号的人敲回车误开浏览器。
            let r = unsafe {
                MessageBoxW(
                    0,
                    text.as_ptr(),
                    cap.as_ptr(),
                    MB_ICONINFORMATION | MB_YESNO | MB_DEFBUTTON2,
                )
            };
            trace::ev("about", if r == IDYES { "open_repo" } else { "close" });
            if r == IDYES {
                shell_open_url(REPO_URL);
            }
        }
        ID_QUIT => unsafe { PostQuitMessage(0) },
        id if (ID_MAX_BASE..ID_MAX_BASE + 100).contains(&id) => {
            // 子菜单「绳上最多相片数」：改完立刻重排，多出来的相片会被摘下但文件不动
            a.cfg.max_pegs = (id - ID_MAX_BASE) as i64;
            persist_cfg(a);
            a.rescan();
            trace::ev("max_pegs", &a.cfg.max_pegs.to_string());
        }
        id if (ID_SCALE_BASE..ID_SCALE_BASE + SCALE_CHOICES.len() as u16).contains(&id) => {
            let pct = SCALE_CHOICES[(id - ID_SCALE_BASE) as usize].0;
            a.cfg.card_scale = pct;
            set_card_scale(pct);
            persist_cfg(a);
            // 面板高度和缩略图尺寸都跟着变：清掉旧缩略图 → 重建窗口 → 重排
            a.pegs.clear();
            rebuild_windows();
            a.rescan();
            a.dirty = true;
            trace::ev("card_scale", &pct.to_string());
        }
        id if (ID_ICON_BASE..ID_ICON_BASE + ICON_CHOICES.len() as u16).contains(&id) => {
            a.cfg.icon_theme = ICON_CHOICES[(id - ID_ICON_BASE) as usize].0.into();
            persist_cfg(a);
            update_tray_icon();
            trace::ev("icon_theme", &a.cfg.icon_theme);
        }
        id if (ID_WIND_BASE..ID_WIND_BASE + 100).contains(&id) => {
            a.cfg.wind = (id - ID_WIND_BASE) as i64;
            persist_cfg(a);
            // 关微风时把正在摆的相片就地冻结，否则要等 5 秒衰减才静止
            if a.cfg.wind == 0 {
                a.calm_all();
            }
            a.dirty = true;
            trace::ev("wind", &a.cfg.wind.to_string());
        }
        _ => {}
    }
}

/// 拖出：OLE CF_HDROP，交给系统决定落到应用（发副本）还是文件夹（存一份）。
/// 相片文件本身不动，仍留在绳上；3.5s 抑制收起由 dragging_until 保证。
fn start_drag(id: &str) {
    let path = app().item_path(id);
    if let Some(p) = path {
        trace::ev("drag_start", &p.to_string_lossy());
        let ok = crate::drag::drag_file(&p);
        trace::ev("drag_end", if ok { "ok" } else { "fail" });
        // DoDragDrop 会在 OLE 模态循环里消费掉 LBUTTONUP，窗口过程收不到抬起，
        // 手势状态会一直停在 down=true / dragging=true。这里显式复位，
        // dragging_until 仍保留 3.5s 抑制收起（等价原版 dragOut）。
        let a = app();
        a.gesture.down = false;
        a.gesture.held = false;
        a.gesture.dragging = false;
        a.gesture.last_click_at = 0;
    } else {
        trace::ev("drag_start", "fail:no-item");
    }
}

// ---------------- 入口 ----------------

pub struct GuiOptions {
    pub data_dir: PathBuf,
    pub inbox_dir: PathBuf,
    pub cfg: Settings,
    pub pictures: PathBuf,
    pub shots_override: Option<PathBuf>,
    pub probe_out: Option<PathBuf>,
}

pub fn run(opts: GuiOptions) {
    unsafe {
        SetProcessDpiAwarenessContext(-4); // PER_MONITOR_AWARE_V2
    }
    let t0 = now();
    let mut core = CaptureCore::start(t0);
    let cfg = opts.cfg.clone();
    core.set_options(Some(cfg.take_over), Some(cfg.clipboard_watch));
    if let Some(snap) = win32::clipboard_snapshot() {
        core.set_baseline_key(Some(visual::visual_key(&snap.quantized, snap.width, snap.height)));
    }
    let screenshots = opts.shots_override.unwrap_or_else(|| opts.pictures.join("Screenshots"));
    let _ = fs::create_dir_all(&screenshots);
    let first_run = !cfg.first_run_done;
    let force_show = std::env::var("TQ_FORCE_SHOW").is_ok();
    let mut cfg2 = cfg.clone();
    if first_run {
        cfg2.first_run_done = true;
        let _ = Settings::save(&opts.data_dir, &cfg2);
    }

    let class_name = wide("PicLineWindow");
    let title = wide("图墙");
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    unsafe {
        let cls = WndClassExW {
            cb_size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            lpfn_wnd_proc: wnd_proc as *const c_void,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: instance,
            h_icon: 0,
            h_cursor: sys_cursor(IDC_ARROW),
            h_br_background: 0,
            lpsz_menu_name: std::ptr::null(),
            lpsz_class_name: class_name.as_ptr(),
            h_icon_sm: 0,
        };
        RegisterClassExW(&cls);
    }
    let controller = unsafe {
        CreateWindowExW(
            0, class_name.as_ptr(), title.as_ptr(), 0,
            0, 0, 0, 0, -3isize, 0, instance, std::ptr::null_mut(),
        )
    };

    // 先应用相片大小档位：面板高度、缩略图尺寸都由它决定，
    // 必须赶在 App 初始化（offset 用 hide_offset()）和重建窗口之前
    set_card_scale(cfg2.card_scale);
    let cfg_sig_init = cfg2.to_json();
    unsafe {
        APP = Some(App {
            cfg: cfg2,
            data_dir: opts.data_dir,
            inbox_dir: opts.inbox_dir,
            screenshots,
            pictures: opts.pictures,
            displays: Vec::new(),
            controller,
            tray_added: false,
            tray_icon: 0,
            tray_icon_owned: false,
            tray_mode: String::new(),
            items: Vec::new(),
            pegs: Vec::new(),
            core,
            tracker: MemTracker::default(),
            shown: false,
            pinned: false,
            offset: hide_offset(),
            anim_from: hide_offset(),
            anim_to: hide_offset(),
            anim_start: t0,
            anim_ms: 1,
            animating: false,
            since_in_band: 0,
            hide_at: 0,
            peek_until: 0,
            capturing: false,
            dirty: true, // 启动后首帧必定要画
            dragging_until: 0,
            gesture: Gesture::default(),
            menu_open: false,
            menu_id: String::new(),
            menu_x: 0.0,
            menu_y: 0.0,
            toast: String::new(),
            toast_until: 0,
            fg_fullscreen: false,
            pending: HashMap::new(),
            last_tick: [t0; 6],
            next_gust: t0 + 1500,
            gusts: Vec::new(),
            rng: 8_812_726_314_123_252,
            timer_ms: FRAME_IDLE_MS,
            last_physics_ms: t0,
            fps_frames: 0,
            fps_since: t0,
            last_items_sig: String::new(),
            cfg_sig: cfg_sig_init,
            probe_out: opts.probe_out,
            probe_start: std::time::Instant::now(),
            first_run_show_at: if first_run || force_show { t0 + 800 } else { 0 },
            force_show,
            last_mem: String::new(),
        });
    }

    rebuild_displays(class_name.as_ptr(), instance);
    app().rescan();
    add_tray(controller);
    app().tray_added = true;
    unsafe {
        RegisterHotKey(controller, 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_T);
        SetTimer(controller, 1, FRAME_IDLE_MS, std::ptr::null_mut());
    }
    render_all();

    loop {
        let mut msg: Msg = unsafe { std::mem::zeroed() };
        let r = unsafe { GetMessageW(&mut msg, 0, 0, 0) };
        if r <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if let Some(out) = app().probe_out.clone() {
            if app().probe_start.elapsed() >= std::time::Duration::from_secs(12) {
                let s = crate::memprobe::sample();
                let _ = fs::write(&out, s.to_probe_json());
                app().probe_out = None;
                unsafe { PostQuitMessage(0) };
            }
        }
    }

    unsafe {
        UnregisterHotKey(controller, 1);
        let mut n: NotifyIconDataW = std::mem::zeroed();
        n.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
        n.h_wnd = controller;
        n.u_id = 1;
        Shell_NotifyIconW(NIM_DELETE, &mut n);
        // 托盘已摘掉，私有图标句柄此刻释放才安全（共享系统图标不动）
        if app().tray_icon_owned && app().tray_icon != 0 {
            DestroyIcon(app().tray_icon);
        }
    }
    for d in &app().displays {
        destroy_surface(&d.surface);
    }
    let _ = &app().last_mem;
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_variant_follows_system_only_in_auto() {
        // auto：浅色任务栏 -> 日间浅色图标；深色任务栏 -> 夜间深色图标
        assert_eq!(super::icon_variant("auto", true), "day");
        assert_eq!(super::icon_variant("auto", false), "night");
        // 手动锁定不受系统影响
        assert_eq!(super::icon_variant("day", false), "day");
        assert_eq!(super::icon_variant("night", true), "night");
        // 乱值按 auto（settings 层已夹紧，这里双保险）
        assert_eq!(super::icon_variant("sepia", true), "day");
    }

    #[test]
    fn theme_change_filter_only_accepts_immersive_color_set() {
        let imm = super::wide("ImmersiveColorSet");
        let env = super::wide("Environment");
        let lp_imm = imm.as_ptr() as isize;
        let lp_env = env.as_ptr() as isize;
        assert!(super::is_theme_change(super::WM_SETTINGCHANGE, lp_imm));
        assert!(!super::is_theme_change(super::WM_SETTINGCHANGE, lp_env));
        assert!(!super::is_theme_change(super::WM_SETTINGCHANGE, 0));
        // 经典主题消息不看 lParam
        assert!(super::is_theme_change(super::WM_THEMECHANGED, 0));
        // 其它消息即便带同名 lParam 也不认
        assert!(!super::is_theme_change(super::WM_TIMER, lp_imm));
    }

    #[test]
    fn about_text_carries_repo_entry() {
        let t = super::about_text();
        // 版本号跟着 Cargo.toml 走，不写死
        assert!(t.contains(&format!("图墙 v{}", env!("CARGO_PKG_VERSION"))));
        // 仓库入口：地址得真在正文里，且是 https（ShellExecuteW 才认）
        assert!(t.contains(super::REPO_URL), "关于页正文里没有仓库地址");
        assert!(super::REPO_URL.starts_with("https://github.com/"));
        // 结尾问句必须存在：MB_YESNO 的按钮没有自定义文案，
        // 少了这句用户不知道点「是」会开浏览器
        assert!(t.trim_end().ends_with("现在打开这个仓库吗?"), "关于页缺『打开仓库』的问句");
    }

    #[test]
    fn menu_hit_mapping() {
        // 分隔项是第 4 项，不响应点击
        assert_eq!(super::menu_index(10.0, 10.0, 20.0, 10.0 + 5.0 + 3.0), Some(0));
        assert_eq!(super::menu_index(10.0, 10.0, 20.0, 10.0 + 5.0 + 26.0 * 3.0 + 2.0), Some(3));
        assert_eq!(super::menu_index(10.0, 10.0, 5.0, 20.0), None);
        assert_eq!(super::menu_index(10.0, 10.0, 20.0, 10.0 + 5.0 + 26.0 * 4.0 + 4.0), None);
    }

    #[test]
    fn menu_geometry_matches_css() {
        assert_eq!(super::menu_height(), 10.0 + 9.0 + 156.0);
    }

    /// 几何类测试要串行（缩放是全局原子），并且每个档位都得过一遍。
    fn with_scales(f: impl Fn(f32)) {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for pct in [85i64, 100, 115] {
            super::set_card_scale(pct);
            f(super::card_scale());
        }
        super::set_card_scale(100);
    }

    #[test]
    fn hint_capsule_fits_text_and_panel() {
        let w = super::hint_text_width();
        let capsule = w + 2.0 * super::HINT_PAD_X;
        assert!(w > 250.0, "提示文案宽度估算异常: {}", w);
        assert!(capsule < 460.0, "胶囊 {}px 超出底部可用区域会压到别处", capsule);
        with_scales(|_s| {
            assert!(super::hint_y() + super::HINT_H <= super::panel_h(), "胶囊底部越出面板");
        });
        assert!((super::HINT_INK >> 24) == 0xFF, "提示文字必须不透明，否则又会被壁纸吃掉");
    }

    #[test]
    fn hidden_badge_stays_inside_panel_and_clear_of_hint() {
        let hint_right = super::HINT_X - super::HINT_PAD_X
            + super::hint_text_width()
            + 2.0 * super::HINT_PAD_X;
        for lw in [1024.0f32, 1280.0, 1706.0, 2560.0] {
            for bw in [70.0f32, 90.0, 130.0] {
                let x = super::badge_x(lw, bw, hint_right);
                assert!(x >= 0.0, "lw={} bw={} x={} 越出左边界", lw, bw, x);
                assert!(x + bw <= lw, "lw={} bw={} x={} 越出右边界", lw, bw, x);
                assert!(x >= hint_right + 8.0 - 0.5, "lw={} bw={} 压到了提示条", lw, bw);
            }
        }
        // 极窄屏放不下时，允许靠紧提示条，但不能跑到面板外
        let x = super::badge_x(320.0, 130.0, hint_right);
        assert!(x >= 0.0 && x + 130.0 <= 320.0, "窄屏兜底越界: x={}", x);
    }

    #[test]
    fn text_width_scales_with_digits_and_fullwidth() {
        let one = super::text_width("另有 1 张", super::HINT_FONT);
        let many = super::text_width("另有 100 张", super::HINT_FONT);
        assert!(many > one, "位数变多应更宽: {} vs {}", one, many);
        // 全角按 1 个字宽、半角按 0.45；估宽必须明显大于"全按半角算"
        assert!(one > 4.0 * super::HINT_FONT * 0.45);
    }

    #[test]
    fn xbtn_hit_area_covers_button_and_stays_clear_of_neighbor() {
        with_scales(|s| {
            // 卡片中心 x=0、绳点 ropey=10 ⇒ 卡片右上角 (card_w/2, 10+卡顶偏移)
            let (l, t) = super::xbtn_hit_rect(0.0, 10.0);
            let size = super::xbtn_size();
            let hit = super::xbtn_hit_size();
            let vx = super::card_w() / 2.0 - size / 2.0;
            let vy = 10.0 + super::card_top_offset() - size / 2.0;
            assert!(l <= vx && l + hit >= vx + size, "scale={} 热区水平没盖住按钮", s);
            assert!(t <= vy && t + hit >= vy + size, "scale={} 热区竖直没盖住按钮", s);
            // 相邻卡片右移 spacing，其 cursor_hits 左缘内缩 2px
            let neighbor_left = super::spacing() - super::card_w() / 2.0 - 2.0;
            assert!(l + hit < neighbor_left,
                    "scale={} ✕ 热区右缘 {} 侵入相邻卡片 {}", s, l + hit, neighbor_left);
            // 旧版命中只有 18×18 且一半在卡片外；热区必须明显更大，且小档位不低于 28px
            assert!(hit >= 28.0 && hit > size, "scale={} 热区 {} 太小", s, hit);
        });
    }

    #[test]
    fn bottom_elements_survive_reveal_overshoot() {
        with_scales(|s| {
            // easeOutBack 峰值 e=1.1 ⇒ offset = -hide + |hide|*1.1
            let peak = (-super::hide_offset()) * 0.1;
            if (s - 1.0).abs() < 1e-6 {
                assert!((peak - 22.2).abs() < 0.01, "基准档过冲峰值算错了: {}", peak);
            }
            for &off in &[0.0f32, 5.0, peak] {
                let hy = super::hint_y();
                let screen_y = super::bottom_anchored_y(hy, off) + off;
                assert!((screen_y - hy).abs() < 1e-3,
                        "scale={} offset={} 时胶囊被顶到 {}（应钉在 {}）", s, off, screen_y, hy);
                assert!(screen_y + super::HINT_H <= super::panel_h(),
                        "scale={} offset={} 胶囊下沿越出 {}px 窗口", s, off, super::panel_h());
            }
            // 收起（offset<0）不补偿，照常跟随面板向上滑出
            let hy = super::hint_y();
            assert!((super::bottom_anchored_y(hy, -100.0) - hy).abs() < 1e-3);
        });
    }

    #[test]
    fn fast_frame_timer_must_stay_below_windows_tick() {
        // Windows USER 定时器把 elapse 向上量化到 15.625ms 的整数倍：
        // 请求 16ms 会大量落到 2 个 tick = 31.25ms ≈ 32fps（2026-11-07 本机实测）。
        // 这条断言防止有人"顺手把 10 改回 16"，导致帧率悄悄腰斩。
        assert!(super::FRAME_FAST_MS < 16);
        assert!(super::FRAME_IDLE_MS >= 60);
    }

    #[test]
    fn physics_dt_tracks_real_elapsed_and_caps_stalls() {
        let d = super::physics_dt;
        assert!((d(1000, 1015) - 0.015).abs() < 1e-6, "正常 15.6ms 帧");
        assert!((d(1000, 1031) - 0.031).abs() < 1e-6, "抖动 31ms 帧不应被当成 16ms");
        assert!((d(1000, 5000) - 0.033).abs() < 1e-6, "休眠唤醒要夹住");
        assert_eq!(d(1000, 1000), 0.0);
    }

    #[test]
    fn ease_out_back_overshoots() {
        let p = 0.7f32;
        let c1 = 1.70158f32;
        let c3 = c1 + 1.0;
        let u = p - 1.0;
        let e = 1.0 + c3 * u * u * u + c1 * u * u;
        assert!(e > 1.0, "展开曲线应有过冲, 实得 {}", e);
    }
}
