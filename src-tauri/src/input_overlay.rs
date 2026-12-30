use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use tauri::{AppHandle, Manager};

use crate::monitor::MonitorInfo;
use crate::settings::{self, InputOverlayPosition};
use crate::state::AppState;

pub const BASE_WIDTH: i32 = 309;
pub const BASE_HEIGHT: i32 = 166;
pub const BASE_MARGIN: i32 = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputOverlayConfig {
    pub enabled: bool,
    pub position: InputOverlayPosition,
    pub scale_pct: u32,
    pub opacity_pct: u32,
    pub target_output_idx: u32,
}

impl Default for InputOverlayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            position: InputOverlayPosition::BottomLeft,
            scale_pct: settings::INPUT_OVERLAY_SCALE_DEFAULT_PCT,
            opacity_pct: settings::INPUT_OVERLAY_OPACITY_DEFAULT_PCT,
            target_output_idx: 0,
        }
    }
}

/// Computes DPI- and user-scale-aware overlay dimensions `(width, height, margin, total_scale)`.
pub fn compute_input_overlay_dimensions(dpi: i32, scale_pct: u32) -> (i32, i32, i32, f32) {
    let dpi_scale = (dpi.max(96) as f32 / 96.0).clamp(1.0, 2.5);
    let user_scale = settings::sanitize_input_overlay_scale(scale_pct) as f32 / 100.0;
    let total_scale = dpi_scale * user_scale;
    let width = (BASE_WIDTH as f32 * total_scale).round().max(140.0) as i32;
    let height = (BASE_HEIGHT as f32 * total_scale).round().max(80.0) as i32;
    let margin = (BASE_MARGIN as f32 * dpi_scale).round().max(10.0) as i32;
    (width, height, margin, total_scale)
}

/// Computes the top-left virtual-screen origin for the requested corner, clamped inside `mon`.
pub fn compute_input_overlay_origin(
    mon: &MonitorInfo,
    width: i32,
    height: i32,
    position: InputOverlayPosition,
    margin: i32,
) -> (i32, i32) {
    let raw_x = match position {
        InputOverlayPosition::TopLeft | InputOverlayPosition::BottomLeft => mon.left + margin,
        InputOverlayPosition::TopRight | InputOverlayPosition::BottomRight => {
            mon.right - width - margin
        }
    };
    let raw_y = match position {
        InputOverlayPosition::TopLeft | InputOverlayPosition::TopRight => mon.top + margin,
        InputOverlayPosition::BottomLeft | InputOverlayPosition::BottomRight => {
            mon.bottom - height - margin
        }
    };
    let max_x = (mon.right - width - margin).max(mon.left);
    let min_x = (mon.left + margin).min(max_x);
    let max_y = (mon.bottom - height - margin).max(mon.top);
    let min_y = (mon.top + margin).min(max_y);
    (raw_x.clamp(min_x, max_x), raw_y.clamp(min_y, max_y))
}

#[derive(Debug, Clone, Copy)]
pub struct KeyLayout {
    pub bit: u32,
    pub vk: i32,
    pub label: &'static str,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub small_font: bool,
}

