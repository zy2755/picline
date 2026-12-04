//! 关于窗口：一个自绘的小对话框。
//!
//! 为什么不用 MessageBox：
//!   1. 按钮文字写死成「是/否」，没法说清"点这个是开浏览器"；
//!   2. 正文里的网址只是一串字符，不能点。
//! 所以这里自己画一个：横幅 + 图标 + 版本信息 + 可点击链接 + 「确定」。
//!
//! 结构上与面板窗口平行：注册独立窗口类、独立 wnd_proc，**不是模态**——
//! 托盘程序本来就没有主窗口，窗口开着也照样收截图、走帧循环。
//! 重绘走内存 DC + BitBlt 双缓冲，绘制方法复用 gdi::Canvas（from_hdc）。
//!
//! 配色刻意用图墙自己的暖色系（米白底 / 暖棕链接），没有照搬参考图的蓝。

use crate::api::*;
use crate::gdi::Canvas;
use crate::trace;
use std::ffi::c_void;
use std::sync::Mutex;

// ---- 布局（逻辑像素 / DIP，绘制时整体乘 DPI 缩放）----
const W: f32 = 460.0;
const H: f32 = 362.0;
const PAD: f32 = 26.0;
const BANNER_H: f32 = 106.0;
const ICON_BOX: f32 = 62.0;
const ICON_PAD: f32 = 4.0; // 图标白底比图标本体大出来的边
const LINK_SIZE: f32 = 13.0;
const LINK_H: f32 = 24.0; // 链接行高（也是命中热区高度）
const LINK_GAP: f32 = 26.0;
const BTN_W: f32 = 104.0;
const BTN_H: f32 = 34.0;
const BTN_MARGIN: f32 = 20.0;

// ---- 颜色（0xAARRGGBB）----
const C_BG: u32 = 0xFF_FBF7EF; // 窗口底：米白
const C_BANNER_TOP: u32 = 0xFF_EAD3B3; // 横幅渐变上：暖沙
const C_BANNER_BOTTOM: u32 = 0xFF_FAF3E7; // 横幅渐变下：米白（与正文无缝衔接）
const C_TITLE: u32 = 0xFF_3E2C1A; // 标题：深棕
const C_SUB: u32 = 0xFF_8B7256; // 副标题：浅棕
const C_TEXT: u32 = 0xFF_3F3529; // 正文
const C_MUTED: u32 = 0xFF_7A6A58; // 次要信息
const C_LINK: u32 = 0xFF_A2603A; // 链接：暖棕
const C_LINK_HOVER: u32 = 0xFF_7C4222; // 悬停：更深
const C_RULE: u32 = 0xFF_E4D5C0; // 分隔线
const C_BTN: u32 = 0xFF_C89A66; // 按钮底（与绳子/夹子同色系）
const C_BTN_HOVER: u32 = 0xFF_B0824F;
const C_BTN_TEXT: u32 = 0xFF_FFFFFF;

/// 大图标固定用「夜间」那套（深底浅线）：关于窗口底色本来就是浅米白，
/// 日间图标是米杏底，贴上去几乎没有边界。深底款在浅底上才有轮廓。
/// 值同 gui.rs 的 IDI_APP_NIGHT。
const ICON_NIGHT: u16 = 103;
/// 标题栏左上角那个小图标（WM_SETICON）
const WM_SETICON: u32 = 0x0080;
const ICON_SMALL: usize = 0;
const ICON_BIG: usize = 1;

/// 仓库地址只在这里写一次
pub const REPO_URL: &str = "https://github.com/zy2755/picline";

/// (文案, 链接)。全部是可真实点开的地址；改这里同时改文案宽度与布局。
const LINKS: [(&str, &str); 5] = [
    ("GitHub 仓库", "https://github.com/zy2755/picline"),
    ("下载新版", "https://github.com/zy2755/picline/releases/latest"),
    ("问题反馈", "https://github.com/zy2755/picline/issues"),
    ("MIT 许可证", "https://github.com/zy2755/picline/blob/main/LICENSE"),
    ("灵感来源 Tendedero", "https://github.com/alejandrobujan/tendedero"),
];

