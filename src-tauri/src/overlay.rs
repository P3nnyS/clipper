use std::sync::atomic::{AtomicU64, Ordering};

use crate::monitor::{self, MonitorInfo};
use crate::settings::OverlayCorner;

pub const OVERLAY_WIDTH: i32 = 296;
pub const OVERLAY_HEIGHT: i32 = 74;
pub const OVERLAY_MARGIN: i32 = 28;

static OVERLAY_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Pure placement helper computing the overlay window's top-left pixel coordinates
/// relative to the currently recorded DXGI monitor bounds.
pub fn compute_overlay_origin(
    mon: &MonitorInfo,
    width: i32,
    _height: i32,
    corner: OverlayCorner,
    margin: i32,
) -> (i32, i32) {
    let x = match corner {
        OverlayCorner::TopRight => mon.right - width - margin,
        OverlayCorner::TopLeft => mon.left + margin,
    };
    let y = mon.top + margin;
    (x, y)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use core::ffi::c_void;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::thread;
    use std::time::{Duration, Instant};

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
        GetDC, GetDeviceCaps, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
        ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
        CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_LEFT,
        DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_BOLD, FW_MEDIUM, LOGPIXELSX,
        OUT_DEFAULT_PRECIS, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
        RegisterClassW, SetWindowDisplayAffinity, TranslateMessage, UpdateLayeredWindow, MSG,
        PM_REMOVE, ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const AC_SRC_OVER: u8 = 0x00;
    const AC_SRC_ALPHA: u8 = 0x01;
    const CLASS_NAME: &str = "ClipperOverlayBadge";

    fn to_wide_null(text: &str) -> Vec<u16> {
        OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    fn sd_rounded_box(px: f32, py: f32, hx: f32, hy: f32, r: f32) -> f32 {
        let qx = px.abs() - hx + r;
        let qy = py.abs() - hy + r;
        let out = qx.max(0.0).hypot(qy.max(0.0));
        let inside = qx.max(qy).min(0.0);
        out + inside - r
    }

    fn clamp01(v: f32) -> f32 {
        v.clamp(0.0, 1.0)
    }

    fn draw_pill_background(pixels: &mut [u32], w: i32, h: i32, scale: f32) {
        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.5;
        let hx = cx - 1.5 * scale;
        let hy = cy - 1.5 * scale;
        let radius = 15.0 * scale;

        for y in 0..h {
            for x in 0..w {
                let px = x as f32 + 0.5 - cx;
                let py = y as f32 + 0.5 - cy;
                let dist = sd_rounded_box(px, py, hx, hy, radius);
                let fill_a = clamp01(0.5 - dist) * 0.94;

                if fill_a <= 0.001 {
                    pixels[(y * w + x) as usize] = 0;
                    continue;
                }

                // Deep obsidian base (#101319) with crisp golden rim.
                let mut r = 16.0f32;
                let mut g = 19.0f32;
                let mut b = 25.0f32;

                let rim_dist = (dist + 1.1 * scale).abs() - 0.8 * scale;
                let rim_a = clamp01(0.5 - rim_dist) * 0.58;
                if rim_a > 0.0 {
                    r = r * (1.0 - rim_a) + 245.0 * rim_a;
                    g = g * (1.0 - rim_a) + 166.0 * rim_a;
                    b = b * (1.0 - rim_a) + 35.0 * rim_a;
                }

                // Crisp amber recording indicator dot on left side
                let dot_x = 30.0 * scale - cx;
                let dot_y = 0.0;
                let dot_d = (px - dot_x).hypot(py - dot_y) - 7.8 * scale;
                let dot_a = clamp01(0.5 - dot_d);
                if dot_a > 0.0 {
                    r = r * (1.0 - dot_a) + 245.0 * dot_a;
                    g = g * (1.0 - dot_a) + 166.0 * dot_a;
                    b = b * (1.0 - dot_a) + 35.0 * dot_a;
                }
                let inner_d = (px - dot_x).hypot(py - dot_y) - 3.4 * scale;
                let inner_a = clamp01(0.5 - inner_d);
                if inner_a > 0.0 {
                    r = r * (1.0 - inner_a) + 255.0 * inner_a;
                    g = g * (1.0 - inner_a) + 247.0 * inner_a;
                    b = b * (1.0 - inner_a) + 230.0 * inner_a;
                }

                let pr = (r * fill_a).round().clamp(0.0, 255.0) as u32;
                let pg = (g * fill_a).round().clamp(0.0, 255.0) as u32;
                let pb = (b * fill_a).round().clamp(0.0, 255.0) as u32;
                let pa = (fill_a * 255.0).round().clamp(0.0, 255.0) as u32;
                pixels[(y * w + x) as usize] = (pa << 24) | (pr << 16) | (pg << 8) | pb;
            }
        }
    }

    pub fn spawn_overlay_thread(
        mon: Option<MonitorInfo>,
        corner: OverlayCorner,
        title: String,
        subtitle: String,
        generation: u64,
    ) {
        let _ = thread::Builder::new()
            .name("clipper-win32-overlay".to_string())
            .spawn(move || unsafe {
                let screen_dc = GetDC(None);
                let dpi = if !screen_dc.0.is_null() {
                    let val = GetDeviceCaps(Some(screen_dc), LOGPIXELSX);
                    ReleaseDC(None, screen_dc);
                    val.max(96)
                } else {
                    96
                };
                let scale = (dpi as f32 / 96.0).clamp(1.0, 2.5);
                let width = (OVERLAY_WIDTH as f32 * scale).round() as i32;
                let height = (OVERLAY_HEIGHT as f32 * scale).round() as i32;
                let margin = (OVERLAY_MARGIN as f32 * scale).round() as i32;

                let (x, y) = if let Some(ref m) = mon {
                    compute_overlay_origin(m, width, height, corner, margin)
                } else {
                    (margin, margin)
                };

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

                let ex_style = WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW;

                let Ok(hwnd) = CreateWindowExW(
                    ex_style,
                    PCWSTR(class_w.as_ptr()),
                    PCWSTR(to_wide_null("ClipperOverlay").as_ptr()),
                    WS_POPUP,
                    x,
                    y,
                    width,
                    height,
                    None,
                    None,
                    Some(hinstance),
                    None,
                ) else {
                    return;
                };

                // Exclude the badge from screen capture so rapid back-to-back clips stay clean.
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

                let hdc_mem = CreateCompatibleDC(None);
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: width,
                        biHeight: -height, // top-down DIB
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };

                let mut bits_ptr: *mut c_void = core::ptr::null_mut();
                let Ok(hbmp) = CreateDIBSection(
                    Some(hdc_mem),
                    &bmi,
                    DIB_RGB_COLORS,
                    &mut bits_ptr,
                    None,
                    0,
                ) else {
                    let _ = DeleteDC(hdc_mem);
                    let _ = DestroyWindow(hwnd);
                    return;
                };

                if bits_ptr.is_null() {
                    let _ = DeleteObject(hbmp.into());
                    let _ = DeleteDC(hdc_mem);
                    let _ = DestroyWindow(hwnd);
                    return;
                }

                let old_bmp = SelectObject(hdc_mem, hbmp.into());
                let pixel_count = (width * height) as usize;
                let pixels = std::slice::from_raw_parts_mut(bits_ptr.cast::<u32>(), pixel_count);
                draw_pill_background(pixels, width, height, scale);

                // Render crisp larger white title + muted subtitle scaled for system DPI.
                let _ = SetBkMode(hdc_mem, TRANSPARENT);
                let font_name = to_wide_null("Segoe UI");

                let title_font = CreateFontW(
                    (23.0 * scale).round() as i32,
                    0,
                    0,
                    0,
                    FW_BOLD.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                    PCWSTR(font_name.as_ptr()),
                );
                let sub_font = CreateFontW(
                    (16.0 * scale).round() as i32,
                    0,
                    0,
                    0,
                    FW_MEDIUM.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                    PCWSTR(font_name.as_ptr()),
                );

                let text_left = (55.0 * scale).round() as i32;
                let text_right = width - (16.0 * scale).round() as i32;

                let old_font = SelectObject(hdc_mem, title_font.into());
                let _ = SetTextColor(hdc_mem, COLORREF(0x00F8_F5F3));
                let mut title_w = to_wide_null(&title);
                title_w.pop();
                let mut title_rect = RECT {
                    left: text_left,
                    top: (12.0 * scale).round() as i32,
                    right: text_right,
                    bottom: (40.0 * scale).round() as i32,
                };
                let _ = DrawTextW(
                    hdc_mem,
                    &mut title_w,
                    &mut title_rect,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                );

                let _ = SelectObject(hdc_mem, sub_font.into());
                let _ = SetTextColor(hdc_mem, COLORREF(0x00B3_A298));
                let mut sub_w = to_wide_null(&subtitle);
                sub_w.pop();
                let mut sub_rect = RECT {
                    left: text_left,
                    top: (40.0 * scale).round() as i32,
                    right: text_right,
                    bottom: (62.0 * scale).round() as i32,
                };
                let _ = DrawTextW(
                    hdc_mem,
                    &mut sub_w,
                    &mut sub_rect,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                );

                // GDI DrawText clears the alpha byte to 0 on pixels it touches; restore alpha=255.
                for px in pixels.iter_mut() {
                    let a = (*px >> 24) & 0xFF;
                    let r = (*px >> 16) & 0xFF;
                    let g = (*px >> 8) & 0xFF;
                    let b = *px & 0xFF;
                    if a == 0 && (r > 0 || g > 0 || b > 0) {
                        *px = (0xFF << 24) | (r << 16) | (g << 8) | b;
                    }
                }

                let _ = SelectObject(hdc_mem, old_font);
                let _ = DeleteObject(title_font.into());
                let _ = DeleteObject(sub_font.into());

                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE,
                );

                let dst_pt = POINT { x, y };
                let src_pt = POINT { x: 0, y: 0 };
                let size = SIZE {
                    cx: width,
                    cy: height,
                };

                let total = Duration::from_millis(2200);
                let fade_in = Duration::from_millis(120);
                let fade_out_start = Duration::from_millis(1960);
                let start = Instant::now();
                let mut msg = MSG::default();

                while start.elapsed() < total
                    && OVERLAY_GENERATION.load(Ordering::Relaxed) == generation
                {
                    let elapsed = start.elapsed();
                    let alpha = if elapsed < fade_in {
                        ((elapsed.as_secs_f32() / fade_in.as_secs_f32()) * 255.0) as u8
                    } else if elapsed >= fade_out_start {
                        let t = (elapsed - fade_out_start).as_secs_f32()
                            / (total - fade_out_start).as_secs_f32();
                        ((1.0 - t).clamp(0.0, 1.0) * 255.0) as u8
                    } else {
                        255
                    };

                    let blend = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER,
                        BlendFlags: 0,
                        SourceConstantAlpha: alpha,
                        AlphaFormat: AC_SRC_ALPHA,
                    };
                    let _ = UpdateLayeredWindow(
                        hwnd,
                        None,
                        Some(&dst_pt),
                        Some(&size),
                        Some(hdc_mem),
                        Some(&src_pt),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    );

                    while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    thread::sleep(Duration::from_millis(16));
                }

                let _ = SelectObject(hdc_mem, old_bmp);
                let _ = DeleteObject(hbmp.into());
                let _ = DeleteDC(hdc_mem);
                let _ = DestroyWindow(hwnd);
            });
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn spawn_overlay_thread(
        _mon: Option<MonitorInfo>,
        _corner: OverlayCorner,
        _title: String,
        _subtitle: String,
        _generation: u64,
    ) {
    }
}