// Logical coordinates inside 309x166 card:
// Left keyboard block: x=10..203 (w=193), y=10..156 (h=146).
// Gap: 12 px.
// Right mouse block: x=215..299 (w=84), y=10..156 (h=146).
pub const KEY_LAYOUT: &[KeyLayout] = &[
    // Row 0: Esc, 1..5
    KeyLayout { bit: 0,  vk: 0x1B, label: "Esc",   x: 10.0,  y: 10.0,  w: 43.0,  h: 26.0, small_font: true },
    KeyLayout { bit: 1,  vk: 0x31, label: "1",     x: 57.0,  y: 10.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 2,  vk: 0x32, label: "2",     x: 87.0,  y: 10.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 3,  vk: 0x33, label: "3",     x: 117.0, y: 10.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 4,  vk: 0x34, label: "4",     x: 147.0, y: 10.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 5,  vk: 0x35, label: "5",     x: 177.0, y: 10.0,  w: 26.0,  h: 26.0, small_font: false },
    // Row 1: Tab, Q..T
    KeyLayout { bit: 6,  vk: 0x09, label: "Tab",   x: 10.0,  y: 40.0,  w: 43.0,  h: 26.0, small_font: true },
    KeyLayout { bit: 7,  vk: 0x51, label: "Q",     x: 57.0,  y: 40.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 8,  vk: 0x57, label: "W",     x: 87.0,  y: 40.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 9,  vk: 0x45, label: "E",     x: 117.0, y: 40.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 10, vk: 0x52, label: "R",     x: 147.0, y: 40.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 11, vk: 0x54, label: "T",     x: 177.0, y: 40.0,  w: 26.0,  h: 26.0, small_font: false },
    // Row 2: Shift, A..G
    KeyLayout { bit: 12, vk: 0x10, label: "Shift", x: 10.0,  y: 70.0,  w: 43.0,  h: 26.0, small_font: true },
    KeyLayout { bit: 13, vk: 0x41, label: "A",     x: 57.0,  y: 70.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 14, vk: 0x53, label: "S",     x: 87.0,  y: 70.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 15, vk: 0x44, label: "D",     x: 117.0, y: 70.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 16, vk: 0x46, label: "F",     x: 147.0, y: 70.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 17, vk: 0x47, label: "G",     x: 177.0, y: 70.0,  w: 26.0,  h: 26.0, small_font: false },
    // Row 3: Ctrl, Z..B
    KeyLayout { bit: 18, vk: 0x11, label: "Ctrl",  x: 10.0,  y: 100.0, w: 43.0,  h: 26.0, small_font: true },
    KeyLayout { bit: 19, vk: 0x5A, label: "Z",     x: 57.0,  y: 100.0, w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 20, vk: 0x58, label: "X",     x: 87.0,  y: 100.0, w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 21, vk: 0x43, label: "C",     x: 117.0, y: 100.0, w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 22, vk: 0x56, label: "V",     x: 147.0, y: 100.0, w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 23, vk: 0x42, label: "B",     x: 177.0, y: 100.0, w: 26.0,  h: 26.0, small_font: false },
    // Row 4: Alt, Space
    KeyLayout { bit: 24, vk: 0x12, label: "Alt",   x: 10.0,  y: 130.0, w: 43.0,  h: 26.0, small_font: true },
    KeyLayout { bit: 25, vk: 0x20, label: "Space", x: 57.0,  y: 130.0, w: 146.0, h: 26.0, small_font: true },
];

pub const BIT_MOUSE_LMB: u32 = 26;
pub const BIT_MOUSE_RMB: u32 = 27;
pub const BIT_MOUSE_MMB: u32 = 28;
pub const BIT_MOUSE_MB4: u32 = 29;
pub const BIT_MOUSE_MB5: u32 = 30;

struct SharedOverlayState {
    stop: Arc<AtomicBool>,
    config_gen: Arc<AtomicU64>,
    config: Arc<Mutex<InputOverlayConfig>>,
    thread: Option<JoinHandle<()>>,
}

pub struct InputOverlayManager {
    inner: Mutex<SharedOverlayState>,
}

impl Default for InputOverlayManager {
    fn default() -> Self {
        Self {
            inner: Mutex::new(SharedOverlayState {
                stop: Arc::new(AtomicBool::new(false)),
                config_gen: Arc::new(AtomicU64::new(1)),
                config: Arc::new(Mutex::new(InputOverlayConfig::default())),
                thread: None,
            }),
        }
    }
}

impl InputOverlayManager {
    pub fn sync(&self, next: InputOverlayConfig) {
        let mut handle_to_join: Option<JoinHandle<()>> = None;
        if let Ok(mut guard) = self.inner.lock() {
            if let Ok(mut cfg) = guard.config.lock() {
                *cfg = next.clone();
            }
            guard.config_gen.fetch_add(1, Ordering::Release);

            if !next.enabled {
                guard.stop.store(true, Ordering::Release);
                handle_to_join = guard.thread.take();
            } else {
                // Reap finished thread if any before spawning.
                if guard
                    .thread
                    .as_ref()
                    .is_some_and(|handle| handle.is_finished())
                {
                    let finished = guard.thread.take();
                    if let Some(h) = finished {
                        let _ = h.join();
                    }
                }
                if guard.thread.is_none() {
                    guard.stop.store(false, Ordering::Release);
                    #[cfg(target_os = "windows")]
                    {
                        let stop = Arc::clone(&guard.stop);
                        let config_gen = Arc::clone(&guard.config_gen);
                        let config = Arc::clone(&guard.config);
                        guard.thread = win32_impl::spawn_input_overlay_thread(
                            stop,
                            config_gen,
                            config,
                        );
                    }
                }
            }
        }
        if let Some(handle) = handle_to_join {
            let _ = handle.join();
        }
    }

