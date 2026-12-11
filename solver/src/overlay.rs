//! Native Win32 Per-Pixel Alpha Click-Through Overlay for Vault of the Void.
//!
//! Styled to blend seamlessly with Vault of the Void's dark gothic-void aesthetic
//! (deep obsidian-violet slate, antique burnished gold filigree, arcane amethyst accents).
//! Zero external GUI dependencies — uses pure Win32 GDI + `UpdateLayeredWindow`.

use crate::autoplay::{slider_t_to_speed, speed_to_slider_t};
use crate::engine::{FightPlan, StepKind};
use crate::mem::LiveBattleState;
use crate::prefight::PrefightPlan;
use std::ffi::c_void;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::ptr;

/// Snapshot of Autoplayer state displayed on the HUD & synchronized with the interactive Speed Slider.
#[derive(Clone, Debug, PartialEq)]
pub struct OverlayAutoplayInfo {
    pub enabled: bool,
    pub speed: f32,
    pub status_text: String,
}

impl Default for OverlayAutoplayInfo {
    fn default() -> Self {
        Self {
            enabled: false,
            speed: 1.0,
            status_text: "AUTO OFF (F8)".to_string(),
        }
    }
}

const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;

const ULW_ALPHA: u32 = 0x0000_0002;
const AC_SRC_OVER: u8 = 0x00;
const AC_SRC_ALPHA: u8 = 0x01;
const BI_RGB: u32 = 0;
const DIB_RGB_COLORS: u32 = 0;
const TRANSPARENT_BK: i32 = 1;
const ANTIALIASED_QUALITY: u32 = 4;
const FW_NORMAL: i32 = 400;
const FW_SEMIBOLD: i32 = 600;
const FW_BOLD: i32 = 700;
const DT_LEFT: u32 = 0x0000_0000;
const DT_CENTER: u32 = 0x0000_0001;
const DT_RIGHT: u32 = 0x0000_0002;
const DT_SINGLELINE: u32 = 0x0000_0020;
const DT_VCENTER: u32 = 0x0000_0004;
const DT_NOPREFIX: u32 = 0x0000_0800;
const DT_END_ELLIPSIS: u32 = 0x0000_8000;
const PM_REMOVE: u32 = 0x0001;
const HWND_TOPMOST: isize = -1;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_SHOWWINDOW: u32 = 0x0040;
const SW_HIDE: i32 = 0;
const SM_CXSCREEN: i32 = 0;
const SM_CYSCREEN: i32 = 1;
const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;
const GWLP_USERDATA: i32 = -21;
const WM_MOUSEACTIVATE: u32 = 0x0021;
const MA_NOACTIVATE: isize = 3;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_CAPTURECHANGED: u32 = 0x0215;

// Layout constants for the interactive Autoplayer Control Strip docked inside the HUD panel
const CTRL_BAR_H: i32 = 58;
const CTRL_BTN_X: i32 = 6;
const CTRL_BTN_Y: i32 = 6;
const CTRL_BTN_W: i32 = 104;
const CTRL_BTN_H: i32 = 28;
const SLIDER_TRACK_X0: i32 = 122;
const SLIDER_TRACK_PAD_R: i32 = 12;
const SLIDER_TRACK_Y: i32 = 26;

#[repr(C)]
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Size {
    cx: i32,
    cy: i32,
}

#[repr(C)]
struct BlendFunction {
    blend_op: u8,
    blend_flags: u8,
    source_constant_alpha: u8,
    alpha_format: u8,
}

#[repr(C)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    bmi_header: BitmapInfoHeader,
    bmi_colors: [u32; 1],
}

#[repr(C)]
struct WndClassExW {
    cb_size: u32,
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: *mut c_void,
    h_icon: *mut c_void,
    h_cursor: *mut c_void,
    hbr_background: *mut c_void,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: *mut c_void,
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt: Point,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(lpModuleName: *const u16) -> *mut c_void;
    fn GetCurrentProcessId() -> u32;
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(lpwcx: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        dwExStyle: u32,
        lpClassName: *const u16,
        lpWindowName: *const u16,
        dwStyle: u32,
        x: i32,
        y: i32,
        nWidth: i32,
        nHeight: i32,
        hWndParent: *mut c_void,
        hMenu: *mut c_void,
        hInstance: *mut c_void,
        lpParam: *mut c_void,
    ) -> *mut c_void;
    fn DestroyWindow(hWnd: *mut c_void) -> i32;
    fn DefWindowProcW(hWnd: *mut c_void, msg: u32, wParam: usize, lParam: isize) -> isize;
    fn PeekMessageW(
        lpMsg: *mut Msg,
        hWnd: *mut c_void,
        wMsgFilterMin: u32,
        wMsgFilterMax: u32,
        wRemoveMsg: u32,
    ) -> i32;
    fn TranslateMessage(lpMsg: *const Msg) -> i32;
    fn DispatchMessageW(lpMsg: *const Msg) -> isize;
    fn GetDC(hWnd: *mut c_void) -> *mut c_void;
    fn ReleaseDC(hWnd: *mut c_void, hDC: *mut c_void) -> i32;
    fn UpdateLayeredWindow(
        hWnd: *mut c_void,
        hdcDst: *mut c_void,
        pptDst: *const Point,
        psize: *const Size,
        hdcSrc: *mut c_void,
        pptSrc: *const Point,
        crKey: u32,
        pblend: *const BlendFunction,
        dwFlags: u32,
    ) -> i32;
    fn SetWindowPos(
        hWnd: *mut c_void,
        hWndInsertAfter: *mut c_void,
        X: i32,
        Y: i32,
        cx: i32,
        cy: i32,
        uFlags: u32,
    ) -> i32;
    fn ShowWindow(hWnd: *mut c_void, nCmdShow: i32) -> i32;
    fn EnumWindows(
        lpEnumFunc: unsafe extern "system" fn(*mut c_void, isize) -> i32,
        lParam: isize,
    ) -> i32;
    fn GetWindowThreadProcessId(hWnd: *mut c_void, lpdwProcessId: *mut u32) -> u32;
    fn IsWindowVisible(hWnd: *mut c_void) -> i32;
    fn IsIconic(hWnd: *mut c_void) -> i32;
    fn GetForegroundWindow() -> *mut c_void;
    fn SetProcessDpiAwarenessContext(value: isize) -> i32;
    fn SetProcessDPIAware() -> i32;
    fn SetWindowLongPtrW(hWnd: *mut c_void, nIndex: i32, dwNewLong: isize) -> isize;
    fn GetWindowLongPtrW(hWnd: *mut c_void, nIndex: i32) -> isize;
    fn SetCapture(hWnd: *mut c_void) -> *mut c_void;
    fn ReleaseCapture() -> i32;
    fn GetClientRect(hWnd: *mut c_void, lpRect: *mut Rect) -> i32;
    fn ClientToScreen(hWnd: *mut c_void, lpPoint: *mut Point) -> i32;
    fn GetSystemMetrics(nIndex: i32) -> i32;
    fn DrawTextW(
        hdc: *mut c_void,
        lpchText: *const u16,
        cchText: i32,
        lprc: *mut Rect,
        format: u32,
    ) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        pbmi: *const BitmapInfo,
        usage: u32,
        ppvBits: *mut *mut c_void,
        hSection: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, h: *mut c_void) -> *mut c_void;
    fn DeleteObject(ho: *mut c_void) -> i32;
    fn CreateFontW(
        cHeight: i32,
        cWidth: i32,
        cEscapement: i32,
        cOrientation: i32,
        cWeight: i32,
        bItalic: u32,
        bUnderline: u32,
        bStrikeOut: u32,
        iCharSet: u32,
        iOutPrecision: u32,
        iClipPrecision: u32,
        iQuality: u32,
        iPitchAndFamily: u32,
        pszFaceName: *const u16,
    ) -> *mut c_void;
    fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
    fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// RGBA color (unpremultiplied 0..=255).
