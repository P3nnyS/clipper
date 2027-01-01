use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::recorder::{self, RecorderManager};
use crate::state::AppState;

pub const AUTO_FOCUS_CLICK_DEBOUNCE: Duration = Duration::from_millis(200);
pub const AUTO_FOCUS_KEYBOARD_DEBOUNCE: Duration = Duration::from_millis(350);
pub const AUTO_FOCUS_COOLDOWN: Duration = Duration::from_millis(600);
const AUTO_FOCUS_POLL_INTERVAL: Duration = Duration::from_millis(50);
const FIXED_POLL_INTERVAL: Duration = Duration::from_millis(500);
const MONITOR_CACHE_TTL: Duration = Duration::from_secs(3);
const RECENT_CLICK_WINDOW: Duration = Duration::from_millis(350);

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
    pub native_width: u32,
    pub native_height: u32,
    pub refresh_hz: u32,
    pub is_primary: bool,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Debounce + cooldown state machine for `auto_focus`:
/// - mouse-click transitions (`VK_LBUTTON` / `VK_RBUTTON`): 200 ms
/// - keyboard transitions (e.g. Alt+Tab): 350 ms
/// - minimum cooldown between consecutive monitor restarts: 600 ms
#[derive(Debug, Clone)]
pub struct MonitorDebounceState {
    active_idx: u32,
    pending_idx: Option<u32>,
    pending_since: Option<Instant>,
    pending_by_click: bool,
    last_switch_at: Option<Instant>,
    click_debounce: Duration,
    keyboard_debounce: Duration,
    cooldown: Duration,
}

impl MonitorDebounceState {
    pub fn new(
        initial_idx: u32,
        click_debounce: Duration,
        keyboard_debounce: Duration,
        cooldown: Duration,
    ) -> Self {
        Self {
            active_idx: initial_idx,
            pending_idx: None,
            pending_since: None,
            pending_by_click: false,
            last_switch_at: None,
            click_debounce,
            keyboard_debounce,
            cooldown,
        }
    }

    pub fn active_idx(&self) -> u32 {
        self.active_idx
    }

    pub fn sync_active(&mut self, idx: u32) {
        self.active_idx = idx;
        self.pending_idx = None;
        self.pending_since = None;
        self.pending_by_click = false;
    }

    pub fn mark_switched(&mut self, at: Instant) {
        self.last_switch_at = Some(at);
    }

    pub fn observe_with_trigger(
        &mut self,
        observed_idx: u32,
        triggered_by_click: bool,
        now: Instant,
    ) -> Option<u32> {
        if observed_idx == self.active_idx {
            self.pending_idx = None;
            self.pending_since = None;
            self.pending_by_click = false;
            return None;
        }

        match (self.pending_idx, self.pending_since) {
            (Some(pending), Some(since)) if pending == observed_idx => {
                self.pending_by_click |= triggered_by_click;
                let required = if self.pending_by_click {
                    self.click_debounce
                } else {
                    self.keyboard_debounce
                };
                let cooled_down = self
                    .last_switch_at
                    .map_or(true, |last| now.duration_since(last) >= self.cooldown);

                if now.duration_since(since) >= required && cooled_down {
                    self.active_idx = observed_idx;
                    self.pending_idx = None;
                    self.pending_since = None;
                    self.pending_by_click = false;
                    self.last_switch_at = Some(now);
                    Some(observed_idx)
                } else {
                    None
                }
            }
            _ => {
                self.pending_idx = Some(observed_idx);
                self.pending_since = Some(now);
                self.pending_by_click = triggered_by_click;
                None
            }
        }
    }
}

/// Picks the highest-resolution monitor (using registry native resolution so an active
/// non-native fullscreen game like `1280×1024` never downgrades the session canvas, breaking
/// ties by refresh rate, primary flag, then lowest `output_idx`) as the fixed session canvas
/// and FPS ceiling for `AutoFocus`.
pub fn select_auto_focus_canvas_monitor(monitors: &[MonitorInfo]) -> Option<&MonitorInfo> {
    monitors.iter().max_by_key(|m| {
        let w = if m.native_width >= 64 { m.native_width } else { m.width };
        let h = if m.native_height >= 64 { m.native_height } else { m.height };
        let pixels = u64::from(w) * u64::from(h);
        (pixels, m.refresh_hz, m.is_primary, std::cmp::Reverse(m.output_idx))
    })
}

