use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager};

use crate::clipper::{self, ClipSavePayload, CLIP_SAVED_EVENT};
use crate::library;
use crate::monitor::{self, MonitorInfo};
use crate::overlay;
use crate::sound;
use crate::state::AppState;

/// Converts a top-down 32-bit BGRA pixel buffer into a valid 24-bit RGB PNG payload.
pub(crate) fn encode_bgra_to_png(bgra: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("Invalid screenshot dimensions.".to_string());
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "Screenshot dimensions overflowed.".to_string())?;
    if bgra.len() < expected {
        return Err("Pixel buffer shorter than expected.".to_string());
    }

    let pixel_count = (width as usize) * (height as usize);
    let mut rgb = Vec::with_capacity(pixel_count * 3);
    for px in bgra[..expected].chunks_exact(4) {
        rgb.push(px[2]); // R
        rgb.push(px[1]); // G
        rgb.push(px[0]); // B
    }

    let mut out = Vec::with_capacity(pixel_count / 2 + 1024);
    {
        let writer = BufWriter::new(&mut out);
        let mut encoder = png::Encoder::new(writer, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut png_writer = encoder
            .write_header()
            .map_err(|err| format!("Failed to write PNG header: {err}"))?;
        png_writer
            .write_image_data(&rgb)
            .map_err(|err| format!("Failed to compress PNG data: {err}"))?;
    }
    Ok(out)
}

/// Builds a universally compatible bottom-up 32-bit `CF_DIB` payload (`BITMAPINFOHEADER` + BGRX)
/// from a top-down BGRA pixel buffer so Discord/Slack/browsers paste directly via Ctrl+V.
pub(crate) fn build_cf_dib_bytes(bgra: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("Invalid clipboard image dimensions.".to_string());
    }
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| "Clipboard row size overflowed.".to_string())?;
    let pixel_bytes = row_bytes
        .checked_mul(height as usize)
        .ok_or_else(|| "Clipboard image size overflowed.".to_string())?;
    if bgra.len() < pixel_bytes {
        return Err("Pixel buffer shorter than expected for clipboard.".to_string());
    }

    let mut out = Vec::with_capacity(40 + pixel_bytes);
    // 40-byte BITMAPINFOHEADER (bottom-up positive biHeight, 32-bit BI_RGB)
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(width as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&(height as i32).to_le_bytes()); // biHeight (bottom-up)
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    out.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    for y in (0..height as usize).rev() {
        let row_start = y * row_bytes;
        for px in bgra[row_start..row_start + row_bytes].chunks_exact(4) {
            out.push(px[0]);
            out.push(px[1]);
            out.push(px[2]);
            out.push(255);
        }
    }

    Ok(out)
}

fn write_png_atomic(path: &Path, png_bytes: &[u8]) -> Result<(), String> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let part = path.with_extension(format!("{nonce}.part.png"));
    std::fs::write(&part, png_bytes)
        .map_err(|err| format!("Failed to write screenshot file: {err}"))?;
    if let Err(err) = std::fs::rename(&part, path) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("Failed to move screenshot to final location: {err}"));
    }
    Ok(())
}