#[derive(Clone, Copy)]
struct Color {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl Color {
    const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
    const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
}

// Vault of the Void Gothic-Void Palette
const COL_BG_TOP: Color = Color::rgba(17, 12, 27, 236);
const COL_BG_BOT: Color = Color::rgba(11, 8, 18, 242);
const COL_PANEL_INNER: Color = Color::rgba(26, 19, 41, 215);
const COL_GOLD_BRIGHT: Color = Color::rgba(232, 192, 102, 255);
const COL_GOLD: Color = Color::rgba(206, 161, 74, 245);
const COL_GOLD_DIM: Color = Color::rgba(120, 90, 38, 200);
const COL_AMETHYST: Color = Color::rgba(154, 99, 255, 255);
const COL_AMETHYST_BG: Color = Color::rgba(62, 32, 108, 210);
const COL_CRIMSON_BG: Color = Color::rgba(82, 17, 29, 235);
const COL_CRIMSON_BD: Color = Color::rgba(232, 68, 86, 255);
const COL_AMBER_BG: Color = Color::rgba(74, 51, 16, 230);
const COL_TEXT_MAIN: Color = Color::rgb(244, 236, 221);
const COL_TEXT_SUB: Color = Color::rgb(176, 164, 198);
const COL_TEXT_MUTED: Color = Color::rgb(124, 114, 148);
const COL_EMERALD: Color = Color::rgb(96, 224, 154);
const COL_CYAN: Color = Color::rgb(94, 212, 245);
const COL_CORAL: Color = Color::rgb(255, 112, 112);

/// Offscreen 32-bit premultiplied BGRA canvas + crisp antialiased GDI text rasterizer.
struct Canvas {
    w: i32,
    h: i32,
    hdc: *mut c_void,
    hbmp: *mut c_void,
    orig_bmp: *mut c_void,
    bits: *mut u8,
    // Separate grayscale text mask surface (white on black) for clean alpha compositing
    text_dc: *mut c_void,
    text_bmp: *mut c_void,
    orig_text_bmp: *mut c_void,
    orig_text_font: *mut c_void,
    text_bits: *mut u8,
    text_w: i32,
    text_h: i32,
    font_title: *mut c_void,
    font_section: *mut c_void,
    font_bold: *mut c_void,
    font_body: *mut c_void,
    font_small: *mut c_void,
    font_badge: *mut c_void,
}

impl Canvas {
    fn new(w: i32, h: i32) -> Result<Self, String> {
        let w = w.max(64);
        let h = h.max(64);
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            let hdc = CreateCompatibleDC(screen_dc);
            let text_dc = CreateCompatibleDC(screen_dc);
            ReleaseDC(ptr::null_mut(), screen_dc);
            if hdc.is_null() || text_dc.is_null() {
                if !hdc.is_null() { DeleteDC(hdc); }
                if !text_dc.is_null() { DeleteDC(text_dc); }
                return Err("CreateCompatibleDC failed".into());
            }
            let (hbmp, bits) = create_dib(hdc, w, h)?;
            let orig_bmp = SelectObject(hdc, hbmp);

            let tw = 640;
            let th = 64;
            let (text_bmp, text_bits) = create_dib(text_dc, tw, th)?;
            let orig_text_bmp = SelectObject(text_dc, text_bmp);
            SetBkMode(text_dc, TRANSPARENT_BK);
            SetTextColor(text_dc, 0x00FF_FFFF);

            let make_font = |px: i32, weight: i32, face: &str| -> *mut c_void {
                let wf = wide(face);
                CreateFontW(
                    -px,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    1, // DEFAULT_CHARSET
                    0,
                    0,
                    ANTIALIASED_QUALITY,
                    0,
                    wf.as_ptr(),
                )
            };

            let font_title = make_font(17, FW_BOLD, "Georgia");
            let font_section = make_font(12, FW_BOLD, "Segoe UI");
            let font_bold = make_font(14, FW_BOLD, "Segoe UI");
            let font_body = make_font(13, FW_SEMIBOLD, "Segoe UI");
            let font_small = make_font(12, FW_NORMAL, "Segoe UI");
            let font_badge = make_font(14, FW_BOLD, "Georgia");
            // Capture stock font handle so Drop can deselect our custom fonts before DeleteObject!
            let orig_text_font = SelectObject(text_dc, font_body);
            SelectObject(text_dc, orig_text_font);

            Ok(Self {
                w,
                h,
                hdc,
                hbmp,
                orig_bmp,
                bits,
                text_dc,
                text_bmp,
                orig_text_bmp,
                orig_text_font,
                text_bits,
                text_w: tw,
                text_h: th,
                font_title,
                font_section,
                font_bold,
                font_body,
                font_small,
                font_badge,
            })
        }
    }

    fn clear(&mut self) {
        let len = (self.w as usize) * (self.h as usize) * 4;
        unsafe {
            ptr::write_bytes(self.bits, 0, len);
        }
    }

    #[inline]
    fn blend_px(&mut self, x: i32, y: i32, c: Color) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || c.a == 0 {
            return;
        }
        let idx = ((y as usize) * (self.w as usize) + (x as usize)) * 4;
        let sa = c.a as u32;
        let inv = 255 - sa;
        // Premultiplied source
        let sr = (c.r as u32 * sa + 127) / 255;
        let sg = (c.g as u32 * sa + 127) / 255;
        let sb = (c.b as u32 * sa + 127) / 255;
        unsafe {
            let db = *self.bits.add(idx) as u32;
            let dg = *self.bits.add(idx + 1) as u32;
            let dr = *self.bits.add(idx + 2) as u32;
            let da = *self.bits.add(idx + 3) as u32;
            *self.bits.add(idx) = (sb + (db * inv + 127) / 255).min(255) as u8;
            *self.bits.add(idx + 1) = (sg + (dg * inv + 127) / 255).min(255) as u8;
            *self.bits.add(idx + 2) = (sr + (dr * inv + 127) / 255).min(255) as u8;
            *self.bits.add(idx + 3) = (sa + (da * inv + 127) / 255).min(255) as u8;
        }
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.w);
        let y1 = (y + h).min(self.h);
        for py in y0..y1 {
            for px in x0..x1 {
                self.blend_px(px, py, c);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_vgrad_rounded(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        top: Color,
        bot: Color,
    ) {
        let r = radius.max(0).min(w / 2).min(h / 2) as f32;
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.w);
        let y1 = (y + h).min(self.h);
        let denom = (h - 1).max(1) as f32;
        for py in y0..y1 {
            let t = ((py - y) as f32 / denom).clamp(0.0, 1.0);
            let cr = (top.r as f32 + (bot.r as f32 - top.r as f32) * t) as u8;
            let cg = (top.g as f32 + (bot.g as f32 - top.g as f32) * t) as u8;
            let cb = (top.b as f32 + (bot.b as f32 - top.b as f32) * t) as u8;
            let ca = (top.a as f32 + (bot.a as f32 - top.a as f32) * t) as u8;
            for px in x0..x1 {
                let cov = rounded_rect_cov(px - x, py - y, w, h, r);
                if cov > 0.004 {
                    let a = ((ca as f32) * cov).round().clamp(0.0, 255.0) as u8;
                    self.blend_px(px, py, Color::rgba(cr, cg, cb, a));
                }
            }
        }
    }

    fn fill_rounded(&mut self, x: i32, y: i32, w: i32, h: i32, radius: i32, c: Color) {
        self.fill_vgrad_rounded(x, y, w, h, radius, c, c);
    }

    #[allow(clippy::too_many_arguments)]
    fn stroke_rounded(&mut self, x: i32, y: i32, w: i32, h: i32, radius: i32, thickness: f32, c: Color) {
        let r = radius.max(0).min(w / 2).min(h / 2) as f32;
        let x0 = (x - 1).max(0);
        let y0 = (y - 1).max(0);
        let x1 = (x + w + 1).min(self.w);
        let y1 = (y + h + 1).min(self.h);
        for py in y0..y1 {
            for px in x0..x1 {
                let d = rounded_rect_sdf(px - x, py - y, w, h, r);
                // Border spans d in [-thickness, 0]
                if d <= 0.75 && d >= -thickness - 0.75 {
                    let outer = (0.75 - d).clamp(0.0, 1.0);
                    let inner = (d + thickness + 0.75).clamp(0.0, 1.0);
                    let cov = outer.min(inner);
                    if cov > 0.01 {
                        let a = ((c.a as f32) * cov).round().clamp(0.0, 255.0) as u8;
                        self.blend_px(px, py, Color::rgba(c.r, c.g, c.b, a));
                    }
                }
            }
        }
    }

    fn fill_circle(&mut self, cx: i32, cy: i32, radius: f32, c: Color) {
        let r_int = radius.ceil() as i32 + 1;
        for py in (cy - r_int).max(0)..=(cy + r_int).min(self.h - 1) {
            for px in (cx - r_int).max(0)..=(cx + r_int).min(self.w - 1) {
                let dist = (((px - cx) as f32).hypot((py - cy) as f32)) - radius;
                if dist < 0.75 {
                    let cov = (0.75 - dist).clamp(0.0, 1.0);
                    let a = ((c.a as f32) * cov).round().clamp(0.0, 255.0) as u8;
                    self.blend_px(px, py, Color::rgba(c.r, c.g, c.b, a));
                }
            }
        }
    }

    fn stroke_circle(&mut self, cx: i32, cy: i32, radius: f32, thickness: f32, c: Color) {
        let r_int = (radius + thickness).ceil() as i32 + 2;
        for py in (cy - r_int).max(0)..=(cy + r_int).min(self.h - 1) {
            for px in (cx - r_int).max(0)..=(cx + r_int).min(self.w - 1) {
                let d = (((px - cx) as f32).hypot((py - cy) as f32) - radius).abs();
                if d < thickness * 0.5 + 0.75 {
                    let cov = (thickness * 0.5 + 0.75 - d).clamp(0.0, 1.0);
                    let a = ((c.a as f32) * cov).round().clamp(0.0, 255.0) as u8;
                    self.blend_px(px, py, Color::rgba(c.r, c.g, c.b, a));
                }
            }
        }
    }

    fn fill_diamond(&mut self, cx: i32, cy: i32, r: i32, c: Color) {
        for dy in -r..=r {
            let span = r - dy.abs();
            for dx in -span..=span {
                self.blend_px(cx + dx, cy + dy, c);
            }
        }
    }

    /// Single-pass distance-to-segment antialiased line (zero alpha over-darkening on translucent strokes!).
    fn draw_line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, c: Color) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;
        if len_sq < 1e-4 {
            return;
        }
        let half_r = (thickness * 0.5).max(0.5);
        let pad = half_r + 1.5;
        let min_x = (x0.min(x1) - pad).floor().max(0.0) as i32;
        let max_x = (x0.max(x1) + pad).ceil().min((self.w - 1) as f32) as i32;
        let min_y = (y0.min(y1) - pad).floor().max(0.0) as i32;
        let max_y = (y0.max(y1) + pad).ceil().min((self.h - 1) as f32) as i32;
        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let t = (((fx - x0) * dx + (fy - y0) * dy) / len_sq).clamp(0.0, 1.0);
                let cx = x0 + dx * t;
                let cy = y0 + dy * t;
                let dist = (fx - cx).hypot(fy - cy);
                if dist < half_r + 0.75 {
                    let cov = (half_r + 0.75 - dist).clamp(0.0, 1.0);
                    let a = ((c.a as f32) * cov).round().clamp(0.0, 255.0) as u8;
                    self.blend_px(px, py, Color::rgba(c.r, c.g, c.b, a));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &mut self,
        text: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        font: *mut c_void,
        color: Color,
        flags: u32,
        shadow: bool,
    ) {
        if text.is_empty() || w <= 0 || h <= 0 {
            return;
        }
        let cw = w.min(self.text_w);
        let ch = h.min(self.text_h);
        unsafe {
            // Clear only the used strip of the text mask
            for row in 0..ch {
                let row_ptr = self.text_bits.add((row as usize) * (self.text_w as usize) * 4);
                ptr::write_bytes(row_ptr, 0, (cw as usize) * 4);
            }
            SelectObject(self.text_dc, font);
            let mut rc = Rect { left: 0, top: 0, right: cw, bottom: ch };
            let wt = wide(text);
            DrawTextW(
                self.text_dc,
                wt.as_ptr(),
                (wt.len() as i32) - 1,
                &mut rc,
                flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }

        if shadow {
            for ry in 0..ch {
                let row_off = (ry as usize) * (self.text_w as usize) * 4;
                for rx in 0..cw {
                    let cov = unsafe { *self.text_bits.add(row_off + (rx as usize) * 4 + 1) };
                    if cov > 8 {
                        let a = ((cov as u32 * color.a as u32 * 185) / (255 * 255)) as u8;
                        self.blend_px(x + rx + 1, y + ry + 1, Color::rgba(6, 4, 10, a));
                    }
                }
            }
        }

        for ry in 0..ch {
            let row_off = (ry as usize) * (self.text_w as usize) * 4;
            for rx in 0..cw {
                let cov = unsafe { *self.text_bits.add(row_off + (rx as usize) * 4 + 1) };
                if cov > 4 {
                    let a = ((cov as u32 * color.a as u32 + 127) / 255) as u8;
                    self.blend_px(x + rx, y + ry, Color::rgba(color.r, color.g, color.b, a));
                }
            }
        }
    }

    fn save_bmp(&self, path: &Path, bg_for_preview: Option<Color>) -> Result<(), String> {
        let w = self.w as u32;
        let h = self.h as u32;
        let row_stride = ((w * 3 + 3) & !3) as usize;
        let pixel_bytes = row_stride * (h as usize);
        let file_size = 54 + pixel_bytes;

        let mut buf = Vec::with_capacity(file_size);
        // BITMAPFILEHEADER (14 bytes)
        buf.extend_from_slice(b"BM");
        buf.extend_from_slice(&(file_size as u32).to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&54u32.to_le_bytes());
        // BITMAPINFOHEADER (40 bytes)
        buf.extend_from_slice(&40u32.to_le_bytes());
        buf.extend_from_slice(&(self.w).to_le_bytes());
        buf.extend_from_slice(&(self.h).to_le_bytes()); // bottom-up
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&24u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
        buf.extend_from_slice(&2835u32.to_le_bytes());
        buf.extend_from_slice(&2835u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());

        let bg = bg_for_preview.unwrap_or(Color::rgb(14, 10, 22));
        let mut row = vec![0u8; row_stride];
        for y in (0..self.h).rev() {
            for x in 0..self.w {
                let idx = ((y as usize) * (self.w as usize) + (x as usize)) * 4;
                let (sb, sg, sr, sa) = unsafe {
                    (
                        *self.bits.add(idx) as u32,
                        *self.bits.add(idx + 1) as u32,
                        *self.bits.add(idx + 2) as u32,
                        *self.bits.add(idx + 3) as u32,
                    )
                };
                let inv = 255 - sa;
                let b = (sb + (bg.b as u32 * inv + 127) / 255).min(255) as u8;
                let g = (sg + (bg.g as u32 * inv + 127) / 255).min(255) as u8;
                let r = (sr + (bg.r as u32 * inv + 127) / 255).min(255) as u8;
                let o = (x as usize) * 3;
                row[o] = b;
                row[o + 1] = g;
                row[o + 2] = r;
            }
            buf.extend_from_slice(&row);
        }

        let mut f = File::create(path).map_err(|e| format!("create bmp: {e}"))?;
        f.write_all(&buf).map_err(|e| format!("write bmp: {e}"))?;
        Ok(())
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            // Restore stock GDI objects before deleting our DIBs & fonts (prevents Win32 GDI handle leaks!)
            if !self.orig_bmp.is_null() {
                SelectObject(self.hdc, self.orig_bmp);
            }
            if !self.orig_text_bmp.is_null() {
                SelectObject(self.text_dc, self.orig_text_bmp);
            }
            if !self.orig_text_font.is_null() {
                SelectObject(self.text_dc, self.orig_text_font);
            }
            DeleteObject(self.font_title);
            DeleteObject(self.font_section);
            DeleteObject(self.font_bold);
            DeleteObject(self.font_body);
            DeleteObject(self.font_small);
            DeleteObject(self.font_badge);
            DeleteObject(self.hbmp);
            DeleteObject(self.text_bmp);
            DeleteDC(self.hdc);
            DeleteDC(self.text_dc);
        }
    }
}