/// Resolves the desired DXGI `output_idx` against connected monitors.
/// If a fixed monitor was disconnected, safely falls back to primary (`output_idx = 0`)
/// and returns a localized notice string for the UI.
#[cfg(test)]
pub fn resolve_target_output_idx(
    mode: &MonitorMode,
    monitors: &[MonitorInfo],
    foreground_idx: Option<u32>,
) -> (u32, Option<String>) {
    resolve_target_output_idx_localized(mode, monitors, foreground_idx, crate::i18n::DEFAULT_LANGUAGE)
}

pub fn resolve_target_output_idx_localized(
    mode: &MonitorMode,
    monitors: &[MonitorInfo],
    foreground_idx: Option<u32>,
    lang: &str,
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
                let notice = crate::i18n::format_monitor_disconnected(lang, *output_idx, fallback);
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
        MonitorFromWindow, DEVMODEW, DISPLAY_DEVICEW, ENUM_CURRENT_SETTINGS,
        ENUM_REGISTRY_SETTINGS, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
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

    pub fn query_registry_native_size(device_name: &[u16; 32]) -> Option<(u32, u32)> {
        let mut dev_mode = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let ok = unsafe {
            EnumDisplaySettingsW(
                PCWSTR(device_name.as_ptr()),
                ENUM_REGISTRY_SETTINGS,
                &mut dev_mode,
            )
            .as_bool()
        };
        if ok && dev_mode.dmPelsWidth >= 64 && dev_mode.dmPelsHeight >= 64 {
            Some((dev_mode.dmPelsWidth & !1, dev_mode.dmPelsHeight & !1))
        } else {
            None
        }
    }

    fn query_display_details(
        device_name: &str,
        raw_device_name: &[u16; 32],
        fallback_idx: u32,
    ) -> (String, u32, bool, Option<(u32, u32)>) {
        let wide_name = string_to_wide_null(device_name);

        let mut dev_mode = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let (refresh_hz, current_size) = unsafe {
            if EnumDisplaySettingsW(
                PCWSTR(wide_name.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut dev_mode,
            )
            .as_bool()
            {
                let cur = (dev_mode.dmPelsWidth >= 64 && dev_mode.dmPelsHeight >= 64)
                    .then_some((dev_mode.dmPelsWidth & !1, dev_mode.dmPelsHeight & !1));
                (dev_mode.dmDisplayFrequency, cur)
            } else {
                (60, None)
            }
        };
        let native_size = query_registry_native_size(raw_device_name).or(current_size);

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
                            friendly_name = format!("Display {}", fallback_idx + 1);
                        }
                    }
                    break;
                }
                idx += 1;
            }
        }

        if friendly_name.is_empty() {
            friendly_name = format!("Display {}", fallback_idx + 1);
        }

        (friendly_name, refresh_hz.max(1), is_primary, native_size)
    }

    pub fn list_monitors() -> Vec<MonitorInfo> {
        let mut monitors = Vec::new();
        let mut seen_devices = std::collections::HashSet::new();
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
            return monitors;
        };

        let mut global_output_idx = 0u32;
        let mut adapter_idx = 0u32;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_idx) } {
            let mut local_idx = 0u32;
            while let Ok(output) = unsafe { adapter.EnumOutputs(local_idx) } {
                let current_global = global_output_idx;
                global_output_idx += 1;
                if let Ok(desc) = unsafe { output.GetDesc() } {
                    if desc.AttachedToDesktop.as_bool() {
                        let device_name = utf16_null_to_string(&desc.DeviceName);
                        let key = device_name.to_ascii_lowercase();
                        if seen_devices.insert(key) {
                            let coords = desc.DesktopCoordinates;
                            let width = (coords.right - coords.left).unsigned_abs();
                            let height = (coords.bottom - coords.top).unsigned_abs();
                            let (display_name, refresh_hz, is_primary, native_size) =
                                query_display_details(&device_name, &desc.DeviceName, current_global);
                            let (native_width, native_height) =
                                native_size.unwrap_or((width, height));

                            monitors.push(MonitorInfo {
                                output_idx: current_global,
                                device_name,
                                display_name,
                                width,
                                height,
                                native_width,
                                native_height,
                                refresh_hz,
                                is_primary,
                                left: coords.left,
                                top: coords.top,
                                right: coords.right,
                                bottom: coords.bottom,
                            });
                        }
                    }
                }
                local_idx += 1;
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

    pub fn poll_mouse_click() -> bool {
        unsafe {
            let left = GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16;
            let right = GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16;
            // Read only MSB (0x8000 = currently pressed); avoid LSB (0x0001) so games never drop clicks.
            (left & 0x8000) != 0 || (right & 0x8000) != 0
        }
    }

    pub fn prime_mouse_click_state() {
        let _ = poll_mouse_click();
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

    pub fn poll_mouse_click() -> bool {
        false
    }

    pub fn prime_mouse_click_state() {}

    pub fn query_registry_native_size(_device_name: &[u16; 32]) -> Option<(u32, u32)> {
        None
    }
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    imp::list_monitors()
}

pub fn query_registry_native_size(device_name: &[u16; 32]) -> Option<(u32, u32)> {
    imp::query_registry_native_size(device_name)
}

pub fn foreground_monitor_output_idx(monitors: &[MonitorInfo]) -> Option<u32> {
    imp::foreground_monitor_output_idx(monitors)
}

/// Spawns a lightweight monitor watcher handling `auto_focus` (200 ms click / 350 ms keyboard /
/// 600 ms cooldown) and unplugged-monitor recovery back to primary (`output_idx = 0`).
pub fn spawn_monitor_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut debounce = MonitorDebounceState::new(
            0,
            AUTO_FOCUS_CLICK_DEBOUNCE,
            AUTO_FOCUS_KEYBOARD_DEBOUNCE,
            AUTO_FOCUS_COOLDOWN,
        );
        let mut cached_monitors: Vec<MonitorInfo> = Vec::new();
        let mut last_monitor_refresh: Option<Instant> = None;
        let mut last_unplug_check = Instant::now();
        let mut last_click_at: Option<Instant> = None;
        let mut was_auto_focus = false;

        loop {
            let poll_delay = if was_auto_focus {
                AUTO_FOCUS_POLL_INTERVAL
            } else {
                FIXED_POLL_INTERVAL
            };
            tokio::time::sleep(poll_delay).await;

            let state = app.state::<AppState>();
            if state.is_quitting() {
                break;
            }

            let recorder = app.state::<RecorderManager>();
            let is_buf_running = recorder.is_running();
            let is_manual_running = recorder.is_manual_recording();
            if !is_buf_running && !is_manual_running {
                was_auto_focus = false;
                continue;
            }

            // Read settings live so switching Fixed -> AutoFocus takes effect immediately.
            let settings = state.current_settings();
            let current_active = state.active_output_idx();
            // Only resync debounce when the actual active monitor changed externally (never wipe pending timers!).
            if debounce.active_idx() != current_active {
                debounce.sync_active(current_active);
            }

            match settings.monitor_mode {
                MonitorMode::AutoFocus => {
                    // On ddagrab/gdigrab fallback, manual recording stays locked to its initial monitor.
                    if is_manual_running && !recorder.can_hot_swap_native_monitor() {
                        continue;
                    }
                    if !was_auto_focus {
                        was_auto_focus = true;
                        last_click_at = None;
                        imp::prime_mouse_click_state();
                        last_monitor_refresh = None;
                    }

                    let now = Instant::now();
                    if imp::poll_mouse_click() {
                        last_click_at = Some(now);
                    }
                    let triggered_by_click = last_click_at
                        .is_some_and(|t| now.duration_since(t) <= RECENT_CLICK_WINDOW);

                    let should_refresh = cached_monitors.is_empty()
                        || last_monitor_refresh
                            .map_or(true, |t| now.duration_since(t) >= MONITOR_CACHE_TTL);
                    if should_refresh {
                        cached_monitors = tokio::task::spawn_blocking(list_monitors)
                            .await
                            .unwrap_or_default();
                        last_monitor_refresh = Some(now);
                    }

                    let fg_idx = foreground_monitor_output_idx(&cached_monitors);
                    // Ignore shell/desktop/taskbar focus changes (keep current active monitor untouched).
                    let Some(observed) = fg_idx else {
                        continue;
                    };

                    if let Some(switch_to) =
                        debounce.observe_with_trigger(observed, triggered_by_click, now)
                    {
                        let _ = recorder::switch_monitor_live_or_restart(&app, switch_to, None).await;
                        debounce.mark_switched(Instant::now());
                    }
                }
                MonitorMode::Fixed { output_idx } => {
                    was_auto_focus = false;
                    last_click_at = None;
                    if is_manual_running && !is_buf_running {
                        continue;
                    }
                    if output_idx == 0 && current_active == 0 {
                        continue;
                    }
                    if last_unplug_check.elapsed() < Duration::from_millis(1500) {
                        continue;
                    }
                    last_unplug_check = Instant::now();

                    let monitors = tokio::task::spawn_blocking(list_monitors)
                        .await
                        .unwrap_or_default();
                    let (target, notice) = resolve_target_output_idx_localized(
                        &settings.monitor_mode,
                        &monitors,
                        None,
                        &settings.language,
                    );
                    if target != current_active {
                        debounce.sync_active(target);
                        let _ = recorder::switch_monitor_live_or_restart(&app, target, notice).await;
                        debounce.mark_switched(Instant::now());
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
                display_name: "Monitor A".to_string(),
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
            },
        ]
    }

    #[test]
    fn switches_in_200ms_on_click_350ms_on_keyboard_with_600ms_cooldown() {
        let monitors = sample_monitors();
        let canvas = select_auto_focus_canvas_monitor(&monitors).unwrap();
        assert_eq!(canvas.output_idx, 0);
        assert_eq!(canvas.refresh_hz, 180);
        let t0 = Instant::now();
        let mut sm = MonitorDebounceState::new(
            0,
            AUTO_FOCUS_CLICK_DEBOUNCE,
            AUTO_FOCUS_KEYBOARD_DEBOUNCE,
            AUTO_FOCUS_COOLDOWN,
        );

        // Mouse click on monitor 1 commits at 200 ms.
        assert_eq!(sm.observe_with_trigger(1, true, t0), None);
        assert_eq!(sm.observe_with_trigger(1, false, t0 + Duration::from_millis(150)), None);
        assert_eq!(sm.observe_with_trigger(1, false, t0 + Duration::from_millis(200)), Some(1));

        // Cooldown (600 ms) blocks rapid back-to-back click switch back to monitor 0.
        let t_switch = t0 + Duration::from_millis(200);
        assert_eq!(sm.observe_with_trigger(0, true, t_switch + Duration::from_millis(100)), None);
        assert_eq!(sm.observe_with_trigger(0, false, t_switch + Duration::from_millis(400)), None);
        // Once 600 ms cooldown elapses from t_switch, the pending click switch commits.
        assert_eq!(sm.observe_with_trigger(0, false, t_switch + Duration::from_millis(600)), Some(0));

        // Keyboard (Alt+Tab) switch waits 350 ms.
        let t_kb = t_switch + Duration::from_millis(1500);
        assert_eq!(sm.observe_with_trigger(1, false, t_kb), None);
        assert_eq!(sm.observe_with_trigger(1, false, t_kb + Duration::from_millis(250)), None);
        assert_eq!(sm.observe_with_trigger(1, false, t_kb + Duration::from_millis(350)), Some(1));

        // Keyboard pending upgraded by a click commits at 200 ms instead of 350 ms.
        let t_up = t_kb + Duration::from_millis(1500);
        assert_eq!(sm.observe_with_trigger(0, false, t_up), None);
        assert_eq!(sm.observe_with_trigger(0, true, t_up + Duration::from_millis(100)), None);
        assert_eq!(sm.observe_with_trigger(0, false, t_up + Duration::from_millis(210)), Some(0));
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
        let text = notice.unwrap();
        assert!(text.contains("Display 2"), "expected 1-based Display 2, got: {text}");
        assert!(text.contains("Display 1"), "expected 1-based Display 1, got: {text}");
    }

    #[test]
    fn keeps_selected_fixed_monitor_when_connected() {
        let monitors = sample_monitors();
        let (target, notice) = resolve_target_output_idx(&MonitorMode::Fixed { output_idx: 1 }, &monitors, None);
        assert_eq!(target, 1);
        assert!(notice.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn lists_real_dxgi_monitors_on_windows() {
        let monitors = list_monitors();
        assert!(!monitors.is_empty(), "expected at least one DXGI monitor");
        assert!(monitors.iter().any(|m| m.is_primary));
    }
}