fn paint_black_mask_rects_bgra(
    bgra: &mut [u8],
    width: u32,
    height: u32,
    rects: &[crate::privacy_mask::NormalizedMaskRect],
) {
    let row_stride = (width as usize) * 4;
    for rect in rects {
        let Some((x0, y0, x1, y1)) = rect.to_frame_rect(width, height) else {
            continue;
        };
        let sx0 = (x0.max(0) as usize).min(width as usize);
        let sy0 = (y0.max(0) as usize).min(height as usize);
        let sx1 = (x1.max(0) as usize).min(width as usize);
        let sy1 = (y1.max(0) as usize).min(height as usize);
        for y in sy0..sy1 {
            let row_base = y * row_stride;
            for x in sx0..sx1 {
                let off = row_base + x * 4;
                if off + 3 < bgra.len() {
                    bgra[off] = 0;
                    bgra[off + 1] = 0;
                    bgra[off + 2] = 0;
                    bgra[off + 3] = 255;
                }
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use core::ffi::c_void;

    use windows::Win32::Foundation::{GlobalFree, HANDLE, POINT};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    const CF_DIB_FORMAT: u32 = 8;

    pub fn copy_dib_to_clipboard(dib: &[u8]) -> Result<(), String> {
        unsafe {
            let mut opened = false;
            for _ in 0..4 {
                if OpenClipboard(None).is_ok() {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            if !opened {
                return Err("Failed to open Windows clipboard.".to_string());
            }

            let hmem = match GlobalAlloc(GMEM_MOVEABLE, dib.len()) {
                Ok(mem) => mem,
                Err(err) => {
                    let _ = CloseClipboard();
                    return Err(format!("Failed to allocate clipboard memory: {err}"));
                }
            };

            let dst = GlobalLock(hmem);
            if dst.is_null() {
                let _ = GlobalFree(Some(hmem));
                let _ = CloseClipboard();
                return Err("Failed to lock clipboard memory.".to_string());
            }

            core::ptr::copy_nonoverlapping(dib.as_ptr(), dst.cast::<u8>(), dib.len());
            let _ = GlobalUnlock(hmem);

            if EmptyClipboard().is_err() {
                let _ = GlobalFree(Some(hmem));
                let _ = CloseClipboard();
                return Err("Failed to clear Windows clipboard.".to_string());
            }
            let set_res = SetClipboardData(CF_DIB_FORMAT, Some(HANDLE(hmem.0)));
            let _ = CloseClipboard();

            if set_res.is_err() {
                let _ = GlobalFree(Some(hmem));
                return Err("Failed to write screenshot to clipboard.".to_string());
            }
            Ok(())
        }
    }

    pub fn cursor_monitor_output_idx(monitors: &[MonitorInfo]) -> Option<u32> {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            monitor::monitor_idx_for_point(monitors, pt.x, pt.y)
        } else {
            None
        }
    }

    /// Captures the requested virtual-desktop rectangle via pure Win32 GDI `BitBlt`
    /// using `SRCCOPY` only (deliberately omitting `CAPTUREBLT` to avoid layered-window conflicts).
    pub fn capture_rect_bgra(
        left: i32,
        top: i32,
        width: i32,
        height: i32,
    ) -> Result<Vec<u8>, String> {
        if width <= 0 || height <= 0 {
            return Err("Invalid monitor coordinates.".to_string());
        }

        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.0.is_null() {
                return Err("Failed to acquire screen DC.".to_string());
            }

            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.0.is_null() {
                ReleaseDC(None, screen_dc);
                return Err("Failed to create compatible memory DC.".to_string());
            }

            let hbmp = CreateCompatibleBitmap(screen_dc, width, height);
            if hbmp.0.is_null() {
                let _ = DeleteDC(mem_dc);
                ReleaseDC(None, screen_dc);
                return Err("Failed to create compatible bitmap.".to_string());
            }

            let old_obj = SelectObject(mem_dc, hbmp.into());
            let blt_res = BitBlt(
                mem_dc,
                0,
                0,
                width,
                height,
                Some(screen_dc),
                left,
                top,
                SRCCOPY,
            );

            if let Err(err) = blt_res {
                let _ = SelectObject(mem_dc, old_obj);
                let _ = DeleteObject(hbmp.into());
                let _ = DeleteDC(mem_dc);
                ReleaseDC(None, screen_dc);
                return Err(format!("BitBlt capture error: {err}"));
            }

            let mut bmi = BITMAPINFO {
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

            let byte_len = (width as usize) * (height as usize) * 4;
            let mut buffer = vec![0u8; byte_len];
            let copied_lines = GetDIBits(
                mem_dc,
                hbmp,
                0,
                height as u32,
                Some(buffer.as_mut_ptr().cast::<c_void>()),
                &mut bmi,
                DIB_RGB_COLORS,
            );

            let _ = SelectObject(mem_dc, old_obj);
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);

            if copied_lines == 0 {
                return Err("GetDIBits failed to read pixel data.".to_string());
            }

            Ok(buffer)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn cursor_monitor_output_idx(_monitors: &[MonitorInfo]) -> Option<u32> {
        None
    }

    pub fn capture_rect_bgra(
        _left: i32,
        _top: i32,
        _width: i32,
        _height: i32,
    ) -> Result<Vec<u8>, String> {
        Err("Screenshot capture is only supported on Windows.".to_string())
    }

    pub fn copy_dib_to_clipboard(_dib: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// Always selects the monitor the user is currently on, independent of the video recording
/// `monitorMode` setting: cursor monitor (`GetCursorPos`) first, then foreground window monitor
/// (shell/taskbar classes excluded), falling back to the primary display (`#0`).
pub(crate) fn select_active_monitor(
    monitors: &[MonitorInfo],
    cursor_idx: Option<u32>,
    foreground_idx: Option<u32>,
) -> Option<MonitorInfo> {
    if monitors.is_empty() {
        return None;
    }
    cursor_idx
        .and_then(|idx| monitors.iter().find(|m| m.output_idx == idx))
        .or_else(|| foreground_idx.and_then(|idx| monitors.iter().find(|m| m.output_idx == idx)))
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.iter().find(|m| m.output_idx == 0))
        .or_else(|| monitors.first())
        .cloned()
}

/// Captures the active monitor directly via Win32 GDI `BitBlt` (no FFmpeg spawn),
/// independent of the video recording `monitorMode` setting, saves
/// `{App}_{YYYY-MM-DD}_{HH-MM-SS}.png` into `clipsDir`, fires sound + capture-excluded
/// Win32 badge (`Screenshot Saved`), and emits `clip-saved` so the gallery updates immediately.
pub async fn capture_screenshot(app: &AppHandle) -> Result<ClipSavePayload, String> {
    let state = app.state::<AppState>();
    let settings = state.current_settings();
    let clips_dir = PathBuf::from(&settings.clips_dir);
    let clips_dir_task = clips_dir.clone();
    let copy_to_clipboard = settings.copy_screenshot_to_clipboard;
    let started = Instant::now();
    let app_prefix = tokio::task::spawn_blocking(clipper::foreground_app_prefix)
        .await
        .unwrap_or_else(|_| "Desktop".to_string());
    let app_prefix_for_task = app_prefix.clone();
    let privacy_mask_blacklist = if settings.privacy_blacklist_mode
        == crate::settings::PrivacyBlacklistMode::Mask
        && !settings.privacy_blacklist.is_empty()
    {
        settings.privacy_blacklist.clone()
    } else {
        Vec::new()
    };

    let (target_idx, width, height, output_path) =
        tokio::task::spawn_blocking(move || -> Result<(u32, u32, u32, PathBuf), String> {
            let monitors = monitor::list_monitors();
            let cursor_idx = imp::cursor_monitor_output_idx(&monitors);
            let fg_idx = monitor::foreground_monitor_output_idx(&monitors);
            let mon = select_active_monitor(&monitors, cursor_idx, fg_idx)
                .ok_or_else(|| "No active monitor found.".to_string())?;
            let w = (mon.right - mon.left).max(1);
            let h = (mon.bottom - mon.top).max(1);

            let mut bgra = imp::capture_rect_bgra(mon.left, mon.top, w, h)?;
            if !privacy_mask_blacklist.is_empty() {
                let mut pid_cache = crate::privacy_mask::PidExeCache::new();
                let snap = crate::privacy_mask::scan_all_monitors_window_masks(
                    &monitors,
                    &privacy_mask_blacklist,
                    &mut pid_cache,
                );
                if let Some(rects) = snap.masks_by_monitor.get(&mon.output_idx) {
                    if !rects.is_empty() {
                        paint_black_mask_rects_bgra(&mut bgra, w as u32, h as u32, rects);
                    }
                }
            }
            if copy_to_clipboard {
                if let Ok(dib) = build_cf_dib_bytes(&bgra, w as u32, h as u32) {
                    let _ = imp::copy_dib_to_clipboard(&dib);
                }
            }
            let png_bytes = encode_bgra_to_png(&bgra, w as u32, h as u32)?;

            let shots_dir = library::screenshots_subdir(&clips_dir_task);
            std::fs::create_dir_all(&shots_dir)
                .map_err(|err| format!("Failed to create screenshots folder: {err}"))?;
            let output_path =
                clipper::generate_unique_media_path(&shots_dir, &app_prefix_for_task, "png");
            write_png_atomic(&output_path, &png_bytes)?;

            Ok((mon.output_idx, w as u32, h as u32, output_path))
        })
        .await
        .map_err(|err| format!("Screenshot task error: {err}"))??;

    // Trigger instant audio + capture-excluded corner badge (`WDA_EXCLUDEFROMCAPTURE` prevents leaks).
    let label_prefix = app_prefix;
    if settings.sound_enabled {
        sound::play_clip_saved_chime(settings.sound_volume_pct, &settings.custom_sound_path);
    }
    if settings.overlay_enabled {
        let subtitle = format!("{width}×{height} · {label_prefix}");
        let title = crate::i18n::strings(&settings.language).screenshot_saved_title;
        overlay::show_overlay_badge(
            target_idx,
            settings.overlay_corner,
            settings.overlay_scale_pct,
            settings.overlay_custom_image_path.clone(),
            title.to_string(),
            subtitle,
        );
    }

    let item = library::build_screenshot_item_in_root(&clips_dir, &output_path, width, height)?;
    let mut pruned_count = 0usize;
    if settings.storage_limit_include_screenshots && settings.max_storage_gb > 0 {
        let fav_ids = app
            .try_state::<crate::library_meta::LibraryMetaManager>()
            .map(|m| m.favorite_ids());
        let pruned_ids = library::enforce_storage_limit_with_favorites(
            &clips_dir,
            settings.max_storage_gb,
            true,
            Some(&output_path),
            fav_ids.as_ref(),
        );
        pruned_count = pruned_ids.len();
        if !pruned_ids.is_empty() {
            if let Some(meta) = app.try_state::<crate::library_meta::LibraryMetaManager>() {
                meta.remove_ids(&pruned_ids);
            }
            let _ = app.emit(crate::library_meta::LIBRARY_META_CHANGED_EVENT, ());
        }
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let payload = clipper::build_clip_saved_payload(item, 0, elapsed_ms, pruned_count);

    let _ = app.emit(CLIP_SAVED_EVENT, &payload);
    Ok(payload)
}

/// Resolves normalized `0..1` coordinates against `(src_w, src_h)` into exact pixel integers
/// `(x, y, w, h)` for lossless PNG cropping (no even-pixel requirement; enforces `>= 8×8`
/// when the source image is at least `8×8`, otherwise `>= 1×1`).
pub fn resolve_png_crop_pixels(
    region: clipper::CropRegion,
    src_w: u32,
    src_h: u32,
) -> Result<(u32, u32, u32, u32), String> {
    if !region.x.is_finite()
        || !region.y.is_finite()
        || !region.width.is_finite()
        || !region.height.is_finite()
    {
        return Err("Invalid crop coordinates.".to_string());
    }
    if src_w == 0 || src_h == 0 {
        return Err("Invalid image dimensions.".to_string());
    }
    let min_dim = if src_w >= 8 && src_h >= 8 { 8 } else { 1 };
    let nx = region.x.clamp(0.0, 1.0);
    let ny = region.y.clamp(0.0, 1.0);
    let nw = region.width.clamp(0.0, 1.0 - nx);
    let nh = region.height.clamp(0.0, 1.0 - ny);

    let x = (nx * src_w as f64).round().clamp(0.0, (src_w - 1) as f64) as u32;
    let y = (ny * src_h as f64).round().clamp(0.0, (src_h - 1) as f64) as u32;
    let w = ((nw * src_w as f64).round() as u32).min(src_w - x);
    let h = ((nh * src_h as f64).round() as u32).min(src_h - y);

    if w < min_dim || h < min_dim {
        return Err(format!(
            "Crop selection is too small (minimum {min_dim}×{min_dim} pixels)."
        ));
    }
    Ok((x, y, w, h))
}

fn decode_png_pixels(path: &Path) -> Result<(u32, u32, png::ColorType, Vec<u8>), String> {
    let file =
        std::fs::File::open(path).map_err(|err| format!("Failed to open image file: {err}"))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("Failed to read PNG header: {err}"))?;
    let header_info = reader.info();
    if header_info.width == 0
        || header_info.height == 0
        || header_info.width > 4096
        || header_info.height > 4096
    {
        return Err(format!(
            "Unsupported PNG dimensions ({}x{}, max 4096x4096).",
            header_info.width, header_info.height
        ));
    }
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "Failed to determine PNG buffer size.".to_string())?;
    let mut decoded = vec![0u8; buf_size];
    let info = reader
        .next_frame(&mut decoded)
        .map_err(|err| format!("Failed to decode PNG frame: {err}"))?;
    decoded.truncate(info.buffer_size());
    Ok((info.width, info.height, info.color_type, decoded))
}

fn color_type_bpp(color_type: png::ColorType) -> Result<usize, String> {
    match color_type {
        png::ColorType::Grayscale => Ok(1),
        png::ColorType::GrayscaleAlpha => Ok(2),
        png::ColorType::Rgb => Ok(3),
        png::ColorType::Rgba => Ok(4),
        png::ColorType::Indexed => Err("Indexed PNG format is not supported.".to_string()),
    }
}

/// Crops a PNG losslessly without even-pixel rounding, preserving the original color type.
pub fn crop_png_lossless_bytes(
    source_path: &Path,
    region: clipper::CropRegion,
) -> Result<(Vec<u8>, u32, u32), String> {
    let (src_w, src_h, color_type, pixels) = decode_png_pixels(source_path)?;
    let bpp = color_type_bpp(color_type)?;
    let (x, y, w, h) = resolve_png_crop_pixels(region, src_w, src_h)?;
    let src_stride = (src_w as usize) * bpp;
    let dst_stride = (w as usize) * bpp;
    let x_byte = (x as usize) * bpp;

    let mut cropped = Vec::with_capacity(dst_stride * (h as usize));
    for row in y..(y + h) {
        let start = (row as usize) * src_stride + x_byte;
        cropped.extend_from_slice(&pixels[start..start + dst_stride]);
    }

    let mut out = Vec::with_capacity(cropped.len() / 2 + 1024);
    {
        let writer = BufWriter::new(&mut out);
        let mut encoder = png::Encoder::new(writer, w, h);
        encoder.set_color(color_type);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut png_writer = encoder
            .write_header()
            .map_err(|err| format!("Failed to write cropped PNG header: {err}"))?;
        png_writer
            .write_image_data(&cropped)
            .map_err(|err| format!("Failed to compress cropped PNG data: {err}"))?;
    }
    Ok((out, w, h))
}

fn generate_cropped_png_path(shots_dir: &Path, source_path: &Path) -> PathBuf {
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Screenshot");
    let first = shots_dir.join(format!("{stem}_crop.png"));
    if !first.exists() {
        return first;
    }
    for idx in 2..=999 {
        let candidate = shots_dir.join(format!("{stem}_crop_{idx}.png"));
        if !candidate.exists() {
            return candidate;
        }
    }
    shots_dir.join(format!("{stem}_crop_new.png"))
}

/// Saves a lossless PNG crop either atomically over the original file (`overwrite == true`)
/// or as `<root>/screenshots/<stem>_crop.png`.
pub fn crop_screenshot_file(
    root_dir: &Path,
    source_path: &Path,
    region: clipper::CropRegion,
    overwrite: bool,
) -> Result<library::ClipItem, String> {
    let canonical = library::ensure_path_within_dir(root_dir, source_path)?;
    let (png_bytes, w, h) = crop_png_lossless_bytes(&canonical, region)?;

    let dest_path = if overwrite {
        // Preserve caller's display path format (avoiding Windows `\\?\` verbatim prefix)
        // so frontend cache-busting keys stay consistent with `list_clips`.
        source_path.to_path_buf()
    } else {
        let shots_dir = library::screenshots_subdir(root_dir);
        std::fs::create_dir_all(&shots_dir)
            .map_err(|err| format!("Failed to create screenshots folder: {err}"))?;
        generate_cropped_png_path(&shots_dir, &canonical)
    };

    if overwrite {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let part = dest_path.with_extension(format!("crop.{nonce}.part.png"));
        let backup = dest_path.with_extension(format!("old.{nonce}.bak"));
        let _ = std::fs::remove_file(&backup);
        std::fs::write(&part, &png_bytes)
            .map_err(|err| format!("Failed to write cropped PNG: {err}"))?;
        let rename_retry = |from: &Path, to: &Path| {
            let mut last = None;
            for attempt in 0..5 {
                match std::fs::rename(from, to) {
                    Ok(()) => return Ok(()),
                    Err(err) => {
                        last = Some(err);
                        if attempt < 4 {
                            std::thread::sleep(std::time::Duration::from_millis(40));
                        }
                    }
                }
            }
            Err(last.unwrap_or_else(|| {
                std::io::Error::other("rename failed")
            }))
        };
        rename_retry(&dest_path, &backup)
            .map_err(|err| format!("Failed to back up original screenshot: {err}"))?;
        if let Err(err) = rename_retry(&part, &dest_path) {
            let _ = rename_retry(&backup, &dest_path);
            let _ = std::fs::remove_file(&part);
            return Err(format!("Failed to replace original screenshot: {err}"));
        }
        let _ = std::fs::remove_file(&backup);
        library::remove_cached_sidecars(root_dir, &dest_path);
    } else {
        write_png_atomic(&dest_path, &png_bytes)?;
    }

    library::build_screenshot_item_in_root(root_dir, &dest_path, w, h)
}

/// Crops a PNG region directly in memory and copies it to the Windows clipboard as `CF_DIB`.
pub fn copy_cropped_png_to_clipboard(
    root_dir: &Path,
    source_path: &Path,
    region: clipper::CropRegion,
) -> Result<(), String> {
    let canonical = library::ensure_path_within_dir(root_dir, source_path)?;
    let (src_w, src_h, color_type, pixels) = decode_png_pixels(&canonical)?;
    let bpp = color_type_bpp(color_type)?;
    let (x, y, w, h) = resolve_png_crop_pixels(region, src_w, src_h)?;
    let src_stride = (src_w as usize) * bpp;

    let mut bgra = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for row in y..(y + h) {
        let row_start = (row as usize) * src_stride + (x as usize) * bpp;
        let row_slice = &pixels[row_start..row_start + (w as usize) * bpp];
        match color_type {
            png::ColorType::Rgb => {
                for px in row_slice.chunks_exact(3) {
                    bgra.extend_from_slice(&[px[2], px[1], px[0], 255]);
                }
            }
            png::ColorType::Rgba => {
                for px in row_slice.chunks_exact(4) {
                    bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
                }
            }
            png::ColorType::Grayscale => {
                for &g in row_slice {
                    bgra.extend_from_slice(&[g, g, g, 255]);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for px in row_slice.chunks_exact(2) {
                    bgra.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
            }
            png::ColorType::Indexed => unreachable!(),
        }
    }

    let dib = build_cf_dib_bytes(&bgra, w, h)?;
    imp::copy_dib_to_clipboard(&dib)
}

/// Decodes a PNG file from disk and copies it to the Windows clipboard as `CF_DIB`
/// using the existing `png` crate and Win32 clipboard helpers (zero extra dependencies).
pub fn copy_png_file_to_clipboard(path: &Path) -> Result<(), String> {
    let (width, height, color_type, pixels) = decode_png_pixels(path)?;
    let count = (width as usize) * (height as usize);
    let mut bgra = Vec::with_capacity(count * 4);

    match color_type {
        png::ColorType::Rgb => {
            for px in pixels.chunks_exact(3) {
                bgra.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
        png::ColorType::Rgba => {
            for px in pixels.chunks_exact(4) {
                bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in &pixels {
                bgra.extend_from_slice(&[g, g, g, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in pixels.chunks_exact(2) {
                bgra.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        png::ColorType::Indexed => {
            return Err("Indexed PNG format is not supported for clipboard copy.".to_string());
        }
    }

    let dib = build_cf_dib_bytes(&bgra, width, height)?;
    imp::copy_dib_to_clipboard(&dib)
}

#[cfg(all(test, windows))]
pub(crate) fn capture_active_monitor_png_for_test(
    out_dir: &Path,
) -> Result<(u32, u32, PathBuf), String> {
    let monitors = monitor::list_monitors();
    let cursor_idx = imp::cursor_monitor_output_idx(&monitors);
    let fg_idx = monitor::foreground_monitor_output_idx(&monitors);
    let mon = select_active_monitor(&monitors, cursor_idx, fg_idx)
        .ok_or_else(|| "No active monitor found.".to_string())?;
    let w = (mon.right - mon.left).max(1);
    let h = (mon.bottom - mon.top).max(1);
    let bgra = imp::capture_rect_bgra(mon.left, mon.top, w, h)?;
    let png_bytes = encode_bgra_to_png(&bgra, w as u32, h as u32)?;
    std::fs::create_dir_all(out_dir)
        .map_err(|err| format!("Failed to create test screenshot dir: {err}"))?;
    let out_path = clipper::generate_unique_media_path(out_dir, "TestShot", "png");
    write_png_atomic(&out_path, &png_bytes)?;
    Ok((w as u32, h as u32, out_path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn encodes_bgra_buffer_to_valid_png_with_expected_dimensions() {
        let width = 8u32;
        let height = 4u32;
        let mut bgra = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                // B, G, R, A
                bgra.extend_from_slice(&[(x * 30) as u8, (y * 60) as u8, 220, 255]);
            }
        }

        let png_bytes = encode_bgra_to_png(&bgra, width, height).unwrap();
        assert_eq!(&png_bytes[0..8], b"\x89PNG\r\n\x1a\n");

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_png_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Desktop_2026-12-25_23-10-00.png");
        write_png_atomic(&path, &png_bytes).unwrap();

        assert_eq!(library::parse_png_dimensions(&path), Some((width, height)));
        let item = library::build_screenshot_item(&path, width, height).unwrap();
        assert_eq!(item.media_kind, library::MediaKind::Screenshot);
        assert_eq!(item.width, Some(width));
        assert_eq!(item.height, Some(height));
        assert_eq!(item.thumbnail_path.as_deref(), Some(item.path.as_str()));

        // Verify full decode succeeds cleanly.
        let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut decoded).unwrap();
        assert_eq!(info.width, width);
        assert_eq!(info.height, height);
        assert_eq!(decoded[0], 220); // first pixel R

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_bottom_up_cf_dib_header_and_pixels_for_clipboard() {
        // 2x2 top-down BGRA: row0=[red, green], row1=[blue, white]
        let bgra = vec![
            0, 0, 255, 128,   0, 255, 0, 128,
            255, 0, 0, 128,   255, 255, 255, 128,
        ];
        let dib = build_cf_dib_bytes(&bgra, 2, 2).unwrap();
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
        // Bottom-up row 0 in DIB must be original row 1 (blue first, alpha forced 255).
        assert_eq!(&dib[40..44], &[255, 0, 0, 255]);
        assert_eq!(&dib[48..52], &[0, 0, 255, 255]);
    }

    #[test]
    fn selects_active_monitor_by_cursor_then_foreground_then_primary() {
        let monitors = vec![
            MonitorInfo {
                output_idx: 0,
                device_name: "\\\\.\\DISPLAY1".to_string(),
                display_name: "Display 1".to_string(),
                width: 2560,
                height: 1440,
                native_width: 2560,
                native_height: 1440,
                refresh_hz: 180,
                is_primary: true,
                left: 0,
                top: 0,
                right: 2560,
                bottom: 1440,
            },
            MonitorInfo {
                output_idx: 1,
                device_name: "\\\\.\\DISPLAY2".to_string(),
                display_name: "Display 2".to_string(),
                width: 1920,
                height: 1080,
                native_width: 1920,
                native_height: 1080,
                refresh_hz: 60,
                is_primary: false,
                left: 2560,
                top: 0,
                right: 4480,
                bottom: 1080,
            },
        ];

        // Cursor monitor takes highest priority over foreground window.
        assert_eq!(select_active_monitor(&monitors, Some(1), Some(0)).unwrap().output_idx, 1);
        // If cursor is unavailable or invalid, fall back to foreground window monitor.
        assert_eq!(select_active_monitor(&monitors, None, Some(1)).unwrap().output_idx, 1);
        assert_eq!(select_active_monitor(&monitors, Some(99), Some(1)).unwrap().output_idx, 1);
        // If neither cursor nor non-shell foreground window resolves, fall back to primary (#0).
        assert_eq!(select_active_monitor(&monitors, None, None).unwrap().output_idx, 0);
        assert!(select_active_monitor(&[], Some(0), Some(1)).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn captures_real_small_gdi_rect_to_png_without_captureblt() {
        let monitors = monitor::list_monitors();
        let mon = monitors.iter().find(|m| m.is_primary).expect("primary monitor");
        let bgra = imp::capture_rect_bgra(mon.left, mon.top, 64, 64).unwrap();
        let png_bytes = encode_bgra_to_png(&bgra, 64, 64).unwrap();
        assert_eq!(&png_bytes[0..8], b"\x89PNG\r\n\x1a\n");
        assert!(png_bytes.len() > 64);
    }

    #[test]
    fn crops_png_losslessly_with_odd_dimensions_and_bounds_check() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("clipper_png_crop_test_{nonce}"));
        let shots_dir = library::screenshots_subdir(&root);
        std::fs::create_dir_all(&shots_dir).unwrap();

        // Build a 100×80 test PNG where pixel (x, y) has RGB = (x, y, 200).
        let w = 100u32;
        let h = 80u32;
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                bgra.extend_from_slice(&[200u8, y as u8, x as u8, 255]);
            }
        }
        let src_path = shots_dir.join("Source_2026-12-26_12-00-00.png");
        write_png_atomic(&src_path, &encode_bgra_to_png(&bgra, w, h).unwrap()).unwrap();

        // Odd pixel region: x=11, y=13, width=37, height=29 (verifies no even rounding!).
        let odd_region = clipper::CropRegion {
            x: 11.0 / 100.0,
            y: 13.0 / 80.0,
            width: 37.0 / 100.0,
            height: 29.0 / 80.0,
            ..Default::default()
        };
        let (rx, ry, rw, rh) = resolve_png_crop_pixels(odd_region, w, h).unwrap();
        assert_eq!((rx, ry, rw, rh), (11, 13, 37, 29));

        let cropped_item = crop_screenshot_file(&root, &src_path, odd_region, false).unwrap();
        assert_eq!(cropped_item.width, Some(37));
        assert_eq!(cropped_item.height, Some(29));
        assert!(cropped_item.file_name.ends_with("_crop.png"));
        assert!(PathBuf::from(&cropped_item.path).starts_with(&shots_dir));

        let (cw, ch, ctype, cpix) = decode_png_pixels(Path::new(&cropped_item.path)).unwrap();
        assert_eq!((cw, ch, ctype), (37, 29, png::ColorType::Rgb));
        // Top-left pixel of crop must match original (11, 13) exactly.
        assert_eq!(&cpix[0..3], &[11, 13, 200]);

        // Reject tiny region (< 8×8 on >= 8×8 image).
        let tiny = clipper::CropRegion {
            x: 0.0,
            y: 0.0,
            width: 0.02,
            height: 0.02,
            ..Default::default()
        };
        assert!(resolve_png_crop_pixels(tiny, w, h).is_err());

        // Overwrite replaces original atomically.
        let overwritten = crop_screenshot_file(&root, &src_path, odd_region, true).unwrap();
        assert_eq!(overwritten.path, src_path.to_string_lossy());
        assert_eq!(overwritten.width, Some(37));
        assert_eq!(overwritten.height, Some(29));
        assert_eq!(library::parse_png_dimensions(&src_path), Some((37, 29)));

        let _ = std::fs::remove_dir_all(&root);
    }
}
