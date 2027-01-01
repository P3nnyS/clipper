use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::monitor::MonitorInfo;

const PID_CACHE_TTL: Duration = Duration::from_secs(5);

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

/// Short-lived PID -> exe basename cache preventing repeated `OpenProcess` calls on every frame/event.
#[derive(Debug, Default)]
pub struct PidExeCache {
    entries: HashMap<u32, (Option<String>, Instant)>,
}

impl PidExeCache {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(target_os = "windows")]
    pub fn resolve(
        &mut self,
        hwnd: windows::Win32::Foundation::HWND,
        pid: u32,
    ) -> Option<String> {
        let now = Instant::now();
        if let Some((cached, ts)) = self.entries.get(&pid) {
            if now.duration_since(*ts) < PID_CACHE_TTL {
                return cached.clone();
            }
        }
        let resolved = crate::recorder::resolve_window_exe_name(hwnd, pid);
        // Periodically prune stale entries if cache grows large.
        if self.entries.len() > 256 {
            self.entries
                .retain(|_, (_, ts)| now.duration_since(*ts) < PID_CACHE_TTL);
        }
        self.entries.insert(pid, (resolved.clone(), now));
        resolved
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Lock-free readable multi-monitor privacy mask map shared with `NativeWgc`.
/// Updating ALL monitors simultaneously guarantees zero-gap masking across `Auto Focus` hot-swaps.
#[derive(Debug, Default)]
pub struct PrivacyMaskState {
    has_any_rects: AtomicBool,
    masks_by_monitor: Mutex<HashMap<u32, Vec<NormalizedMaskRect>>>,
}

impl PrivacyMaskState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Single relaxed atomic check — ~0 overhead when no blacklisted window is visible anywhere.
    #[inline]
    pub fn has_rects(&self) -> bool {
        self.has_any_rects.load(Ordering::Relaxed)
    }

    pub fn set_all_monitors(&self, next: HashMap<u32, Vec<NormalizedMaskRect>>) {
        let non_empty = next.values().any(|v| !v.is_empty());
        if let Ok(mut guard) = self.masks_by_monitor.lock() {
            *guard = next;
        }
        self.has_any_rects.store(non_empty, Ordering::Release);
    }

    #[cfg(test)]
    pub fn set_rects_for_monitor(&self, output_idx: u32, rects: Vec<NormalizedMaskRect>) {
        if let Ok(mut guard) = self.masks_by_monitor.lock() {
            if rects.is_empty() {
                guard.remove(&output_idx);
            } else {
                guard.insert(output_idx, rects);
            }
            let non_empty = guard.values().any(|v| !v.is_empty());
            self.has_any_rects.store(non_empty, Ordering::Release);
        }
    }

    pub fn clear(&self) {
        if self.has_any_rects.swap(false, Ordering::Release) {
            if let Ok(mut guard) = self.masks_by_monitor.lock() {
                guard.clear();
            }
        }
    }

    pub fn snapshot_rects_for_monitor(&self, output_idx: u32) -> Vec<NormalizedMaskRect> {
        if !self.has_rects() {
            return Vec::new();
        }
        self.masks_by_monitor
            .lock()
            .ok()
            .and_then(|g| g.get(&output_idx).cloned())
            .unwrap_or_default()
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
    if hit.top > subject.top {
        out.push(PixelRect {
            left: subject.left,
            top: subject.top,
            right: subject.right,
            bottom: hit.top,
        });
    }
    if hit.bottom < subject.bottom {
        out.push(PixelRect {
            left: subject.left,
            top: hit.bottom,
            right: subject.right,
            bottom: subject.bottom,
        });
    }
    if hit.left > subject.left {
        out.push(PixelRect {
            left: subject.left,
            top: hit.top,
            right: hit.left,
            bottom: hit.bottom,
        });
    }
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
/// Each tuple is `(window_rect, is_blacklisted, is_opaque_occluder)`.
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

/// Computes mask maps for ALL connected monitors from a single Z-order window snapshot.
pub fn compute_all_monitors_masked_rects(
    windows_top_to_bottom: &[(PixelRect, bool, bool)],
    monitors: &[MonitorInfo],
) -> HashMap<u32, Vec<NormalizedMaskRect>> {
    let mut out = HashMap::with_capacity(monitors.len());
    for mon in monitors {
        let bounds = PixelRect {
            left: mon.left,
            top: mon.top,
            right: mon.right,
            bottom: mon.bottom,
        };
        let rects = compute_visible_masked_rects(windows_top_to_bottom, bounds);
        if !rects.is_empty() {
            out.insert(mon.output_idx, rects);
        }
    }
    out
}

#[derive(Debug, Default)]
pub struct AllMonitorMaskSnapshot {
    pub masks_by_monitor: HashMap<u32, Vec<NormalizedMaskRect>>,
    pub matched_apps: Vec<String>,
    pub has_visible_blacklisted: bool,
}

#[cfg(target_os = "windows")]
pub fn scan_all_monitors_window_masks(
    monitors: &[MonitorInfo],
    blacklist: &[String],
    pid_cache: &mut PidExeCache,
) -> AllMonitorMaskSnapshot {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;
    use std::sync::OnceLock;
    use windows::core::{BOOL, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };

    if blacklist.is_empty() || monitors.is_empty() {
        return AllMonitorMaskSnapshot::default();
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
        let hmod = LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let proc = GetProcAddress(hmod, windows::core::s!("DwmGetWindowAttribute"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, DwmGetWindowAttributeFn>(proc))
    });

    const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
    const DWMWA_CLOAKED: u32 = 14;

    struct ScanCtx<'a> {
        blacklist: &'a [String],
        dwm_fn: Option<DwmGetWindowAttributeFn>,
        pid_cache: &'a mut PidExeCache,
        z_windows: Vec<(PixelRect, bool, bool)>,
        matched_apps: Vec<String>,
        has_any_blacklisted: bool,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut ScanCtx<'_>);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }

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
        if !px_rect.is_valid() {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return BOOL(1);
        }

        let exe_opt = ctx.pid_cache.resolve(hwnd, pid);
        let matched_exe = exe_opt.as_deref().filter(|exe| {
            pid != std::process::id() && crate::recorder::is_process_blacklisted(exe, ctx.blacklist)
        });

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

        let is_occluder = !is_click_through_layered;
        ctx.z_windows.push((px_rect, is_blacklisted, is_occluder));
        BOOL(1)
    }

    let mut ctx = ScanCtx {
        blacklist,
        dwm_fn: *dwm_fn,
        pid_cache,
        z_windows: Vec::with_capacity(64),
        matched_apps: Vec::new(),
        has_any_blacklisted: false,
    };

    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM((&mut ctx as *mut ScanCtx<'_>) as isize));
    }

    if !ctx.has_any_blacklisted {
        return AllMonitorMaskSnapshot::default();
    }

    let masks_by_monitor = compute_all_monitors_masked_rects(&ctx.z_windows, monitors);
    let has_visible_blacklisted = masks_by_monitor.values().any(|v| !v.is_empty());
    AllMonitorMaskSnapshot {
        masks_by_monitor,
        matched_apps: ctx.matched_apps,
        has_visible_blacklisted,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn scan_all_monitors_window_masks(
    _monitors: &[MonitorInfo],
    _blacklist: &[String],
    _pid_cache: &mut PidExeCache,
) -> AllMonitorMaskSnapshot {
    AllMonitorMaskSnapshot::default()
}

/// Spawns a lightweight out-of-context WinEventHook pump that signals `notify` immediately on
/// foreground, show/hide, cloak/uncloak, minimize, and move/resize events to prevent flash leaks.
pub struct WinEventNotifier {
    thread_id: Arc<std::sync::atomic::AtomicU32>,
    stop_flag: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl WinEventNotifier {
    pub fn stop(mut self) {
        self.stop_flag.store(true, Ordering::Release);
        #[cfg(target_os = "windows")]
        {
            let mut tid = self.thread_id.load(Ordering::Acquire);
            if tid == 0 {
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
                while tid == 0
                    && std::time::Instant::now() < deadline
                    && self.handle.as_ref().is_some_and(|h| !h.is_finished())
                {
                    std::thread::yield_now();
                    tid = self.thread_id.load(Ordering::Acquire);
                }
            }
            if tid != 0 {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                        tid,
                        windows::Win32::UI::WindowsAndMessaging::WM_QUIT,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
            }
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(target_os = "windows")]
pub fn spawn_win_event_notifier(
    notify: Arc<tokio::sync::Notify>,
    stop: Arc<AtomicBool>,
) -> Option<WinEventNotifier> {
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{FreeLibrary, HWND};
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW, TranslateMessage, MSG,
        PM_NOREMOVE, WM_QUIT,
    };

    type WinEventProc = unsafe extern "system" fn(
        h_win_event_hook: *mut c_void,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        id_event_thread: u32,
        dwms_event_time: u32,
    );
    type SetWinEventHookFn = unsafe extern "system" fn(
        event_min: u32,
        event_max: u32,
        hmod_win_event_proc: *mut c_void,
        pfn_win_event_proc: WinEventProc,
        id_process: u32,
        id_thread: u32,
        dw_flags: u32,
    ) -> *mut c_void;
    type UnhookWinEventFn = unsafe extern "system" fn(*mut c_void) -> i32;

    static EVENT_NOTIFY: OnceLock<Mutex<Option<Arc<tokio::sync::Notify>>>> = OnceLock::new();
    if let Ok(mut g) = EVENT_NOTIFY.get_or_init(|| Mutex::new(None)).lock() {
        *g = Some(notify);
    }

    unsafe extern "system" fn win_event_cb(
        _hook: *mut c_void,
        _event: u32,
        hwnd: HWND,
        id_object: i32,
        _id_child: i32,
        _thread: u32,
        _time: u32,
    ) {
        // Only react to top-level window object events (OBJID_WINDOW == 0).
        if hwnd.0.is_null() || id_object != 0 {
            return;
        }
        if let Some(m) = EVENT_NOTIFY.get() {
            if let Ok(g) = m.try_lock() {
                if let Some(ref n) = *g {
                    n.notify_one();
                }
            }
        }
    }

    const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
    const WINEVENT_SKIPOWNPROCESS: u32 = 0x0002;
    const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
    const EVENT_SYSTEM_MOVESIZEEND: u32 = 0x000B;
    const EVENT_SYSTEM_MINIMIZESTART: u32 = 0x0016;
    const EVENT_SYSTEM_MINIMIZEEND: u32 = 0x0017;
    const EVENT_OBJECT_SHOW: u32 = 0x8002;
    const EVENT_OBJECT_HIDE: u32 = 0x8003;
    const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
    const EVENT_OBJECT_CLOAKED: u32 = 0x8017;
    const EVENT_OBJECT_UNCLOAKED: u32 = 0x8018;

    let thread_id = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let tid_cb = Arc::clone(&thread_id);
    let stop_cb = Arc::clone(&stop);
    let handle = std::thread::Builder::new()
        .name("clipper-privacy-winevent".to_string())
        .spawn(move || unsafe {
            // Force-create the thread message queue before publishing thread_id so WM_QUIT cannot race.
            let mut init_msg = MSG::default();
            let _ = PeekMessageW(&mut init_msg, None, 0, 0, PM_NOREMOVE);
            let my_tid = GetCurrentThreadId();
            tid_cb.store(my_tid, Ordering::Release);
            if stop_cb.load(Ordering::Acquire) {
                return;
            }
            let user32: Vec<u16> = "user32.dll\0".encode_utf16().collect();
            let Ok(hmod) = LoadLibraryExW(
                PCWSTR(user32.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            ) else {
                return;
            };
            struct LibGuard(windows::Win32::Foundation::HMODULE);
            impl Drop for LibGuard {
                fn drop(&mut self) {
                    unsafe {
                        let _ = FreeLibrary(self.0);
                    }
                }
            }
            let _lib_guard = LibGuard(hmod);
            let Some(set_proc) = GetProcAddress(hmod, windows::core::s!("SetWinEventHook")) else {
                return;
            };
            let Some(unhook_proc) = GetProcAddress(hmod, windows::core::s!("UnhookWinEvent"))
            else {
                return;
            };
            let set_hook = std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                SetWinEventHookFn,
            >(set_proc);
            let unhook = std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                UnhookWinEventFn,
            >(unhook_proc);

            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let ranges = [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
                (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
                (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
                (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
            ];
            let mut hooks = Vec::with_capacity(ranges.len());
            for (lo, hi) in ranges {
                let h = set_hook(lo, hi, core::ptr::null_mut(), win_event_cb, 0, 0, flags);
                if !h.is_null() {
                    hooks.push(h);
                }
            }

            let mut msg = MSG::default();
            // Blocking GetMessageW consumes ~0% CPU until a WinEvent or WM_QUIT arrives.
            if !stop_cb.load(Ordering::Acquire) {
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    if stop_cb.load(Ordering::Acquire) {
                        break;
                    }
                }
            }
            let _ = PostThreadMessageW(my_tid, WM_QUIT, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0));
            for h in hooks {
                let _ = unhook(h);
            }
        })
        .ok()?;
    Some(WinEventNotifier {
        thread_id,
        stop_flag: stop,
        handle: Some(handle),
    })
}

#[cfg(not(target_os = "windows"))]
pub fn spawn_win_event_notifier(
    _notify: Arc<tokio::sync::Notify>,
    _stop: Arc<AtomicBool>,
) -> Option<WinEventNotifier> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_mon(idx: u32, left: i32, top: i32, right: i32, bottom: i32) -> MonitorInfo {
        MonitorInfo {
            output_idx: idx,
            device_name: format!("\\\\.\\DISPLAY{}", idx + 1),
            display_name: format!("Display {}", idx + 1),
            width: (right - left) as u32,
            height: (bottom - top) as u32,
            native_width: (right - left) as u32,
            native_height: (bottom - top) as u32,
            refresh_hz: 60,
            is_primary: idx == 0,
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn subtracts_occluder_and_masks_only_exposed_background_strips() {
        let mon = PixelRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let fg_game = PixelRect {
            left: 400,
            top: 200,
            right: 1400,
            bottom: 800,
        };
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
        assert_eq!(masked.len(), 4);

        let fg_x = 900.0 / 1920.0;
        let fg_y = 500.0 / 1080.0;
        assert!(masked
            .iter()
            .all(|r| !(fg_x > r.x0 && fg_x < r.x1 && fg_y > r.y0 && fg_y < r.y1)));

        for (px, py) in [(250.0, 150.0), (1500.0, 850.0), (250.0, 500.0), (1500.0, 500.0)] {
            let nx = px / 1920.0;
            let ny = py / 1080.0;
            assert!(masked
                .iter()
                .any(|r| nx >= r.x0 && nx <= r.x1 && ny >= r.y0 && ny <= r.y1));
        }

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

        let transparent_hud = PixelRect {
            left: 300,
            top: 150,
            right: 600,
            bottom: 350,
        };
        assert_eq!(
            compute_visible_masked_rects(
                &[(transparent_hud, false, false), (bg_chrome, true, true)],
                mon,
            )
            .len(),
            1
        );
    }

    #[test]
    fn builds_multi_monitor_mask_map_simultaneously() {
        let d1 = mk_mon(0, 0, 0, 1920, 1080);
        let d2 = mk_mon(1, 1920, 0, 4480, 1440);
        let notepad_d1 = PixelRect {
            left: 100,
            top: 100,
            right: 800,
            bottom: 600,
        };
        let chrome_d2 = PixelRect {
            left: 2000,
            top: 100,
            right: 3600,
            bottom: 1100,
        };
        let map = compute_all_monitors_masked_rects(
            &[(notepad_d1, true, true), (chrome_d2, true, true)],
            &[d1, d2],
        );
        let state = PrivacyMaskState::new();
        state.set_all_monitors(map);
        assert!(state.has_rects());
        assert_eq!(state.snapshot_rects_for_monitor(0).len(), 1);
        assert_eq!(state.snapshot_rects_for_monitor(1).len(), 1);
        assert!(state.snapshot_rects_for_monitor(2).is_empty());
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

    #[cfg(target_os = "windows")]
    #[test]
    fn measures_multi_monitor_scan_and_pid_cache_latency() {
        let mons = crate::monitor::list_monitors();
        if mons.is_empty() {
            return;
        }
        let bl = vec!["chrome.exe".to_string(), "Notepad.exe".to_string()];
        let mut cache = PidExeCache::new();
        let t0 = Instant::now();
        let _first = scan_all_monitors_window_masks(&mons, &bl, &mut cache);
        let cold_us = t0.elapsed().as_micros();

        let t1 = Instant::now();
        let _second = scan_all_monitors_window_masks(&mons, &bl, &mut cache);
        let warm_us = t1.elapsed().as_micros();
        println!(
            "PRIVACY_MASK_SCAN mons={} cached_pids={} cold_ms={:.3} warm_ms={:.3}",
            mons.len(),
            cache.len(),
            cold_us as f64 / 1000.0,
            warm_us as f64 / 1000.0
        );
        assert!(warm_us < 10_000, "warm multi-monitor scan took too long: {warm_us}us");
    }
}
