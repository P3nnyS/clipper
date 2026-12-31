use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

/// Integer virtual-screen rectangle `(left, top, right, bottom)` matching Win32/DWM coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PixelRect {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn is_valid(&self) -> bool {
        self.right > self.left && self.bottom > self.top
    }
}

/// Monitor-normalized rectangle (`0.0..=1.0`) so DPI scaling (e.g. 125% Display 2) stays exact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NormalizedMaskRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl NormalizedMaskRect {
    pub fn to_frame_rect(self, frame_w: u32, frame_h: u32) -> Option<(i32, i32, i32, i32)> {
        let fw = frame_w as f32;
        let fh = frame_h as f32;
        let left = (self.x0 * fw).floor().clamp(0.0, fw) as i32;
        let top = (self.y0 * fh).floor().clamp(0.0, fh) as i32;
        let right = (self.x1 * fw).ceil().clamp(0.0, fw) as i32;
        let bottom = (self.y1 * fh).ceil().clamp(0.0, fh) as i32;
        if right > left && bottom > top {
            Some((left, top, right, bottom))
        } else {
            None
        }
    }
}

#[derive(Debug, Default)]
pub struct PrivacyMaskState {
    has_rects: AtomicBool,
    target_output_idx: AtomicU32,
    rects: Mutex<Vec<NormalizedMaskRect>>,
}

