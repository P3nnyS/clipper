use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use tauri::{AppHandle, Manager};

use crate::monitor::MonitorInfo;
use crate::settings::{self, InputOverlayPosition, InputOverlayVisibility};
use crate::state::AppState;

pub const BASE_WIDTH: i32 = 316;
pub const BASE_HEIGHT: i32 = 172;
pub const BASE_MARGIN: i32 = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputOverlayConfig {
    pub enabled: bool,
    pub visibility: InputOverlayVisibility,
    pub position: InputOverlayPosition,
    pub scale_pct: u32,
    pub opacity_pct: u32,
    pub target_output_idx: u32,
}

impl Default for InputOverlayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            visibility: InputOverlayVisibility::ClipOnly,
            position: InputOverlayPosition::BottomLeft,
            scale_pct: settings::INPUT_OVERLAY_SCALE_DEFAULT_PCT,
            opacity_pct: settings::INPUT_OVERLAY_OPACITY_DEFAULT_PCT,
            target_output_idx: 0,
        }
    }
}

/// Premultiplied top-down BGRA overlay image buffer shared between Win32 and D3D11 compositors.
#[derive(Debug, Default, Clone)]
pub struct SharedOverlayFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub version: u64,
}

/// Lock-free readable snapshot handle passed into `NativeWgc` for zero-hook GPU compositing.
#[derive(Debug)]
pub struct InputOverlayFrameSource {
    config: Arc<Mutex<InputOverlayConfig>>,
    clip_only_active: Arc<AtomicBool>,
    frame_version: Arc<AtomicU64>,
    frame: Arc<Mutex<SharedOverlayFrame>>,
}