    pub fn shutdown(&self) {
        let handle = if let Ok(mut guard) = self.inner.lock() {
            guard.stop.store(true, Ordering::Release);
            guard.thread.take()
        } else {
            None
        };
        if let Some(h) = handle {
            let _ = h.join();
        }
    }
}

pub fn sync_from_settings(app: &AppHandle) {
    let Some(manager) = app.try_state::<InputOverlayManager>() else {
        return;
    };
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let prefs = state.current_settings();
    let cfg = InputOverlayConfig {
        enabled: prefs.input_overlay_enabled,
        position: prefs.input_overlay_position,
        scale_pct: prefs.input_overlay_scale,
        opacity_pct: prefs.input_overlay_opacity,
        target_output_idx: state.active_output_idx(),
    };
    manager.sync(cfg);
}

#[cfg(target_os = "windows")]
mod win32_impl {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
        MonitorFromPoint, SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER,
        ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
        CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER,
        DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_BOLD, FW_SEMIBOLD, HBITMAP, HDC,
        HFONT, HGDIOBJ, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
        RegisterClassW, ShowWindow, TranslateMessage, UpdateLayeredWindow, MSG, PM_REMOVE,
        SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    use super::{
        compute_input_overlay_dimensions, compute_input_overlay_origin, InputOverlayConfig,
        BIT_MOUSE_LMB, BIT_MOUSE_MB4, BIT_MOUSE_MB5, BIT_MOUSE_MMB, BIT_MOUSE_RMB, KEY_LAYOUT,
    };
    use crate::monitor::{self, MonitorInfo};

    const CLASS_NAME: &str = "ClipperInputOverlay";
    const POLL_INTERVAL: Duration = Duration::from_millis(16);

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[inline]
    fn clamp01(v: f32) -> f32 {
        v.clamp(0.0, 1.0)
    }

