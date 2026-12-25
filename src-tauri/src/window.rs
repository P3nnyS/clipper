use tauri::{AppHandle, Manager};

use crate::hotkey;
use crate::recorder::RecorderManager;
use crate::state::AppState;

pub const MAIN_WINDOW_LABEL: &str = "main";

/// Restores, shows, and brings the main window to focus.
pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Hides the main window into the system tray without terminating the process.
pub fn hide_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = window.hide();
    }
}

/// Unregisters global hotkeys, gracefully stops FFmpeg, removes `temp_buffer`, and exits Clipper.
pub fn request_quit(app: &AppHandle, state: &AppState) {
    state.mark_quitting();
    hotkey::unregister_all(app);
    if let Some(recorder) = app.try_state::<RecorderManager>() {
        recorder.shutdown_blocking(true);
    }
    app.exit(0);
}
