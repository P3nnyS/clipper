use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::ffmpeg::configure_background_command;
use crate::monitor::{self, MonitorInfo};
use crate::settings::{self, OverlayCorner};

pub const OVERLAY_WIDTH: i32 = 296;
pub const OVERLAY_HEIGHT: i32 = 74;
pub const OVERLAY_MARGIN: i32 = 28;
const DEFAULT_LOGO_PNG: &[u8] = include_bytes!("../icons/128x128.png");

static OVERLAY_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Computes DPI- and user-scale-aware overlay dimensions `(width, height, margin, total_scale)`.
pub fn compute_overlay_dimensions(dpi: i32, scale_pct: u32) -> (i32, i32, i32, f32) {
    let dpi_scale = (dpi.max(96) as f32 / 96.0).clamp(1.0, 2.5);
    let user_scale = settings::sanitize_overlay_scale_pct(scale_pct) as f32 / 100.0;
    let total_scale = dpi_scale * user_scale;
    let width = (OVERLAY_WIDTH as f32 * total_scale).round().max(120.0) as i32;
    let height = (OVERLAY_HEIGHT as f32 * total_scale).round().max(36.0) as i32;
    let margin = (OVERLAY_MARGIN as f32 * dpi_scale).round().max(12.0) as i32;
    (width, height, margin, total_scale)
}

/// Pure placement helper computing the overlay window's top-left pixel coordinates
/// relative to the currently recorded DXGI monitor bounds, clamped so scaled badges
/// never clip past the monitor edges.
pub fn compute_overlay_origin(
    mon: &MonitorInfo,
    width: i32,
    height: i32,
    corner: OverlayCorner,
    margin: i32,
) -> (i32, i32) {
    let raw_x = match corner {
        OverlayCorner::TopRight => mon.right - width - margin,
        OverlayCorner::TopLeft => mon.left + margin,
    };
    let raw_y = mon.top + margin;
    let max_x = (mon.right - width - margin).max(mon.left);
    let min_x = (mon.left + margin).min(max_x);
    let max_y = (mon.bottom - height - margin).max(mon.top);
    let min_y = (mon.top + margin).min(max_y);
    (raw_x.clamp(min_x, max_x), raw_y.clamp(min_y, max_y))
}

