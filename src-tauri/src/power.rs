use tauri::{AppHandle, Manager};

use crate::state::AppState;

pub const MAIN_WINDOW_LABEL: &str = "main";

#[cfg(windows)]
mod imp {
    use core::ffi::c_void;
    use std::mem::size_of;

    use tauri::WebviewWindow;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
    use webview2_com::TrySuspendCompletedHandler;
    use windows::core::Interface;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_STATE,
    };

    pub fn set_efficiency_mode(enabled: bool) {
        let mut state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: if enabled {
                PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            } else {
                0
            },
        };

        unsafe {
            let _ = SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                (&mut state as *mut PROCESS_POWER_THROTTLING_STATE).cast::<c_void>(),
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            );
        }
    }

    pub fn suspend_webview(window: &WebviewWindow) {
        let _ = window.with_webview(|webview| unsafe {
            let controller = webview.controller();
            let _ = controller.SetIsVisible(false);
            let Ok(core) = controller.CoreWebView2() else {
                return;
            };
            let Ok(core3) = core.cast::<ICoreWebView2_3>() else {
                return;
            };

            let handler = TrySuspendCompletedHandler::create(Box::new(|_hr, _suspended| Ok(())));
            let _ = core3.TrySuspend(&handler);
        });
    }

    pub fn resume_webview(window: &WebviewWindow) {
        let _ = window.with_webview(|webview| unsafe {
            let controller = webview.controller();
            let _ = controller.SetIsVisible(true);
            let Ok(core) = controller.CoreWebView2() else {
                return;
            };
            let Ok(core3) = core.cast::<ICoreWebView2_3>() else {
                return;
            };
            let _ = core3.Resume();
        });
    }

    #[link(name = "winmm")]
    extern "system" {
        fn timeBeginPeriod(uPeriod: u32) -> u32;
        fn timeEndPeriod(uPeriod: u32) -> u32;
    }

    pub fn begin_high_res_timer() -> bool {
        // TIMERR_NOERROR == 0
        unsafe { timeBeginPeriod(1) == 0 }
    }

    pub fn end_high_res_timer() {
        unsafe {
            let _ = timeEndPeriod(1);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use tauri::WebviewWindow;

    pub fn set_efficiency_mode(_enabled: bool) {}
    pub fn suspend_webview(_window: &WebviewWindow) {}
    pub fn resume_webview(_window: &WebviewWindow) {}
    pub fn begin_high_res_timer() -> bool {
        false
    }
    pub fn end_high_res_timer() {}
}

/// RAII guard requesting Windows 1 ms system timer resolution (`timeBeginPeriod(1)`)
/// strictly while live capture is running, releasing via `timeEndPeriod(1)` on drop.
pub struct HighResTimerGuard {
    active: bool,
}

impl HighResTimerGuard {
    pub fn acquire() -> Self {
        Self {
            active: imp::begin_high_res_timer(),
        }
    }
}

impl Drop for HighResTimerGuard {
    fn drop(&mut self) {
        if self.active {
            imp::end_high_res_timer();
            self.active = false;
        }
    }
}

/// Activates Windows Efficiency Mode (`EcoQoS`) on `clipper.exe` and suspends WebView2
/// while the window is hidden in the system tray. Child `ffmpeg.exe` is unaffected.
pub fn enter_tray_efficiency_mode(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        imp::suspend_webview(&window);
    }
    imp::set_efficiency_mode(true);
    if let Some(state) = app.try_state::<AppState>() {
        state.set_efficiency_mode(true);
    }
}

/// Restores normal CPU execution speed and resumes WebView2 immediately when opening the UI.
pub fn exit_tray_efficiency_mode(app: &AppHandle) {
    imp::set_efficiency_mode(false);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        imp::resume_webview(&window);
    }
    if let Some(state) = app.try_state::<AppState>() {
        state.set_efficiency_mode(false);
    }
}