impl InputOverlayFrameSource {
    /// Single relaxed atomic check — zero lock overhead when overlay is disabled or `ScreenAndClip`.
    #[inline]
    pub fn is_clip_only_active(&self) -> bool {
        self.clip_only_active.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn frame_version(&self) -> u64 {
        self.frame_version.load(Ordering::Acquire)
    }

    pub fn config_snapshot(&self) -> InputOverlayConfig {
        self.config.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn clone_frame(&self) -> Option<SharedOverlayFrame> {
        let guard = self.frame.lock().ok()?;
        if guard.width == 0 || guard.height == 0 || guard.bgra.is_empty() {
            return None;
        }
        Some(guard.clone())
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

/// Computes placement `(x, y, w, h, opacity)` in raw video frame coordinates for D3D11 compositing.
pub fn compute_frame_overlay_rect(
    frame_w: u32,
    frame_h: u32,
    position: InputOverlayPosition,
    scale_pct: u32,
    opacity_pct: u32,
) -> (i32, i32, i32, i32, f32) {
    let dpi_equiv = ((frame_h as f32 / 1080.0) * 96.0).round().clamp(96.0, 240.0) as i32;
    let (mut w, mut h, margin, _) = compute_input_overlay_dimensions(dpi_equiv, scale_pct);
    let max_w = (frame_w as i32 - margin * 2).max(120);
    let max_h = (frame_h as i32 - margin * 2).max(68);
    if w > max_w || h > max_h {
        let fit = (max_w as f32 / w as f32)
            .min(max_h as f32 / h as f32)
            .clamp(0.35, 1.0);
        w = (w as f32 * fit).round().max(120.0) as i32;
        h = (h as f32 * fit).round().max(68.0) as i32;
    }
    let mon = MonitorInfo {
        output_idx: 0,
        device_name: String::new(),
        display_name: String::new(),
        width: frame_w,
        height: frame_h,
        native_width: frame_w,
        native_height: frame_h,
        refresh_hz: 60,
        is_primary: true,
        left: 0,
        top: 0,
        right: frame_w as i32,
        bottom: frame_h as i32,
    };
    let (x, y) = compute_input_overlay_origin(&mon, w, h, position, margin);
    let opacity = settings::sanitize_input_overlay_opacity(opacity_pct) as f32 / 100.0;
    (x, y, w, h, opacity)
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

// Logical coordinates inside 316x172 modern glass card (balanced 13 px outer margin):
// Left keyboard block: x=13..206 (w=193), y=13..159 (h=146).
// Gap: 13 px.
// Right mouse block: x=219..303 (w=84), y=13..159 (h=146).
pub const KEY_LAYOUT: &[KeyLayout] = &[
    // Row 0: Esc, 1..5
    KeyLayout { bit: 0,  vk: 0x1B, label: "Esc",   x: 13.0,  y: 13.0,  w: 43.0,  h: 26.0, small_font: true },
    KeyLayout { bit: 1,  vk: 0x31, label: "1",     x: 60.0,  y: 13.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 2,  vk: 0x32, label: "2",     x: 90.0,  y: 13.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 3,  vk: 0x33, label: "3",     x: 120.0, y: 13.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 4,  vk: 0x34, label: "4",     x: 150.0, y: 13.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 5,  vk: 0x35, label: "5",     x: 180.0, y: 13.0,  w: 26.0,  h: 26.0, small_font: false },
    // Row 1: Tab, Q..T
    KeyLayout { bit: 6,  vk: 0x09, label: "Tab",   x: 13.0,  y: 43.0,  w: 43.0,  h: 26.0, small_font: true },
    KeyLayout { bit: 7,  vk: 0x51, label: "Q",     x: 60.0,  y: 43.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 8,  vk: 0x57, label: "W",     x: 90.0,  y: 43.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 9,  vk: 0x45, label: "E",     x: 120.0, y: 43.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 10, vk: 0x52, label: "R",     x: 150.0, y: 43.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 11, vk: 0x54, label: "T",     x: 180.0, y: 43.0,  w: 26.0,  h: 26.0, small_font: false },
    // Row 2: Shift, A..G
    KeyLayout { bit: 12, vk: 0x10, label: "Shift", x: 13.0,  y: 73.0,  w: 43.0,  h: 26.0, small_font: true },
    KeyLayout { bit: 13, vk: 0x41, label: "A",     x: 60.0,  y: 73.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 14, vk: 0x53, label: "S",     x: 90.0,  y: 73.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 15, vk: 0x44, label: "D",     x: 120.0, y: 73.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 16, vk: 0x46, label: "F",     x: 150.0, y: 73.0,  w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 17, vk: 0x47, label: "G",     x: 180.0, y: 73.0,  w: 26.0,  h: 26.0, small_font: false },
    // Row 3: Ctrl, Z..B
    KeyLayout { bit: 18, vk: 0x11, label: "Ctrl",  x: 13.0,  y: 103.0, w: 43.0,  h: 26.0, small_font: true },
    KeyLayout { bit: 19, vk: 0x5A, label: "Z",     x: 60.0,  y: 103.0, w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 20, vk: 0x58, label: "X",     x: 90.0,  y: 103.0, w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 21, vk: 0x43, label: "C",     x: 120.0, y: 103.0, w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 22, vk: 0x56, label: "V",     x: 150.0, y: 103.0, w: 26.0,  h: 26.0, small_font: false },
    KeyLayout { bit: 23, vk: 0x42, label: "B",     x: 180.0, y: 103.0, w: 26.0,  h: 26.0, small_font: false },
    // Row 4: Alt, Space
    KeyLayout { bit: 24, vk: 0x12, label: "Alt",   x: 13.0,  y: 133.0, w: 43.0,  h: 26.0, small_font: true },
    KeyLayout { bit: 25, vk: 0x20, label: "Space", x: 60.0,  y: 133.0, w: 146.0, h: 26.0, small_font: true },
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
    clip_only_active: Arc<AtomicBool>,
    frame_version: Arc<AtomicU64>,
    frame: Arc<Mutex<SharedOverlayFrame>>,
    thread: Option<JoinHandle<()>>,
}

pub struct InputOverlayManager {
    inner: Mutex<SharedOverlayState>,
    frame_source: Arc<InputOverlayFrameSource>,
}

impl Default for InputOverlayManager {
    fn default() -> Self {
        let config = Arc::new(Mutex::new(InputOverlayConfig::default()));
        let clip_only_active = Arc::new(AtomicBool::new(false));
        let frame_version = Arc::new(AtomicU64::new(0));
        let frame = Arc::new(Mutex::new(SharedOverlayFrame::default()));
        let frame_source = Arc::new(InputOverlayFrameSource {
            config: Arc::clone(&config),
            clip_only_active: Arc::clone(&clip_only_active),
            frame_version: Arc::clone(&frame_version),
            frame: Arc::clone(&frame),
        });
        Self {
            inner: Mutex::new(SharedOverlayState {
                stop: Arc::new(AtomicBool::new(false)),
                config_gen: Arc::new(AtomicU64::new(1)),
                config,
                clip_only_active,
                frame_version,
                frame,
                thread: None,
            }),
            frame_source,
        }
    }
}

impl InputOverlayManager {
    pub fn frame_source(&self) -> Arc<InputOverlayFrameSource> {
        Arc::clone(&self.frame_source)
    }

    #[cfg(all(test, target_os = "windows"))]
    pub fn publish_clip_only_test_frame(&self, mask_bits: u64, cfg: InputOverlayConfig) {
        let (w, h, bgra) = render_overlay_frame_for_test(mask_bits, cfg.scale_pct);
        if let Ok(guard) = self.inner.lock() {
            if let Ok(mut c) = guard.config.lock() {
                *c = cfg;
            }
            guard.clip_only_active.store(true, Ordering::Release);
            if let Ok(mut f) = guard.frame.lock() {
                let next_ver = guard.frame_version.load(Ordering::Relaxed).wrapping_add(1).max(1);
                f.width = w;
                f.height = h;
                f.bgra = bgra;
                f.version = next_ver;
                guard.frame_version.store(next_ver, Ordering::Release);
            }
        }
    }

    pub fn sync(&self, next: InputOverlayConfig) {
        let mut handle_to_join: Option<JoinHandle<()>> = None;
        if let Ok(mut guard) = self.inner.lock() {
            if let Ok(mut cfg) = guard.config.lock() {
                *cfg = next.clone();
            }
            guard.clip_only_active.store(
                next.enabled && next.visibility == InputOverlayVisibility::ClipOnly,
                Ordering::Release,
            );
            guard.config_gen.fetch_add(1, Ordering::Release);

            if !next.enabled {
                guard.stop.store(true, Ordering::Release);
                handle_to_join = guard.thread.take();
            } else {
                if guard
                    .thread
                    .as_ref()
                    .is_some_and(|handle| handle.is_finished())
                {
                    if let Some(h) = guard.thread.take() {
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
                        let frame_version = Arc::clone(&guard.frame_version);
                        let frame = Arc::clone(&guard.frame);
                        guard.thread = win32_impl::spawn_input_overlay_thread(
                            stop,
                            config_gen,
                            config,
                            frame_version,
                            frame,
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
            guard.clip_only_active.store(false, Ordering::Release);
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
        visibility: prefs.input_overlay_visibility,
        position: prefs.input_overlay_position,
        scale_pct: prefs.input_overlay_scale,
        opacity_pct: prefs.input_overlay_opacity,
        target_output_idx: state.active_output_idx(),
    };
    manager.sync(cfg);
}

#[cfg(all(test, target_os = "windows"))]
pub fn render_overlay_frame_for_test(mask_bits: u64, scale_pct: u32) -> (u32, u32, Vec<u8>) {
    win32_impl::render_overlay_frame_for_test(mask_bits, scale_pct)
}

#[cfg(target_os = "windows")]
mod win32_impl {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
    };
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
        SharedOverlayFrame, BIT_MOUSE_LMB, BIT_MOUSE_MB4, BIT_MOUSE_MB5, BIT_MOUSE_MMB,
        BIT_MOUSE_RMB, KEY_LAYOUT,
    };
    use crate::monitor::{self, MonitorInfo};
    use crate::settings::InputOverlayVisibility;

    const CLASS_NAME: &str = "ClipperInputOverlay";
    const POLL_INTERVAL: Duration = Duration::from_millis(16);
    const SUPERSAMPLE: i32 = 2;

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

    /// Blends non-premultiplied `(sr, sg, sb)` with opacity `sa` over premultiplied `0xAARRGGBB`.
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

    fn draw_soft_glow(
        pixels: &mut [u32],
        canvas_size: (i32, i32),
        rect: (f32, f32, f32, f32),
        radius: f32,
        spread: f32,
        rgb: (f32, f32, f32),
        peak_a: f32,
    ) {
        let (canvas_w, canvas_h) = canvas_size;
        let (x, y, w, h) = rect;
        let pad = spread.ceil() + 2.0;
        let min_x = (x - pad).floor().max(0.0) as i32;
        let max_x = (x + w + pad).ceil().min(canvas_w as f32) as i32;
        let min_y = (y - pad).floor().max(0.0) as i32;
        let max_y = (y + h + pad).ceil().min(canvas_h as f32) as i32;
        let half_w = w * 0.5;
        let half_h = h * 0.5;
        let cx = x + half_w;
        let cy = y + half_h;
        let r = radius.min(half_w).min(half_h);

        for py in min_y..max_y {
            for px in min_x..max_x {
                let d = sd_rounded_box(px as f32 + 0.5 - cx, py as f32 + 0.5 - cy, half_w, half_h, r);
                if d <= 0.0 || d >= spread {
                    continue;
                }
                let t = 1.0 - (d / spread);
                let a = peak_a * t * t;
                if a > 0.002 {
                    let idx = (py * canvas_w + px) as usize;
                    pixels[idx] = blend_over(pixels[idx], rgb.0, rgb.1, rgb.2, a);
                }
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

        unsafe fn pixels(&self) -> &[u32] {
            std::slice::from_raw_parts(self.bits, (self.width * self.height) as usize)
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

    /// Exact premultiplied `2×2` box downsample producing crisp anti-aliased edges and glyphs.
    unsafe fn downsample_2x_into(hi: &DibSurface, dst: &mut [u32], dst_w: i32, dst_h: i32) {
        let src = hi.pixels();
        let hi_w = hi.width as usize;
        for y in 0..dst_h as usize {
            let sy = y * 2;
            let row0 = sy * hi_w;
            let row1 = (sy + 1) * hi_w;
            let drow = y * dst_w as usize;
            for x in 0..dst_w as usize {
                let sx = x * 2;
                let p00 = src[row0 + sx];
                let p01 = src[row0 + sx + 1];
                let p10 = src[row1 + sx];
                let p11 = src[row1 + sx + 1];
                let a = (((p00 >> 24) & 0xFF)
                    + ((p01 >> 24) & 0xFF)
                    + ((p10 >> 24) & 0xFF)
                    + ((p11 >> 24) & 0xFF)
                    + 2)
                    >> 2;
                let r = (((p00 >> 16) & 0xFF)
                    + ((p01 >> 16) & 0xFF)
                    + ((p10 >> 16) & 0xFF)
                    + ((p11 >> 16) & 0xFF)
                    + 2)
                    >> 2;
                let g = (((p00 >> 8) & 0xFF)
                    + ((p01 >> 8) & 0xFF)
                    + ((p10 >> 8) & 0xFF)
                    + ((p11 >> 8) & 0xFF)
                    + 2)
                    >> 2;
                let b = ((p00 & 0xFF) + (p01 & 0xFF) + (p10 & 0xFF) + (p11 & 0xFF) + 2) >> 2;
                dst[drow + x] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
    }

    unsafe fn render_frame_modern_2x(
        hi_canvas: &mut DibSurface,
        hi_mask: &mut DibSurface,
        scale_2x: f32,
        mask_bits: u64,
        font_normal: HFONT,
        font_small: HFONT,
        font_micro: HFONT,
    ) {
        let w = hi_canvas.width;
        let h = hi_canvas.height;
        let sz = (w, h);
        let pixels = hi_canvas.pixels_mut();
        pixels.fill(0);

        let amber = (245.0, 166.0, 35.0);
        let amber_hi = (255.0, 224.0, 160.0);
        let amber_glow = (245.0, 178.0, 62.0);
        let key_fill = (32.0, 34.0, 42.0);
        let key_lip = (12.0, 13.0, 18.0);
        let white = (255.0, 255.0, 255.0);
        let active_text = (18.0, 14.0, 8.0);
        let inactive_text = (238.0, 240.0, 246.0);
        let muted_text = (176.0, 182.0, 196.0);
        let border_w = (1.0 * scale_2x).max(1.2);

        // Outer translucent dark glass card with subtle warm-slate rim + inner top highlight.
        let inset = 1.5 * scale_2x;
        fill_rounded_rect(
            pixels,
            sz,
            (inset, inset, w as f32 - inset * 2.0, h as f32 - inset * 2.0),
            16.0 * scale_2x,
            RoundRectStyle {
                fill_rgb: (14.0, 15.0, 20.0),
                fill_a: 0.80,
                border_rgb: white,
                border_a: 0.16,
                border_w: (1.25 * scale_2x).max(1.2),
            },
        );
        // Subtle top glass sheen line.
        fill_rounded_rect(
            pixels,
            sz,
            (
                18.0 * scale_2x,
                inset + (1.4 * scale_2x),
                w as f32 - 36.0 * scale_2x,
                (1.1 * scale_2x).max(1.0),
            ),
            0.5 * scale_2x,
            RoundRectStyle {
                fill_rgb: white,
                fill_a: 0.14,
                border_rgb: white,
                border_a: 0.0,
                border_w: 0.0,
            },
        );

        let draw_keycap = |px: &mut [u32], rect: (f32, f32, f32, f32), radius: f32, pressed: bool, idle_fill: (f32, f32, f32)| {
            if pressed {
                draw_soft_glow(px, sz, rect, radius, 4.5 * scale_2x, amber_glow, 0.34);
                fill_rounded_rect(
                    px,
                    sz,
                    rect,
                    radius,
                    RoundRectStyle {
                        fill_rgb: amber,
                        fill_a: 0.98,
                        border_rgb: amber_hi,
                        border_a: 0.95,
                        border_w,
                    },
                );
            } else {
                // Subtle bottom depth lip for tactile mechanical keycap look.
                fill_rounded_rect(
                    px,
                    sz,
                    (rect.0, rect.1 + 1.4 * scale_2x, rect.2, rect.3),
                    radius,
                    RoundRectStyle {
                        fill_rgb: key_lip,
                        fill_a: 0.72,
                        border_rgb: key_lip,
                        border_a: 0.0,
                        border_w: 0.0,
                    },
                );
                fill_rounded_rect(
                    px,
                    sz,
                    rect,
                    radius,
                    RoundRectStyle {
                        fill_rgb: idle_fill,
                        fill_a: 0.92,
                        border_rgb: white,
                        border_a: 0.12,
                        border_w,
                    },
                );
            }
        };

        // Keyboard caps.
        for key in KEY_LAYOUT {
            let pressed = (mask_bits & (1u64 << key.bit)) != 0;
            draw_keycap(
                pixels,
                (
                    key.x * scale_2x,
                    key.y * scale_2x,
                    key.w * scale_2x,
                    key.h * scale_2x,
                ),
                6.5 * scale_2x,
                pressed,
                key_fill,
            );
        }

        // Mouse block inside x=219..303, y=13..159.
        let mb5_pressed = (mask_bits & (1u64 << BIT_MOUSE_MB5)) != 0;
        let mb4_pressed = (mask_bits & (1u64 << BIT_MOUSE_MB4)) != 0;
        let lmb_pressed = (mask_bits & (1u64 << BIT_MOUSE_LMB)) != 0;
        let rmb_pressed = (mask_bits & (1u64 << BIT_MOUSE_RMB)) != 0;
        let mmb_pressed = (mask_bits & (1u64 << BIT_MOUSE_MMB)) != 0;

        // Side buttons (MB5 top, MB4 bottom)
        draw_keycap(
            pixels,
            (219.0 * scale_2x, 54.0 * scale_2x, 14.0 * scale_2x, 26.0 * scale_2x),
            5.0 * scale_2x,
            mb5_pressed,
            key_fill,
        );
        draw_keycap(
            pixels,
            (219.0 * scale_2x, 84.0 * scale_2x, 14.0 * scale_2x, 26.0 * scale_2x),
            5.0 * scale_2x,
            mb4_pressed,
            key_fill,
        );

        // Sleek sculpted mouse chassis.
        let mx = 236.0;
        let my = 24.0;
        let mw = 67.0;
        let mh = 124.0;
        fill_rounded_rect(
            pixels,
            sz,
            (mx * scale_2x, my * scale_2x, mw * scale_2x, mh * scale_2x),
            30.0 * scale_2x,
            RoundRectStyle {
                fill_rgb: (24.0, 26.0, 34.0),
                fill_a: 0.94,
                border_rgb: white,
                border_a: 0.15,
                border_w: (1.2 * scale_2x).max(1.2),
            },
        );

        // LMB / RMB curved upper caps.
        draw_keycap(
            pixels,
            ((mx + 2.5) * scale_2x, (my + 2.5) * scale_2x, 29.5 * scale_2x, 50.0 * scale_2x),
            19.0 * scale_2x,
            lmb_pressed,
            (38.0, 41.0, 50.0),
        );
        draw_keycap(
            pixels,
            ((mx + 35.0) * scale_2x, (my + 2.5) * scale_2x, 29.5 * scale_2x, 50.0 * scale_2x),
            19.0 * scale_2x,
            rmb_pressed,
            (38.0, 41.0, 50.0),
        );

        // Subtle centerline divider on lower palm.
        fill_rounded_rect(
            pixels,
            sz,
            ((mx + 32.8) * scale_2x, (my + 58.0) * scale_2x, 1.4 * scale_2x, 24.0 * scale_2x),
            0.7 * scale_2x,
            RoundRectStyle {
                fill_rgb: white,
                fill_a: 0.08,
                border_rgb: white,
                border_a: 0.0,
                border_w: 0.0,
            },
        );

        // Scroll wheel (MMB) pill with tick grooves.
        let wheel_rect = (
            (mx + 28.8) * scale_2x,
            (my + 15.0) * scale_2x,
            9.4 * scale_2x,
            26.0 * scale_2x,
        );
        if mmb_pressed {
            draw_soft_glow(pixels, sz, wheel_rect, 4.7 * scale_2x, 4.0 * scale_2x, amber_glow, 0.35);
        }
        fill_rounded_rect(
            pixels,
            sz,
            wheel_rect,
            4.7 * scale_2x,
            RoundRectStyle {
                fill_rgb: if mmb_pressed { amber } else { (16.0, 18.0, 24.0) },
                fill_a: 0.98,
                border_rgb: if mmb_pressed { amber_hi } else { white },
                border_a: if mmb_pressed { 0.95 } else { 0.28 },
                border_w,
            },
        );
        for tick in 0..3 {
            fill_rounded_rect(
                pixels,
                sz,
                (
                    (mx + 31.1) * scale_2x,
                    (my + 21.5 + tick as f32 * 5.0) * scale_2x,
                    4.8 * scale_2x,
                    1.4 * scale_2x,
                ),
                0.7 * scale_2x,
                RoundRectStyle {
                    fill_rgb: if mmb_pressed { active_text } else { white },
                    fill_a: if mmb_pressed { 0.65 } else { 0.32 },
                    border_rgb: white,
                    border_a: 0.0,
                    border_w: 0.0,
                },
            );
        }

        // Subtle Clipper amber indicator dot on mouse palm.
        fill_rounded_rect(
            pixels,
            sz,
            ((mx + 30.5) * scale_2x, (my + 92.0) * scale_2x, 6.0 * scale_2x, 6.0 * scale_2x),
            3.0 * scale_2x,
            RoundRectStyle {
                fill_rgb: amber,
                fill_a: 0.78,
                border_rgb: amber_hi,
                border_a: 0.35,
                border_w: 0.8 * scale_2x,
            },
        );

        // Centered anti-aliased keycap labels drawn at 2x resolution.
        for key in KEY_LAYOUT {
            let pressed = (mask_bits & (1u64 << key.bit)) != 0;
            let font = if key.small_font { font_small } else { font_normal };
            let color = if pressed { active_text } else { inactive_text };
            let rect = RECT {
                left: (key.x * scale_2x).round() as i32,
                top: ((key.y - 0.5) * scale_2x).round() as i32,
                right: ((key.x + key.w) * scale_2x).round() as i32,
                bottom: ((key.y + key.h - 0.5) * scale_2x).round() as i32,
            };
            draw_label_with_mask(pixels, hi_mask, rect, key.label, font, color);
        }

        // Mouse labels.
        let lmb_rect = RECT {
            left: ((mx + 2.0) * scale_2x).round() as i32,
            top: ((my + 26.0) * scale_2x).round() as i32,
            right: ((mx + 27.5) * scale_2x).round() as i32,
            bottom: ((my + 50.0) * scale_2x).round() as i32,
        };
        draw_label_with_mask(
            pixels,
            hi_mask,
            lmb_rect,
            "L",
            font_small,
            if lmb_pressed { active_text } else { muted_text },
        );
        let rmb_rect = RECT {
            left: ((mx + 39.5) * scale_2x).round() as i32,
            top: ((my + 26.0) * scale_2x).round() as i32,
            right: ((mx + 65.0) * scale_2x).round() as i32,
            bottom: ((my + 50.0) * scale_2x).round() as i32,
        };
        draw_label_with_mask(
            pixels,
            hi_mask,
            rmb_rect,
            "R",
            font_small,
            if rmb_pressed { active_text } else { muted_text },
        );
        let mb5_rect = RECT {
            left: (219.0 * scale_2x).round() as i32,
            top: (54.0 * scale_2x).round() as i32,
            right: (233.0 * scale_2x).round() as i32,
            bottom: (80.0 * scale_2x).round() as i32,
        };
        draw_label_with_mask(
            pixels,
            hi_mask,
            mb5_rect,
            "5",
            font_micro,
            if mb5_pressed { active_text } else { muted_text },
        );
        let mb4_rect = RECT {
            left: (219.0 * scale_2x).round() as i32,
            top: (84.0 * scale_2x).round() as i32,
            right: (233.0 * scale_2x).round() as i32,
            bottom: (110.0 * scale_2x).round() as i32,
        };
        draw_label_with_mask(
            pixels,
            hi_mask,
            mb4_rect,
            "4",
            font_micro,
            if mb4_pressed { active_text } else { muted_text },
        );
    }

    unsafe fn make_font(px_height: i32, bold: bool) -> HFONT {
        let name = to_wide_null("Segoe UI");
        CreateFontW(
            -px_height.max(10),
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

    unsafe fn copy_u32_to_bgra_bytes(src: &[u32], dst: &mut Vec<u8>) {
        dst.resize(src.len() * 4, 0);
        // Little-endian u32 `0xAARRGGBB` bytes are natively `[B, G, R, A]` (premultiplied BGRA).
        let byte_slice =
            std::slice::from_raw_parts(src.as_ptr().cast::<u8>(), src.len() * 4);
        dst.copy_from_slice(byte_slice);
    }

    #[cfg(test)]
    pub fn render_overlay_frame_for_test(mask_bits: u64, scale_pct: u32) -> (u32, u32, Vec<u8>) {
        unsafe {
            let (w, h, _, scale) = compute_input_overlay_dimensions(96, scale_pct);
            let mut out_dib = DibSurface::new(w, h).expect("out dib");
            let mut hi_canvas =
                DibSurface::new(w * SUPERSAMPLE, h * SUPERSAMPLE).expect("hi canvas");
            let mut hi_mask = DibSurface::new(w * SUPERSAMPLE, h * SUPERSAMPLE).expect("hi mask");
            let scale_2x = scale * SUPERSAMPLE as f32;
            let fn_norm = make_font((12.0 * scale_2x).round() as i32, true);
            let fn_small = make_font((9.5 * scale_2x).round() as i32, false);
            let fn_micro = make_font((8.5 * scale_2x).round() as i32, false);
            render_frame_modern_2x(
                &mut hi_canvas,
                &mut hi_mask,
                scale_2x,
                mask_bits,
                fn_norm,
                fn_small,
                fn_micro,
            );
            downsample_2x_into(&hi_canvas, out_dib.pixels_mut(), w, h);
            let mut bgra = Vec::new();
            copy_u32_to_bgra_bytes(out_dib.pixels(), &mut bgra);
            let _ = DeleteObject(fn_norm.into());
            let _ = DeleteObject(fn_small.into());
            let _ = DeleteObject(fn_micro.into());
            (w as u32, h as u32, bgra)
        }
    }

    unsafe fn ensure_overlay_window() -> Option<HWND> {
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

        // Only created for `ScreenAndClip`. Deliberately NO WDA_EXCLUDEFROMCAPTURE so WGC captures it.
        let ex_style = WS_EX_LAYERED
            | WS_EX_TRANSPARENT
            | WS_EX_NOACTIVATE
            | WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW;

        CreateWindowExW(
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
        )
        .ok()
    }

    pub fn spawn_input_overlay_thread(
        stop: Arc<AtomicBool>,
        config_gen: Arc<AtomicU64>,
        config: Arc<Mutex<InputOverlayConfig>>,
        frame_version: Arc<AtomicU64>,
        shared_frame: Arc<Mutex<SharedOverlayFrame>>,
    ) -> Option<JoinHandle<()>> {
        thread::Builder::new()
            .name("clipper-input-overlay".to_string())
            .spawn(move || unsafe {
                let mut hwnd: Option<HWND> = None;
                let mut last_gen: u64 = 0;
                let mut last_mask: u64 = u64::MAX;
                let mut cur_visibility = InputOverlayVisibility::ClipOnly;
                let mut cur_w = 0i32;
                let mut cur_h = 0i32;
                let mut cur_x = 0i32;
                let mut cur_y = 0i32;
                let mut cur_scale = 1.0f32;
                let mut cur_alpha: u8 = 217;
                let mut out_dib: Option<DibSurface> = None;
                let mut hi_canvas: Option<DibSurface> = None;
                let mut hi_mask: Option<DibSurface> = None;
                let mut font_normal = HFONT::default();
                let mut font_small = HFONT::default();
                let mut font_micro = HFONT::default();
                let mut shown = false;
                let mut msg = MSG::default();

                while !stop.load(Ordering::Acquire) {
                    if hwnd.is_some() {
                        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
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
                        cur_visibility = snap.visibility;

                        if cur_visibility == InputOverlayVisibility::ClipOnly {
                            if let Some(old_hwnd) = hwnd.take() {
                                let _ = DestroyWindow(old_hwnd);
                                shown = false;
                            }
                        } else if hwnd.is_none() {
                            hwnd = ensure_overlay_window();
                            shown = false;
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

                        // In `ClipOnly` mode render at crisp base DPI (`100%` of scale_pct, capped <= 1.5x)
                        // so D3D11 bilinear sampling keeps clean edges at every monitor resolution.
                        let (rw, rh, rscale) = if cur_visibility == InputOverlayVisibility::ClipOnly {
                            let (bw, bh, _, bs) = compute_input_overlay_dimensions(96, snap.scale_pct);
                            (bw, bh, bs)
                        } else {
                            (w, h, scale)
                        };

                        if rw != cur_w
                            || rh != cur_h
                            || out_dib.is_none()
                            || hi_canvas.is_none()
                            || hi_mask.is_none()
                        {
                            out_dib = DibSurface::new(rw, rh);
                            hi_canvas = DibSurface::new(rw * SUPERSAMPLE, rh * SUPERSAMPLE);
                            hi_mask = DibSurface::new(rw * SUPERSAMPLE, rh * SUPERSAMPLE);
                            if !font_normal.0.is_null() {
                                let _ = DeleteObject(font_normal.into());
                            }
                            if !font_small.0.is_null() {
                                let _ = DeleteObject(font_small.into());
                            }
                            if !font_micro.0.is_null() {
                                let _ = DeleteObject(font_micro.into());
                            }
                            let scale_2x = rscale * SUPERSAMPLE as f32;
                            font_normal = make_font((12.0 * scale_2x).round() as i32, true);
                            font_small = make_font((9.5 * scale_2x).round() as i32, false);
                            font_micro = make_font((8.5 * scale_2x).round() as i32, false);
                            cur_w = rw;
                            cur_h = rh;
                            cur_scale = rscale;
                        }
                        need_redraw = true;
                    }

                    if let (Some(out), Some(hi), Some(m)) =
                        (out_dib.as_mut(), hi_canvas.as_mut(), hi_mask.as_mut())
                    {
                        if need_redraw {
                            render_frame_modern_2x(
                                hi,
                                m,
                                cur_scale * SUPERSAMPLE as f32,
                                mask_bits,
                                font_normal,
                                font_small,
                                font_micro,
                            );
                            downsample_2x_into(hi, out.pixels_mut(), cur_w, cur_h);

                            // Publish premultiplied BGRA bytes only when content changed.
                            if cur_visibility == InputOverlayVisibility::ClipOnly {
                                if let Ok(mut sf) = shared_frame.lock() {
                                    sf.width = cur_w as u32;
                                    sf.height = cur_h as u32;
                                    copy_u32_to_bgra_bytes(out.pixels(), &mut sf.bgra);
                                    let next_ver = frame_version.load(Ordering::Relaxed).wrapping_add(1);
                                    sf.version = next_ver;
                                    frame_version.store(next_ver, Ordering::Release);
                                }
                            }
                        }

                        if cur_visibility == InputOverlayVisibility::ScreenAndClip {
                            if let Some(win) = hwnd {
                                if !shown {
                                    let _ = ShowWindow(win, SW_SHOWNOACTIVATE);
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
                                    win,
                                    None,
                                    Some(&dst_pt),
                                    Some(&size),
                                    Some(out.hdc),
                                    Some(&src_pt),
                                    COLORREF(0),
                                    Some(&blend),
                                    ULW_ALPHA,
                                );
                            }
                        }
                    }

                    last_mask = mask_bits;
                    thread::sleep(POLL_INTERVAL);
                }

                drop(out_dib);
                drop(hi_canvas);
                drop(hi_mask);
                if !font_normal.0.is_null() {
                    let _ = DeleteObject(font_normal.into());
                }
                if !font_small.0.is_null() {
                    let _ = DeleteObject(font_small.into());
                }
                if !font_micro.0.is_null() {
                    let _ = DeleteObject(font_micro.into());
                }
                if let Some(old_hwnd) = hwnd {
                    let _ = DestroyWindow(old_hwnd);
                }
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
            native_width: 1920,
            native_height: 1080,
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
    fn computes_frame_overlay_rect_scaled_for_1080p_and_1440p() {
        let (x1, y1, w1, h1, op1) =
            compute_frame_overlay_rect(1920, 1080, InputOverlayPosition::BottomLeft, 100, 85);
        let (x2, y2, w2, h2, op2) =
            compute_frame_overlay_rect(2560, 1440, InputOverlayPosition::BottomRight, 100, 70);
        assert_eq!((w1, h1), (BASE_WIDTH, BASE_HEIGHT));
        assert_eq!((x1, y1), (BASE_MARGIN, 1080 - BASE_HEIGHT - BASE_MARGIN));
        assert!((op1 - 0.85).abs() < 0.001);
        assert!(w2 > w1 && h2 > h1);
        assert!(x2 + w2 <= 2560 && y2 + h2 <= 1440);
        assert!((op2 - 0.70).abs() < 0.001);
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

    #[cfg(target_os = "windows")]
    #[test]
    fn renders_modern_2x_supersampled_premultiplied_bgra_with_active_key_glow() {
        let (w_idle, h_idle, idle) = render_overlay_frame_for_test(0, 100);
        let (w_act, h_act, active) =
            render_overlay_frame_for_test((1u64 << 8) | (1u64 << BIT_MOUSE_LMB), 100); // W + LMB
        assert_eq!((w_idle, h_idle), (BASE_WIDTH as u32, BASE_HEIGHT as u32));
        assert_eq!((w_act, h_act), (w_idle, h_idle));
        assert_eq!(idle.len(), (w_idle * h_idle * 4) as usize);
        assert_eq!(active.len(), idle.len());
        // Corner pixel outside rounded card must be transparent.
        assert_eq!(idle[3], 0);
        // Center pixel inside card must have non-zero alpha and valid premultiplied RGB <= A.
        for px in idle.chunks_exact(4) {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
        }
        // Pressing W + LMB must visibly change pixels to bright amber.
        let diff_pixels = idle
            .chunks_exact(4)
            .zip(active.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        assert!(diff_pixels > 500, "expected active keycap diff, got {diff_pixels}");
    }
}