/// Decodes a PNG byte slice into tightly-packed 8-bit RGBA pixels using the existing `png` crate.
/// Validates `width`/`height` (`1..=4096`) strictly BEFORE allocating the pixel buffer.
pub fn decode_png_rgba_bytes(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let header_info = reader.info();
    if header_info.width == 0
        || header_info.height == 0
        || header_info.width > 4096
        || header_info.height > 4096
    {
        return None;
    }
    let buf_size = reader.output_buffer_size()?;
    let mut raw = vec![0u8; buf_size];
    let info = reader.next_frame(&mut raw).ok()?;
    if info.width == 0 || info.height == 0 || info.width > 4096 || info.height > 4096 {
        return None;
    }
    let slice = &raw[..info.buffer_size()];
    let count = (info.width as usize) * (info.height as usize);
    let mut rgba = Vec::with_capacity(count * 4);
    match info.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(slice),
        png::ColorType::Rgb => {
            for px in slice.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in slice {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in slice.chunks_exact(2) {
                rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        png::ColorType::Indexed => return None,
    }
    Some((info.width, info.height, rgba))
}

const MAX_OVERLAY_FILE_BYTES: u64 = 16 * 1024 * 1024;

pub fn validate_overlay_image_path(raw: &str, allowed_exts: &[&str]) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if crate::settings::is_unc_path(trimmed) {
        return Err("Network UNC paths are not allowed for overlay images.".to_string());
    }
    let path = Path::new(trimmed);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if !ext
        .as_deref()
        .is_some_and(|e| allowed_exts.contains(&e))
    {
        return Err("Unsupported image extension for overlay icon.".to_string());
    }
    let meta = std::fs::metadata(path)
        .map_err(|_| "Selected image file was not found.".to_string())?;
    if !meta.is_file() {
        return Err("Selected image file was not found.".to_string());
    }
    if meta.len() > MAX_OVERLAY_FILE_BYTES {
        return Err("Selected image file is too large (max 16 MB).".to_string());
    }
    Ok(())
}

fn load_overlay_icon(custom_image_path: &str) -> Option<(u32, u32, Vec<u8>)> {
    let trimmed = custom_image_path.trim();
    if !trimmed.is_empty()
        && validate_overlay_image_path(trimmed, &["png"]).is_ok()
    {
        if let Ok(bytes) = std::fs::read(trimmed) {
            if let Some(decoded) = decode_png_rgba_bytes(&bytes) {
                return Some(decoded);
            }
        }
    }
    decode_png_rgba_bytes(DEFAULT_LOGO_PNG)
}

/// Removes previously imported managed overlay icons inside `icons_dir`, optionally keeping `keep_path`.
pub fn clear_managed_overlay_icons_except(icons_dir: &Path, keep_path: Option<&Path>) {
    let keep_name = keep_path.and_then(|p| p.file_name()).and_then(|n| n.to_str());
    let Ok(entries) = std::fs::read_dir(icons_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.starts_with("overlay_icon_")
                    && name.ends_with(".png")
                    && keep_name != Some(name)
                {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
}

pub fn clear_managed_overlay_icons(icons_dir: &Path) {
    clear_managed_overlay_icons_except(icons_dir, None);
}

fn downscale_rgba_fit(src_w: u32, src_h: u32, rgba: &[u8], max_side: u32) -> (u32, u32, Vec<u8>) {
    if src_w <= max_side && src_h <= max_side {
        return (src_w, src_h, rgba.to_vec());
    }
    let scale = (max_side as f32 / src_w.max(src_h) as f32).min(1.0);
    let dst_w = (src_w as f32 * scale).round().max(1.0) as u32;
    let dst_h = (src_h as f32 * scale).round().max(1.0) as u32;
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    for dy in 0..dst_h {
        let sy = ((dy as f32 + 0.5) / dst_h as f32 * src_h as f32)
            .floor()
            .clamp(0.0, (src_h - 1) as f32) as usize;
        for dx in 0..dst_w {
            let sx = ((dx as f32 + 0.5) / dst_w as f32 * src_w as f32)
                .floor()
                .clamp(0.0, (src_w - 1) as f32) as usize;
            let si = (sy * src_w as usize + sx) * 4;
            let di = (dy as usize * dst_w as usize + dx as usize) * 4;
            out[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
        }
    }
    (dst_w, dst_h, out)
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|err| format!("Failed to encode PNG header: {err}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|err| format!("Failed to encode PNG image: {err}"))?;
    }
    Ok(buf)
}

/// Imports a user-selected image (PNG/JPG/JPEG/WebP/BMP) into `<icons_dir>/overlay_icon_<nonce>.png`
/// normalized to 256×256 via the bundled FFmpeg sidecar (or direct PNG validation fallback).
pub fn import_overlay_image_to_png(
    ffmpeg_path: Option<&Path>,
    source_path: &Path,
    icons_dir: &Path,
) -> Result<PathBuf, String> {
    validate_overlay_image_path(
        &source_path.to_string_lossy(),
        &["png", "jpg", "jpeg", "webp", "bmp"],
    )?;
    std::fs::create_dir_all(icons_dir)
        .map_err(|err| format!("Failed to create overlay icons folder: {err}"))?;

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dest = icons_dir.join(format!("overlay_icon_{nonce}.png"));
    let part = icons_dir.join(format!("overlay_icon_{nonce}.part.png"));

    let mut converted = false;
    if let Some(ff) = ffmpeg_path {
        let mut cmd = Command::new(ff);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(source_path)
            .args([
                "-vf",
                "scale=256:256:force_original_aspect_ratio=increase,crop=256:256",
                "-frames:v",
                "1",
            ])
            .arg(&part)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        configure_background_command(&mut cmd);
        if let Ok(output) = cmd.output() {
            if output.status.success() && part.is_file() {
                if let Ok(bytes) = std::fs::read(&part) {
                    if decode_png_rgba_bytes(&bytes).is_some() {
                        converted = true;
                    }
                }
            }
        }
    }

    if !converted {
        let _ = std::fs::remove_file(&part);
        let bytes = std::fs::read(source_path)
            .map_err(|err| format!("Failed to read selected image: {err}"))?;
        let (w, h, rgba) = decode_png_rgba_bytes(&bytes).ok_or_else(|| {
            "Unsupported or invalid image file (use PNG, JPG, WebP, or BMP).".to_string()
        })?;
        if w > 4096 || h > 4096 {
            return Err("Selected image is too large (max 4096x4096).".to_string());
        }
        let final_bytes = if w > 256 || h > 256 {
            let (dw, dh, scaled) = downscale_rgba_fit(w, h, &rgba, 256);
            encode_rgba_png(dw, dh, &scaled)?
        } else {
            bytes
        };
        std::fs::write(&part, &final_bytes)
            .map_err(|err| format!("Failed to save overlay image: {err}"))?;
    }

    // Move the new image into place first; remove old icons only after rename succeeds.
    std::fs::rename(&part, &dest).map_err(|err| {
        let _ = std::fs::remove_file(&part);
        format!("Failed to finalize overlay image: {err}")
    })?;
    clear_managed_overlay_icons_except(icons_dir, Some(&dest));
    Ok(dest)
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
        MonitorFromPoint, SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
        DEFAULT_PITCH, DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
        DT_VCENTER, FF_SWISS, FW_BOLD, FW_MEDIUM, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS,
        TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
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

    fn draw_pill_background(pixels: &mut [u32], w: i32, h: i32, scale: f32, draw_fallback_dot: bool) {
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

                if draw_fallback_dot {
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
                }

                let pr = (r * fill_a).round().clamp(0.0, 255.0) as u32;
                let pg = (g * fill_a).round().clamp(0.0, 255.0) as u32;
                let pb = (b * fill_a).round().clamp(0.0, 255.0) as u32;
                let pa = (fill_a * 255.0).round().clamp(0.0, 255.0) as u32;
                pixels[(y * w + x) as usize] = (pa << 24) | (pr << 16) | (pg << 8) | pb;
            }
        }
    }

    fn sample_bilinear_rgba(
        src: &[u8],
        src_w: u32,
        src_h: u32,
        sx: f32,
        sy: f32,
    ) -> (f32, f32, f32, f32) {
        let max_x = (src_w - 1) as f32;
        let max_y = (src_h - 1) as f32;
        let cx = sx.clamp(0.0, max_x);
        let cy = sy.clamp(0.0, max_y);
        let x0 = cx.floor() as u32;
        let y0 = cy.floor() as u32;
        let x1 = (x0 + 1).min(src_w - 1);
        let y1 = (y0 + 1).min(src_h - 1);
        let fx = cx - x0 as f32;
        let fy = cy - y0 as f32;

        let px = |x: u32, y: u32| -> [f32; 4] {
            let idx = ((y * src_w + x) * 4) as usize;
            [
                src[idx] as f32,
                src[idx + 1] as f32,
                src[idx + 2] as f32,
                src[idx + 3] as f32 / 255.0,
            ]
        };

        let p00 = px(x0, y0);
        let p10 = px(x1, y0);
        let p01 = px(x0, y1);
        let p11 = px(x1, y1);

        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let r = lerp(lerp(p00[0], p10[0], fx), lerp(p01[0], p11[0], fx), fy);
        let g = lerp(lerp(p00[1], p10[1], fx), lerp(p01[1], p11[1], fx), fy);
        let b = lerp(lerp(p00[2], p10[2], fx), lerp(p01[2], p11[2], fx), fy);
        let a = lerp(lerp(p00[3], p10[3], fx), lerp(p01[3], p11[3], fx), fy);
        (r, g, b, a)
    }

    #[allow(clippy::too_many_arguments)]
    fn composite_rounded_icon(
        pixels: &mut [u32],
        canvas_w: i32,
        canvas_h: i32,
        icon_w: u32,
        icon_h: u32,
        icon_rgba: &[u8],
        icon_x: i32,
        icon_y: i32,
        icon_size: i32,
        corner_radius: f32,
    ) {
        if icon_size <= 0 || icon_w == 0 || icon_h == 0 {
            return;
        }
        let side = icon_w.min(icon_h) as f32;
        let crop_x = (icon_w as f32 - side) * 0.5;
        let crop_y = (icon_h as f32 - side) * 0.5;
        let half = icon_size as f32 * 0.5;

        for dy in 0..icon_size {
            let py = icon_y + dy;
            if py < 0 || py >= canvas_h {
                continue;
            }
            for dx in 0..icon_size {
                let px = icon_x + dx;
                if px < 0 || px >= canvas_w {
                    continue;
                }
                let dist = sd_rounded_box(
                    dx as f32 + 0.5 - half,
                    dy as f32 + 0.5 - half,
                    half,
                    half,
                    corner_radius.min(half),
                );
                let mask_a = clamp01(0.5 - dist);
                if mask_a <= 0.001 {
                    continue;
                }

                let u = ((dx as f32 + 0.5) / icon_size as f32) * (side - 1.0) + crop_x;
                let v = ((dy as f32 + 0.5) / icon_size as f32) * (side - 1.0) + crop_y;
                let (sr, sg, sb, sa) = sample_bilinear_rgba(icon_rgba, icon_w, icon_h, u, v);
                let src_a = (sa * mask_a).clamp(0.0, 1.0);
                if src_a <= 0.001 {
                    continue;
                }

                let dst_idx = (py * canvas_w + px) as usize;
                let dst = pixels[dst_idx];
                let da = ((dst >> 24) & 0xFF) as f32 / 255.0;
                let dr = ((dst >> 16) & 0xFF) as f32;
                let dg = ((dst >> 8) & 0xFF) as f32;
                let db = (dst & 0xFF) as f32;

                // Source-over in premultiplied space so semi-transparent custom logos stay crisp.
                let out_a = (src_a + da * (1.0 - src_a)).clamp(0.0, 1.0);
                let out_r = (sr * src_a + dr * (1.0 - src_a)).round().clamp(0.0, 255.0) as u32;
                let out_g = (sg * src_a + dg * (1.0 - src_a)).round().clamp(0.0, 255.0) as u32;
                let out_b = (sb * src_a + db * (1.0 - src_a)).round().clamp(0.0, 255.0) as u32;
                let out_a_u32 = (out_a * 255.0).round().clamp(0.0, 255.0) as u32;
                pixels[dst_idx] = (out_a_u32 << 24) | (out_r << 16) | (out_g << 8) | out_b;
            }
        }
    }

    pub fn spawn_overlay_thread(
        mon: Option<MonitorInfo>,
        corner: OverlayCorner,
        scale_pct: u32,
        custom_image_path: String,
        title: String,
        subtitle: String,
        generation: u64,
    ) {
        let _ = thread::Builder::new()
            .name("clipper-win32-overlay".to_string())
            .spawn(move || unsafe {
                let target_pt = match mon {
                    Some(ref m) => POINT {
                        x: (m.left + m.right) / 2,
                        y: (m.top + m.bottom) / 2,
                    },
                    None => POINT { x: 0, y: 0 },
                };
                let hmon = MonitorFromPoint(target_pt, MONITOR_DEFAULTTONEAREST);
                let mut dpi_x: u32 = 96;
                let mut dpi_y: u32 = 96;
                let dpi = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
                {
                    (dpi_x as i32).max(96)
                } else {
                    96
                };
                let (mut width, mut height, margin, mut scale) =
                    compute_overlay_dimensions(dpi, scale_pct);

                if let Some(ref m) = mon {
                    let max_w = (m.right - m.left - margin * 2).max(120);
                    let max_h = (m.bottom - m.top - margin * 2).max(36);
                    if width > max_w || height > max_h {
                        let fit = (max_w as f32 / width as f32)
                            .min(max_h as f32 / height as f32)
                            .clamp(0.4, 1.0);
                        width = (width as f32 * fit).round() as i32;
                        height = (height as f32 * fit).round() as i32;
                        scale *= fit;
                    }
                }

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
                let icon = load_overlay_icon(&custom_image_path);
                draw_pill_background(pixels, width, height, scale, icon.is_none());

                let text_left = if let Some((iw, ih, ref rgba)) = icon {
                    let icon_size = (44.0 * scale).round().max(20.0) as i32;
                    let icon_x = (14.0 * scale).round() as i32;
                    let icon_y = ((height - icon_size) / 2).max(0);
                    composite_rounded_icon(
                        pixels,
                        width,
                        height,
                        iw,
                        ih,
                        rgba,
                        icon_x,
                        icon_y,
                        icon_size,
                        10.0 * scale,
                    );
                    icon_x + icon_size + (12.0 * scale).round() as i32
                } else {
                    (55.0 * scale).round() as i32
                };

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

                let text_right = width - (16.0 * scale).round() as i32;

                // Render text onto an isolated black DIB luminance mask and composite
                // anti-aliased glyph coverage so rounded pill edges never get alpha=255 halos.
                let mask_dc = CreateCompatibleDC(None);
                let mut mask_ptr: *mut c_void = core::ptr::null_mut();
                let mask_bmp_opt = CreateDIBSection(
                    Some(mask_dc),
                    &bmi,
                    DIB_RGB_COLORS,
                    &mut mask_ptr,
                    None,
                    0,
                )
                .ok();
                if let Some(mask_bmp) = mask_bmp_opt {
                    if !mask_ptr.is_null() {
                        let old_mask_bmp = SelectObject(mask_dc, mask_bmp.into());
                        let mask_px =
                            std::slice::from_raw_parts_mut(mask_ptr.cast::<u32>(), pixel_count);
                        let _ = SetBkMode(mask_dc, TRANSPARENT);
                        let _ = SetTextColor(mask_dc, COLORREF(0x00FF_FFFF));

                        let draw_flags =
                            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;

                        let blend_mask = |dst: &mut [u32], src: &[u32], rgb: (f32, f32, f32)| {
                            for i in 0..dst.len() {
                                let sp = src[i];
                                let cov = (((sp >> 16) & 0xFF) + ((sp >> 8) & 0xFF) + (sp & 0xFF))
                                    as f32
                                    / (3.0 * 255.0);
                                if cov <= 0.004 {
                                    continue;
                                }
                                let dp = dst[i];
                                let da = ((dp >> 24) & 0xFF) as f32 / 255.0;
                                let dr = ((dp >> 16) & 0xFF) as f32;
                                let dg = ((dp >> 8) & 0xFF) as f32;
                                let db = (dp & 0xFF) as f32;
                                let oa = (cov + da * (1.0 - cov)).clamp(0.0, 1.0);
                                let or = (rgb.0 * cov + dr * (1.0 - cov)).round().clamp(0.0, 255.0) as u32;
                                let og = (rgb.1 * cov + dg * (1.0 - cov)).round().clamp(0.0, 255.0) as u32;
                                let ob = (rgb.2 * cov + db * (1.0 - cov)).round().clamp(0.0, 255.0) as u32;
                                let oa_u = (oa * 255.0).round().clamp(0.0, 255.0) as u32;
                                dst[i] = (oa_u << 24) | (or << 16) | (og << 8) | ob;
                            }
                        };

                        mask_px.fill(0);
                        let old_font = SelectObject(mask_dc, title_font.into());
                        let mut title_w = to_wide_null(&title);
                        title_w.pop();
                        let mut title_rect = RECT {
                            left: text_left,
                            top: (12.0 * scale).round() as i32,
                            right: text_right,
                            bottom: (40.0 * scale).round() as i32,
                        };
                        let _ = DrawTextW(mask_dc, &mut title_w, &mut title_rect, draw_flags);
                        blend_mask(pixels, mask_px, (243.0, 245.0, 248.0));

                        mask_px.fill(0);
                        let _ = SelectObject(mask_dc, sub_font.into());
                        let mut sub_w = to_wide_null(&subtitle);
                        sub_w.pop();
                        let mut sub_rect = RECT {
                            left: text_left,
                            top: (40.0 * scale).round() as i32,
                            right: text_right,
                            bottom: (62.0 * scale).round() as i32,
                        };
                        let _ = DrawTextW(mask_dc, &mut sub_w, &mut sub_rect, draw_flags);
                        blend_mask(pixels, mask_px, (152.0, 162.0, 179.0));

                        let _ = SelectObject(mask_dc, old_font);
                        let _ = SelectObject(mask_dc, old_mask_bmp);
                    }
                    let _ = DeleteObject(mask_bmp.into());
                }
                let _ = DeleteDC(mask_dc);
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
        _scale_pct: u32,
        _custom_image_path: String,
        _title: String,
        _subtitle: String,
        _generation: u64,
    ) {
    }
}

/// Displays the non-activating, capture-excluded Win32 corner notification for ~2.2 seconds
/// on the target DXGI monitor with custom scale, icon image, title, and subtitle.
pub fn show_overlay_badge(
    active_output_idx: u32,
    corner: OverlayCorner,
    scale_pct: u32,
    custom_image_path: String,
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

    imp::spawn_overlay_thread(
        target,
        corner,
        scale_pct,
        custom_image_path,
        title,
        subtitle,
        generation,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_secondary() -> MonitorInfo {
        MonitorInfo {
            output_idx: 1,
            device_name: "\\\\.\\DISPLAY2".to_string(),
            display_name: "Monitor B".to_string(),
            width: 1920,
            height: 1080,
            native_width: 1920,
            native_height: 1080,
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

    #[test]
    fn scales_overlay_dimensions_within_bounds_and_decodes_default_logo() {
        let (w60, h60, _, s60) = compute_overlay_dimensions(96, 20); // clamped to 60%
        let (w100, h100, m100, s100) = compute_overlay_dimensions(96, 100);
        let (w180, h180, _, s180) = compute_overlay_dimensions(96, 250); // clamped to 180%

        assert!((s60 - 0.6).abs() < 0.01);
        assert!((s100 - 1.0).abs() < 0.01);
        assert!((s180 - 1.8).abs() < 0.01);
        assert!(w60 < w100 && w100 < w180);
        assert!(h60 < h100 && h100 < h180);
        assert_eq!((w100, h100, m100), (OVERLAY_WIDTH, OVERLAY_HEIGHT, OVERLAY_MARGIN));

        // 150% DPI * 180% user scale
        let (whi, hhi, mhi, _) = compute_overlay_dimensions(144, 180);
        assert!(whi > w180 && hhi > h180 && mhi > m100);

        // Origin stays inside small monitor bounds even at large sizes.
        let small_mon = MonitorInfo {
            output_idx: 0,
            device_name: "\\\\.\\DISPLAY1".to_string(),
            display_name: "Tiny".to_string(),
            width: 400,
            height: 200,
            native_width: 400,
            native_height: 200,
            refresh_hz: 60,
            is_primary: true,
            left: 0,
            top: 0,
            right: 400,
            bottom: 200,
        };
        let (ox, oy) = compute_overlay_origin(&small_mon, 500, 120, OverlayCorner::TopRight, 28);
        assert_eq!((ox, oy), (0, 28));

        // Embedded default Clipper logo decodes cleanly.
        let (lw, lh, rgba) = decode_png_rgba_bytes(DEFAULT_LOGO_PNG).expect("valid default logo");
        assert!(lw >= 32 && lh >= 32);
        assert_eq!(rgba.len(), (lw * lh * 4) as usize);
    }

    #[test]
    fn downscales_oversized_fallback_image_and_keeps_new_managed_icon() {
        let big = vec![200u8; 512 * 256 * 4];
        let (dw, dh, scaled) = downscale_rgba_fit(512, 256, &big, 256);
        assert_eq!((dw, dh), (256, 128));
        assert_eq!(scaled.len(), 256 * 128 * 4);
        let encoded = encode_rgba_png(dw, dh, &scaled).unwrap();
        assert_eq!(decode_png_rgba_bytes(&encoded).map(|(w, h, _)| (w, h)), Some((256, 128)));

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_overlay_icon_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let old_icon = dir.join("overlay_icon_1.png");
        let new_icon = dir.join("overlay_icon_2.png");
        std::fs::write(&old_icon, b"old").unwrap();
        std::fs::write(&new_icon, b"new").unwrap();
        clear_managed_overlay_icons_except(&dir, Some(&new_icon));
        assert!(!old_icon.exists());
        assert!(new_icon.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