fn create_dib(hdc: *mut c_void, w: i32, h: i32) -> Result<(*mut c_void, *mut u8), String> {
    let bmi = BitmapInfo {
        bmi_header: BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: w,
            bi_height: -h, // top-down DIB
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: BI_RGB,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        },
        bmi_colors: [0],
    };
    let mut bits: *mut c_void = ptr::null_mut();
    let hbmp = unsafe { CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0) };
    if hbmp.is_null() || bits.is_null() {
        return Err("CreateDIBSection failed".into());
    }
    Ok((hbmp, bits as *mut u8))
}

#[inline]
fn rounded_rect_sdf(px: i32, py: i32, w: i32, h: i32, r: f32) -> f32 {
    let cx = (px as f32 + 0.5) - (w as f32 * 0.5);
    let cy = (py as f32 + 0.5) - (h as f32 * 0.5);
    let hx = (w as f32 * 0.5) - r;
    let hy = (h as f32 * 0.5) - r;
    let qx = cx.abs() - hx;
    let qy = cy.abs() - hy;
    let out_dist = qx.max(0.0).hypot(qy.max(0.0));
    let in_dist = qx.max(qy).min(0.0);
    out_dist + in_dist - r
}

#[inline]
fn rounded_rect_cov(px: i32, py: i32, w: i32, h: i32, r: f32) -> f32 {
    let d = rounded_rect_sdf(px, py, w, h, r);
    (0.5 - d).clamp(0.0, 1.0)
}

/// Renders the gothic-void Autoplayer ON/OFF toggle button + draggable Speed Slider (`0.25x`..`5.00x`).
/// Used both on the live clickable control strip (`ctrl_hwnd`) and embedded into `--preview` BMPs.
fn render_autoplay_bar(c: &mut Canvas, ox: i32, oy: i32, w: i32, h: i32, ap: &OverlayAutoplayInfo) {
    // Recessed obsidian-amethyst bar frame
    c.fill_rounded(ox, oy, w, h, 7, Color::rgba(22, 15, 36, 232));
    c.stroke_rounded(
        ox,
        oy,
        w,
        h,
        7,
        1.1,
        if ap.enabled { COL_EMERALD } else { COL_GOLD_DIM },
    );

    // 1. Left: AUTO ON / OFF toggle pill button
    let bx = ox + CTRL_BTN_X;
    let by = oy + CTRL_BTN_Y;
    let (btn_bg, btn_bd, btn_fg, btn_txt) = if ap.enabled {
        (Color::rgba(20, 74, 50, 240), COL_EMERALD, Color::rgb(220, 255, 235), "● AUTO ON")
    } else {
        (Color::rgba(46, 30, 68, 230), COL_GOLD, COL_TEXT_MAIN, "○ AUTO OFF")
    };
    c.fill_rounded(bx, by, CTRL_BTN_W, CTRL_BTN_H, 6, btn_bg);
    c.stroke_rounded(bx, by, CTRL_BTN_W, CTRL_BTN_H, 6, 1.3, btn_bd);
    c.draw_text(
        btn_txt,
        bx,
        by,
        CTRL_BTN_W,
        CTRL_BTN_H,
        c.font_section,
        btn_fg,
        DT_CENTER,
        true,
    );

    // 2. Right: SPEED label + numeric readout + draggable track & gold knob
    let tx0 = ox + SLIDER_TRACK_X0;
    let tx1 = (ox + w - SLIDER_TRACK_PAD_R).max(tx0 + 40);
    let tw = tx1 - tx0;
    let ty = oy + SLIDER_TRACK_Y;

    c.draw_text(
        "SPEED",
        tx0,
        oy + 3,
        64,
        14,
        c.font_small,
        COL_TEXT_MUTED,
        DT_LEFT,
        false,
    );
    let speed_lbl = format!("{:.2}x", ap.speed);
    c.draw_text(
        &speed_lbl,
        tx1 - 54,
        oy + 3,
        54,
        14,
        c.font_section,
        COL_GOLD_BRIGHT,
        DT_RIGHT,
        true,
    );

    // Sunken slider track background
    c.fill_rounded(tx0, ty - 3, tw, 6, 3, Color::rgba(10, 7, 18, 235));
    c.stroke_rounded(tx0, ty - 3, tw, 6, 3, 0.8, Color::rgba(92, 74, 128, 170));

    // Active filled bar (amethyst -> gold)
    let t = speed_to_slider_t(ap.speed);
    let knob_x = tx0 + ((tw as f32) * t).round() as i32;
    let fill_w = (knob_x - tx0).max(4);
    let fill_col = if ap.enabled { COL_EMERALD } else { COL_AMETHYST };
    c.fill_rounded(tx0, ty - 3, fill_w, 6, 3, fill_col);

    // Reference tick marks at 0.25x, 1.0x, 2.5x, 5.0x
    for &mark in &[0.25f32, 1.0, 2.5, 5.0] {
        let mt = speed_to_slider_t(mark);
        let mx = tx0 + ((tw as f32) * mt).round() as i32;
        c.fill_rect(mx, ty + 5, 1, 3, COL_GOLD_DIM);
    }

    // Antique-gold circular thumb knob with obsidian diamond core
    c.fill_circle(knob_x, ty, 7.5, COL_GOLD_BRIGHT);
    c.stroke_circle(knob_x, ty, 7.5, 1.2, Color::rgb(255, 240, 185));
    c.fill_diamond(knob_x, ty, 3, Color::rgb(24, 15, 42));

    // 3. Bottom status + hotkey hint row
    let hint = format!("{} · F8 Auto · F6/F7 Spd · F10 HUD · Esc", ap.status_text);
    c.draw_text(
        &hint,
        ox + 8,
        oy + h - 18,
        w - 16,
        16,
        c.font_small,
        if ap.enabled { COL_EMERALD } else { COL_TEXT_SUB },
        DT_LEFT,
        false,
    );
}

