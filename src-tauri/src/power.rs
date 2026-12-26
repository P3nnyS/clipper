use std::sync::atomic::{AtomicI64, Ordering};

use tauri::{AppHandle, Manager};

use crate::state::AppState;

pub const MAIN_WINDOW_LABEL: &str = "main";

#[cfg(windows)]
mod imp {
    use core::ffi::c_void;
    use std::mem::size_of;
    use std::sync::OnceLock;

    use tauri::WebviewWindow;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
    use webview2_com::TrySuspendCompletedHandler;
    use windows::core::Interface;
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, ProcessPowerThrottling, SetProcessInformation,
        SetThreadInformation, SetThreadPriority, ThreadPowerThrottling,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_STATE, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
        THREAD_PRIORITY_ABOVE_NORMAL,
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

    pub fn boost_realtime_capture_thread() {
        let state = THREAD_POWER_THROTTLING_STATE {
            Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        unsafe {
            let thread = GetCurrentThread();
            let _ = SetThreadInformation(
                thread,
                ThreadPowerThrottling,
                (&state as *const THREAD_POWER_THROTTLING_STATE).cast::<c_void>(),
                size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
            );
            let _ = SetThreadPriority(thread, THREAD_PRIORITY_ABOVE_NORMAL);
        }
    }

    pub fn qpc_now_100ns() -> i64 {
        static QPC_FREQ: OnceLock<i64> = OnceLock::new();
        let freq = *QPC_FREQ.get_or_init(|| {
            let mut f: i64 = 0;
            unsafe {
                let _ = QueryPerformanceFrequency(&mut f);
            }
            f.max(1)
        });
        let mut counter: i64 = 0;
        unsafe {
            let _ = QueryPerformanceCounter(&mut counter);
        }
        ((counter as i128 * 10_000_000i128) / freq as i128) as i64
    }
}

#[cfg(not(windows))]
mod imp {
    use std::sync::OnceLock;
    use std::time::Instant;
    use tauri::WebviewWindow;

    pub fn set_efficiency_mode(_enabled: bool) {}
    pub fn suspend_webview(_window: &WebviewWindow) {}
    pub fn resume_webview(_window: &WebviewWindow) {}
    pub fn begin_high_res_timer() -> bool {
        false
    }
    pub fn end_high_res_timer() {}
    pub fn boost_realtime_capture_thread() {}
    pub fn qpc_now_100ns() -> i64 {
        static START: OnceLock<Instant> = OnceLock::new();
        let start = START.get_or_init(Instant::now);
        (start.elapsed().as_nanos() / 100) as i64
    }
}

/// Opts the calling real-time capture/audio thread out of process-wide tray `EcoQoS`
/// throttling and elevates it to `THREAD_PRIORITY_ABOVE_NORMAL`.
pub fn boost_realtime_capture_thread() {
    imp::boost_realtime_capture_thread();
}

/// Returns the monotonic QPC clock in 100 ns units (matching WGC `SystemRelativeTime`).
pub fn qpc_now_100ns() -> i64 {
    imp::qpc_now_100ns()
}

/// Anchors a shared session `t0` QPC timestamp atomically on the first caller and returns it.
pub fn anchor_session_t0(shared_t0: &AtomicI64, now_100ns: i64) -> i64 {
    let candidate = now_100ns.max(1);
    match shared_t0.compare_exchange(0, candidate, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => candidate,
        Err(existing) => existing,
    }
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