/// Displays the non-activating, capture-excluded Win32 corner notification for ~2.2 seconds
/// on the target DXGI monitor with custom title and subtitle.
pub fn show_overlay_badge(
    active_output_idx: u32,
    corner: OverlayCorner,
    title: String,
    subtitle: String,
) {
    let generation = OVERLAY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let monitors = monitor::list_monitors();
    let target = monitors
        .iter()
        .find(|m| m.output_idx == active_output_idx)
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.first())
        .cloned();

    imp::spawn_overlay_thread(target, corner, title, subtitle, generation);
}

/// Displays the non-activating, capture-excluded Win32 corner notification for ~2.2 seconds
/// on the currently recorded DXGI monitor.
pub fn show_clip_saved_overlay(active_output_idx: u32, corner: OverlayCorner, subtitle: String) {
    show_overlay_badge(active_output_idx, corner, "Klip Alındı".to_string(), subtitle);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_secondary() -> MonitorInfo {
        MonitorInfo {
            output_idx: 1,
            device_name: "\\\\.\\DISPLAY2".to_string(),
            display_name: "PHL 223V5".to_string(),
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            is_primary: false,
            left: -1920,
            top: 138,
            right: 0,
            bottom: 1218,
        }
    }

    #[test]
    fn computes_overlay_position_on_negative_coordinate_monitor() {
        let mon = sample_secondary();
        assert_eq!(
            compute_overlay_origin(&mon, OVERLAY_WIDTH, OVERLAY_HEIGHT, OverlayCorner::TopRight, OVERLAY_MARGIN),
            (-324, 166)
        );
        assert_eq!(
            compute_overlay_origin(&mon, OVERLAY_WIDTH, OVERLAY_HEIGHT, OverlayCorner::TopLeft, OVERLAY_MARGIN),
            (-1892, 166)
        );
    }
}