/// Compute top-right panel & embedded control strip geometry for a canvas of `(cw, ch)`.
fn hud_ctrl_strip_rect(cw: i32) -> (i32, i32, i32, i32) {
    let panel_w = 396.min(cw - 28);
    let pad = 16;
    let margin = 18;
    let px = (cw - panel_w - margin).max(10);
    let py = margin;
    (px + pad, py + 51, (panel_w - pad * 2).max(200), CTRL_BAR_H)
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut it = s.chars();
    let taken: String = it.by_ref().take(max_chars).collect();
    if it.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

/// Renders the full Vault of the Void Clairvoyant HUD + tactical card/target badges onto `c`.
#[allow(clippy::too_many_arguments)]
fn render_hud(
    c: &mut Canvas,
    state: Option<&LiveBattleState>,
    plan: Option<&FightPlan>,
    prefight: Option<&PrefightPlan>,
    status_line: &str,
    autoplay: &OverlayAutoplayInfo,
    embed_ctrl_bar: bool,
) {
    c.clear();

    // 1. In-world tactical badges & Step #1 targeting line (when in battle with a plan)
    if let (Some(st), Some(pl)) = (state, plan) {
        if st.in_battle && st.screen_w > 1.0 && st.screen_h > 1.0 {
            let sx = c.w as f32 / st.screen_w;
            let sy = c.h as f32 / st.screen_h;

            // Draw targeting vector for Step #1 first (behind badges)
            if let Some(first) = pl.steps.first() {
                if let (Some(src), Some(dst)) = (first.src_xy, first.dst_xy) {
                    let x0 = src[0] * sx;
                    let y0 = (src[1] - 48.0) * sy;
                    let x1 = dst[0] * sx;
                    let y1 = dst[1] * sy;
                    // Subtle arcane glow + bright antique gold core line
                    c.draw_line(x0, y0, x1, y1, 6.0, Color::rgba(154, 99, 255, 85));
                    c.draw_line(x0, y0, x1, y1, 2.2, Color::rgba(232, 192, 102, 225));
                    // Target reticle on enemy
                    c.stroke_circle(x1 as i32, y1 as i32, 28.0, 2.5, COL_CRIMSON_BD);
                    c.stroke_circle(x1 as i32, y1 as i32, 21.0, 1.5, COL_GOLD_BRIGHT);
                    c.fill_diamond(x1 as i32, (y1 - 36.0) as i32, 5, COL_GOLD_BRIGHT);
                }
            }

            // Numbered tactical badges over hand cards / spells / potions
            for step in &pl.steps {
                if let Some(src) = step.src_xy {
                    let bx = (src[0] * sx).round() as i32;
                    let by = ((src[1] - 78.0) * sy).round() as i32;
                    let (fill, ring, tag) = match step.kind {
                        StepKind::PlayCard { .. } => (Color::rgba(36, 24, 58, 235), COL_GOLD_BRIGHT, "PLAY"),
                        StepKind::PurgeCard { .. } => (Color::rgba(68, 22, 92, 235), COL_AMETHYST, "PURGE"),
                        StepKind::PetAction { .. } => (Color::rgba(28, 54, 48, 235), COL_EMERALD, "PET"),
                        StepKind::CastSpell { .. } => (Color::rgba(16, 48, 66, 235), COL_CYAN, "SPELL"),
                        StepKind::UsePotion { .. } => (Color::rgba(18, 56, 38, 235), COL_EMERALD, "POT"),
                        StepKind::EndTurn => continue,
                    };
                    // Pill with step number + action tag
                    let pw = 74;
                    let ph = 26;
                    c.fill_rounded(bx - pw / 2, by - ph / 2, pw, ph, 13, fill);
                    c.stroke_rounded(bx - pw / 2, by - ph / 2, pw, ph, 13, 1.6, ring);
                    let txt = format!("#{} {}", step.step_num, tag);
                    c.draw_text(
                        &txt,
                        bx - pw / 2,
                        by - ph / 2,
                        pw,
                        ph,
                        c.font_section,
                        COL_TEXT_MAIN,
                        DT_CENTER,
                        true,
                    );
                }
            }
        }
    }

    // 2. Main Gothic-Void HUD Panel docked top-right
    let panel_w = 396.min(c.w - 28);
    let pad = 16;
    let margin = 18;
    let px = (c.w - panel_w - margin).max(10);
    let py = margin;

    let step_count = plan.map(|p| p.steps.len().min(8)).unwrap_or(0);
    let next_count = plan.map(|p| p.next_turn_preview.len().min(4)).unwrap_or(0);
    let draw_count = plan.map(|p| p.upcoming_draws.len().min(8)).unwrap_or(0);
    let ctrl_extra = CTRL_BAR_H + 8;

    let panel_h = if let (Some(st), Some(_pl)) = (state, plan) {
        if st.in_battle {
            let mut h = 152 + ctrl_extra; // header + autoplay bar + verdict + stats bar
            h += 24 + (step_count as i32) * 32 + 12;
            if next_count > 0 {
                h += 24 + (next_count as i32) * 20 + 10;
            }
            if draw_count > 0 {
                h += 26 + ((draw_count as i32 + 1) / 2) * 22 + 14;
            }
            h.min(c.h - margin * 2)
        } else {
            136 + ctrl_extra
        }
    } else if let (Some(st), Some(pf)) = (state, prefight) {
        if st.in_prefight && !st.in_battle {
            let mut h = 53 + ctrl_extra; // header + autoplay bar
            h += 42 + 48; // matchup banner + 4 stat chips
            if !pf.danger_tags.is_empty() {
                h += 30;
            }
            h += 22; // swaps section header
            h += if pf.swaps.is_empty() {
                34
            } else {
                (pf.swaps.len().min(4) as i32) * 48
            };
            if !pf.stone_recs.is_empty() {
                h += 12 + 22 + (pf.stone_recs.len().min(3) as i32) * 44;
            }
            h += 34; // footer tip + bottom frame padding
            h.min(c.h - margin * 2)
        } else {
            136 + ctrl_extra
        }
    } else {
        136 + ctrl_extra
    };

    // Soft outer void drop shadow
    c.fill_rounded(px + 4, py + 6, panel_w, panel_h, 12, Color::rgba(4, 2, 8, 120));
    // Obsidian-violet gradient card body
    c.fill_vgrad_rounded(px, py, panel_w, panel_h, 10, COL_BG_TOP, COL_BG_BOT);
    // Double antique void-gold gothic frame
    c.stroke_rounded(px, py, panel_w, panel_h, 10, 1.8, COL_GOLD);
    c.stroke_rounded(px + 4, py + 4, panel_w - 8, panel_h - 8, 7, 1.0, COL_GOLD_DIM);
    // Corner diamond filigree
    for &(dx, dy) in &[
        (px + 11, py + 11),
        (px + panel_w - 11, py + 11),
        (px + 11, py + panel_h - 11),
        (px + panel_w - 11, py + panel_h - 11),
    ] {
        c.fill_diamond(dx, dy, 3, COL_GOLD_BRIGHT);
    }

    // Header bar
    c.fill_vgrad_rounded(
        px + 6,
        py + 6,
        panel_w - 12,
        36,
        6,
        Color::rgba(52, 27, 88, 190),
        Color::rgba(24, 15, 42, 190),
    );
    c.draw_text(
        "CLAIRVOYANT ORACLE",
        px + pad + 4,
        py + 8,
        panel_w - 135,
        30,
        c.font_title,
        COL_GOLD_BRIGHT,
        DT_LEFT,
        true,
    );

    // Live WELL512a / Mode badge
    let badge_txt = match state {
        Some(st) if st.in_battle => format!("R{} · WELL512a", st.battle_round),
        Some(st) if st.in_prefight && st.room_name == "rm_deckmanager" => "DECK MGR".into(),
        Some(st) if st.in_prefight => "PRE-FIGHT".into(),
        Some(_) => "STANDBY".into(),
        None => "OFFLINE".into(),
    };
    let bw = 112;
    c.fill_rounded(px + panel_w - bw - 14, py + 12, bw, 22, 11, COL_AMETHYST_BG);
    c.stroke_rounded(px + panel_w - bw - 14, py + 12, bw, 22, 11, 1.0, COL_AMETHYST);
    c.draw_text(
        &badge_txt,
        px + panel_w - bw - 14,
        py + 12,
        bw,
        22,
        c.font_small,
        COL_TEXT_MAIN,
        DT_CENTER,
        false,
    );

    // Gold hairline divider
    c.fill_rect(px + pad, py + 45, panel_w - pad * 2, 1, COL_GOLD_DIM);

    // Interactive Autoplayer Toggle & Speed Slider slot (drawn inline for BMP previews;
    // during live play the separate interactive `ctrl_hwnd` sits cleanly on top of this slot!)
    if embed_ctrl_bar {
        render_autoplay_bar(c, px + pad, py + 51, panel_w - pad * 2, CTRL_BAR_H, autoplay);
    }

    let mut cy = py + 53 + ctrl_extra;

    let (st, pl) = match (state, plan) {
        (Some(s), Some(p)) if s.in_battle => (s, p),
        _ => {
            // Pre-Fight / Deck Manager Optimizer panel!
            if let (Some(s), Some(pf)) = (state, prefight) {
                if s.in_prefight && !s.in_battle {
                    let has_recs = !pf.swaps.is_empty() || !pf.stone_recs.is_empty();
                    let short_matchup = truncate_label(&pf.matchup_label, 35);
                    let (b_bg, b_bd, b_fg, b_title) = if has_recs {
                        (
                            COL_AMBER_BG,
                            COL_GOLD_BRIGHT,
                            COL_GOLD_BRIGHT,
                            format!("✦  {short_matchup}"),
                        )
                    } else {
                        (
                            Color::rgba(18, 62, 42, 225),
                            COL_EMERALD,
                            COL_EMERALD,
                            format!("✓  OPTIMAL · {short_matchup}"),
                        )
                    };
                    c.fill_rounded(px + pad, cy, panel_w - pad * 2, 34, 7, b_bg);
                    c.stroke_rounded(px + pad, cy, panel_w - pad * 2, 34, 7, 1.4, b_bd);
                    c.draw_text(
                        &b_title,
                        px + pad + 6,
                        cy,
                        panel_w - pad * 2 - 12,
                        34,
                        c.font_badge,
                        b_fg,
                        DT_CENTER,
                        true,
                    );
                    cy += 42;

                    // 4 compact Pre-Fight stat chips
                    let chip_gap = 6;
                    let chip_w = (panel_w - pad * 2 - chip_gap * 3) / 4;
                    let deck_col = match pf.deck_size.cmp(&20) {
                        std::cmp::Ordering::Equal => COL_EMERALD,
                        std::cmp::Ordering::Less => COL_CORAL,
                        std::cmp::Ordering::Greater => COL_GOLD_BRIGHT,
                    };
                    let bp_val = if pf.loose_stones_count > 0 {
                        format!("{} · {}◆", pf.backpack_size, pf.loose_stones_count)
                    } else {
                        format!("{}", pf.backpack_size)
                    };
                    let hp_val = if (pf.opt_proj_hp - pf.base_proj_hp).abs() >= 0.4 {
                        format!("{:.0}→{:.0}", pf.base_proj_hp, pf.opt_proj_hp)
                    } else {
                        format!("{:.0}/{}", pf.opt_proj_hp, s.max_hp.max(1))
                    };
                    let hp_col = if pf.opt_proj_hp + 0.2 >= pf.base_proj_hp {
                        COL_EMERALD
                    } else {
                        COL_CORAL
                    };
                    let chips = [
                        ("DECK", format!("{}/20", pf.deck_size), deck_col),
                        ("BACKPACK", bp_val, COL_AMETHYST),
                        ("2T HP", hp_val, hp_col),
                        ("TIME", format!("{:.1}ms", pf.compute_us as f64 / 1000.0), COL_CYAN),
                    ];
                    for (i, (k, v, vc)) in chips.iter().enumerate() {
                        let cx = px + pad + (i as i32) * (chip_w + chip_gap);
                        c.fill_rounded(cx, cy, chip_w, 38, 6, COL_PANEL_INNER);
                        c.stroke_rounded(cx, cy, chip_w, 38, 6, 1.0, Color::rgba(92, 72, 128, 160));
                        c.draw_text(k, cx, cy + 2, chip_w, 15, c.font_small, COL_TEXT_MUTED, DT_CENTER, false);
                        c.draw_text(v, cx, cy + 16, chip_w, 20, c.font_bold, *vc, DT_CENTER, true);
                    }
                    cy += 48;

                    // Enemy Passive / Matchup Danger Alert Strip
                    if !pf.danger_tags.is_empty() {
                        let danger_line = format!(
                            "⚠  {}",
                            truncate_label(&pf.danger_tags.iter().take(3).cloned().collect::<Vec<_>>().join(" · "), 60)
                        );
                        c.fill_rounded(px + pad, cy, panel_w - pad * 2, 23, 5, COL_CRIMSON_BG);
                        c.stroke_rounded(px + pad, cy, panel_w - pad * 2, 23, 5, 1.0, COL_CRIMSON_BD);
                        c.draw_text(
                            &danger_line,
                            px + pad + 8,
                            cy + 1,
                            panel_w - pad * 2 - 16,
                            21,
                            c.font_small,
                            Color::rgb(255, 224, 224),
                            DT_LEFT,
                            false,
                        );
                        cy += 30;
                    }

                    // Deck <-> Backpack Swap Recommendations
                    c.draw_text(
                        &format!("BACKPACK ↔ DECK SWAPS  ({} rec)", pf.swaps.len()),
                        px + pad,
                        cy,
                        panel_w - pad * 2,
                        18,
                        c.font_section,
                        COL_GOLD,
                        DT_LEFT,
                        false,
                    );
                    cy += 22;

                    if pf.swaps.is_empty() {
                        c.fill_rounded(px + pad, cy, panel_w - pad * 2, 28, 5, Color::rgba(22, 34, 30, 195));
                        c.stroke_rounded(px + pad, cy, panel_w - pad * 2, 28, 5, 1.0, Color::rgba(72, 168, 118, 150));
                        let msg = if pf.backpack_size == 0 {
                            "Backpack is empty — deck ready as-is."
                        } else {
                            "Current 20-card deck already optimal for this fight!"
                        };
                        c.draw_text(
                            msg,
                            px + pad + 10,
                            cy + 4,
                            panel_w - pad * 2 - 20,
                            20,
                            c.font_small,
                            COL_EMERALD,
                            DT_LEFT,
                            false,
                        );
                        cy += 34;
                    } else {
                        for (idx, sw) in pf.swaps.iter().take(4).enumerate() {
                            c.fill_rounded(px + pad, cy, panel_w - pad * 2, 42, 5, Color::rgba(28, 21, 44, 210));
                            c.stroke_rounded(px + pad, cy, panel_w - pad * 2, 42, 5, 1.0, Color::rgba(104, 80, 146, 155));
                            let ncx = px + pad + 14;
                            let ncy = cy + 21;
                            let ring_col = if sw.out_code.is_none() { COL_EMERALD } else { COL_GOLD_BRIGHT };
                            c.fill_circle(ncx, ncy, 10.0, Color::rgba(52, 34, 86, 240));
                            c.stroke_circle(ncx, ncy, 10.0, 1.2, ring_col);
                            c.draw_text(
                                &(idx + 1).to_string(),
                                ncx - 10,
                                ncy - 10,
                                20,
                                20,
                                c.font_small,
                                COL_TEXT_MAIN,
                                DT_CENTER,
                                false,
                            );

                            let main_lbl = if sw.out_code.is_none() {
                                format!("ADD  {}", truncate_label(&sw.in_name, 26))
                            } else {
                                format!(
                                    "{} → {}",
                                    truncate_label(&sw.out_name, 14),
                                    truncate_label(&sw.in_name, 15)
                                )
                            };
                            c.draw_text(
                                &main_lbl,
                                px + pad + 30,
                                cy + 2,
                                panel_w - pad * 2 - 100,
                                20,
                                c.font_body,
                                if sw.out_code.is_none() { COL_EMERALD } else { COL_TEXT_MAIN },
                                DT_LEFT,
                                true,
                            );
                            let (delta_txt, delta_col) = if sw.hp_delta >= 0.4 {
                                (format!("+{:.1} HP", sw.hp_delta), COL_EMERALD)
                            } else if sw.score_delta >= 5.0 {
                                (format!("+{:.0} EV", sw.score_delta), COL_GOLD_BRIGHT)
                            } else {
                                ("UPGRADE".into(), COL_CYAN)
                            };
                            c.draw_text(
                                &delta_txt,
                                px + panel_w - pad - 72,
                                cy + 3,
                                66,
                                18,
                                c.font_small,
                                delta_col,
                                DT_RIGHT,
                                false,
                            );
                            c.draw_text(
                                &truncate_label(&sw.reason, 46),
                                px + pad + 30,
                                cy + 22,
                                panel_w - pad * 2 - 38,
                                17,
                                c.font_small,
                                COL_TEXT_SUB,
                                DT_LEFT,
                                false,
                            );
                            cy += 48;
                        }
                    }

                    // Loose Void Stone Socket Recommendations
                    if !pf.stone_recs.is_empty() {
                        cy += 4;
                        c.fill_rect(px + pad, cy, panel_w - pad * 2, 1, COL_GOLD_DIM);
                        cy += 7;
                        c.draw_text(
                            "VOID STONE SOCKETS",
                            px + pad,
                            cy,
                            panel_w - pad * 2,
                            18,
                            c.font_section,
                            COL_AMETHYST,
                            DT_LEFT,
                            false,
                        );
                        cy += 22;

                        for sr in pf.stone_recs.iter().take(3) {
                            c.fill_rounded(px + pad, cy, panel_w - pad * 2, 38, 5, Color::rgba(32, 20, 56, 205));
                            c.stroke_rounded(px + pad, cy, panel_w - pad * 2, 38, 5, 1.0, Color::rgba(148, 96, 235, 165));
                            c.fill_diamond(px + pad + 14, cy + 19, 5, COL_CYAN);
                            let line1 = format!(
                                "{} → {}",
                                truncate_label(&sr.stone_name, 22),
                                truncate_label(&sr.target_name, 20)
                            );
                            c.draw_text(
                                &line1,
                                px + pad + 28,
                                cy + 2,
                                panel_w - pad * 2 - 36,
                                19,
                                c.font_body,
                                COL_TEXT_MAIN,
                                DT_LEFT,
                                true,
                            );
                            c.draw_text(
                                &truncate_label(&sr.reason, 48),
                                px + pad + 28,
                                cy + 20,
                                panel_w - pad * 2 - 36,
                                16,
                                c.font_small,
                                COL_CYAN,
                                DT_LEFT,
                                false,
                            );
                            cy += 44;
                        }
                    }

                    let footer = if has_recs {
                        "F11 Auto-Apply Swaps & Stones · F10 Hide · Esc Stop"
                    } else if pf.is_exact_matchup {
                        "Deck optimal for next fight · updates live · F10 Hide"
                    } else {
                        "General floor matchup · enter Pre-Fight for exact opt"
                    };
                    c.draw_text(
                        footer,
                        px + pad + 2,
                        cy + 4,
                        panel_w - pad * 2 - 4,
                        18,
                        c.font_small,
                        if has_recs { COL_GOLD_BRIGHT } else { COL_TEXT_MUTED },
                        DT_LEFT,
                        false,
                    );
                    return;
                }
            }

            c.draw_text(
                status_line,
                px + pad,
                cy + 6,
                panel_w - pad * 2,
                24,
                c.font_bold,
                COL_TEXT_MAIN,
                DT_LEFT,
                true,
            );
            c.draw_text(
                "Enter Pre-Fight or Battle · F10 toggles HUD visibility.",
                px + pad,
                cy + 34,
                panel_w - pad * 2,
                22,
                c.font_small,
                COL_TEXT_SUB,
                DT_LEFT,
                false,
            );
            return;
        }
    };

    // Verdict banner
    let (v_bg, v_bd, v_fg, v_title) = if pl.is_lethal_this_turn {
        (COL_CRIMSON_BG, COL_CRIMSON_BD, Color::rgb(255, 226, 230), "★  LETHAL THIS TURN  ★")
    } else if pl.is_lethal_next_turn {
        (COL_AMBER_BG, COL_GOLD_BRIGHT, COL_GOLD_BRIGHT, "✦  LETHAL NEXT TURN  ✦")
    } else {
        (
            COL_PANEL_INNER,
            COL_AMETHYST,
            COL_TEXT_MAIN,
            "◆  OPTIMAL CLAIRVOYANT LINE",
        )
    };
    c.fill_rounded(px + pad, cy, panel_w - pad * 2, 34, 7, v_bg);
    c.stroke_rounded(px + pad, cy, panel_w - pad * 2, 34, 7, 1.4, v_bd);
    c.draw_text(
        v_title,
        px + pad,
        cy,
        panel_w - pad * 2,
        34,
        c.font_badge,
        v_fg,
        DT_CENTER,
        true,
    );
    cy += 42;

    // 4 compact stat chips
    let chip_gap = 6;
    let chip_w = (panel_w - pad * 2 - chip_gap * 3) / 4;
    let chips = [
        ("HP", format!("{}/{}", pl.projected_hp, st.max_hp), COL_EMERALD),
        ("THREAT", format!("{}", pl.projected_threat_taken), if pl.projected_threat_taken == 0 { COL_EMERALD } else { COL_CORAL }),
        ("DMG", format!("{}", pl.projected_dmg_dealt), COL_GOLD_BRIGHT),
        ("TIME", format!("{:.1}ms", pl.compute_us as f64 / 1000.0), COL_CYAN),
    ];
    for (i, (k, v, vc)) in chips.iter().enumerate() {
        let cx = px + pad + (i as i32) * (chip_w + chip_gap);
        c.fill_rounded(cx, cy, chip_w, 38, 6, COL_PANEL_INNER);
        c.stroke_rounded(cx, cy, chip_w, 38, 6, 1.0, Color::rgba(92, 72, 128, 160));
        c.draw_text(k, cx, cy + 2, chip_w, 15, c.font_small, COL_TEXT_MUTED, DT_CENTER, false);
        c.draw_text(v, cx, cy + 16, chip_w, 20, c.font_bold, *vc, DT_CENTER, true);
    }
    cy += 48;

    // Optimal Step Sequence
    c.draw_text(
        &format!("OPTIMAL SEQUENCE  ({} nodes)", pl.nodes_evaluated),
        px + pad,
        cy,
        panel_w - pad * 2,
        18,
        c.font_section,
        COL_GOLD,
        DT_LEFT,
        false,
    );
    cy += 22;

    for step in pl.steps.iter().take(8) {
        let (tag, tag_col) = match step.kind {
            StepKind::PlayCard { .. } => ("PLAY", COL_GOLD_BRIGHT),
            StepKind::PurgeCard { .. } => ("PURGE", COL_AMETHYST),
            StepKind::PetAction { .. } => ("PET", COL_EMERALD),
            StepKind::CastSpell { .. } => ("SPELL", COL_CYAN),
            StepKind::UsePotion { .. } => ("POTION", COL_EMERALD),
            StepKind::EndTurn => ("END", COL_TEXT_MUTED),
        };
        c.fill_rounded(px + pad, cy, panel_w - pad * 2, 27, 5, Color::rgba(28, 21, 44, 200));
        c.stroke_rounded(px + pad, cy, panel_w - pad * 2, 27, 5, 1.0, Color::rgba(80, 62, 114, 130));
        // Step number circle
        let ncx = px + pad + 14;
        let ncy = cy + 13;
        c.fill_circle(ncx, ncy, 10.0, Color::rgba(52, 34, 86, 240));
        c.stroke_circle(ncx, ncy, 10.0, 1.2, tag_col);
        c.draw_text(
            &step.step_num.to_string(),
            ncx - 10,
            ncy - 10,
            20,
            20,
            c.font_small,
            COL_TEXT_MAIN,
            DT_CENTER,
            false,
        );
        // Main label
        c.draw_text(
            &step.label,
            px + pad + 30,
            cy + 2,
            panel_w - pad * 2 - 96,
            23,
            c.font_body,
            COL_TEXT_MAIN,
            DT_LEFT,
            true,
        );
        // Right-aligned tag or detail
        let right_txt = if !step.detail.is_empty() && step.detail.len() <= 14 {
            step.detail.as_str()
        } else {
            tag
        };
        c.draw_text(
            right_txt,
            px + panel_w - pad - 76,
            cy + 2,
            70,
            23,
            c.font_small,
            tag_col,
            DT_RIGHT,
            false,
        );
        cy += 32;
    }

    // Turn+1 Clairvoyant Preview
    if !pl.next_turn_preview.is_empty() {
        cy += 4;
        c.fill_rect(px + pad, cy, panel_w - pad * 2, 1, COL_GOLD_DIM);
        cy += 7;
        c.draw_text(
            "NEXT TURN PREVIEW (CLAIRVOYANT)",
            px + pad,
            cy,
            panel_w - pad * 2,
            18,
            c.font_section,
            COL_AMETHYST,
            DT_LEFT,
            false,
        );
        cy += 20;
        for (i, line) in pl.next_turn_preview.iter().take(4).enumerate() {
            let txt = format!("{}. {}", i + 1, line);
            c.draw_text(
                &txt,
                px + pad + 6,
                cy,
                panel_w - pad * 2 - 10,
                19,
                c.font_small,
                COL_TEXT_SUB,
                DT_LEFT,
                false,
            );
            cy += 20;
        }
    }

    // Upcoming Draws (2-column grid with WELL512a [SHUFFLE] markers)
    if !pl.upcoming_draws.is_empty() {
        cy += 6;
        c.fill_rect(px + pad, cy, panel_w - pad * 2, 1, COL_GOLD_DIM);
        cy += 7;
        c.draw_text(
            "UPCOMING DRAWS (EXACT DECK + WELL512a)",
            px + pad,
            cy,
            panel_w - pad * 2,
            18,
            c.font_section,
            COL_GOLD,
            DT_LEFT,
            false,
        );
        cy += 22;

        let col_w = (panel_w - pad * 2 - 8) / 2;
        for (i, d) in pl.upcoming_draws.iter().take(8).enumerate() {
            let col = (i % 2) as i32;
            let row = (i / 2) as i32;
            let dx = px + pad + col * (col_w + 8);
            let dy = cy + row * 22;
            let bg = if d.after_shuffle {
                Color::rgba(52, 24, 86, 175)
            } else {
                Color::rgba(24, 18, 36, 175)
            };
            let bd = if d.after_shuffle {
                Color::rgba(154, 99, 255, 190)
            } else {
                Color::rgba(76, 62, 102, 120)
            };
            c.fill_rounded(dx, dy, col_w, 19, 4, bg);
            c.stroke_rounded(dx, dy, col_w, 19, 4, 0.9, bd);
            let label = if d.after_shuffle {
                format!("{}↻ {}", d.pos, d.card_name)
            } else {
                format!("{}. {}", d.pos, d.card_name)
            };
            let tc = if d.after_shuffle { Color::rgb(224, 198, 255) } else { COL_TEXT_SUB };
            c.draw_text(&label, dx + 6, dy, col_w - 10, 19, c.font_small, tc, DT_LEFT, false);
        }
    }
}

/// Renders a crisp standalone 1920x1080 preview BMP showcasing the overlay styled over a dark
/// Vault of the Void battlefield layout (used by `--preview <path>`).
pub fn render_preview_bmp(
    state: &LiveBattleState,
    plan: &FightPlan,
    autoplay: &OverlayAutoplayInfo,
    out_path: &Path,
) -> Result<(), String> {
    let mut canvas = Canvas::new(1920, 1080)?;
    render_hud(&mut canvas, Some(state), Some(plan), None, "PREVIEW MODE", autoplay, true);
    // Composite over a dark gothic-void battlefield backdrop so markers & panel transparency are clear
    let mut backdrop = Canvas::new(1920, 1080)?;
    backdrop.fill_vgrad_rounded(
        0,
        0,
        1920,
        1080,
        0,
        Color::rgb(22, 14, 34),
        Color::rgb(9, 6, 15),
    );
    // Subtle battlefield silhouettes for hand cards and enemies so marker alignment is visible
    for e in &state.enemies {
        let ex = e.x as i32;
        let ey = e.y as i32;
        backdrop.fill_rounded(ex - 72, ey - 100, 144, 180, 12, Color::rgba(38, 24, 56, 200));
        backdrop.stroke_rounded(ex - 72, ey - 100, 144, 180, 12, 1.5, COL_GOLD_DIM);
        backdrop.draw_text(&e.name, ex - 70, ey + 48, 140, 22, backdrop.font_body, COL_TEXT_MAIN, DT_CENTER, true);
        let hp_txt = format!("HP {}/{}", e.hp, e.max_hp);
        backdrop.draw_text(&hp_txt, ex - 70, ey + 68, 140, 18, backdrop.font_small, COL_CORAL, DT_CENTER, false);
    }
    for card in &state.hand {
        let cx = card.x as i32;
        let cy = card.y as i32;
        backdrop.fill_rounded(cx - 64, cy - 90, 128, 175, 10, Color::rgba(32, 24, 48, 220));
        backdrop.stroke_rounded(cx - 64, cy - 90, 128, 175, 10, 1.5, COL_GOLD_DIM);
        backdrop.draw_text(&card.name, cx - 60, cy - 22, 120, 24, backdrop.font_body, COL_TEXT_MAIN, DT_CENTER, true);
        backdrop.draw_text(&card.code, cx - 60, cy + 12, 120, 18, backdrop.font_small, COL_TEXT_MUTED, DT_CENTER, false);
    }
    for sp in &state.spells {
        let sx = sp.x as i32;
        let sy = sp.y as i32;
        backdrop.fill_circle(sx, sy, 36.0, Color::rgba(20, 44, 64, 220));
        backdrop.stroke_circle(sx, sy, 36.0, 1.5, COL_CYAN);
        backdrop.draw_text(&sp.name, sx - 52, sy + 40, 104, 18, backdrop.font_small, COL_CYAN, DT_CENTER, false);
    }
    for pot in &state.potions {
        let px = pot.x as i32;
        let py = pot.y as i32;
        backdrop.fill_circle(px, py, 28.0, Color::rgba(22, 52, 38, 220));
        backdrop.stroke_circle(px, py, 28.0, 1.5, COL_EMERALD);
        backdrop.draw_text(&pot.name, px - 56, py + 32, 112, 18, backdrop.font_small, COL_EMERALD, DT_CENTER, false);
    }

    // Alpha-composite overlay canvas onto backdrop
    let total = (1920 * 1080) as usize;
    unsafe {
        for i in 0..total {
            let o = i * 4;
            let sb = *canvas.bits.add(o) as u32;
            let sg = *canvas.bits.add(o + 1) as u32;
            let sr = *canvas.bits.add(o + 2) as u32;
            let sa = *canvas.bits.add(o + 3) as u32;
            if sa == 0 {
                continue;
            }
            let inv = 255 - sa;
            let db = *backdrop.bits.add(o) as u32;
            let dg = *backdrop.bits.add(o + 1) as u32;
            let dr = *backdrop.bits.add(o + 2) as u32;
            *backdrop.bits.add(o) = (sb + (db * inv + 127) / 255).min(255) as u8;
            *backdrop.bits.add(o + 1) = (sg + (dg * inv + 127) / 255).min(255) as u8;
            *backdrop.bits.add(o + 2) = (sr + (dr * inv + 127) / 255).min(255) as u8;
            *backdrop.bits.add(o + 3) = 255;
        }
    }
    backdrop.save_bmp(out_path, None)
}

/// Renders a standalone 1920x1080 preview BMP showcasing the Pre-Fight Deck, Backpack &
/// Void Stone Optimizer HUD over a stylized Pre-Fight enemy preview screen (`--preview-prefight`).
pub fn render_prefight_preview_bmp(
    state: &LiveBattleState,
    prefight: &PrefightPlan,
    autoplay: &OverlayAutoplayInfo,
    out_path: &Path,
) -> Result<(), String> {
    let mut canvas = Canvas::new(1920, 1080)?;
    render_hud(
        &mut canvas,
        Some(state),
        None,
        Some(prefight),
        "PRE-FIGHT PREVIEW",
        autoplay,
        true,
    );
    let mut backdrop = Canvas::new(1920, 1080)?;
    backdrop.fill_vgrad_rounded(
        0,
        0,
        1920,
        1080,
        0,
        Color::rgb(20, 13, 32),
        Color::rgb(8, 5, 14),
    );
    backdrop.draw_text(
        &format!("PRE-FIGHT: {}", prefight.matchup_label.to_uppercase()),
        120,
        74,
        1180,
        36,
        backdrop.font_title,
        COL_GOLD_BRIGHT,
        DT_LEFT,
        true,
    );
    for (i, e) in state.prefight_enemies.iter().enumerate() {
        let ex = 340 + (i as i32) * 280;
        let ey = 460;
        backdrop.fill_rounded(ex - 96, ey - 120, 192, 230, 12, Color::rgba(38, 24, 56, 200));
        backdrop.stroke_rounded(ex - 96, ey - 120, 192, 230, 12, 1.5, COL_GOLD_DIM);
        backdrop.draw_text(&e.name, ex - 90, ey + 42, 180, 22, backdrop.font_body, COL_TEXT_MAIN, DT_CENTER, true);
        let hp_txt = format!("HP {} · AP {}", e.hp, e.ap);
        backdrop.draw_text(&hp_txt, ex - 90, ey + 66, 180, 18, backdrop.font_small, COL_CORAL, DT_CENTER, false);
        if !e.passive.is_empty() {
            backdrop.draw_text(&e.passive, ex - 90, ey + 86, 180, 18, backdrop.font_small, COL_GOLD, DT_CENTER, false);
        }
    }
    let total = (1920 * 1080) as usize;
    unsafe {
        for i in 0..total {
            let o = i * 4;
            let sb = *canvas.bits.add(o) as u32;
            let sg = *canvas.bits.add(o + 1) as u32;
            let sr = *canvas.bits.add(o + 2) as u32;
            let sa = *canvas.bits.add(o + 3) as u32;
            if sa == 0 {
                continue;
            }
            let inv = 255 - sa;
            let db = *backdrop.bits.add(o) as u32;
            let dg = *backdrop.bits.add(o + 1) as u32;
            let dr = *backdrop.bits.add(o + 2) as u32;
            *backdrop.bits.add(o) = (sb + (db * inv + 127) / 255).min(255) as u8;
            *backdrop.bits.add(o + 1) = (sg + (dg * inv + 127) / 255).min(255) as u8;
            *backdrop.bits.add(o + 2) = (sr + (dr * inv + 127) / 255).min(255) as u8;
            *backdrop.bits.add(o + 3) = 255;
        }
    }
    backdrop.save_bmp(out_path, None)
}

struct CtrlInteractionState {
    enabled: bool,
    speed: f32,
    ctrl_w: i32,
    dragging_slider: bool,
    dirty: bool,
}

unsafe extern "system" fn wnd_proc(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize {
    if msg == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE;
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn ctrl_wnd_proc(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize {
    if msg == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE;
    }
    let ptr_val = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if ptr_val != 0 {
        let st = &mut *(ptr_val as *mut CtrlInteractionState);
        let mx = (lp & 0xFFFF) as i16 as i32;
        let my = ((lp >> 16) & 0xFFFF) as i16 as i32;
        let tx0 = SLIDER_TRACK_X0;
        let tx1 = (st.ctrl_w - SLIDER_TRACK_PAD_R).max(tx0 + 40);
        let tw = (tx1 - tx0).max(1) as f32;

        match msg {
            WM_LBUTTONDOWN => {
                // Hit-test AUTO ON/OFF pill button
                if (CTRL_BTN_X..=CTRL_BTN_X + CTRL_BTN_W).contains(&mx)
                    && (CTRL_BTN_Y - 2..=CTRL_BTN_Y + CTRL_BTN_H + 4).contains(&my)
                {
                    st.enabled = !st.enabled;
                    st.dirty = true;
                    return 0;
                }
                // Hit-test Speed Slider track & label region
                if (tx0 - 10..=tx1 + 10).contains(&mx) && (0..=CTRL_BAR_H - 14).contains(&my) {
                    st.dragging_slider = true;
                    SetCapture(hwnd);
                    let t = ((mx - tx0) as f32 / tw).clamp(0.0, 1.0);
                    st.speed = slider_t_to_speed(t);
                    st.dirty = true;
                    return 0;
                }
            }
            WM_MOUSEMOVE => {
                if st.dragging_slider {
                    let t = ((mx - tx0) as f32 / tw).clamp(0.0, 1.0);
                    let new_sp = slider_t_to_speed(t);
                    if (new_sp - st.speed).abs() >= 0.01 {
                        st.speed = new_sp;
                        st.dirty = true;
                    }
                    return 0;
                }
            }
            WM_LBUTTONUP => {
                if st.dragging_slider {
                    st.dragging_slider = false;
                    ReleaseCapture();
                    st.dirty = true;
                    return 0;
                }
            }
            WM_CAPTURECHANGED => {
                if st.dragging_slider {
                    st.dragging_slider = false;
                    st.dirty = true;
                }
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

struct FindCtx {
    target_pid: u32,
    found_hwnd: *mut c_void,
}

unsafe extern "system" fn enum_windows_cb(hwnd: *mut c_void, lparam: isize) -> i32 {
    let ctx = &mut *(lparam as *mut FindCtx);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == ctx.target_pid && IsWindowVisible(hwnd) != 0 {
        let mut rc = Rect::default();
        if GetClientRect(hwnd, &mut rc) != 0 && (rc.right - rc.left) > 200 && (rc.bottom - rc.top) > 150 {
            ctx.found_hwnd = hwnd;
            return 0; // stop enumeration
        }
    }
    1
}

/// Locates the visible, focused client rectangle (in physical screen coordinates) of `VaultoftheVoid.exe`.
/// Returns `None` when the game window is minimized or not the foreground window so the overlay hides cleanly on Alt-Tab.
pub fn find_game_client_rect(pid: u32) -> Option<Rect> {
    let mut ctx = FindCtx {
        target_pid: pid,
        found_hwnd: ptr::null_mut(),
    };
    unsafe {
        EnumWindows(enum_windows_cb, (&mut ctx as *mut FindCtx) as isize);
        if ctx.found_hwnd.is_null() || IsIconic(ctx.found_hwnd) != 0 {
            return None;
        }
        // Only show overlay while Vault of the Void (or our own non-activating control bar) is foreground!
        let fg = GetForegroundWindow();
        if !fg.is_null() {
            let mut fg_pid = 0u32;
            GetWindowThreadProcessId(fg, &mut fg_pid);
            let self_pid = GetCurrentProcessId();
            if fg_pid != pid && fg_pid != self_pid {
                return None;
            }
        }
        let mut rc = Rect::default();
        if GetClientRect(ctx.found_hwnd, &mut rc) == 0 {
            return None;
        }
        let mut tl = Point { x: rc.left, y: rc.top };
        ClientToScreen(ctx.found_hwnd, &mut tl);
        Some(Rect {
            left: tl.x,
            top: tl.y,
            right: tl.x + (rc.right - rc.left),
            bottom: tl.y + (rc.bottom - rc.top),
        })
    }
}

pub fn enable_dpi_awareness() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            SetProcessDPIAware();
        }
    });
}

pub struct LiveOverlay {
    hwnd: *mut c_void,
    ctrl_hwnd: *mut c_void,
    canvas: Canvas,
    ctrl_canvas: Canvas,
    ctrl_state: *mut CtrlInteractionState,
    rect: Rect,
    ctrl_rect: Rect,
    last_ap: OverlayAutoplayInfo,
    visible: bool,
}

impl LiveOverlay {
    pub fn create(initial_enabled: bool, initial_speed: f32) -> Result<Self, String> {
        enable_dpi_awareness();
        let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1280);
        let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(720);
        let class_name = wide("VotvClairvoyantOverlayClass");
        let ctrl_class_name = wide("VotvClairvoyantCtrlClass");
        let title = wide("Vault of the Void — Clairvoyant Solver");
        let ctrl_title = wide("Vault of the Void — Autoplayer Controls");
        let hinst = unsafe { GetModuleHandleW(ptr::null()) };

        let wc = WndClassExW {
            cb_size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            lpfn_wnd_proc: Some(wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: ptr::null_mut(),
            h_cursor: ptr::null_mut(),
            hbr_background: ptr::null_mut(),
            lpsz_menu_name: ptr::null(),
            lpsz_class_name: class_name.as_ptr(),
            h_icon_sm: ptr::null_mut(),
        };
        unsafe { RegisterClassExW(&wc) };

        let wc_ctrl = WndClassExW {
            cb_size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            lpfn_wnd_proc: Some(ctrl_wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: ptr::null_mut(),
            h_cursor: ptr::null_mut(),
            hbr_background: ptr::null_mut(),
            lpsz_menu_name: ptr::null(),
            lpsz_class_name: ctrl_class_name.as_ptr(),
            h_icon_sm: ptr::null_mut(),
        };
        unsafe { RegisterClassExW(&wc_ctrl) };

        // Fullscreen main HUD & arrows window: 100% click-through (`WS_EX_TRANSPARENT`)!
        let ex_style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                sw,
                sh,
                ptr::null_mut(),
                ptr::null_mut(),
                hinst,
                ptr::null_mut(),
            )
        };
        if hwnd.is_null() {
            return Err("CreateWindowExW failed for overlay".into());
        }

        // Compact interactive Autoplayer Toggle + Speed Slider bar: clickable WITHOUT `WS_EX_TRANSPARENT`,
        // owned by `hwnd` (so Win32 DWM guarantees `ctrl_hwnd` ALWAYS stays strictly above `hwnd` with zero blink!),
        // and non-activating (`WS_EX_NOACTIVATE` + `MA_NOACTIVATE`) so game never loses focus!
        let (cx, cy, cw, ch) = hud_ctrl_strip_rect(sw);
        let ctrl_ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let ctrl_hwnd = unsafe {
            CreateWindowExW(
                ctrl_ex,
                ctrl_class_name.as_ptr(),
                ctrl_title.as_ptr(),
                WS_POPUP,
                cx,
                cy,
                cw,
                ch,
                hwnd,
                ptr::null_mut(),
                hinst,
                ptr::null_mut(),
            )
        };
        if ctrl_hwnd.is_null() {
            unsafe { DestroyWindow(hwnd) };
            return Err("CreateWindowExW failed for autoplay control strip".into());
        }

        let ctrl_state = Box::into_raw(Box::new(CtrlInteractionState {
            enabled: initial_enabled,
            speed: initial_speed,
            ctrl_w: cw,
            dragging_slider: false,
            dirty: false,
        }));
        unsafe {
            SetWindowLongPtrW(ctrl_hwnd, GWLP_USERDATA, ctrl_state as isize);
        }

        let canvas = Canvas::new(sw, sh)?;
        let ctrl_canvas = Canvas::new(cw, ch)?;
        Ok(Self {
            hwnd,
            ctrl_hwnd,
            canvas,
            ctrl_canvas,
            ctrl_state,
            rect: Rect { left: 0, top: 0, right: sw, bottom: sh },
            ctrl_rect: Rect { left: cx, top: cy, right: cx + cw, bottom: cy + ch },
            last_ap: OverlayAutoplayInfo {
                enabled: initial_enabled,
                speed: initial_speed,
                status_text: if initial_enabled {
                    format!("AUTO ON ({:.2}x)", initial_speed)
                } else {
                    "AUTO OFF (F8)".to_string()
                },
            },
            visible: false,
        })
    }

    pub fn pump_messages(&self) {
        unsafe {
            let mut msg: Msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while PeekMessageW(&mut msg, self.ctrl_hwnd, 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    /// True while the user is actively dragging the in-game Speed Slider knob.
    pub fn is_dragging_slider(&self) -> bool {
        unsafe { !self.ctrl_state.is_null() && (*self.ctrl_state).dragging_slider }
    }

    /// Pump control window events; if the user clicked AUTO ON/OFF or dragged the Speed Slider,
    /// immediately redraws ONLY the compact control strip (60+ FPS smooth) and returns
    /// `Some((enabled, speed, is_dragging))`.
    pub fn poll_ui_events(&mut self) -> Option<(bool, f32, bool)> {
        self.pump_messages();
        if self.ctrl_state.is_null() {
            return None;
        }
        let (dirty, enabled, speed, dragging) = unsafe {
            let st = &mut *self.ctrl_state;
            let d = st.dirty;
            st.dirty = false;
            (d, st.enabled, st.speed, st.dragging_slider)
        };
        if dirty {
            self.last_ap.enabled = enabled;
            self.last_ap.speed = speed;
            self.last_ap.status_text = if enabled {
                format!("AUTO ON ({:.2}x)", speed)
            } else {
                "AUTO OFF (F8)".to_string()
            };
            if self.visible {
                self.present_ctrl_strip(false);
            }
            Some((enabled, speed, dragging))
        } else {
            None
        }
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        if !self.ctrl_hwnd.is_null() {
            unsafe { ShowWindow(self.ctrl_hwnd, SW_HIDE) };
        }
        if !self.hwnd.is_null() {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
        self.pump_messages();
    }

    /// Lightweight refresh of ONLY the compact Autoplayer Toggle + Speed Slider strip
    /// (avoids re-rasterizing the full fullscreen HUD canvas or churning Z-order on status changes).
    pub fn update_autoplay_bar(&mut self, autoplay: &OverlayAutoplayInfo) {
        if self.last_ap == *autoplay {
            return;
        }
        self.last_ap = autoplay.clone();
        if self.visible {
            self.present_ctrl_strip(false);
        }
    }

    fn present_ctrl_strip(&mut self, reposition: bool) {
        let cw = (self.ctrl_rect.right - self.ctrl_rect.left).max(200);
        let ch = (self.ctrl_rect.bottom - self.ctrl_rect.top).max(CTRL_BAR_H);
        if cw != self.ctrl_canvas.w || ch != self.ctrl_canvas.h {
            if let Ok(nc) = Canvas::new(cw, ch) {
                self.ctrl_canvas = nc;
            }
        }
        if !self.ctrl_state.is_null() {
            unsafe {
                let st = &mut *self.ctrl_state;
                st.ctrl_w = cw;
                if !st.dragging_slider {
                    st.enabled = self.last_ap.enabled;
                    st.speed = self.last_ap.speed;
                }
            }
        }
        self.ctrl_canvas.clear();
        render_autoplay_bar(&mut self.ctrl_canvas, 0, 0, cw, ch, &self.last_ap);

        let pt_dst = Point { x: self.ctrl_rect.left, y: self.ctrl_rect.top };
        let sz = Size { cx: self.ctrl_canvas.w, cy: self.ctrl_canvas.h };
        let pt_src = Point { x: 0, y: 0 };
        let bf = BlendFunction {
            blend_op: AC_SRC_OVER,
            blend_flags: 0,
            source_constant_alpha: 255,
            alpha_format: AC_SRC_ALPHA,
        };
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            UpdateLayeredWindow(
                self.ctrl_hwnd,
                screen_dc,
                &pt_dst,
                &sz,
                self.ctrl_canvas.hdc,
                &pt_src,
                0,
                &bf,
                ULW_ALPHA,
            );
            ReleaseDC(ptr::null_mut(), screen_dc);
            if reposition {
                SetWindowPos(
                    self.ctrl_hwnd,
                    HWND_TOPMOST as *mut c_void,
                    self.ctrl_rect.left,
                    self.ctrl_rect.top,
                    self.ctrl_canvas.w,
                    self.ctrl_canvas.h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        target_rect: Option<Rect>,
        state: Option<&LiveBattleState>,
        plan: Option<&FightPlan>,
        prefight: Option<&PrefightPlan>,
        status_line: &str,
        autoplay: &OverlayAutoplayInfo,
    ) {
        let Some(r) = target_rect else {
            self.hide();
            return;
        };
        let was_visible = self.visible;
        let rect_changed = !was_visible || self.rect != r;
        let ap_changed = !was_visible || self.last_ap != *autoplay;

        let rw = (r.right - r.left).max(400);
        let rh = (r.bottom - r.top).max(300);
        if rw != self.canvas.w || rh != self.canvas.h {
            if let Ok(new_c) = Canvas::new(rw, rh) {
                self.canvas = new_c;
            }
        }
        self.rect = r;
        self.last_ap = autoplay.clone();
        self.visible = true;

        render_hud(&mut self.canvas, state, plan, prefight, status_line, autoplay, false);

        let pt_dst = Point { x: self.rect.left, y: self.rect.top };
        let sz = Size { cx: self.canvas.w, cy: self.canvas.h };
        let pt_src = Point { x: 0, y: 0 };
        let bf = BlendFunction {
            blend_op: AC_SRC_OVER,
            blend_flags: 0,
            source_constant_alpha: 255,
            alpha_format: AC_SRC_ALPHA,
        };
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            UpdateLayeredWindow(
                self.hwnd,
                screen_dc,
                &pt_dst,
                &sz,
                self.canvas.hdc,
                &pt_src,
                0,
                &bf,
                ULW_ALPHA,
            );
            ReleaseDC(ptr::null_mut(), screen_dc);
            if rect_changed {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST as *mut c_void,
                    self.rect.left,
                    self.rect.top,
                    self.canvas.w,
                    self.canvas.h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }

        let (cx, cy, cw, ch) = hud_ctrl_strip_rect(self.canvas.w);
        let new_ctrl_rect = Rect {
            left: self.rect.left + cx,
            top: self.rect.top + cy,
            right: self.rect.left + cx + cw,
            bottom: self.rect.top + cy + ch,
        };
        let ctrl_rect_changed = !was_visible || self.ctrl_rect != new_ctrl_rect;
        self.ctrl_rect = new_ctrl_rect;
        if ctrl_rect_changed || ap_changed {
            self.present_ctrl_strip(ctrl_rect_changed);
        }
        self.pump_messages();
    }
}

impl Drop for LiveOverlay {
    fn drop(&mut self) {
        if !self.ctrl_hwnd.is_null() {
            unsafe {
                SetWindowLongPtrW(self.ctrl_hwnd, GWLP_USERDATA, 0);
                DestroyWindow(self.ctrl_hwnd);
            }
        }
        if !self.ctrl_state.is_null() {
            unsafe {
                drop(Box::from_raw(self.ctrl_state));
            }
            self.ctrl_state = ptr::null_mut();
        }
        if !self.hwnd.is_null() {
            unsafe { DestroyWindow(self.hwnd) };
        }
    }
}