#[derive(Clone, Copy, Default)]
struct RectI {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl RectI {
    fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
}

struct St {
    hwnd: isize,
    /// 上次绘制时算出的链接热区（物理像素），鼠标消息直接查这张表
    links: Vec<(RectI, &'static str)>,
    ok: RectI,
    /// -1 = 无，0..links.len() = 某条链接，-2 = 确定按钮
    hover: i32,
    tracking: bool,
    /// 大图标句柄（私有，窗口销毁时 DestroyIcon）
    icon: isize,
    /// 标题栏图标句柄（私有，同一批销毁）
    icon_small: isize,
}

static ST: Mutex<St> = Mutex::new(St {
    hwnd: 0,
    links: Vec::new(),
    ok: RectI { x: 0, y: 0, w: 0, h: 0 },
    hover: -1,
    tracking: false,
    icon: 0,
    icon_small: 0,
});

fn st() -> std::sync::MutexGuard<'static, St> {
    ST.lock().unwrap_or_else(|e| e.into_inner())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 打开外部链接。尊重 TQ_NO_SHELL：验收脚本里只留 trace，不真的拉起浏览器。
fn open_url(url: &str) {
    trace::ev("about_link", url);
    if std::env::var_os("TQ_NO_SHELL").is_some() {
        return;
    }
    let f = wide(url);
    let op = wide("open");
    unsafe { ShellExecuteW(0, op.as_ptr(), f.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
}

/// 窗口底色的等比渐变：横幅只有 100 来像素高，逐行填 1px 比引一套
/// LinearGradientBrush 省事，也不会在缩放时出现色带。
fn lerp_color(a: u32, b: u32, t: f32) -> u32 {
    let f = |shift: u32| {
        let ca = ((a >> shift) & 0xFF) as f32;
        let cb = ((b >> shift) & 0xFF) as f32;
        (ca + (cb - ca) * t).round().clamp(0.0, 255.0) as u32
    };
    (f(24) << 24) | (f(16) << 16) | (f(8) << 8) | f(0)
}

/// exe 自身的最后写入时间 = 构建时间（复制到安装目录不会改它）。
/// 用户来报问题时，这一行能立刻确认他跑的是哪次构建。
fn build_stamp() -> String {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return "未知".into(),
    };
    let path = wide(&exe.to_string_lossy());
    unsafe {
        let mut data: Win32FileAttributeData = std::mem::zeroed();
        if GetFileAttributesExW(path.as_ptr(), GET_FILEEX_INFO_STANDARD, &mut data) == 0 {
            return "未知".into();
        }
        let mut local = FileTime::default();
        if FileTimeToLocalFileTime(&data.write, &mut local) == 0 {
            return "未知".into();
        }
        let mut t = SystemTime::default();
        if FileTimeToSystemTime(&local, &mut t) == 0 {
            return "未知".into();
        }
        format!("{:04}-{:02}-{:02} {:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute)
    }
}

fn version_line() -> String {
    let arch = if cfg!(target_pointer_width = "64") { "x64" } else { "x86" };
    format!("图墙 {} ({})", env!("CARGO_PKG_VERSION"), arch)
}

struct Layout {
    links: Vec<(RectI, &'static str)>,
    ok: RectI,
}

/// 排版：链接按文字实际宽度流式排，超宽换行。
/// 命中热区与绘制用同一份结果，所以点在字上就一定能点中。
fn layout(cv: &Canvas, sf: f32, cw: i32) -> Layout {
    let u = |v: f32| (v * sf).round() as i32;
    let size = LINK_SIZE * sf;
    let mut out = Vec::new();
    let mut x = u(PAD);
    let mut y = u(228.0);
    let limit = cw - u(PAD);
    for (label, url) in LINKS {
        let w = cv.measure_text(label, size).ceil() as i32;
        if x + w > limit && x > u(PAD) {
            x = u(PAD);
            y += u(LINK_H + 2.0);
        }
        out.push((RectI { x, y, w, h: u(LINK_H) }, url));
        x += w + u(LINK_GAP);
    }
    // 「确定」贴右下角
    let ok = RectI {
        x: cw - u(PAD) - u(BTN_W),
        y: u(H - BTN_MARGIN - BTN_H),
        w: u(BTN_W),
        h: u(BTN_H),
    };
    Layout { links: out, ok }
}

unsafe fn draw(hdc: isize, cw: i32, ch: i32, sf: f32) {
    let u = |v: f32| (v * sf).round() as i32;
    let cv = match Canvas::from_hdc(hdc) {
        Some(c) => c,
        None => return,
    };
    let lay = layout(&cv, sf, cw);
    let hover;
    let icon;
    {
        let s = st();
        hover = s.hover;
        icon = s.icon;
    }

    cv.fill_rect(0, 0, cw, ch, C_BG);

    // 横幅渐变（1px 一行，末端与正文底色对齐）
    let bh = u(BANNER_H).min(ch);
    for y in 0..bh {
        let t = y as f32 / bh.max(1) as f32;
        cv.fill_rect(0, y, cw, 1, lerp_color(C_BANNER_TOP, C_BANNER_BOTTOM, t));
    }

    // 图标白底：让方形图标从渐变里"浮"出来一层
    let ibox = u(ICON_BOX);
    cv.round_rect(
        u(PAD) - u(ICON_PAD),
        u(22.0) - u(ICON_PAD),
        ibox + u(ICON_PAD) * 2,
        ibox + u(ICON_PAD) * 2,
        u(15.0),
        0xFF_FFFF_FF,
    );

    // 标题 / 副标题
    let tx = u(PAD + ICON_BOX + 20.0);
    cv.text("图墙", tx as f32, u(22.0) as f32, u(280.0) as f32, u(40.0) as f32, 27.0 * sf, C_TITLE, false);
    cv.text(
        "截图,晾起来",
        tx as f32 + 2.0 * sf,
        u(62.0) as f32,
        u(280.0) as f32,
        u(22.0) as f32,
        12.5 * sf,
        C_SUB,
        false,
    );

    // 版本三行
    let body_x = u(PAD) as f32;
    cv.text(&version_line(), body_x, u(128.0) as f32, u(400.0) as f32, u(22.0) as f32, 14.0 * sf, C_TEXT, false);
    cv.text(
        "MIT 许可 · 纯 Win32 + GDI+ 实现,无第三方库",
        body_x,
        u(152.0) as f32,
        u(400.0) as f32,
        u(20.0) as f32,
        12.0 * sf,
        C_MUTED,
        false,
    );
    let stamp = format!("构建于 {}", build_stamp());
    cv.text(&stamp, body_x, u(172.0) as f32, u(400.0) as f32, u(20.0) as f32, 12.0 * sf, C_MUTED, false);

    // 分隔线
    cv.fill_rect(u(PAD), u(198.0), cw - u(PAD) * 2, (1.0 * sf).round().max(1.0) as i32, C_RULE);

    // 分组标题
    cv.text("相关链接", body_x, u(206.0) as f32, u(200.0) as f32, u(18.0) as f32, 11.5 * sf, C_MUTED, false);

    // 链接：悬停那条换成深色并加下划线
    for (i, (r, _)) in lay.links.iter().enumerate() {
        let active = hover == i as i32;
        let color = if active { C_LINK_HOVER } else { C_LINK };
        cv.text(
            LINKS[i].0,
            r.x as f32,
            r.y as f32,
            r.w as f32 + 2.0,
            u(LINK_H) as f32,
            LINK_SIZE * sf,
            color,
            false,
        );
        if active {
            let uy = r.y + u(LINK_H) - (3.0 * sf).round() as i32;
            cv.fill_rect(r.x, uy, r.w, (1.0 * sf).round().max(1.0) as i32, color);
        }
    }

    // 「确定」按钮
    let btn_hover = hover == -2;
    cv.round_rect(
        lay.ok.x,
        lay.ok.y,
        lay.ok.w,
        lay.ok.h,
        u(9.0),
        if btn_hover { C_BTN_HOVER } else { C_BTN },
    );
    cv.text(
        "确定",
        lay.ok.x as f32,
        lay.ok.y as f32,
        lay.ok.w as f32,
        lay.ok.h as f32,
        13.0 * sf,
        C_BTN_TEXT,
        true,
    );

    // 记下热区供鼠标消息用
    {
        let mut s = st();
        s.links = lay.links.clone();
        s.ok = lay.ok;
    }

    // 图标走 GDI（DrawIconEx 比用 GDI+ 解 ico 简单）：
    // 必须等 Canvas 释放 Graphics 之后再画，避免两套绘制对象同时挂在同一个 DC 上
    drop(cv);
    if icon != 0 {
        let pad = u(ICON_PAD) + u(6.0);
        DrawIconEx(
            hdc,
            u(PAD) + pad,
            u(22.0) + pad,
            icon,
            ibox - pad * 2,
            ibox - pad * 2,
            0,
            0,
            DI_NORMAL,
        );
    }
}

fn dpi_scale(hwnd: isize) -> f32 {
    let dpi = unsafe {
        let d = GetDpiForWindow(hwnd);
        if d > 0 { d } else { GetDpiForSystem() }
    };
    if dpi > 96 { dpi as f32 / 96.0 } else { 1.0 }
}

fn hit_test(px: i32, py: i32) -> i32 {
    let s = st();
    for (i, (r, _)) in s.links.iter().enumerate() {
        if r.contains(px, py) {
            return i as i32;
        }
    }
    if s.ok.contains(px, py) {
        return -2;
    }
    -1
}

fn point_from_lparam(lp: isize) -> (i32, i32) {
    let x = (lp & 0xFFFF) as u16 as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

unsafe extern "system" fn about_proc(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_PAINT => {
            let mut ps: PaintStruct = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if hdc != 0 {
                let mut rc = Rect { l: 0, t: 0, r: 0, b: 0 };
                GetClientRect(hwnd, &mut rc);
                let (cw, ch) = (rc.r.max(1), rc.b.max(1));
                // 双缓冲：整幅画进内存位图再一次性贴上去，悬停切换不闪
                let mem = CreateCompatibleDC(hdc);
                let bmp = CreateCompatibleBitmap(hdc, cw, ch);
                let old = SelectObject(mem, bmp);
                let sf = dpi_scale(hwnd);
                draw(mem, cw, ch, sf);
                // gdi32 的 BitBlt 要显式声明 ROP 常量 SRCCOPY
                BitBlt(hdc, 0, 0, cw, ch, mem, 0, 0, SRCCOPY);
                SelectObject(mem, old);
                DeleteObject(bmp);
                DeleteDC(mem);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1, // 自己全画，别让系统先刷一遍白底（会闪）
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lp);
            let h = hit_test(x, y);
            let need_track;
            {
                let mut s = st();
                need_track = !s.tracking;
                s.tracking = true;
                if s.hover != h {
                    s.hover = h;
                    drop(s);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
            }
            if need_track {
                let mut tme = TrackMouseEventW {
                    cb_size: std::mem::size_of::<TrackMouseEventW>() as u32,
                    dw_flags: TME_LEAVE,
                    hwnd_track: hwnd,
                    dw_hover_time: 0,
                };
                TrackMouseEvent(&mut tme);
            }
            0
        }
        WM_MOUSELEAVE => {
            let mut s = st();
            s.tracking = false;
            if s.hover != -1 {
                s.hover = -1;
                drop(s);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_SETCURSOR => {
            // 悬停可点元素时换手型；其余交给系统默认箭头
            let over = {
                let s = st();
                s.hover >= 0 || s.hover == -2
            };
            if over {
                let hand = LoadCursorW(0, IDC_HAND as usize as *const u16);
                if hand != 0 {
                    SetCursor(hand);
                }
                return 1;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_LBUTTONUP => {
            let (x, y) = point_from_lparam(lp);
            let h = hit_test(x, y);
            if h >= 0 {
                let url = {
                    let s = st();
                    s.links.get(h as usize).map(|(_, u)| *u)
                };
                if let Some(url) = url {
                    open_url(url);
                }
            } else if h == -2 {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_KEYDOWN => {
            // Esc / 回车都能关：这是对话框的肌肉记忆
            if wp as u32 == VK_ESCAPE || wp as u32 == VK_RETURN {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DPICHANGED => {
            // 拖到另一块缩放不同的屏幕：系统给了建议矩形，照着摆并重绘。
            // 不处理的话客户区会保持旧的物理尺寸，字和图标都发虚。
            let want = lp as *const Rect;
            if !want.is_null() {
                // api::Rect 没实现 Copy，逐字段读（比给结构体加派生更省事）
                let (l, t, rr, bb) = ((*want).l, (*want).t, (*want).r, (*want).b);
                // SWP_NOZORDER | SWP_NOACTIVATE
                SetWindowPos(hwnd, 0, l, t, rr - l, bb - t, 0x0014);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            let mut s = st();
            for h in [s.icon, s.icon_small] {
                if h != 0 {
                    DestroyIcon(h);
                }
            }
            s.icon = 0;
            s.icon_small = 0;
            s.hwnd = 0;
            s.hover = -1;
            s.links.clear();
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn register_class() {
    static REGISTERED: Mutex<bool> = Mutex::new(false);
    let mut done = REGISTERED.lock().unwrap_or_else(|e| e.into_inner());
    if *done {
        return;
    }
    let class = wide("PicLineAbout");
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let cls = WndClassExW {
            cb_size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            lpfn_wnd_proc: about_proc as *const c_void,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: inst,
            h_icon: 0,
            h_cursor: LoadCursorW(0, 32512 as usize as *const u16), // IDC_ARROW
            h_br_background: 0,
            lpsz_menu_name: std::ptr::null(),
            lpsz_class_name: class.as_ptr(),
            h_icon_sm: 0,
        };
        if RegisterClassExW(&cls) != 0 {
            *done = true;
        }
    }
}

/// 打开关于窗口。已经在开就只把它提到前面（不叠第二个）。
pub fn show() {
    unsafe {
        {
            let s = st();
            if s.hwnd != 0 && IsWindow(s.hwnd) != 0 {
                SetForegroundWindow(s.hwnd);
                return;
            }
        }
        register_class();

        let dpi = {
            let d = GetDpiForSystem();
            if d > 96 { d as f32 / 96.0 } else { 1.0 }
        };
        let mut frame = Rect {
            l: 0,
            t: 0,
            r: (W * dpi).round() as i32,
            b: (H * dpi).round() as i32,
        };
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        AdjustWindowRectEx(&mut frame, style, 0, 0);
        let (ww, wh) = (frame.r - frame.l, frame.b - frame.t);

        // 主显示器居中（不盖任务栏的位置感对这个小窗口够用了）
        let sw = GetSystemMetrics(0);
        let sh = GetSystemMetrics(1);
        let (wx, wy) = ((sw - ww) / 2, (sh - wh) / 2);

        let inst = GetModuleHandleW(std::ptr::null());
        let class = wide("PicLineAbout");
        let title = wide("关于 图墙");
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            style,
            wx,
            wy,
            ww,
            wh,
            0,
            0,
            inst,
            std::ptr::null_mut(),
        );
        if hwnd == 0 {
            trace::ev("about_window", "create_failed");
            return;
        }

        // 大图标：ico 里最大 256，这里按 62 DIP 取最接近的尺寸，高缩放不发虚
        let px = (ICON_BOX * dpi).round() as i32;
        let icon = LoadImageW(inst, ICON_NIGHT as usize as *const u16, 1, px, px, 0);
        // 标题栏图标：不给的话左上角是个默认空白方块
        let (scx, scy) = (GetSystemMetrics(49), GetSystemMetrics(50));
        let small = LoadImageW(inst, ICON_NIGHT as usize as *const u16, 1, scx, scy, 0);
        if small != 0 {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL, small);
            SendMessageW(hwnd, WM_SETICON, ICON_BIG, small);
        }

        {
            let mut s = st();
            s.hwnd = hwnd;
            s.icon = icon;
            s.icon_small = small;
            s.hover = -1;
            s.tracking = false;
        }
        trace::ev("about_window", "open");
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        UpdateWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_link_is_https_and_named() {
        // 链接写错最典型的后果是点了没反应：地址必须是 https，文案不能是空的
        for (label, url) in LINKS {
            assert!(!label.trim().is_empty(), "链接文案为空");
            assert!(url.starts_with("https://"), "{url} 不是 https");
        }
        // 仓库地址必须出现在链接表里，否则「GitHub 仓库」那条就成了摆设
        assert!(LINKS.iter().any(|(_, u)| *u == REPO_URL));
    }

    #[test]
    fn version_line_has_number_and_arch() {
        let v = version_line();
        assert!(v.contains(env!("CARGO_PKG_VERSION")));
        assert!(v.contains("x64") || v.contains("x86"));
    }

    #[test]
    fn gradient_endpoints_are_exact() {
        // 渐变两头必须精确等于设定色，中间才不会被"整体偏色"
        assert_eq!(lerp_color(0xFF_000000, 0xFF_FFFFFF, 0.0), 0xFF_000000);
        assert_eq!(lerp_color(0xFF_000000, 0xFF_FFFFFF, 1.0), 0xFF_FFFFFF);
        assert_eq!(lerp_color(0xFF_102030, 0xFF_102030, 0.5), 0xFF_102030);
        // 半程：0x00 -> 0xFF 应落在 128 附近
        let mid = lerp_color(0xFF_000000, 0xFF_FFFFFF, 0.5);
        assert_eq!((mid >> 16) & 0xFF, 128);
        assert_eq!(mid >> 24, 0xFF);
    }

    #[test]
    fn hit_test_ignores_outside_points() {
        {
            let mut s = st();
            s.links = vec![(RectI { x: 10, y: 20, w: 100, h: 24 }, "https://x")];
            s.ok = RectI { x: 300, y: 300, w: 104, h: 34 };
        }
        assert_eq!(hit_test(10, 20), 0);
        assert_eq!(hit_test(109, 43), 0);
        assert_eq!(hit_test(110, 44), -1);
        assert_eq!(hit_test(350, 310), -2);
        assert_eq!(hit_test(0, 0), -1);
    }
}