impl PrivacyMaskState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Single relaxed atomic check — ~0 overhead when no blacklisted window is visible.
    #[inline]
    pub fn has_rects(&self) -> bool {
        self.has_rects.load(Ordering::Relaxed)
    }

    pub fn set_target_output_idx(&self, output_idx: u32) {
        self.target_output_idx.store(output_idx, Ordering::Relaxed);
    }

    pub fn target_output_idx(&self) -> u32 {
        self.target_output_idx.load(Ordering::Relaxed)
    }

    pub fn set_rects(&self, next: Vec<NormalizedMaskRect>) {
        let non_empty = !next.is_empty();
        if let Ok(mut guard) = self.rects.lock() {
            *guard = next;
        }
        self.has_rects.store(non_empty, Ordering::Release);
    }

    pub fn clear(&self) {
        if self.has_rects.swap(false, Ordering::Release) {
            if let Ok(mut guard) = self.rects.lock() {
                guard.clear();
            }
        }
    }

    pub fn snapshot_rects(&self) -> Vec<NormalizedMaskRect> {
        if !self.has_rects() {
            return Vec::new();
        }
        self.rects.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

pub fn rect_intersect(a: PixelRect, b: PixelRect) -> Option<PixelRect> {
    let left = a.left.max(b.left);
    let top = a.top.max(b.top);
    let right = a.right.min(b.right);
    let bottom = a.bottom.min(b.bottom);
    if right > left && bottom > top {
        Some(PixelRect {
            left,
            top,
            right,
            bottom,
        })
    } else {
        None
    }
}

/// Subtracts `occluder` from `subject`, returning 0..=4 non-overlapping visible strips.
pub fn rect_subtract(subject: PixelRect, occluder: PixelRect) -> Vec<PixelRect> {
    let Some(hit) = rect_intersect(subject, occluder) else {
        return vec![subject];
    };
    let mut out = Vec::with_capacity(4);
    // Top strip
    if hit.top > subject.top {
        out.push(PixelRect {
            left: subject.left,
            top: subject.top,
            right: subject.right,
            bottom: hit.top,
        });
    }
    // Bottom strip
    if hit.bottom < subject.bottom {
        out.push(PixelRect {
            left: subject.left,
            top: hit.bottom,
            right: subject.right,
            bottom: subject.bottom,
        });
    }
    // Left middle strip
    if hit.left > subject.left {
        out.push(PixelRect {
            left: subject.left,
            top: hit.top,
            right: hit.left,
            bottom: hit.bottom,
        });
    }
    // Right middle strip
    if hit.right < subject.right {
        out.push(PixelRect {
            left: hit.right,
            top: hit.top,
            right: subject.right,
            bottom: hit.bottom,
        });
    }
    out
}

/// Walks windows in top-to-bottom Z-order inside `monitor_bounds`.
/// Normal opaque windows occlude blacklisted windows behind them so foreground apps/games
/// remain completely visible while only exposed strips of blacklisted windows are blacked out.
/// Each input tuple is `(window_rect, is_blacklisted, is_opaque_occluder)`.
pub fn compute_visible_masked_rects(
    windows_top_to_bottom: &[(PixelRect, bool, bool)],
    monitor_bounds: PixelRect,
) -> Vec<NormalizedMaskRect> {
    let mon_w = monitor_bounds.width();
    let mon_h = monitor_bounds.height();
    if mon_w <= 0 || mon_h <= 0 {
        return Vec::new();
    }

    let mut occluders: Vec<PixelRect> = Vec::new();
    let mut masked_pixel_rects: Vec<PixelRect> = Vec::new();

    for &(raw_rect, is_blacklisted, is_occluder) in windows_top_to_bottom {
        let Some(clipped) = rect_intersect(raw_rect, monitor_bounds) else {
            continue;
        };
        if is_blacklisted {
            let mut visible = vec![clipped];
            for &occ in &occluders {
                let mut next = Vec::with_capacity(visible.len() + 3);
                for piece in visible {
                    next.extend(rect_subtract(piece, occ));
                }
                visible = next;
                if visible.is_empty() {
                    break;
                }
            }
            masked_pixel_rects.extend(visible);
        }
        if is_occluder {
            occluders.push(clipped);
        }
    }

    masked_pixel_rects
        .into_iter()
        .filter(PixelRect::is_valid)
        .map(|r| NormalizedMaskRect {
            x0: ((r.left - monitor_bounds.left) as f32 / mon_w as f32).clamp(0.0, 1.0),
            y0: ((r.top - monitor_bounds.top) as f32 / mon_h as f32).clamp(0.0, 1.0),
            x1: ((r.right - monitor_bounds.left) as f32 / mon_w as f32).clamp(0.0, 1.0),
            y1: ((r.bottom - monitor_bounds.top) as f32 / mon_h as f32).clamp(0.0, 1.0),
        })
        .collect()
}

#[derive(Debug, Default)]
pub struct WindowMaskSnapshot {
    pub rects: Vec<NormalizedMaskRect>,
    pub matched_apps: Vec<String>,
    pub has_visible_blacklisted: bool,
}

#[cfg(target_os = "windows")]
pub fn scan_blacklisted_window_masks(
    monitor_bounds: PixelRect,
    blacklist: &[String],
) -> WindowMaskSnapshot {
    use std::collections::HashMap;
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;
    use std::sync::OnceLock;
    use windows::core::{BOOL, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };

    if blacklist.is_empty() || !monitor_bounds.is_valid() {
        return WindowMaskSnapshot::default();
    }

    type DwmGetWindowAttributeFn = unsafe extern "system" fn(
        hwnd: HWND,
        dw_attribute: u32,
        pv_attribute: *mut c_void,
        cb_attribute: u32,
    ) -> i32;

    static DWM_GET_ATTR: OnceLock<Option<DwmGetWindowAttributeFn>> = OnceLock::new();
    let dwm_fn = DWM_GET_ATTR.get_or_init(|| unsafe {
        let name: Vec<u16> = "dwmapi.dll\0".encode_utf16().collect();
        let hmod = LoadLibraryW(PCWSTR(name.as_ptr())).ok()?;
        let proc = GetProcAddress(hmod, windows::core::s!("DwmGetWindowAttribute"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, DwmGetWindowAttributeFn>(proc))
    });

    const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
    const DWMWA_CLOAKED: u32 = 14;

    struct ScanCtx<'a> {
        blacklist: &'a [String],
        monitor_bounds: PixelRect,
        dwm_fn: Option<DwmGetWindowAttributeFn>,
        pid_exe_cache: HashMap<u32, Option<String>>,
        z_windows: Vec<(PixelRect, bool, bool)>,
        matched_apps: Vec<String>,
        has_any_blacklisted: bool,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut ScanCtx<'_>);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }

        // Skip cloaked windows (other virtual desktops, hidden suspended UWP frames).
        if let Some(dwm) = ctx.dwm_fn {
            let mut cloaked: u32 = 0;
            if dwm(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            ) == 0
                && cloaked != 0
            {
                return BOOL(1);
            }
        }

        let mut class_buf = [0u16; 64];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        let class_name = if class_len > 0 {
            OsString::from_wide(&class_buf[..class_len as usize])
                .to_string_lossy()
                .into_owned()
        } else {
            String::new()
        };
        if matches!(
            class_name.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "ClipperInputOverlay"
                | "ClipperOverlayBadge"
                | "Windows.UI.Core.CoreWindow"
        ) {
            return BOOL(1);
        }

        let mut rect = RECT::default();
        let got_dwm_rect = ctx.dwm_fn.is_some_and(|dwm| {
            dwm(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            ) == 0
        });
        if !got_dwm_rect && GetWindowRect(hwnd, &mut rect).is_err() {
            return BOOL(1);
        }
        let px_rect = PixelRect {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        if !px_rect.is_valid() || rect_intersect(px_rect, ctx.monitor_bounds).is_none() {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return BOOL(1);
        }

        let exe_opt = if let Some(cached) = ctx.pid_exe_cache.get(&pid) {
            cached.clone()
        } else {
            let resolved = crate::recorder::resolve_window_exe_name(hwnd, pid);
            ctx.pid_exe_cache.insert(pid, resolved.clone());
            resolved
        };

        let matched_exe = exe_opt
            .as_deref()
            .filter(|exe| pid != std::process::id() && crate::recorder::is_process_blacklisted(exe, ctx.blacklist));

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let is_click_through_layered =
            (ex_style & WS_EX_LAYERED.0 != 0) && (ex_style & WS_EX_TRANSPARENT.0 != 0);

        let is_blacklisted = matched_exe.is_some();
        if let Some(exe) = matched_exe {
            ctx.has_any_blacklisted = true;
            if !ctx
                .matched_apps
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(exe))
            {
                ctx.matched_apps.push(exe.to_string());
            }
        }

        // Only non-transparent windows may occlude windows behind them.
        let is_occluder = !is_click_through_layered;
        ctx.z_windows.push((px_rect, is_blacklisted, is_occluder));
        let _ = PWSTR::null();
        BOOL(1)
    }

    let mut ctx = ScanCtx {
        blacklist,
        monitor_bounds,
        dwm_fn: *dwm_fn,
        pid_exe_cache: HashMap::new(),
        z_windows: Vec::with_capacity(64),
        matched_apps: Vec::new(),
        has_any_blacklisted: false,
    };

    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM((&mut ctx as *mut ScanCtx<'_>) as isize));
    }

    if !ctx.has_any_blacklisted {
        return WindowMaskSnapshot::default();
    }

    let rects = compute_visible_masked_rects(&ctx.z_windows, monitor_bounds);
    WindowMaskSnapshot {
        has_visible_blacklisted: !rects.is_empty(),
        rects,
        matched_apps: ctx.matched_apps,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn scan_blacklisted_window_masks(
    _monitor_bounds: PixelRect,
    _blacklist: &[String],
) -> WindowMaskSnapshot {
    WindowMaskSnapshot::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtracts_occluder_and_masks_only_exposed_background_strips() {
        let mon = PixelRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // Foreground Clipper/Game window covers center (400..1400, 200..800).
        let fg_game = PixelRect {
            left: 400,
            top: 200,
            right: 1400,
            bottom: 800,
        };
        // Background Chrome spans (200..1600, 100..900) — all 4 outer strips peek around fg_game!
        let bg_chrome = PixelRect {
            left: 200,
            top: 100,
            right: 1600,
            bottom: 900,
        };
        let masked = compute_visible_masked_rects(
            &[(fg_game, false, true), (bg_chrome, true, true)],
            mon,
        );
        assert_eq!(masked.len(), 4, "expected 4 exposed strips around foreground window");

        // Foreground center pixel (900, 500) must NOT be inside any masked rect!
        let fg_x = 900.0 / 1920.0;
        let fg_y = 500.0 / 1080.0;
        assert!(
            masked
                .iter()
                .all(|r| !(fg_x > r.x0 && fg_x < r.x1 && fg_y > r.y0 && fg_y < r.y1)),
            "foreground game center must stay unmasked"
        );

        // Exposed peeking edges of Chrome (250, 150) and (1500, 850) MUST be masked!
        for (px, py) in [(250.0, 150.0), (1500.0, 850.0), (250.0, 500.0), (1500.0, 500.0)] {
            let nx = px / 1920.0;
            let ny = py / 1080.0;
            assert!(
                masked
                    .iter()
                    .any(|r| nx >= r.x0 && nx <= r.x1 && ny >= r.y0 && ny <= r.y1),
                "expected peeking Chrome pixel ({px}, {py}) to be masked"
            );
        }

        // Completely occluded Chrome produces 0 mask rects.
        let full_cover = PixelRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(compute_visible_masked_rects(
            &[(full_cover, false, true), (bg_chrome, true, true)],
            mon
        )
        .is_empty());

        // Foreground transparent layered overlay does NOT punch holes in Chrome's mask.
        let transparent_hud = PixelRect {
            left: 300,
            top: 150,
            right: 600,
            bottom: 350,
        };
        let masked_under_hud = compute_visible_masked_rects(
            &[(transparent_hud, false, false), (bg_chrome, true, true)],
            mon,
        );
        assert_eq!(masked_under_hud.len(), 1);
    }

    #[test]
    fn maps_normalized_mask_rects_to_physical_frame_coordinates() {
        let r = NormalizedMaskRect {
            x0: 0.25,
            y0: 0.5,
            x1: 0.75,
            y1: 1.0,
        };
        assert_eq!(r.to_frame_rect(2560, 1440), Some((640, 720, 1920, 1440)));
        assert_eq!(r.to_frame_rect(1920, 1080), Some((480, 540, 1440, 1080)));
    }
}
