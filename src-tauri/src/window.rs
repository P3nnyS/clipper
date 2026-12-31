use tauri::{AppHandle, Emitter, Manager};

use crate::hotkey;
use crate::library::CLIPS_CHANGED_EVENT;
use crate::power;
use crate::recorder::RecorderManager;
use crate::state::{AppState, APP_STATE_CHANGED_EVENT};

pub const MAIN_WINDOW_LABEL: &str = "main";

/// Exits Efficiency Mode, resumes WebView2, restores/focuses the window, and syncs UI state once.
pub fn show_main_window(app: &AppHandle) {
    power::exit_tray_efficiency_mode(app);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    if let Some(state) = app.try_state::<AppState>() {
        if let Ok(snapshot) = state.snapshot(app) {
            let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
        }
    }
    // Re-sync gallery after WebView2 Resume in case clip events occurred while suspended.
    let _ = app.emit(CLIPS_CHANGED_EVENT, ());
}

/// Hides the window into the system tray, suspends WebView2, and enables Windows Efficiency Mode.
pub fn hide_main_window(app: &AppHandle) {
    if let Some(monitor) = app.try_state::<crate::audio::MicLevelMonitor>() {
        monitor.stop();
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = window.hide();
    }
    power::enter_tray_efficiency_mode(app);
}

/// Unregisters global hotkeys, gracefully stops FFmpeg, removes `temp_buffer`, and exits Clipper.
pub fn request_quit(app: &AppHandle, state: &AppState) {
    state.mark_quitting();
    if let Some(monitor) = app.try_state::<crate::audio::MicLevelMonitor>() {
        monitor.stop();
    }
    power::exit_tray_efficiency_mode(app);
    hotkey::unregister_all(app);
    if let Some(recorder) = app.try_state::<RecorderManager>() {
        recorder.shutdown_blocking(true);
    }
    app.exit(0);
}
