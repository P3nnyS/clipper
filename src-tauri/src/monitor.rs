use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::recorder::{self, RecorderManager};
use crate::state::AppState;

pub const AUTO_FOCUS_DEBOUNCE: Duration = Duration::from_millis(1500);
const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Returns true for Windows shell/desktop/taskbar window classes that should not trigger monitor switches.
pub fn is_shell_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
    )
}

/// Finds the DXGI monitor containing the given virtual-desktop point `(cx, cy)`.
pub fn monitor_idx_for_point(monitors: &[MonitorInfo], cx: i32, cy: i32) -> Option<u32> {
    monitors
        .iter()
        .find(|m| cx >= m.left && cx < m.right && cy >= m.top && cy < m.bottom)
        .map(|m| m.output_idx)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MonitorMode {
    Fixed {
        #[serde(rename = "outputIdx")]
        output_idx: u32,
    },
    AutoFocus,
}

impl Default for MonitorMode {
    fn default() -> Self {
        Self::Fixed { output_idx: 0 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub output_idx: u32,
    pub device_name: String,
    pub display_name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub is_primary: bool,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Pure debounce state machine ensuring `auto_focus` only restarts recording after a
/// monitor change stays settled for `AUTO_FOCUS_DEBOUNCE` (2.5 seconds).
#[derive(Debug, Clone)]
pub struct MonitorDebounceState {
    active_idx: u32,
    pending_idx: Option<u32>,
    pending_since: Option<Instant>,
    debounce: Duration,
}

impl MonitorDebounceState {
    pub fn new(initial_idx: u32, debounce: Duration) -> Self {
        Self {
            active_idx: initial_idx,
            pending_idx: None,
            pending_since: None,
            debounce,
        }
    }

    pub fn active_idx(&self) -> u32 {
        self.active_idx
    }

    pub fn sync_active(&mut self, idx: u32) {
        self.active_idx = idx;
        self.pending_idx = None;
        self.pending_since = None;
    }

    pub fn observe(&mut self, observed_idx: u32, now: Instant) -> Option<u32> {
        if observed_idx == self.active_idx {
            self.pending_idx = None;
            self.pending_since = None;
            return None;
        }

        match (self.pending_idx, self.pending_since) {
            (Some(pending), Some(since)) if pending == observed_idx => {
                if now.duration_since(since) >= self.debounce {
                    self.active_idx = observed_idx;
                    self.pending_idx = None;
                    self.pending_since = None;
                    Some(observed_idx)
                } else {
                    None
                }
            }
            _ => {
                self.pending_idx = Some(observed_idx);
                self.pending_since = Some(now);
                None
            }
        }
    }
}

/// Resolves the desired DXGI `output_idx` against connected monitors.
/// If a fixed monitor was disconnected, safely falls back to primary (`output_idx = 0`)
/// and returns a Turkish notice string for the UI.
pub fn resolve_target_output_idx(
    mode: &MonitorMode,
    monitors: &[MonitorInfo],
    foreground_idx: Option<u32>,
) -> (u32, Option<String>) {
    match mode {
        MonitorMode::Fixed { output_idx } => {
            if monitors.is_empty() {
                return (*output_idx, None);
            }
            if monitors.iter().any(|m| m.output_idx == *output_idx) {
                (*output_idx, None)
            } else {
                let fallback = monitors
                    .iter()
                    .find(|m| m.is_primary)
                    .map(|m| m.output_idx)
                    .unwrap_or(0);
                let notice = format!(
                    "Seçili monitör (output_idx={output_idx}) bağlantısı kesildi; otomatik olarak birincil monitöre (output_idx={fallback}) geçildi."
                );
                (fallback, Some(notice))
            }
        }
        MonitorMode::AutoFocus => {
            let idx = foreground_idx
                .filter(|id| monitors.is_empty() || monitors.iter().any(|m| m.output_idx == *id))
                .or_else(|| monitors.iter().find(|m| m.is_primary).map(|m| m.output_idx))
                .unwrap_or(0);
            (idx, None)
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayDevicesW, EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint,
        MonitorFromWindow, DEVMODEW, DISPLAY_DEVICEW, ENUM_CURRENT_SETTINGS, MONITORINFOEXW,
        MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowRect, MONITORINFOF_PRIMARY,
    };

    fn utf16_null_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        OsString::from_wide(&buf[..len])
            .to_string_lossy()
            .into_owned()
    }

    fn string_to_wide_null(text: &str) -> Vec<u16> {
        OsString::from(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn query_display_details(device_name: &str, fallback_idx: u32) -> (String, u32, bool) {
        let wide_name = string_to_wide_null(device_name);

        let mut dev_mode = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let refresh_hz = unsafe {
            if EnumDisplaySettingsW(
                PCWSTR(wide_name.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut dev_mode,
            )
            .as_bool()
            {
                dev_mode.dmDisplayFrequency
            } else {
                60
            }
        };

        let mut dd = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let mut friendly_name = String::new();
        let mut is_primary = false;

        unsafe {
            if EnumDisplayDevicesW(PCWSTR(wide_name.as_ptr()), 0, &mut dd, 0).as_bool() {
                let candidate = utf16_null_to_string(&dd.DeviceString);
                if !candidate.trim().is_empty()
                    && !candidate.eq_ignore_ascii_case("Generic PnP Monitor")
                {
                    friendly_name = candidate.trim().to_string();
                }
            }

            let mut adapter_dd = DISPLAY_DEVICEW {
                cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            let mut idx = 0u32;
            while EnumDisplayDevicesW(PCWSTR::null(), idx, &mut adapter_dd, 0).as_bool() {
                let name = utf16_null_to_string(&adapter_dd.DeviceName);
                if name.eq_ignore_ascii_case(device_name) {
                    // DISPLAY_DEVICE_PRIMARY_DEVICE == 0x4
                    is_primary = (adapter_dd.StateFlags.0 & 0x4) != 0;
                    if friendly_name.is_empty() {
                        let adapter_str = utf16_null_to_string(&adapter_dd.DeviceString);
                        if !adapter_str.trim().is_empty() {
                            friendly_name = format!("Ekran {}", fallback_idx + 1);
                        }
                    }
                    break;
                }
                idx += 1;
            }
        }

        if friendly_name.is_empty() {
            friendly_name = format!("Ekran {}", fallback_idx + 1);
        }

        (friendly_name, refresh_hz.max(1), is_primary)
    }

    pub fn list_monitors() -> Vec<MonitorInfo> {
        let mut monitors = Vec::new();
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
            return monitors;
        };

        let mut adapter_idx = 0u32;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_idx) } {
            let mut output_idx = 0u32;
            while let Ok(output) = unsafe { adapter.EnumOutputs(output_idx) } {
                if let Ok(desc) = unsafe { output.GetDesc() } {
                    if desc.AttachedToDesktop.as_bool() {
                        let device_name = utf16_null_to_string(&desc.DeviceName);
                        let coords = desc.DesktopCoordinates;
                        let width = (coords.right - coords.left).unsigned_abs();
                        let height = (coords.bottom - coords.top).unsigned_abs();
                        let (display_name, refresh_hz, is_primary) =
                            query_display_details(&device_name, output_idx);

                        monitors.push(MonitorInfo {
                            output_idx,
                            device_name,
                            display_name,
                            width,
                            height,
                            refresh_hz,
                            is_primary,
                            left: coords.left,
                            top: coords.top,
                            right: coords.right,
                            bottom: coords.bottom,
                        });
                    }
                }
                output_idx += 1;
            }
            if !monitors.is_empty() {
                break;
            }
            adapter_idx += 1;
        }

        // Ensure primary fallback flag is marked if driver did not report DISPLAY_DEVICE_PRIMARY_DEVICE.
        if !monitors.is_empty() && !monitors.iter().any(|m| m.is_primary) {
            if let Some(first) = monitors.iter_mut().find(|m| m.left == 0 && m.top == 0) {
                first.is_primary = true;
            } else {
                monitors[0].is_primary = true;
            }
        }

        monitors
    }

    pub fn foreground_monitor_output_idx(monitors: &[MonitorInfo]) -> Option<u32> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return None;
        }

        // Ignore desktop and taskbar focus so clicking the shell never changes the active recording monitor.
        let mut class_buf = [0u16; 64];
        let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
        if class_len > 0 {
            let class_name = utf16_null_to_string(&class_buf[..class_len as usize]);
            if is_shell_window_class(&class_name) {
                return None;
            }
        }

        let mut rect = RECT::default();
        let has_rect = unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok();
        let center = has_rect.then_some((
            (rect.left + rect.right) / 2,
            (rect.top + rect.bottom) / 2,
        ));

        // Resolve via the window center point first, falling back to nearest monitor for the HWND.
        let hmon = unsafe {
            if let Some((cx, cy)) = center {
                MonitorFromPoint(POINT { x: cx, y: cy }, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
            }
        };

        if !hmon.0.is_null() {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if unsafe { GetMonitorInfoW(hmon, &mut info.monitorInfo) }.as_bool() {
                let dev_name = utf16_null_to_string(&info.szDevice);
                if let Some(found) = monitors
                    .iter()
                    .find(|m| m.device_name.eq_ignore_ascii_case(&dev_name))
                {
                    return Some(found.output_idx);
                }
                if (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0 {
                    if let Some(primary) = monitors.iter().find(|m| m.is_primary) {
                        return Some(primary.output_idx);
                    }
                }
            }
        }

        if let Some((cx, cy)) = center {
            return monitor_idx_for_point(monitors, cx, cy);
        }

        None
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn list_monitors() -> Vec<MonitorInfo> {
        Vec::new()
    }

    pub fn foreground_monitor_output_idx(_monitors: &[MonitorInfo]) -> Option<u32> {
        None
    }
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    imp::list_monitors()
}

pub fn foreground_monitor_output_idx(monitors: &[MonitorInfo]) -> Option<u32> {
    imp::foreground_monitor_output_idx(monitors)
}

/// Spawns a lightweight monitor watcher handling `auto_focus` (1.5s debounce) and
/// unplugged-monitor recovery back to primary (`output_idx = 0`).
pub fn spawn_monitor_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(WATCH_POLL_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut debounce = MonitorDebounceState::new(0, AUTO_FOCUS_DEBOUNCE);
        let mut last_unplug_check = Instant::now();

        loop {
            ticker.tick().await;

            let state = app.state::<AppState>();
            if state.is_quitting() {
                break;
            }

            let recorder = app.state::<RecorderManager>();
            if !recorder.is_running() {
                continue;
            }

            // Read settings live every tick so switching Fixed -> AutoFocus takes effect immediately.
            let settings = state.current_settings();
            let current_active = state.active_output_idx();
            // Only resync debounce when the actual active monitor changed externally (never wipe pending timers!).
            if debounce.active_idx() != current_active {
                debounce.sync_active(current_active);
            }

            match settings.monitor_mode {
                MonitorMode::AutoFocus => {
                    let monitors = tokio::task::spawn_blocking(list_monitors)
                        .await
                        .unwrap_or_default();
                    let fg_idx = tokio::task::spawn_blocking({
                        let list = monitors.clone();
                        move || foreground_monitor_output_idx(&list)
                    })
                    .await
                    .ok()
                    .flatten();

                    // Ignore shell/desktop/taskbar focus changes (keep current active monitor untouched).
                    let Some(observed) = fg_idx else {
                        continue;
                    };

                    if let Some(switch_to) = debounce.observe(observed, Instant::now()) {
                        let _ = recorder::restart_for_monitor(&app, switch_to, None).await;
                    }
                }
                MonitorMode::Fixed { output_idx } => {
                    if output_idx == 0 && current_active == 0 {
                        continue;
                    }
                    if last_unplug_check.elapsed() < AUTO_FOCUS_DEBOUNCE {
                        continue;
                    }
                    last_unplug_check = Instant::now();

                    let monitors = tokio::task::spawn_blocking(list_monitors)
                        .await
                        .unwrap_or_default();
                    let (target, notice) =
                        resolve_target_output_idx(&settings.monitor_mode, &monitors, None);
                    if target != current_active {
                        debounce.sync_active(target);
                        let _ = recorder::restart_for_monitor(&app, target, notice).await;
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_monitors() -> Vec<MonitorInfo> {
        vec![
            MonitorInfo {
                output_idx: 0,
                device_name: "\\\\.\\DISPLAY1".to_string(),
                display_name: "VG27AQ3A".to_string(),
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
                display_name: "PHL 223V5".to_string(),
                width: 1920,
                height: 1080,
                refresh_hz: 60,
                is_primary: false,
                left: -1920,
                top: 138,
                right: 0,
                bottom: 1218,
            },
        ]
    }

    #[test]
    fn debounces_auto_focus_switches_until_settled_for_1_5s() {
        let t0 = Instant::now();
        let mut sm = MonitorDebounceState::new(0, AUTO_FOCUS_DEBOUNCE);

        // First observation of monitor 1 arms pending timer without switching.
        assert_eq!(sm.observe(1, t0), None);
        // Fluctuation back to monitor 0 cancels pending switch.
        assert_eq!(sm.observe(0, t0 + Duration::from_millis(800)), None);
        // Switching again restarts the 1.5s timer.
        assert_eq!(sm.observe(1, t0 + Duration::from_millis(1000)), None);
        assert_eq!(sm.observe(1, t0 + Duration::from_millis(2400)), None);
        // At >= 1.5s elapsed (1000 + 1500 = 2500), switch commits.
        assert_eq!(sm.observe(1, t0 + Duration::from_millis(2550)), Some(1));
    }

    #[test]
    fn ignores_shell_classes_and_matches_monitor_by_center_point() {
        assert!(is_shell_window_class("Shell_TrayWnd"));
        assert!(is_shell_window_class("Shell_SecondaryTrayWnd"));
        assert!(is_shell_window_class("Progman"));
        assert!(is_shell_window_class("WorkerW"));
        assert!(!is_shell_window_class("VALORANTUnrealWindow"));

        let monitors = sample_monitors();
        assert_eq!(monitor_idx_for_point(&monitors, 1200, 700), Some(0));
        assert_eq!(monitor_idx_for_point(&monitors, -960, 500), Some(1));
        assert_eq!(monitor_idx_for_point(&monitors, 5000, 5000), None);
    }

    #[test]
    fn falls_back_to_primary_when_fixed_monitor_unplugged() {
        let monitors = vec![sample_monitors()[0].clone()];
        let (target, notice) = resolve_target_output_idx(&MonitorMode::Fixed { output_idx: 1 }, &monitors, None);
        assert_eq!(target, 0);
        assert!(notice.is_some());
        assert!(notice.unwrap().contains("output_idx=1"));
    }

    #[test]
    fn keeps_selected_fixed_monitor_when_connected() {
        let monitors = sample_monitors();
        let (target, notice) = resolve_target_output_idx(&MonitorMode::Fixed { output_idx: 1 }, &monitors, None);
        assert_eq!(target, 1);
        assert!(notice.is_none());
    }

    #[test]
    fn lists_real_dxgi_monitors_on_windows() {
        let monitors = list_monitors();
        assert!(!monitors.is_empty(), "expected at least one DXGI monitor");
        assert!(monitors.iter().any(|m| m.is_primary));
    }
}