    #[inline]
    fn sd_rounded_box(px: f32, py: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
        let qx = px.abs() - half_w + radius;
        let qy = py.abs() - half_h + radius;
        let ox = qx.max(0.0);
        let oy = qy.max(0.0);
        (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - radius
    }

    /// Blends premultiplied `(r, g, b, a)` in `0..=255` over `dst` (`0xAARRGGBB` premultiplied).
    #[inline]
    fn blend_over(dst: u32, sr: f32, sg: f32, sb: f32, sa: f32) -> u32 {
        let alpha = clamp01(sa);
        if alpha <= 0.001 {
            return dst;
        }
        let da = ((dst >> 24) & 0xFF) as f32 / 255.0;
        let dr = ((dst >> 16) & 0xFF) as f32;
        let dg = ((dst >> 8) & 0xFF) as f32;
        let db = (dst & 0xFF) as f32;

        let out_a = (alpha + da * (1.0 - alpha)).clamp(0.0, 1.0);
        let out_r = (sr * alpha + dr * (1.0 - alpha)).round().clamp(0.0, 255.0) as u32;
        let out_g = (sg * alpha + dg * (1.0 - alpha)).round().clamp(0.0, 255.0) as u32;
        let out_b = (sb * alpha + db * (1.0 - alpha)).round().clamp(0.0, 255.0) as u32;
        let out_a_u32 = (out_a * 255.0).round().clamp(0.0, 255.0) as u32;
        (out_a_u32 << 24) | (out_r << 16) | (out_g << 8) | out_b
    }

    struct RoundRectStyle {
        fill_rgb: (f32, f32, f32),
        fill_a: f32,
        border_rgb: (f32, f32, f32),
        border_a: f32,
        border_w: f32,
    }

    fn fill_rounded_rect(
        pixels: &mut [u32],
        canvas_size: (i32, i32),
        rect: (f32, f32, f32, f32),
        radius: f32,
        style: RoundRectStyle,
    ) {
        let (canvas_w, canvas_h) = canvas_size;
        let (x, y, w, h) = rect;
        let min_x = (x - 2.0).floor().max(0.0) as i32;
        let max_x = (x + w + 2.0).ceil().min(canvas_w as f32) as i32;
        let min_y = (y - 2.0).floor().max(0.0) as i32;
        let max_y = (y + h + 2.0).ceil().min(canvas_h as f32) as i32;
        let half_w = w * 0.5;
        let half_h = h * 0.5;
        let cx = x + half_w;
        let cy = y + half_h;
        let r = radius.min(half_w).min(half_h);

        for py in min_y..max_y {
            for px in min_x..max_x {
                let d = sd_rounded_box(px as f32 + 0.5 - cx, py as f32 + 0.5 - cy, half_w, half_h, r);
                let fill_cov = clamp01(0.5 - d);
                if fill_cov <= 0.001 {
                    continue;
                }
                let idx = (py * canvas_w + px) as usize;
                let mut cur = blend_over(
                    pixels[idx],
                    style.fill_rgb.0,
                    style.fill_rgb.1,
                    style.fill_rgb.2,
                    style.fill_a * fill_cov,
                );
                if style.border_a > 0.001 && style.border_w > 0.0 {
                    let inner_cov = clamp01(0.5 - (d + style.border_w));
                    let ring = (fill_cov - inner_cov).max(0.0);
                    if ring > 0.001 {
                        cur = blend_over(
                            cur,
                            style.border_rgb.0,
                            style.border_rgb.1,
                            style.border_rgb.2,
                            style.border_a * ring,
                        );
                    }
                }
                pixels[idx] = cur;
            }
        }
    }

    /// Reads currently held keys/mouse buttons via read-only `GetAsyncKeyState` (zero hooks).
    unsafe fn poll_input_mask() -> u64 {
        let mut mask: u64 = 0;
        for key in KEY_LAYOUT {
            if GetAsyncKeyState(key.vk) < 0 {
                mask |= 1u64 << key.bit;
            }
        }
        if GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 {
            mask |= 1u64 << BIT_MOUSE_LMB;
        }
        if GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0 {
            mask |= 1u64 << BIT_MOUSE_RMB;
        }
        if GetAsyncKeyState(VK_MBUTTON.0 as i32) < 0 {
            mask |= 1u64 << BIT_MOUSE_MMB;
        }
        if GetAsyncKeyState(VK_XBUTTON1.0 as i32) < 0 {
            mask |= 1u64 << BIT_MOUSE_MB4;
        }
        if GetAsyncKeyState(VK_XBUTTON2.0 as i32) < 0 {
            mask |= 1u64 << BIT_MOUSE_MB5;
        }
        mask
    }

    unsafe fn monitor_dpi(mon: Option<&MonitorInfo>) -> i32 {
        let pt = match mon {
            Some(m) => POINT {
                x: (m.left + m.right) / 2,
                y: (m.top + m.bottom) / 2,
            },
            None => POINT { x: 0, y: 0 },
        };
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut dpi_x: u32 = 96;
        let mut dpi_y: u32 = 96;
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() {
            (dpi_x as i32).max(96)
        } else {
            96
        }
    }

    struct DibSurface {
        hdc: HDC,
        hbmp: HBITMAP,
        old_bmp: HGDIOBJ,
        bits: *mut u32,
        width: i32,
        height: i32,
    }

    impl DibSurface {
        unsafe fn new(width: i32, height: i32) -> Option<Self> {
            let hdc = CreateCompatibleDC(None);
            if hdc.0.is_null() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut ptr: *mut c_void = core::ptr::null_mut();
            let Ok(hbmp) = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut ptr, None, 0)
            else {
                let _ = DeleteDC(hdc);
                return None;
            };
            if ptr.is_null() {
                let _ = DeleteObject(hbmp.into());
                let _ = DeleteDC(hdc);
                return None;
            }
            let old_bmp = SelectObject(hdc, hbmp.into());
            Some(Self {
                hdc,
                hbmp,
                old_bmp,
                bits: ptr.cast::<u32>(),
                width,
                height,
            })
        }

        unsafe fn pixels_mut(&mut self) -> &mut [u32] {
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize)
        }
    }

    impl Drop for DibSurface {
        fn drop(&mut self) {
            unsafe {
                let _ = SelectObject(self.hdc, self.old_bmp);
                let _ = DeleteObject(self.hbmp.into());
                let _ = DeleteDC(self.hdc);
            }
        }
    }

    unsafe fn draw_label_with_mask(
        canvas: &mut [u32],
        mask: &mut DibSurface,
        rect: RECT,
        label: &str,
        font: HFONT,
        rgb: (f32, f32, f32),
    ) {
        let canvas_w = mask.width;
        let canvas_h = mask.height;
        let min_x = rect.left.max(0);
        let max_x = rect.right.min(canvas_w);
        let min_y = rect.top.max(0);
        let max_y = rect.bottom.min(canvas_h);
        if min_x >= max_x || min_y >= max_y {
            return;
        }
        let mask_px = mask.pixels_mut();
        for py in min_y..max_y {
            let row = (py * canvas_w) as usize;
            for px in min_x..max_x {
                mask_px[row + px as usize] = 0;
            }
        }

        let old_font = SelectObject(mask.hdc, font.into());
        let _ = SetBkMode(mask.hdc, TRANSPARENT);
        let _ = SetTextColor(mask.hdc, COLORREF(0x00FF_FFFF));
        let mut wide = to_wide_null(label);
        wide.pop();
        let mut draw_rect = rect;
        let _ = DrawTextW(
            mask.hdc,
            &mut wide,
            &mut draw_rect,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        let _ = SelectObject(mask.hdc, old_font);

        // Composite anti-aliased glyph coverage straight onto premultiplied ARGB canvas.
        let mask_px = mask.pixels_mut();
        for py in min_y..max_y {
            let row = (py * canvas_w) as usize;
            for px in min_x..max_x {
                let idx = row + px as usize;
                let sample = mask_px[idx];
                let r = (sample >> 16) & 0xFF;
                let g = (sample >> 8) & 0xFF;
                let b = sample & 0xFF;
                let cov = ((r + g + b) as f32) / (3.0 * 255.0);
                if cov > 0.004 {
                    canvas[idx] = blend_over(canvas[idx], rgb.0, rgb.1, rgb.2, cov);
                }
            }
        }
    }

    unsafe fn render_frame(
        canvas: &mut DibSurface,
        mask: &mut DibSurface,
        scale: f32,
        mask_bits: u64,
        font_normal: HFONT,
        font_small: HFONT,
        font_micro: HFONT,
    ) {
        let w = canvas.width;
        let h = canvas.height;
        let sz = (w, h);
        let pixels = canvas.pixels_mut();
        pixels.fill(0);

        // Outer dark translucent card with subtle warm-slate rim.
        fill_rounded_rect(
            pixels,
            sz,
            (0.0, 0.0, w as f32, h as f32),
            12.0 * scale,
            RoundRectStyle {
                fill_rgb: (15.0, 14.0, 17.0),
                fill_a: 0.82,
                border_rgb: (255.0, 255.0, 255.0),
                border_a: 0.12,
                border_w: (1.2 * scale).max(1.0),
            },
        );

        let amber = (245.0, 166.0, 35.0);
        let amber_border = (255.0, 206.0, 118.0);
        let key_fill = (32.0, 30.0, 36.0);
        let key_border = (255.0, 255.0, 255.0);
        let active_text = (20.0, 16.0, 8.0);
        let inactive_text = (232.0, 228.0, 224.0);
        let muted_text = (168.0, 160.0, 152.0);
        let border_w = (1.0 * scale).max(0.8);

        let btn_style = |pressed: bool, idle_fill: (f32, f32, f32), idle_a: f32| {
            if pressed {
                RoundRectStyle {
                    fill_rgb: amber,
                    fill_a: 0.98,
                    border_rgb: amber_border,
                    border_a: 0.95,
                    border_w,
                }
            } else {
                RoundRectStyle {
                    fill_rgb: idle_fill,
                    fill_a: idle_a,
                    border_rgb: key_border,
                    border_a: 0.11,
                    border_w,
                }
            }
        };

        // Render keyboard caps.
        for key in KEY_LAYOUT {
            let pressed = (mask_bits & (1u64 << key.bit)) != 0;
            fill_rounded_rect(
                pixels,
                sz,
                (key.x * scale, key.y * scale, key.w * scale, key.h * scale),
                5.5 * scale,
                btn_style(pressed, key_fill, 0.88),
            );
        }

        // Mouse silhouette geometry inside x=215..299, y=10..156.
        let mb5_pressed = (mask_bits & (1u64 << BIT_MOUSE_MB5)) != 0;
        let mb4_pressed = (mask_bits & (1u64 << BIT_MOUSE_MB4)) != 0;
        let lmb_pressed = (mask_bits & (1u64 << BIT_MOUSE_LMB)) != 0;
        let rmb_pressed = (mask_bits & (1u64 << BIT_MOUSE_RMB)) != 0;
        let mmb_pressed = (mask_bits & (1u64 << BIT_MOUSE_MMB)) != 0;

        // Side buttons (MB5 top, MB4 bottom)
        fill_rounded_rect(
            pixels,
            sz,
            (215.0 * scale, 52.0 * scale, 13.0 * scale, 25.0 * scale),
            4.5 * scale,
            btn_style(mb5_pressed, key_fill, 0.88),
        );
        fill_rounded_rect(
            pixels,
            sz,
            (215.0 * scale, 81.0 * scale, 13.0 * scale, 25.0 * scale),
            4.5 * scale,
            btn_style(mb4_pressed, key_fill, 0.88),
        );

        // Mouse lower palm body
        let mx = 231.0;
        let my = 21.0;
        let mw = 68.0;
        let mh = 124.0;
        fill_rounded_rect(
            pixels,
            sz,
            (mx * scale, my * scale, mw * scale, mh * scale),
            28.0 * scale,
            RoundRectStyle {
                fill_rgb: (26.0, 24.0, 30.0),
                fill_a: 0.90,
                border_rgb: key_border,
                border_a: 0.13,
                border_w,
            },
        );

        // LMB and RMB upper button caps
        fill_rounded_rect(
            pixels,
            sz,
            ((mx + 2.0) * scale, (my + 2.0) * scale, 30.5 * scale, 52.0 * scale),
            18.0 * scale,
            btn_style(lmb_pressed, (40.0, 38.0, 46.0), 0.92),
        );
        fill_rounded_rect(
            pixels,
            sz,
            ((mx + 35.5) * scale, (my + 2.0) * scale, 30.5 * scale, 52.0 * scale),
            18.0 * scale,
            btn_style(rmb_pressed, (40.0, 38.0, 46.0), 0.92),
        );

        // Scroll wheel (MMB) pill
        fill_rounded_rect(
            pixels,
            sz,
            ((mx + 29.0) * scale, (my + 16.0) * scale, 10.0 * scale, 25.0 * scale),
            5.0 * scale,
            RoundRectStyle {
                fill_rgb: if mmb_pressed { amber } else { (18.0, 17.0, 21.0) },
                fill_a: 0.98,
                border_rgb: if mmb_pressed { amber_border } else { key_border },
                border_a: if mmb_pressed { 0.95 } else { 0.25 },
                border_w,
            },
        );

        // Subtle amber dot accent at bottom palm center.
        fill_rounded_rect(
            pixels,
            sz,
            ((mx + 31.0) * scale, (my + 90.0) * scale, 6.0 * scale, 6.0 * scale),
            3.0 * scale,
            RoundRectStyle {
                fill_rgb: amber,
                fill_a: 0.65,
                border_rgb: amber,
                border_a: 0.0,
                border_w: 0.0,
            },
        );

        // Composite crisp keycap text labels via separate anti-aliased luminance mask.
        for key in KEY_LAYOUT {
            let pressed = (mask_bits & (1u64 << key.bit)) != 0;
            let font = if key.small_font { font_small } else { font_normal };
            let color = if pressed { active_text } else { inactive_text };
            let rect = RECT {
                left: (key.x * scale).round() as i32,
                top: (key.y * scale).round() as i32,
                right: ((key.x + key.w) * scale).round() as i32,
                bottom: ((key.y + key.h) * scale).round() as i32,
            };
            draw_label_with_mask(pixels, mask, rect, key.label, font, color);
        }

        // Mouse labels ("L", "R", "5", "4")
        let lmb_rect = RECT {
            left: ((mx + 2.0) * scale).round() as i32,
            top: ((my + 26.0) * scale).round() as i32,
            right: ((mx + 29.0) * scale).round() as i32,
            bottom: ((my + 50.0) * scale).round() as i32,
        };
        draw_label_with_mask(
            pixels,
            mask,
            lmb_rect,
            "L",
            font_small,
            if lmb_pressed { active_text } else { muted_text },
        );

        let rmb_rect = RECT {
            left: ((mx + 39.0) * scale).round() as i32,
            top: ((my + 26.0) * scale).round() as i32,
            right: ((mx + 66.0) * scale).round() as i32,
            bottom: ((my + 50.0) * scale).round() as i32,
        };
        draw_label_with_mask(
            pixels,
            mask,
            rmb_rect,
            "R",
            font_small,
            if rmb_pressed { active_text } else { muted_text },
        );

        let mb5_rect = RECT {
            left: (215.0 * scale).round() as i32,
            top: (52.0 * scale).round() as i32,
            right: (228.0 * scale).round() as i32,
            bottom: (77.0 * scale).round() as i32,
        };
        draw_label_with_mask(
            pixels,
            mask,
            mb5_rect,
            "5",
            font_micro,
            if mb5_pressed { active_text } else { muted_text },
        );

        let mb4_rect = RECT {
            left: (215.0 * scale).round() as i32,
            top: (81.0 * scale).round() as i32,
            right: (228.0 * scale).round() as i32,
            bottom: (106.0 * scale).round() as i32,
        };
        draw_label_with_mask(
            pixels,
            mask,
            mb4_rect,
            "4",
            font_micro,
            if mb4_pressed { active_text } else { muted_text },
        );
    }

    unsafe fn make_font(px_height: i32, bold: bool) -> HFONT {
        let name = to_wide_null("Segoe UI");
        CreateFontW(
            -px_height.max(8),
            0,
            0,
            0,
            if bold { FW_BOLD.0 } else { FW_SEMIBOLD.0 } as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            PCWSTR(name.as_ptr()),
        )
    }

    pub fn spawn_input_overlay_thread(
        stop: Arc<AtomicBool>,
        config_gen: Arc<AtomicU64>,
        config: Arc<Mutex<InputOverlayConfig>>,
    ) -> Option<JoinHandle<()>> {
        thread::Builder::new()
            .name("clipper-input-overlay".to_string())
            .spawn(move || unsafe {
                let class_w = to_wide_null(CLASS_NAME);
                let hinstance: HINSTANCE = GetModuleHandleW(None)
                    .map(Into::into)
                    .unwrap_or_default();
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wnd_proc),
                    hInstance: hinstance,
                    lpszClassName: PCWSTR(class_w.as_ptr()),
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);

                // Deliberately NO WDA_EXCLUDEFROMCAPTURE so WGC records the overlay at zero extra GPU cost.
                let ex_style = WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW;

                let Ok(hwnd) = CreateWindowExW(
                    ex_style,
                    PCWSTR(class_w.as_ptr()),
                    PCWSTR(to_wide_null("ClipperInputOverlay").as_ptr()),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    Some(hinstance),
                    None,
                ) else {
                    return;
                };

                let mut last_gen: u64 = 0;
                let mut last_mask: u64 = u64::MAX;
                let mut cur_w = 0i32;
                let mut cur_h = 0i32;
                let mut cur_x = 0i32;
                let mut cur_y = 0i32;
                let mut cur_scale = 1.0f32;
                let mut cur_alpha: u8 = 217;
                let mut canvas: Option<DibSurface> = None;
                let mut mask_surface: Option<DibSurface> = None;
                let mut font_normal = HFONT::default();
                let mut font_small = HFONT::default();
                let mut font_micro = HFONT::default();
                let mut shown = false;
                let mut msg = MSG::default();

                while !stop.load(Ordering::Acquire) {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }

                    let gen = config_gen.load(Ordering::Acquire);
                    let mask_bits = poll_input_mask();
                    let cfg_changed = gen != last_gen;
                    let keys_changed = mask_bits != last_mask;

                    if !cfg_changed && !keys_changed {
                        thread::sleep(POLL_INTERVAL);
                        continue;
                    }

                    let mut need_redraw = keys_changed;
                    if cfg_changed {
                        last_gen = gen;
                        let snap = config.lock().map(|g| g.clone()).unwrap_or_default();
                        if !snap.enabled {
                            break;
                        }
                        let monitors = monitor::list_monitors();
                        let mon = monitors
                            .iter()
                            .find(|m| m.output_idx == snap.target_output_idx)
                            .or_else(|| monitors.iter().find(|m| m.is_primary))
                            .or_else(|| monitors.first());
                        let dpi = monitor_dpi(mon);
                        let (mut w, mut h, margin, mut scale) =
                            compute_input_overlay_dimensions(dpi, snap.scale_pct);
                        if let Some(m) = mon {
                            let max_w = (m.right - m.left - margin * 2).max(140);
                            let max_h = (m.bottom - m.top - margin * 2).max(80);
                            if w > max_w || h > max_h {
                                let fit = (max_w as f32 / w as f32)
                                    .min(max_h as f32 / h as f32)
                                    .clamp(0.4, 1.0);
                                w = (w as f32 * fit).round() as i32;
                                h = (h as f32 * fit).round() as i32;
                                scale *= fit;
                            }
                        }
                        let (x, y) = if let Some(m) = mon {
                            compute_input_overlay_origin(m, w, h, snap.position, margin)
                        } else {
                            (margin, margin)
                        };
                        cur_x = x;
                        cur_y = y;
                        cur_alpha = ((snap.opacity_pct.clamp(40, 100) as f32 / 100.0) * 255.0)
                            .round() as u8;

                        if w != cur_w || h != cur_h || canvas.is_none() || mask_surface.is_none() {
                            canvas = DibSurface::new(w, h);
                            mask_surface = DibSurface::new(w, h);
                            if !font_normal.0.is_null() {
                                let _ = DeleteObject(font_normal.into());
                            }
                            if !font_small.0.is_null() {
                                let _ = DeleteObject(font_small.into());
                            }
                            if !font_micro.0.is_null() {
                                let _ = DeleteObject(font_micro.into());
                            }
                            font_normal = make_font((12.0 * scale).round() as i32, true);
                            font_small = make_font((9.5 * scale).round() as i32, false);
                            font_micro = make_font((8.5 * scale).round() as i32, false);
                            cur_w = w;
                            cur_h = h;
                            cur_scale = scale;
                        }
                        need_redraw = true;
                    }

                    if let (Some(c), Some(m)) = (canvas.as_mut(), mask_surface.as_mut()) {
                        if need_redraw {
                            render_frame(
                                c,
                                m,
                                cur_scale,
                                mask_bits,
                                font_normal,
                                font_small,
                                font_micro,
                            );
                        }
                        if !shown {
                            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                            shown = true;
                        }
                        let dst_pt = POINT { x: cur_x, y: cur_y };
                        let src_pt = POINT { x: 0, y: 0 };
                        let size = SIZE {
                            cx: cur_w,
                            cy: cur_h,
                        };
                        let blend = BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            BlendFlags: 0,
                            SourceConstantAlpha: cur_alpha,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                        };
                        let _ = UpdateLayeredWindow(
                            hwnd,
                            None,
                            Some(&dst_pt),
                            Some(&size),
                            Some(c.hdc),
                            Some(&src_pt),
                            COLORREF(0),
                            Some(&blend),
                            ULW_ALPHA,
                        );
                    }

                    last_mask = mask_bits;
                    thread::sleep(POLL_INTERVAL);
                }

                drop(canvas);
                drop(mask_surface);
                if !font_normal.0.is_null() {
                    let _ = DeleteObject(font_normal.into());
                }
                if !font_small.0.is_null() {
                    let _ = DeleteObject(font_small.into());
                }
                if !font_micro.0.is_null() {
                    let _ = DeleteObject(font_micro.into());
                }
                let _ = DestroyWindow(hwnd);
            })
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_monitor() -> MonitorInfo {
        MonitorInfo {
            output_idx: 0,
            device_name: "\\\\.\\DISPLAY1".to_string(),
            display_name: "Display 1".to_string(),
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            is_primary: true,
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    }

    #[test]
    fn computes_all_four_corner_origins_clamped_inside_monitor() {
        let mon = sample_monitor();
        let (w, h, m, _) = compute_input_overlay_dimensions(96, 100);
        assert_eq!((w, h, m), (BASE_WIDTH, BASE_HEIGHT, BASE_MARGIN));

        assert_eq!(
            compute_input_overlay_origin(&mon, w, h, InputOverlayPosition::TopLeft, m),
            (m, m)
        );
        assert_eq!(
            compute_input_overlay_origin(&mon, w, h, InputOverlayPosition::TopRight, m),
            (1920 - w - m, m)
        );
        assert_eq!(
            compute_input_overlay_origin(&mon, w, h, InputOverlayPosition::BottomLeft, m),
            (m, 1080 - h - m)
        );
        assert_eq!(
            compute_input_overlay_origin(&mon, w, h, InputOverlayPosition::BottomRight, m),
            (1920 - w - m, 1080 - h - m)
        );

        let (sw, sh, sm, scale) = compute_input_overlay_dimensions(120, 120);
        assert!(scale > 1.4 && scale < 1.6);
        assert!(sw > w && sh > h && sm >= m);
    }

    #[test]
    fn key_layout_fits_inside_base_canvas_with_unique_bits() {
        let mut seen = 0u64;
        for key in KEY_LAYOUT {
            assert!(key.x >= 0.0 && key.y >= 0.0);
            assert!(key.x + key.w <= BASE_WIDTH as f32);
            assert!(key.y + key.h <= BASE_HEIGHT as f32);
            let flag = 1u64 << key.bit;
            assert_eq!(seen & flag, 0, "duplicate bit for {}", key.label);
            seen |= flag;
        }
        assert_eq!(KEY_LAYOUT.len(), 26);
        for bit in [BIT_MOUSE_LMB, BIT_MOUSE_RMB, BIT_MOUSE_MMB, BIT_MOUSE_MB4, BIT_MOUSE_MB5] {
            let flag = 1u64 << bit;
            assert_eq!(seen & flag, 0);
            seen |= flag;
        }
    }
}
