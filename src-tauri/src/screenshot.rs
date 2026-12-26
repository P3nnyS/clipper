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
    let part = path.with_extension("part.png");
    std::fs::write(&part, png_bytes)
        .map_err(|err| format!("Failed to write screenshot file: {err}"))?;
    if let Err(err) = std::fs::rename(&part, path) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("Failed to move screenshot to final location: {err}"));
    }
    Ok(())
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

            let _ = EmptyClipboard();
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
    let app_prefix = clipper::foreground_app_prefix();

    let (target_idx, width, height, output_path) =
        tokio::task::spawn_blocking(move || -> Result<(u32, u32, u32, PathBuf), String> {
            let monitors = monitor::list_monitors();
            let cursor_idx = imp::cursor_monitor_output_idx(&monitors);
            let fg_idx = monitor::foreground_monitor_output_idx(&monitors);
            let mon = select_active_monitor(&monitors, cursor_idx, fg_idx)
                .ok_or_else(|| "No active monitor found.".to_string())?;
            let w = (mon.right - mon.left).max(1);
            let h = (mon.bottom - mon.top).max(1);

            let bgra = imp::capture_rect_bgra(mon.left, mon.top, w, h)?;
            if copy_to_clipboard {
                if let Ok(dib) = build_cf_dib_bytes(&bgra, w as u32, h as u32) {
                    let _ = imp::copy_dib_to_clipboard(&dib);
                }
            }
            let png_bytes = encode_bgra_to_png(&bgra, w as u32, h as u32)?;

            let shots_dir = library::screenshots_subdir(&clips_dir_task);
            std::fs::create_dir_all(&shots_dir)
                .map_err(|err| format!("Failed to create screenshots folder: {err}"))?;
            let output_path = clipper::generate_unique_media_path(&shots_dir, &app_prefix, "png");
            write_png_atomic(&output_path, &png_bytes)?;

            Ok((mon.output_idx, w as u32, h as u32, output_path))
        })
        .await
        .map_err(|err| format!("Screenshot task error: {err}"))??;

    // Trigger instant audio + capture-excluded corner badge (`WDA_EXCLUDEFROMCAPTURE` prevents leaks).
    let label_prefix = clipper::foreground_app_prefix();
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
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let payload = clipper::build_clip_saved_payload(item, 0, elapsed_ms, 0);

    let _ = app.emit(CLIP_SAVED_EVENT, &payload);
    Ok(payload)
}

/// Decodes a PNG file from disk and copies it to the Windows clipboard as `CF_DIB`
/// using the existing `png` crate and Win32 clipboard helpers (zero extra dependencies).
pub fn copy_png_file_to_clipboard(path: &Path) -> Result<(), String> {
    let file =
        std::fs::File::open(path).map_err(|err| format!("Failed to open image file: {err}"))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("Failed to read PNG header: {err}"))?;
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "Failed to determine PNG buffer size.".to_string())?;
    let mut decoded = vec![0u8; buf_size];
    let info = reader
        .next_frame(&mut decoded)
        .map_err(|err| format!("Failed to decode PNG frame: {err}"))?;
    let pixels = &decoded[..info.buffer_size()];
    let count = (info.width as usize) * (info.height as usize);
    let mut bgra = Vec::with_capacity(count * 4);

    match info.color_type {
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
            for &g in pixels {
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

    let dib = build_cf_dib_bytes(&bgra, info.width, info.height)?;
    imp::copy_dib_to_clipboard(&dib)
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
}
