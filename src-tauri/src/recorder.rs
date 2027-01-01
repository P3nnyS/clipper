use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

use crate::audio::{self, AudioAvailability, AudioBridge};
use crate::encoder::{self, EncoderKind};
use crate::ffmpeg::configure_live_capture_command;
use crate::monitor;
use crate::power::HighResTimerGuard;
use crate::settings::{AppSettings, SEGMENT_DURATION_SECS};
use crate::state::{AppState, RecordingStatus, APP_STATE_CHANGED_EVENT};
use crate::tray;
use crate::window;

pub const RECORDER_METRICS_EVENT: &str = "recorder-metrics";
pub const RECORDER_NOTICE_EVENT: &str = "recorder-notice";
pub const BUFFER_SAFETY_MARGIN_SECS: u32 = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecorderNoticePayload {
    pub kind: String,
    pub title: String,
    pub body: String,
}

pub fn build_recorder_notice(kind: &str, title: &str, body: &str) -> RecorderNoticePayload {
    RecorderNoticePayload {
        kind: kind.to_string(),
        title: title.to_string(),
        body: body.to_string(),
    }
}

/// Formats bookmark offsets as `mm:ss` (or `h:mm:ss` once >= 1 hour).
pub fn format_bookmark_timestamp(secs: f64) -> String {
    let total = if secs.is_finite() {
        secs.max(0.0).floor() as u64
    } else {
        0
    };
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

const PRUNE_INTERVAL: Duration = Duration::from_millis(1000);
const STALE_STARTUP_GRACE: Duration = Duration::from_millis(4500);
const STALE_BUFFER_TIMEOUT: Duration = Duration::from_secs(5);
const HEALTHY_RECOVERY_RESET: Duration = Duration::from_secs(10);
const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_millis(3500);
const MANUAL_GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(20);
const STARTUP_HEALTH_CHECK: Duration = Duration::from_millis(650);

/// Snapshot of ring-buffer directory progress across all active and completed segments.
/// Tracks `count`, `max_idx`, `total_bytes`, and newest `mtime` so an open 0-byte trailing
/// segment on Windows NTFS never masks real capture progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BufferProgressSnapshot {
    pub count: usize,
    pub max_idx: Option<u64>,
    pub total_bytes: u64,
    pub newest_mtime_nanos: u128,
}

/// Returns `true` when any monotonic buffer progress indicator advances over `prev`.
pub fn has_buffer_progressed(
    prev: Option<BufferProgressSnapshot>,
    curr: BufferProgressSnapshot,
) -> bool {
    if curr.count == 0 {
        return false;
    }
    let Some(prev) = prev else {
        return true;
    };
    curr.count > prev.count
        || curr.max_idx > prev.max_idx
        || curr.total_bytes > prev.total_bytes
        || curr.newest_mtime_nanos > prev.newest_mtime_nanos
}

/// Collects a `BufferProgressSnapshot` from the segments currently on disk in `dir`.
pub fn snapshot_buffer_progress(segments: &[(PathBuf, u64)]) -> BufferProgressSnapshot {
    let mut max_idx: Option<u64> = None;
    let mut total_bytes: u64 = 0;
    let mut newest_mtime_nanos: u128 = 0;

    for (path, size) in segments {
        total_bytes = total_bytes.saturating_add(*size);
        if let Some(idx) = parse_segment_index(path) {
            max_idx = Some(max_idx.map_or(idx, |m| m.max(idx)));
        }
        if let Ok(meta) = std::fs::metadata(path) {
            if let Ok(modified) = meta.modified() {
                if let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH) {
                    newest_mtime_nanos = newest_mtime_nanos.max(dur.as_nanos());
                }
            }
        }
    }

    BufferProgressSnapshot {
        count: segments.len(),
        max_idx,
        total_bytes,
        newest_mtime_nanos,
    }
}

/// Matches DXGI / capture stderr lines that signal a dead or stale duplicator session.
pub fn is_fatal_capture_stderr(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "dxgi_error_access_lost",
        "access denied",
        "frame acquisition failed",
        "size changed",
        "format changed",
        "acquirenextframe",
        "outputduplication",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Returns `true` when no new segment progress has occurred for at least `timeout`.
pub fn is_buffer_stale(last_progress_elapsed: Duration, timeout: Duration) -> bool {
    last_progress_elapsed >= timeout
}

/// Captures the stream parameters that must match across a transient DXGI reset
/// (`Alt-Tab` / `DXGI_ERROR_ACCESS_LOST`) to safely keep completed buffer segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureSignature {
    pub output_idx: u32,
    pub resolution: Option<(u32, u32)>,
    pub fps: u32,
    pub multi_track_audio: bool,
}

/// Returns `true` when a transient recovery may preserve completed buffer segments
/// (identical capture signature and fewer than 3 consecutive empty failures).
pub fn should_preserve_buffer_on_recovery(
    prev_sig: Option<&CaptureSignature>,
    next_sig: &CaptureSignature,
    consecutive_empty_failures: u32,
) -> bool {
    prev_sig == Some(next_sig) && consecutive_empty_failures < 3
}

/// Returns progressive auto-recovery backoff delay in milliseconds:
/// fast transient retry (`200 ms`), then progressive backoff (`500 ms -> 1s -> 2s -> 4s -> 8s -> max 10s`).
pub fn recovery_backoff_ms(attempt: u32) -> u64 {
    match attempt {
        0 | 1 => 200,
        2 => 500,
        3 => 1_000,
        4 => 2_000,
        5 => 4_000,
        6 => 8_000,
        _ => 10_000,
    }
}

/// Drops only the trailing actively-written (potentially partial or 0-byte) segment and any
/// stray 0-byte segments, preserving all completed `.ts` files across a transient DXGI reset.
/// Returns `(kept_count, kept_bytes, next_segment_start_number)`.
pub fn prune_trailing_incomplete_segment_sync(dir: &Path) -> (usize, u64, u64) {
    let mut segments = list_segments_sorted(dir);
    if let Some((last_path, _)) = segments.pop() {
        let _ = std::fs::remove_file(last_path);
    }
    segments.retain(|(path, size)| {
        if *size == 0 {
            let _ = std::fs::remove_file(path);
            false
        } else {
            true
        }
    });
    let total_bytes: u64 = segments.iter().map(|(_, sz)| *sz).sum();
    let next_start = next_segment_start_number(dir);
    (segments.len(), total_bytes, next_start)
}

/// Flushes stale ring-buffer segments after a frozen/crashed capture session so `F9`
/// can never replay old frozen frames.
pub fn flush_stale_buffer_sync(dir: &Path) -> (usize, u64) {
    clear_buffer_dir_sync(dir, false);
    (0, 0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureBackend {
    NativeWgc,
    Ddagrab,
    Gdigrab,
}

impl CaptureBackend {
    pub fn display_label(self) -> &'static str {
        match self {
            Self::NativeWgc => "WGC (DX11 · HW)",
            Self::Ddagrab => "ddagrab (DXGI)",
            Self::Gdigrab => "gdigrab (Fallback)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioMode {
    #[default]
    Preparing,
    SystemMic,
    SystemOnly,
    MicOnly,
    Muted,
}

impl AudioMode {
    pub fn from_channels(has_system: bool, has_mic: bool) -> Self {
        match (has_system, has_mic) {
            (true, true) => Self::SystemMic,
            (true, false) => Self::SystemOnly,
            (false, true) => Self::MicOnly,
            (false, false) => Self::Muted,
        }
    }

    pub fn localized_label(self, lang: &str) -> &'static str {
        let s = crate::i18n::strings(lang);
        match self {
            Self::Preparing => s.audio_preparing,
            Self::SystemMic => s.audio_system_and_mic,
            Self::SystemOnly => s.audio_system_only,
            Self::MicOnly => s.audio_mic_only,
            Self::Muted => s.audio_muted,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecorderSnapshot {
    pub capture_backend: Option<CaptureBackend>,
    pub capture_backend_label: Option<String>,
    pub active_output_idx: u32,
    pub monitor_notice: Option<String>,
    pub audio_mode: AudioMode,
    pub audio_mode_label: String,
    pub temp_buffer_dir: String,
    pub segment_duration_secs: u32,
    pub max_segments: u32,
    pub segment_count: usize,
    pub completed_segment_count: usize,
    pub buffer_bytes: u64,
    pub is_ffmpeg_running: bool,
    pub ffmpeg_pid: Option<u32>,
    pub last_error: Option<String>,
    pub is_reconnecting: bool,
    pub reconnecting_hint: Option<String>,
    pub recovery_count: u32,
    pub audio_availability: AudioAvailability,
}

struct RunningSession {
    child: Child,
    backend: CaptureBackend,
    output_idx: u32,
    audio_mode: AudioMode,
    video_stop: Arc<AtomicBool>,
    video_bridge: Option<crate::native_capture::NativeVideoBridge>,
    audio_stop: Arc<AtomicBool>,
    audio_bridges: Vec<AudioBridge>,
    pruner_stop_tx: watch::Sender<bool>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    fatal_stderr_hit: Arc<AtomicBool>,
    stderr_thread: Option<thread::JoinHandle<()>>,
    started_instant: Instant,
    _timer_guard: HighResTimerGuard,
    pid: u32,
    is_manual: bool,
    terminated: bool,
}

impl RunningSession {
    fn terminate_gracefully(mut self) {
        self.terminated = true;
        let _ = self.pruner_stop_tx.send(true);
        self.video_stop.store(true, Ordering::SeqCst);
        self.audio_stop.store(true, Ordering::SeqCst);

        // 1. Signal FFmpeg to finish cleanly via stdin `q`.
        if let Some(mut stdin) = self.child.stdin.take() {
            let _ = stdin.write_all(b"q\n");
            let _ = stdin.flush();
            drop(stdin);
        }

        // 2. Close all TCP input bridges BEFORE waiting on FFmpeg so every demuxer input
        //    (video MPEG-TS + per-app/system PCM + mic PCM) receives an immediate clean EOF.
        if let Some(mut bridge) = self.video_bridge.take() {
            bridge.stop();
        }
        for bridge in &mut self.audio_bridges {
            bridge.stop();
        }

        // 3. Give FFmpeg generous time (20s for manual MP4 flush, 3.5s for ring buffer)
        //    so it never gets killed while flushing the final fragment or container trailers.
        let timeout = if self.is_manual {
            MANUAL_GRACEFUL_STOP_TIMEOUT
        } else {
            GRACEFUL_STOP_TIMEOUT
        };
        let deadline = Instant::now() + timeout;
        let exited = loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break true,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50));
                }
                _ => break false,
            }
        };

        if !exited {
            let tail = self.format_stderr_tail().unwrap_or_default();
            crate::logger::warn(&format!(
                "FFmpeg (pid={}, manual={}) did not exit within {}ms; killing.{}",
                self.pid,
                self.is_manual,
                timeout.as_millis(),
                if tail.is_empty() {
                    String::new()
                } else {
                    format!(" stderr: {tail}")
                }
            ));
            let _ = self.child.kill();
            let _ = self.child.wait();
        }

        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
    }

    fn format_stderr_tail(&self) -> Option<String> {
        let guard = self.stderr_tail.lock().ok()?;
        if guard.is_empty() {
            return None;
        }
        Some(guard.iter().cloned().collect::<Vec<_>>().join(" | "))
    }
}

impl Drop for RunningSession {
    fn drop(&mut self) {
        if self.terminated {
            return;
        }
        self.terminated = true;
        let _ = self.pruner_stop_tx.send(true);
        self.video_stop.store(true, Ordering::SeqCst);
        self.audio_stop.store(true, Ordering::SeqCst);
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(mut bridge) = self.video_bridge.take() {
            bridge.stop();
        }
        for bridge in &mut self.audio_bridges {
            bridge.stop();
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
    }
}

struct ManualRecordingSession {
    session: RunningSession,
    part_path: PathBuf,
    final_path: PathBuf,
    started_instant: Instant,
    resume_buffer_after: bool,
    markers: Vec<f64>,
}

pub struct SnapshotGuard {
    state: Arc<(Mutex<u32>, Condvar)>,
}

impl Drop for SnapshotGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.state;
        if let Ok(mut active) = lock.lock() {
            *active = active.saturating_sub(1);
            if *active == 0 {
                cvar.notify_all();
            }
        }
    }
}

pub struct RecorderManager {
    session: Mutex<Option<RunningSession>>,
    manual_session: Mutex<Option<ManualRecordingSession>>,
    last_capture_sig: Mutex<Option<CaptureSignature>>,
    temp_buffer_dir: PathBuf,
    recovery_count: AtomicU32,
    consecutive_empty_failures: AtomicU32,
    privacy_masked: Arc<AtomicBool>,
    privacy_mask_state: Arc<crate::privacy_mask::PrivacyMaskState>,
    per_app_audio_state: Arc<crate::per_app_audio::PerAppAudioMixerState>,
    user_paused: AtomicBool,
    paused_tail_saved: AtomicBool,
    op_lock: tokio::sync::Mutex<()>,
    snapshot_state: Arc<(Mutex<u32>, Condvar)>,
}

impl RecorderManager {
    pub fn new(temp_buffer_dir: PathBuf) -> Self {
        Self {
            session: Mutex::new(None),
            manual_session: Mutex::new(None),
            last_capture_sig: Mutex::new(None),
            temp_buffer_dir,
            recovery_count: AtomicU32::new(0),
            consecutive_empty_failures: AtomicU32::new(0),
            privacy_masked: Arc::new(AtomicBool::new(false)),
            privacy_mask_state: Arc::new(crate::privacy_mask::PrivacyMaskState::new()),
            per_app_audio_state: Arc::new(crate::per_app_audio::PerAppAudioMixerState::default()),
            user_paused: AtomicBool::new(false),
            paused_tail_saved: AtomicBool::new(false),
            op_lock: tokio::sync::Mutex::new(()),
            snapshot_state: Arc::new((Mutex::new(0), Condvar::new())),
        }
    }

    pub fn privacy_masked_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.privacy_masked)
    }

    pub fn privacy_mask_state(&self) -> Arc<crate::privacy_mask::PrivacyMaskState> {
        Arc::clone(&self.privacy_mask_state)
    }

    pub fn per_app_audio_state(&self) -> Arc<crate::per_app_audio::PerAppAudioMixerState> {
        Arc::clone(&self.per_app_audio_state)
    }

    pub fn active_backend(&self) -> Option<CaptureBackend> {
        if let Ok(guard) = self.manual_session.lock() {
            if let Some(ref m) = *guard {
                return Some(m.session.backend);
            }
        }
        if let Ok(guard) = self.session.lock() {
            if let Some(ref s) = *guard {
                return Some(s.backend);
            }
        }
        None
    }

    pub fn set_privacy_masked(&self, masked: bool) {
        self.privacy_masked.store(masked, Ordering::SeqCst);
    }

    pub fn is_user_paused(&self) -> bool {
        self.user_paused.load(Ordering::SeqCst)
    }

    pub fn set_user_paused(&self, paused: bool) {
        self.user_paused.store(paused, Ordering::SeqCst);
    }

    pub fn is_paused_tail_saved(&self) -> bool {
        self.paused_tail_saved.load(Ordering::SeqCst)
    }

    pub fn set_paused_tail_saved(&self, saved: bool) {
        self.paused_tail_saved.store(saved, Ordering::SeqCst);
    }

    pub async fn lock_op(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.op_lock.lock().await
    }

    pub fn acquire_snapshot_guard(&self) -> SnapshotGuard {
        let (lock, _) = &*self.snapshot_state;
        if let Ok(mut active) = lock.lock() {
            *active = active.saturating_add(1);
        }
        SnapshotGuard {
            state: Arc::clone(&self.snapshot_state),
        }
    }

    pub fn recovery_count(&self) -> u32 {
        self.recovery_count.load(Ordering::SeqCst)
    }

    pub fn bump_recovery_count(&self) -> u32 {
        self.recovery_count.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn reset_recovery_count(&self) {
        self.recovery_count.store(0, Ordering::SeqCst);
    }

    pub fn consecutive_empty_failures(&self) -> u32 {
        self.consecutive_empty_failures.load(Ordering::SeqCst)
    }

    pub fn bump_empty_failures(&self) -> u32 {
        self.consecutive_empty_failures.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn reset_empty_failures(&self) {
        self.consecutive_empty_failures.store(0, Ordering::SeqCst);
    }

    pub fn last_capture_sig(&self) -> Option<CaptureSignature> {
        self.last_capture_sig.lock().ok().and_then(|g| g.clone())
    }

    pub fn set_last_capture_sig(&self, sig: Option<CaptureSignature>) {
        if let Ok(mut g) = self.last_capture_sig.lock() {
            *g = sig;
        }
    }

    pub fn temp_buffer_dir(&self) -> &Path {
        &self.temp_buffer_dir
    }

    pub fn is_running(&self) -> bool {
        self.session
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    pub fn is_manual_recording(&self) -> bool {
        self.manual_session
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    pub fn request_force_idr(&self) {
        if let Ok(guard) = self.session.lock() {
            if let Some(ref session) = *guard {
                if let Some(ref bridge) = session.video_bridge {
                    bridge.request_force_idr();
                }
            }
        }
    }

    pub fn can_hot_swap_native_monitor(&self) -> bool {
        let check = |session: &RunningSession| {
            matches!(session.backend, CaptureBackend::NativeWgc)
                && session.video_bridge.as_ref().is_some_and(|b| b.is_alive())
        };
        if let Ok(guard) = self.session.lock() {
            if let Some(ref s) = *guard {
                return check(s);
            }
        }
        if let Ok(guard) = self.manual_session.lock() {
            if let Some(ref m) = *guard {
                return check(&m.session);
            }
        }
        false
    }

    pub fn try_hot_swap_native_monitor(&self, output_idx: u32) -> bool {
        if let Ok(guard) = self.session.lock() {
            if let Some(ref session) = *guard {
                if matches!(session.backend, CaptureBackend::NativeWgc) {
                    if let Some(ref bridge) = session.video_bridge {
                        if bridge.switch_monitor(output_idx).is_ok() {
                            return true;
                        }
                    }
                }
            }
        }
        if let Ok(guard) = self.manual_session.lock() {
            if let Some(ref manual) = *guard {
                if matches!(manual.session.backend, CaptureBackend::NativeWgc) {
                    if let Some(ref bridge) = manual.session.video_bridge {
                        if bridge.switch_monitor(output_idx).is_ok() {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    pub fn shutdown_blocking(&self, cleanup_buffer_dir: bool) {
        let maybe_manual = self
            .manual_session
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(manual) = maybe_manual {
            manual.session.terminate_gracefully();
            if manual.part_path.is_file() {
                let _ = std::fs::rename(&manual.part_path, &manual.final_path);
            }
        }
        let maybe_session = self.session.lock().ok().and_then(|mut guard| guard.take());
        if let Some(session) = maybe_session {
            session.terminate_gracefully();
        }
        if cleanup_buffer_dir {
            let (lock, cvar) = &*self.snapshot_state;
            let deadline = Instant::now() + Duration::from_secs(5);
            if let Ok(mut active) = lock.lock() {
                while *active > 0 {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        crate::logger::warn("Timed out waiting for active clip snapshot(s) before shutdown cleanup.");
                        break;
                    }
                    match cvar.wait_timeout(active, remaining) {
                        Ok((guard, _)) => active = guard,
                        Err(_) => break,
                    }
                }
            }
            clear_buffer_dir_sync(&self.temp_buffer_dir, true);
        }
    }
}

/// Case-insensitive executable matcher supporting optional `.exe` suffix on either side.
pub fn is_process_blacklisted(exe_name: &str, blacklist: &[String]) -> bool {
    let target_lower = exe_name.trim().to_ascii_lowercase();
    let target_norm = target_lower.strip_suffix(".exe").unwrap_or(&target_lower);
    if target_norm.is_empty() {
        return false;
    }
    blacklist.iter().any(|entry| {
        let e_lower = entry.trim().to_ascii_lowercase();
        let e_norm = e_lower.strip_suffix(".exe").unwrap_or(&e_lower);
        !e_norm.is_empty() && e_norm == target_norm
    })
}

#[cfg(windows)]
fn query_process_exe_name(pid: u32) -> Option<String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => h,
            Err(err) => {
                log_privacy_lookup_error(pid, &format!("OpenProcess failed: {err}"));
                return None;
            }
        };
        let mut path_buf = vec![0u16; 1024];
        let mut path_len = path_buf.len() as u32;
        let query_res = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(path_buf.as_mut_ptr()),
            &mut path_len,
        );
        let _ = CloseHandle(handle);
        if let Err(err) = query_res {
            log_privacy_lookup_error(pid, &format!("QueryFullProcessImageNameW failed: {err}"));
            return None;
        }
        if path_len == 0 {
            return None;
        }
        let full_path = OsString::from_wide(&path_buf[..path_len as usize])
            .to_string_lossy()
            .into_owned();
        Path::new(&full_path)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
    }
}

#[cfg(windows)]
fn log_privacy_lookup_error(pid: u32, detail: &str) {
    static LAST_ERR_PID: AtomicU32 = AtomicU32::new(0);
    if LAST_ERR_PID.swap(pid, Ordering::Relaxed) != pid {
        crate::logger::warn(&format!("Privacy process lookup skipped for pid={pid}: {detail}"));
    }
}

#[cfg(windows)]
fn find_uwp_child_pid(hwnd: windows::Win32::Foundation::HWND, host_pid: u32) -> Option<u32> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetWindowThreadProcessId};

    struct SearchState {
        host_pid: u32,
        found_pid: Option<u32>,
    }

    unsafe extern "system" fn enum_child(child: HWND, lparam: LPARAM) -> BOOL {
        let st = &mut *(lparam.0 as *mut SearchState);
        let mut child_pid: u32 = 0;
        GetWindowThreadProcessId(child, Some(&mut child_pid));
        if child_pid != 0 && child_pid != st.host_pid {
            st.found_pid = Some(child_pid);
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut st = SearchState {
        host_pid,
        found_pid: None,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(hwnd),
            Some(enum_child),
            LPARAM((&mut st as *mut SearchState) as isize),
        );
    }
    st.found_pid
}

#[cfg(windows)]
pub(crate) fn resolve_window_exe_name(
    hwnd: windows::Win32::Foundation::HWND,
    pid: u32,
) -> Option<String> {
    let exe = query_process_exe_name(pid)?;
    // Unwrap UWP host frames so blacklisted Store/UWP apps match their real process name.
    if exe.eq_ignore_ascii_case("ApplicationFrameHost.exe") {
        if let Some(child_pid) = find_uwp_child_pid(hwnd, pid) {
            if let Some(real_exe) = query_process_exe_name(child_pid) {
                return Some(real_exe);
            }
        }
    }
    Some(exe)
}

#[cfg(windows)]
pub fn foreground_exe_name() -> Option<String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
    };

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut class_buf = [0u16; 64];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        if class_len > 0 {
            let class_name = OsString::from_wide(&class_buf[..class_len as usize])
                .to_string_lossy()
                .into_owned();
            if matches!(
                class_name.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return None;
            }
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        resolve_window_exe_name(hwnd, pid)
    }
}

#[cfg(not(windows))]
pub fn foreground_exe_name() -> Option<String> {
    None
}

/// Number of completed segments needed to cover `clip_duration_secs`.
pub fn max_completed_segments_for(clip_duration_secs: u32) -> u32 {
    (clip_duration_secs / SEGMENT_DURATION_SECS).max(1)
}

/// Number of segments retained on disk including safety margin (`clipDurationSecs + 6` + active slot).
pub fn buffer_keep_segments_for(clip_duration_secs: u32) -> usize {
    ((clip_duration_secs.saturating_add(BUFFER_SAFETY_MARGIN_SECS)) / SEGMENT_DURATION_SECS).max(1)
        as usize
        + 1
}

pub fn resolve_temp_buffer_dir(app: &AppHandle) -> PathBuf {
    if let Ok(local_data) = app.path().app_local_data_dir() {
        return local_data.join("temp_buffer");
    }
    std::env::temp_dir().join("clipper_temp_buffer")
}

/// Parses the numeric index from a `seg_XXXXXX.ts` segment filename.
pub fn parse_segment_index(path: &Path) -> Option<u64> {
    let name = path.file_name()?.to_str()?;
    let digits = name.strip_prefix("seg_")?.strip_suffix(".ts")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()
}

/// Returns the next FFmpeg `-segment_start_number` so new segments append cleanly
/// after the highest existing `seg_XXXXXX.ts` index in `dir`.
pub fn next_segment_start_number(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| parse_segment_index(&entry.path()))
        .max()
        .map(|last| last.saturating_add(1))
        .unwrap_or(0)
}

/// Lists `.ts` segment files sorted oldest-first by numeric `seg_%06d.ts` index.
pub fn list_segments_sorted(dir: &Path) -> Vec<(PathBuf, u64)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut segments = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("ts") {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        segments.push((path, size));
    }

    segments.sort_by(|a, b| match (parse_segment_index(&a.0), parse_segment_index(&b.0)) {
        (Some(ai), Some(bi)) => ai.cmp(&bi),
        _ => a.0.file_name().cmp(&b.0.file_name()),
    });
    segments
}

/// Deletes oldest segments until at most `max_segments_on_disk` remain.
#[cfg(test)]
pub fn prune_segments_sync(dir: &Path, max_segments_on_disk: usize) -> (usize, u64) {
    let mut segments = list_segments_sorted(dir);
    let keep = max_segments_on_disk.max(1);

    if segments.len() > keep {
        let remove_count = segments.len() - keep;
        for (old_path, _) in segments.drain(0..remove_count) {
            let _ = std::fs::remove_file(old_path);
        }
    }

    let total_bytes: u64 = segments.iter().map(|(_, size)| *size).sum();
    (segments.len(), total_bytes)
}

/// Prunes only the oldest segments when both count exceeds `min_keep_count` AND the
/// segment is older than `min_keep_age` (guarantees the last `clipDurationSecs + 6` seconds stay intact).
/// Tolerates backward system clock jumps and transient metadata errors without halting cleanup.
pub fn prune_segments_with_margin_sync(
    dir: &Path,
    min_keep_count: usize,
    min_keep_age: Duration,
) -> (usize, u64) {
    let mut segments = list_segments_sorted(dir);
    let keep = min_keep_count.max(1);
    let now = std::time::SystemTime::now();
    let max_rollback_keep = keep.saturating_add(10);

    let mut removed = Vec::new();
    let mut remaining = segments.len();
    for (idx, (old_path, _)) in segments.iter().enumerate() {
        if remaining <= keep {
            break;
        }
        let age_check = std::fs::metadata(old_path)
            .and_then(|m| m.modified())
            .ok()
            .map(|modified| now.duration_since(modified));
        let should_remove = match age_check {
            Some(Ok(age)) => age >= min_keep_age,
            Some(Err(_)) => remaining > max_rollback_keep,
            None => continue,
        };
        if !should_remove {
            continue;
        }
        if std::fs::remove_file(old_path).is_ok() {
            removed.push(idx);
            remaining -= 1;
        }
    }

    if !removed.is_empty() {
        let mut cursor = 0usize;
        segments.retain(|_| {
            let drop_it = removed.contains(&cursor);
            cursor += 1;
            !drop_it
        });
    }

    let total_bytes: u64 = segments.iter().map(|(_, size)| *size).sum();
    (segments.len(), total_bytes)
}

/// Escapes `%` in the directory portion of an FFmpeg segment muxer pattern so usernames/paths
/// containing `%` never get interpreted as format specifiers before joining `seg_%06d.ts`.
pub fn format_ffmpeg_segment_pattern(dir: &Path) -> String {
    let raw = dir.to_string_lossy();
    let escaped = raw.replace('%', "%%");
    let sep = if cfg!(windows) { '\\' } else { '/' };
    if escaped.ends_with(['\\', '/']) {
        format!("{escaped}seg_%06d.ts")
    } else {
        format!("{escaped}{sep}seg_%06d.ts")
    }
}

pub fn clear_buffer_dir_sync(dir: &Path, remove_dir: bool) {
    if !dir.exists() {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    if remove_dir {
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn format_buffer_error(err: &std::io::Error) -> String {
    format!("Failed to create buffer directory: {err}")
}

/// Caps capture FPS safely against the target monitor's refresh rate (returning `(fps, capped_from)`).
pub fn effective_fps_for_monitor(requested_fps: u32, refresh_hz: Option<u32>) -> (u32, Option<u32>) {
    let req = crate::settings::sanitize_fps(requested_fps);
    let Some(hz) = refresh_hz.filter(|&h| h > 0) else {
        return (req, None);
    };
    if req > hz {
        let safe = if hz >= 120 {
            120
        } else if hz >= 90 {
            90
        } else if hz >= 55 {
            60.min(hz)
        } else {
            30.min(hz)
        };
        (safe.max(15), Some(req))
    } else {
        (req, None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AudioInputSpec {
    is_mic: bool,
    volume_pct: u32,
    boost_enabled: bool,
}

impl AudioInputSpec {
    fn sys(volume_pct: u32) -> Self {
        Self {
            is_mic: false,
            volume_pct: volume_pct.min(200),
            boost_enabled: false,
        }
    }

    fn mic(volume_pct: u32, boost_enabled: bool) -> Self {
        Self {
            is_mic: true,
            volume_pct: crate::settings::sanitize_mic_volume_pct(volume_pct),
            boost_enabled,
        }
    }
}

/// Deterministic, silence-safe microphone boost chain replacing bare `dynaudnorm`:
/// removes sub-80 Hz rumble, gates quiet room noise below `-46 dBFS`, lifts quiet speech
/// above `-28 dBFS` with `+13 dB` makeup compression, and clamps peaks cleanly at `0.95`.
pub const MIC_BOOST_FILTER_CHAIN: &str = "highpass=f=80,agate=threshold=-46dB:ratio=3:attack=8:release=260:makeup=1,acompressor=threshold=-28dB:ratio=3.5:attack=5:release=160:makeup=13dB";

fn build_channel_gain_filters(spec: AudioInputSpec) -> String {
    let mut parts: Vec<String> = Vec::new();
    if spec.is_mic && spec.boost_enabled {
        parts.push(MIC_BOOST_FILTER_CHAIN.to_string());
    }
    if spec.volume_pct != 100 {
        let gain = (spec.volume_pct as f32) / 100.0;
        parts.push(format!("volume={gain:.2}"));
    }
    if spec.volume_pct > 100 || (spec.is_mic && spec.boost_enabled) {
        parts.push("alimiter=level=disabled:limit=0.95".to_string());
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(",{}", parts.join(","))
    }
}

/// Builds audio filtergraph chains and `(map_spec, optional_title)` outputs.
/// Adds `aresample=async=1:first_pts=0` on live multi-input streams so clock drift never
/// stalls `ddagrab`. Applies mic gain (`0–400%`), optional boost/auto-level, and `alimiter`
/// BEFORE `asplit=2` so BOTH Track 1 (`Mix`) and Track 3 (`Microphone`) receive identical polish.
/// Omits `volume`/`alimiter` at 100% with boost off for zero extra CPU overhead.
fn build_audio_filter_and_map(
    inputs: &[AudioInputSpec],
    multi_track: bool,
) -> (Vec<String>, Vec<(String, Option<&'static str>)>) {
    match inputs {
        [] => (Vec::new(), Vec::new()),
        [single] => {
            let filters = build_channel_gain_filters(*single);
            if filters.is_empty() {
                (Vec::new(), vec![("1:a".to_string(), None)])
            } else {
                (
                    vec![format!("[1:a]aresample=async=1:first_pts=0{filters}[aout]")],
                    vec![("[aout]".to_string(), None)],
                )
            }
        }
        [sys, mic] if multi_track => {
            let sys_filters = build_channel_gain_filters(*sys);
            let mic_filters = build_channel_gain_filters(*mic);
            // Always apply transparent peak limiter on Track 1 (Mix) so simultaneous loud game +
            // mic audio never hard-clips while remaining untouched at normal levels.
            let chains = vec![
                format!("[1:a]aresample=async=1:first_pts=0{sys_filters},asplit=2[sys_m][sys_t]"),
                format!("[2:a]aresample=async=1:first_pts=0{mic_filters},asplit=2[mic_m][mic_t]"),
                "[sys_m][mic_m]amix=inputs=2:duration=longest:dropout_transition=0:normalize=0,alimiter=level=disabled:limit=0.98:attack=2:release=40[a_mix]".to_string(),
            ];
            (
                chains,
                vec![
                    ("[a_mix]".to_string(), Some("Mix")),
                    ("[sys_t]".to_string(), Some("System")),
                    ("[mic_t]".to_string(), Some("Microphone")),
                ],
            )
        }
        specs => {
            let mut chains = Vec::new();
            let mut mix_inputs = String::new();
            let mut needs_mix_limiter = false;
            for (i, spec) in specs.iter().enumerate() {
                let input_idx = i + 1;
                let filters = build_channel_gain_filters(*spec);
                if spec.volume_pct > 100 || (spec.is_mic && spec.boost_enabled) {
                    needs_mix_limiter = true;
                }
                let label = if filters.is_empty() {
                    format!("ar{input_idx}")
                } else {
                    format!("a{input_idx}")
                };
                chains.push(format!(
                    "[{input_idx}:a]aresample=async=1:first_pts=0{filters}[{label}]"
                ));
                mix_inputs.push_str(&format!("[{label}]"));
            }
            let mix_limiter = if needs_mix_limiter {
                ",alimiter=level=disabled:limit=0.95"
            } else {
                ""
            };
            chains.push(format!(
                "{mix_inputs}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0{mix_limiter}[aout]",
                specs.len()
            ));
            (chains, vec![("[aout]".to_string(), None)])
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_ffmpeg_args_impl(
    backend: CaptureBackend,
    output_idx: u32,
    monitor_resolution: Option<(u32, u32)>,
    monitor_rect: Option<(i32, i32, u32, u32)>,
    encoder_kind: EncoderKind,
    video_codec: crate::settings::VideoCodec,
    settings: &AppSettings,
    capture_fps: u32,
    native_video_url: Option<&str>,
    audio_bridges: &[AudioBridge],
    audio_inputs: &[AudioInputSpec],
    output_pattern: &Path,
    segment_start_number: u64,
    manual_mp4_path: Option<&Path>,
) -> Vec<String> {
    let fps = capture_fps.clamp(15, 120);
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "warning".to_string(),
        "-y".to_string(),
    ];

    let is_native_wgc = matches!(backend, CaptureBackend::NativeWgc);

    match backend {
        CaptureBackend::NativeWgc => {
            let url = native_video_url.unwrap_or("tcp://127.0.0.1:0");
            args.extend([
                "-analyzeduration".to_string(),
                "100000".to_string(),
                "-probesize".to_string(),
                "65536".to_string(),
                "-fpsprobesize".to_string(),
                "0".to_string(),
                "-f".to_string(),
                "mpegts".to_string(),
                "-i".to_string(),
                url.to_string(),
            ]);
        }
        CaptureBackend::Ddagrab => {
            let dda_spec = format!(
                "ddagrab=framerate={fps}:draw_mouse=1:dup_frames=1:output_idx={output_idx}"
            );
            args.extend([
                "-f".to_string(),
                "lavfi".to_string(),
                "-i".to_string(),
                dda_spec,
            ]);
        }
        CaptureBackend::Gdigrab => {
            args.extend([
                "-f".to_string(),
                "gdigrab".to_string(),
                "-framerate".to_string(),
                fps.to_string(),
                "-draw_mouse".to_string(),
                "1".to_string(),
            ]);
            if let Some((ox, oy, w, h)) = monitor_rect {
                let even_w = (w & !1).max(2);
                let even_h = (h & !1).max(2);
                args.extend([
                    "-offset_x".to_string(),
                    ox.to_string(),
                    "-offset_y".to_string(),
                    oy.to_string(),
                    "-video_size".to_string(),
                    format!("{even_w}x{even_h}"),
                ]);
            }
            args.extend(["-i".to_string(), "desktop".to_string()]);
        }
    }

    for bridge in audio_bridges {
        let fmt = bridge.format();
        args.extend([
            "-f".to_string(),
            fmt.ffmpeg_sample_fmt().to_string(),
            "-ar".to_string(),
            fmt.sample_rate.to_string(),
            "-ac".to_string(),
            fmt.channels.to_string(),
            "-i".to_string(),
            bridge.url().to_string(),
        ]);
    }

    let zero_copy_d3d11 =
        matches!(backend, CaptureBackend::Ddagrab) && matches!(encoder_kind, EncoderKind::Nvenc);

    let mut filter_chains = Vec::new();
    let video_map = if is_native_wgc || zero_copy_d3d11 {
        "0:v".to_string()
    } else {
        let target_pix = if matches!(encoder_kind, EncoderKind::Libx264) {
            "yuv420p"
        } else {
            "nv12"
        };
        let vf = match backend {
            CaptureBackend::NativeWgc => unreachable!(),
            CaptureBackend::Ddagrab => {
                format!("[0:v]hwdownload,format=bgra,fps={fps},format={target_pix}[vout]")
            }
            CaptureBackend::Gdigrab => {
                format!("[0:v]fps={fps},format={target_pix}[vout]")
            }
        };
        filter_chains.push(vf);
        "[vout]".to_string()
    };

    let (audio_chains, audio_maps) =
        build_audio_filter_and_map(audio_inputs, settings.multi_track_audio);
    filter_chains.extend(audio_chains);

    if !filter_chains.is_empty() {
        args.push("-filter_complex".to_string());
        args.push(filter_chains.join(";"));
    }

    args.extend(["-map".to_string(), video_map]);
    for (a_map, _) in &audio_maps {
        args.extend(["-map".to_string(), a_map.clone()]);
    }

    if is_native_wgc {
        // Native WGC MFT outputs real-clock H.264 wrapped in MPEG-TS (90 kHz QPC PTS/PCR,
        // 1s IDR keyframes). Preserve hardware timestamps untouched via `-fps_mode passthrough`
        // and apply lossless BT.709 VUI + AUD metadata tagging.
        let bsf = if video_codec == crate::settings::VideoCodec::Hevc {
            "hevc_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=0:aud=insert"
        } else {
            "h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=0:aud=insert"
        };
        args.extend([
            "-c:v".to_string(),
            "copy".to_string(),
            "-fps_mode".to_string(),
            "passthrough".to_string(),
            "-bsf:v".to_string(),
            bsf.to_string(),
        ]);
    } else {
        // Lock strict constant frame rate across FFmpeg capture backends (including zero-copy D3D11 NVENC).
        args.extend([
            "-fps_mode".to_string(),
            "cfr".to_string(),
            "-r".to_string(),
            fps.to_string(),
        ]);

        args.extend(encoder::build_encoder_args_for_codec(
            encoder_kind,
            video_codec,
            fps,
            SEGMENT_DURATION_SECS,
            settings.quality_profile,
            monitor_resolution,
        ));
    }

    if !audio_maps.is_empty() {
        args.extend([
            "-c:a".to_string(),
            "aac".to_string(),
            "-b:a".to_string(),
            settings.quality_profile.audio_bitrate().to_string(),
            "-ar".to_string(),
            "48000".to_string(),
            "-ac".to_string(),
            "2".to_string(),
        ]);
        for (idx, (_, maybe_title)) in audio_maps.iter().enumerate() {
            if let Some(title) = maybe_title {
                args.push(format!("-metadata:s:a:{idx}"));
                args.push(format!("title={title}"));
            }
        }
    } else {
        args.push("-an".to_string());
    }

    if let Some(manual_path) = manual_mp4_path {
        // Write crash-safe Fragmented MP4 with immediate packet flushing during live capture so
        // every completed 1s keyframe fragment is flushed straight to disk (even sudden power
        // loss or process kill never yields a 0:00 missing-moov file). On clean stop,
        // `finalize_manual_recording_file` losslessly remuxes to `+faststart`.
        args.extend([
            "-flush_packets".to_string(),
            "1".to_string(),
            "-f".to_string(),
            "mp4".to_string(),
            "-movflags".to_string(),
            "+frag_keyframe+empty_moov+default_base_moof".to_string(),
            manual_path.to_string_lossy().into_owned(),
        ]);
    } else {
        // Keep continuous MPEG-TS timestamps (-reset_timestamps 0) so 1s segment seams stay
        // smooth (~2–3 ms jitter instead of ~13.3 ms stutter & 59.6 FPS drift).
        // Use `-segment_time 0.5` with `1.0 s` regular IDRs so normal segments stay ~1.0 s
        // while an out-of-band `F9` force-IDR closes the active segment in <= 0.5 s.
        // Enable `flush_packets=1` so packets reach disk continuously rather than stalling in avio.
        args.extend([
            "-f".to_string(),
            "segment".to_string(),
            "-segment_time".to_string(),
            "0.5".to_string(),
            "-segment_format".to_string(),
            "mpegts".to_string(),
            "-segment_format_options".to_string(),
            "flush_packets=1".to_string(),
            "-segment_start_number".to_string(),
            segment_start_number.to_string(),
            "-reset_timestamps".to_string(),
            "0".to_string(),
            match output_pattern.parent() {
                Some(parent) if output_pattern.file_name().and_then(|n| n.to_str()) == Some("seg_%06d.ts") => {
                    format_ffmpeg_segment_pattern(parent)
                }
                _ => output_pattern.to_string_lossy().into_owned(),
            },
        ]);
    }

    args
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn spawn_session_target(
    ffmpeg_path: &Path,
    backend: CaptureBackend,
    output_idx: u32,
    monitor_resolution: Option<(u32, u32)>,
    encoder_kind: EncoderKind,
    settings: &AppSettings,
    capture_fps: u32,
    temp_buffer_dir: &Path,
    clear_existing: bool,
    manual_mp4_path: Option<&Path>,
) -> Result<RunningSession, String> {
    spawn_session_target_with_canvas(
        ffmpeg_path,
        backend,
        output_idx,
        monitor_resolution,
        None,
        encoder_kind,
        settings,
        capture_fps,
        temp_buffer_dir,
        clear_existing,
        manual_mp4_path,
        None,
        None,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn spawn_session_target_with_canvas(
    ffmpeg_path: &Path,
    backend: CaptureBackend,
    output_idx: u32,
    monitor_resolution: Option<(u32, u32)>,
    canvas_override: Option<(u32, u32)>,
    encoder_kind: EncoderKind,
    settings: &AppSettings,
    capture_fps: u32,
    temp_buffer_dir: &Path,
    clear_existing: bool,
    manual_mp4_path: Option<&Path>,
    overlay_source: Option<Arc<crate::input_overlay::InputOverlayFrameSource>>,
    privacy_masked: Option<Arc<AtomicBool>>,
    privacy_mask_state: Option<Arc<crate::privacy_mask::PrivacyMaskState>>,
    per_app_audio_state: Option<Arc<crate::per_app_audio::PerAppAudioMixerState>>,
) -> Result<RunningSession, String> {
    if manual_mp4_path.is_none() {
        std::fs::create_dir_all(temp_buffer_dir)
            .map_err(|err| format_buffer_error(&err))?;
    }
    let segment_start_number = if manual_mp4_path.is_some() {
        0
    } else if clear_existing {
        clear_buffer_dir_sync(temp_buffer_dir, false);
        0
    } else {
        next_segment_start_number(temp_buffer_dir)
    };

    let session_t0_100ns = Arc::new(AtomicI64::new(0));
    let video_stop = Arc::new(AtomicBool::new(false));
    let mut video_bridge: Option<crate::native_capture::NativeVideoBridge> = None;
    let mut effective_res = canvas_override.or(monitor_resolution);

    if matches!(backend, CaptureBackend::NativeWgc) {
        let bridge = crate::native_capture::start_native_capture_bridge(
            crate::native_capture::NativeCaptureConfig {
                output_idx,
                canvas_override,
                fps: capture_fps.clamp(15, 120),
                segment_duration_secs: SEGMENT_DURATION_SECS,
                quality_profile: settings.quality_profile,
                codec: settings.video_codec,
                draw_mouse: true,
                overlay_source,
                privacy_masked,
                privacy_mask_state,
            },
            Arc::clone(&video_stop),
            Arc::clone(&session_t0_100ns),
        )?;
        effective_res = Some((bridge.width(), bridge.height()));
        video_bridge = Some(bridge);
    }

    let audio_stop = Arc::new(AtomicBool::new(false));
    let mut audio_bridges = Vec::new();
    let mut audio_inputs = Vec::new();
    let mut has_system = false;
    let mut has_mic = false;

    if settings.system_audio_enabled {
        let mut sys_bridge = None;
        if settings.per_app_audio_enabled {
            let mixer_state = per_app_audio_state.unwrap_or_else(|| {
                Arc::new(crate::per_app_audio::PerAppAudioMixerState::new(
                    settings.per_app_audio_rules.clone(),
                    settings.per_app_auto_include_new_apps,
                ))
            });
            mixer_state.update(
                settings.per_app_audio_rules.clone(),
                settings.per_app_auto_include_new_apps,
            );
            match crate::per_app_audio::start_per_app_audio_bridge(
                Arc::clone(&audio_stop),
                Arc::clone(&session_t0_100ns),
                mixer_state,
            ) {
                Ok(bridge) => sys_bridge = Some(bridge),
                Err(err) => {
                    crate::logger::warn(&format!(
                        "Per-App Audio unavailable ({err}); falling back to standard System Loopback."
                    ));
                }
            }
        }
        if sys_bridge.is_none() {
            sys_bridge = audio::start_system_audio_bridge(
                Arc::clone(&audio_stop),
                Arc::clone(&session_t0_100ns),
            )
            .ok();
        }
        if let Some(bridge) = sys_bridge {
            audio_bridges.push(bridge);
            audio_inputs.push(AudioInputSpec::sys(settings.system_audio_volume_pct));
            has_system = true;
        }
    }
    if settings.mic_enabled {
        let mic_device_id = (!settings.mic_device_id.trim().is_empty())
            .then(|| settings.mic_device_id.trim().to_string());
        if let Ok(bridge) = audio::start_mic_audio_bridge(
            Arc::clone(&audio_stop),
            Arc::clone(&session_t0_100ns),
            mic_device_id,
        ) {
            audio_bridges.push(bridge);
            audio_inputs.push(AudioInputSpec::mic(
                settings.mic_volume_pct,
                settings.mic_boost_enabled,
            ));
            has_mic = true;
        }
    }

    let gdigrab_rect = if matches!(backend, CaptureBackend::Gdigrab) {
        let mons = monitor::list_monitors();
        mons.iter()
            .find(|m| m.output_idx == output_idx)
            .or_else(|| mons.first())
            .map(|m| (m.left, m.top, m.width, m.height))
    } else {
        None
    };

    let output_pattern = temp_buffer_dir.join("seg_%06d.ts");
    let args = build_ffmpeg_args_impl(
        backend,
        output_idx,
        effective_res,
        gdigrab_rect,
        encoder_kind,
        settings.video_codec,
        settings,
        capture_fps,
        video_bridge.as_ref().map(|b| b.url()),
        &audio_bridges,
        &audio_inputs,
        &output_pattern,
        segment_start_number,
        manual_mp4_path,
    );

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_live_capture_command(&mut cmd);

    let timer_guard = HighResTimerGuard::acquire();
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            video_stop.store(true, Ordering::SeqCst);
            if let Some(mut bridge) = video_bridge {
                bridge.stop();
            }
            audio_stop.store(true, Ordering::SeqCst);
            for bridge in &mut audio_bridges {
                bridge.stop();
            }
            return Err(format!("Failed to launch FFmpeg: {err}"));
        }
    };

    let pid = child.id();
    let native_info = video_bridge
        .as_ref()
        .map(|b| format!(" native_enc='{}' {}x{}@{}fps", b.encoder_name(), b.width(), b.height(), b.fps()))
        .unwrap_or_default();
    crate::logger::info(&format!(
        "Capture started: pid={pid} backend={:?} output_idx={output_idx} res={effective_res:?} fps={capture_fps} encoder={:?}{native_info} multi_track={} manual={} seg_start={segment_start_number}",
        backend,
        encoder_kind,
        settings.multi_track_audio,
        manual_mp4_path.is_some(),
    ));
    let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(12)));
    let fatal_stderr_hit = Arc::new(AtomicBool::new(false));
    let stderr_thread = child.stderr.take().and_then(|stderr| {
        let tail = Arc::clone(&stderr_tail);
        let fatal_flag = Arc::clone(&fatal_stderr_hit);
        thread::Builder::new()
            .name("clipper-ffmpeg-stderr".to_string())
            .spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if is_fatal_capture_stderr(trimmed) {
                        fatal_flag.store(true, Ordering::SeqCst);
                        crate::logger::warn(&format!("Fatal capture stderr detected: {trimmed}"));
                    }
                    if let Ok(mut guard) = tail.lock() {
                        if guard.len() >= 10 {
                            guard.pop_front();
                        }
                        guard.push_back(trimmed.to_string());
                    }
                }
            })
            .ok()
    });

    let (pruner_stop_tx, _rx) = watch::channel(false);

    Ok(RunningSession {
        child,
        backend,
        output_idx,
        audio_mode: AudioMode::from_channels(has_system, has_mic),
        video_stop,
        video_bridge,
        audio_stop,
        audio_bridges,
        pruner_stop_tx,
        stderr_tail,
        fatal_stderr_hit,
        stderr_thread,
        started_instant: Instant::now(),
        _timer_guard: timer_guard,
        pid,
        is_manual: manual_mp4_path.is_some(),
        terminated: false,
    })
}

fn spawn_pruner_task(
    app: AppHandle,
    buffer_dir: PathBuf,
    clip_duration_secs: u32,
    preserved_initial_buffer: bool,
    mut stop_rx: watch::Receiver<bool>,
) {
    let max_completed = max_completed_segments_for(clip_duration_secs) as usize;
    // Keep clipDurationSecs + 6s safety margin plus the actively written last segment.
    let keep_on_disk = buffer_keep_segments_for(clip_duration_secs);
    let min_keep_age =
        Duration::from_secs(u64::from(clip_duration_secs.saturating_add(BUFFER_SAFETY_MARGIN_SECS)));

    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(PRUNE_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_emitted: Option<(usize, usize, bool)> = None;
        let session_started_at = Instant::now();
        let mut last_progress_at = Instant::now();
        let mut last_progress_snapshot: Option<BufferProgressSnapshot> = None;
        let mut saw_baseline = !preserved_initial_buffer;
        let mut produced_new_segment = false;
        let mut healthy_reset_done = false;

        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if *stop_rx.borrow() {
                        break;
                    }

                    let dir_clone = buffer_dir.clone();
                    let (count, bytes, progress) = tokio::task::spawn_blocking(move || {
                        let (cnt, b) = prune_segments_with_margin_sync(&dir_clone, keep_on_disk, min_keep_age);
                        let segments = list_segments_sorted(&dir_clone);
                        let snap = snapshot_buffer_progress(&segments);
                        (cnt, b, snap)
                    })
                    .await
                    .unwrap_or((0, 0, BufferProgressSnapshot::default()));

                    let recorder = app.state::<RecorderManager>();
                    if !saw_baseline {
                        saw_baseline = true;
                        last_progress_snapshot = Some(progress);
                        last_progress_at = Instant::now();
                    } else if has_buffer_progressed(last_progress_snapshot, progress) {
                        last_progress_snapshot = Some(progress);
                        last_progress_at = Instant::now();
                        if !produced_new_segment {
                            produced_new_segment = true;
                            recorder.reset_empty_failures();
                        }
                    }

                    let elapsed_ms = last_progress_at.elapsed().as_millis();
                    let mut crashed_session: Option<(RunningSession, String, bool, bool)> = None;
                    let state = app.state::<AppState>();
                    let mut is_running_now = false;

                    if let Ok(mut session_guard) = recorder.session.lock() {
                        if let Some(session) = session_guard.as_mut() {
                            let fatal_hit = session.fatal_stderr_hit.load(Ordering::SeqCst);
                            let native_err = session.video_bridge.as_ref().and_then(|b| b.take_error());
                            let native_died = session.video_bridge.as_ref().is_some_and(|b| !b.is_alive());
                            let in_grace = session.started_instant.elapsed() < STALE_STARTUP_GRACE;
                            let stale_hit = !in_grace
                                && is_buffer_stale(last_progress_at.elapsed(), STALE_BUFFER_TIMEOUT);

                            if let Ok(Some(exit_status)) = session.child.try_wait() {
                                let detail = session.format_stderr_tail().or(native_err);
                                let msg = match detail {
                                    Some(tail) => format!("FFmpeg exited unexpectedly ({exit_status}): {tail}"),
                                    None => format!("FFmpeg exited unexpectedly ({exit_status})."),
                                };
                                let should_recover = fatal_hit || native_died || !state.is_quitting();
                                if let Some(dead) = session_guard.take() {
                                    crashed_session = Some((dead, msg, should_recover, true));
                                }
                            } else if let Some(err_msg) = native_err {
                                let observed = format!(
                                    "observed=(count={}, max_idx={:?}, total_bytes={}, elapsed_ms={elapsed_ms})",
                                    progress.count, progress.max_idx, progress.total_bytes
                                );
                                let reason = format!("Native capture error ({err_msg}) {observed}");
                                if let Some(stuck) = session_guard.take() {
                                    crashed_session = Some((stuck, reason, true, true));
                                }
                            } else if native_died {
                                let observed = format!(
                                    "observed=(count={}, max_idx={:?}, total_bytes={}, elapsed_ms={elapsed_ms})",
                                    progress.count, progress.max_idx, progress.total_bytes
                                );
                                let reason = format!("Native capture thread stopped unexpectedly {observed}");
                                if let Some(stuck) = session_guard.take() {
                                    crashed_session = Some((stuck, reason, true, true));
                                }
                            } else if fatal_hit || stale_hit {
                                let detail = session.format_stderr_tail().unwrap_or_default();
                                let observed = format!(
                                    "observed=(count={}, max_idx={:?}, total_bytes={}, elapsed_ms={elapsed_ms})",
                                    progress.count, progress.max_idx, progress.total_bytes
                                );
                                let reason = if fatal_hit {
                                    format!("Fatal capture error detected ({detail}) {observed}")
                                } else {
                                    format!(
                                        "Stale buffer detected (no progress for {:.1}s). {observed} {detail}",
                                        last_progress_at.elapsed().as_secs_f32()
                                    )
                                };
                                if let Some(stuck) = session_guard.take() {
                                    crashed_session = Some((stuck, reason, true, fatal_hit));
                                }
                            } else {
                                is_running_now = true;
                            }
                        }
                    }

                    if let Some((dead, reason, auto_recover, is_transient)) = crashed_session {
                        let empty_fails = if produced_new_segment {
                            0
                        } else {
                            recorder.bump_empty_failures()
                        };
                        let preserve_on_recover = is_transient && empty_fails < 3;
                        let flush_dir = buffer_dir.clone();
                        let (kept_count, kept_bytes, next_start) =
                            tokio::task::spawn_blocking(move || {
                                dead.terminate_gracefully();
                                if preserve_on_recover {
                                    prune_trailing_incomplete_segment_sync(&flush_dir)
                                } else {
                                    let (c, b) = flush_stale_buffer_sync(&flush_dir);
                                    (c, b, 0)
                                }
                            })
                            .await
                            .unwrap_or((0, 0, 0));

                        if preserve_on_recover {
                            crate::logger::warn(&format!(
                                "Watchdog tripped (transient): {reason} | preserved {kept_count} completed segments (next_seg={next_start}) | auto_recover={auto_recover}"
                            ));
                        } else {
                            crate::logger::warn(&format!(
                                "Watchdog tripped: {reason} | flushed stale temp_buffer (empty_fails={empty_fails}) | auto_recover={auto_recover}"
                            ));
                        }

                        if auto_recover
                            && !state.is_quitting()
                            && !state.is_privacy_buffer_paused()
                            && !recorder.is_manual_recording()
                        {
                            let attempt = recorder.bump_recovery_count();
                            let hint = (attempt >= 3).then(|| "borderless_hint".to_string());
                            let delay_ms = recovery_backoff_ms(attempt);
                            crate::logger::info(&format!(
                                "Auto-recovery attempt #{attempt} scheduled in {delay_ms} ms (preserve={preserve_on_recover})"
                            ));
                            state.set_reconnecting(true, attempt, hint);
                            let kept_completed = kept_count.min(max_completed);
                            let _ = state.update_recorder_metrics(
                                kept_count,
                                kept_completed,
                                kept_bytes,
                                None,
                                None,
                                None,
                                false,
                                None,
                                None,
                            );
                            if let Ok((st, settings)) = state.set_recording_status(RecordingStatus::Starting) {
                                tray::sync_tray(&app, st, settings.show_tray_status_badge);
                            }
                            if let Ok(snapshot) = state.snapshot(&app) {
                                let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                            }
                            let app_recover = app.clone();
                            tauri::async_runtime::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                                let st = app_recover.state::<AppState>();
                                let rec = app_recover.state::<RecorderManager>();
                                if !st.is_quitting()
                                    && !st.is_privacy_buffer_paused()
                                    && !rec.is_manual_recording()
                                    && !rec.is_running()
                                {
                                    let op_guard = rec.lock_op().await;
                                    if !st.is_quitting()
                                        && !st.is_privacy_buffer_paused()
                                        && !rec.is_manual_recording()
                                        && !rec.is_running()
                                    {
                                        let _ = start_recording_internal_locked(
                                            &app_recover,
                                            None,
                                            None,
                                            preserve_on_recover,
                                            true,
                                            &op_guard,
                                        )
                                        .await;
                                    }
                                }
                            });
                        } else {
                            let _ = state.update_recorder_metrics(
                                kept_count,
                                kept_count.min(max_completed),
                                kept_bytes,
                                None,
                                None,
                                None,
                                false,
                                None,
                                Some(reason),
                            );
                            if let Ok((next_status, settings)) = state.set_recording_status(RecordingStatus::Error) {
                                tray::sync_tray(&app, next_status, settings.show_tray_status_badge);
                            }
                            if let Ok(snapshot) = state.snapshot(&app) {
                                let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                            }
                        }
                        break;
                    }

                    if !healthy_reset_done
                        && is_running_now
                        && session_started_at.elapsed() >= HEALTHY_RECOVERY_RESET
                    {
                        healthy_reset_done = true;
                        if recorder.recovery_count() > 0 {
                            crate::logger::info("Capture healthy for 10s; resetting recovery counter.");
                            recorder.reset_recovery_count();
                            state.set_reconnecting(false, 0, None);
                            if let Ok(snapshot) = state.snapshot(&app) {
                                let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                            }
                        }
                    }

                    let completed = count.saturating_sub(1).min(max_completed);
                    state.update_buffer_usage(count, completed, bytes);

                    // Emit only when visible AND segment count or running state actually changed.
                    let window_visible = app
                        .get_webview_window(window::MAIN_WINDOW_LABEL)
                        .and_then(|w| w.is_visible().ok())
                        .unwrap_or(false);
                    let signature = (count, completed, is_running_now);
                    if window_visible && last_emitted != Some(signature) {
                        last_emitted = Some(signature);
                        let _ = app.emit(
                            RECORDER_METRICS_EVENT,
                            serde_json::json!({
                                "segmentCount": count,
                                "completedSegmentCount": completed,
                                "bufferBytes": bytes,
                            }),
                        );
                    }
                }
                changed = stop_rx.changed() => {
                    if changed.is_err() || *stop_rx.borrow() {
                        break;
                    }
                }
            }
        }
    });
}

pub async fn start_recording(app: &AppHandle) -> Result<(), String> {
    let recorder = app.state::<RecorderManager>();
    let op_guard = recorder.op_lock.lock().await;
    start_recording_internal_locked(app, None, None, false, false, &op_guard).await
}

async fn start_recording_internal_locked(
    app: &AppHandle,
    explicit_output_idx: Option<u32>,
    explicit_notice: Option<String>,
    preserve_buffer: bool,
    from_recovery: bool,
    _op_guard: &tokio::sync::MutexGuard<'_, ()>,
) -> Result<(), String> {
    let recorder = app.state::<RecorderManager>();
    let state = app.state::<AppState>();
    if recorder.is_running() {
        return Ok(());
    }

    let (ffmpeg_path, encoder_kind, settings) = state.capture_launch_params()?;

    // Resolve DXGI output_idx and canvas/FPS ceiling.
    // In AutoFocus mode, keep the canvas and FPS ceiling anchored to the highest-resolution /
    // primary monitor so starting on a 60 Hz secondary display never downgrades Display 1.
    let mode = settings.monitor_mode.clone();
    let lang = settings.language.clone();
    let (target_output_idx, monitor_resolution, canvas_override, capture_fps, monitor_notice) =
        tokio::task::spawn_blocking(move || {
            let monitors = monitor::list_monitors();
            let (idx, mut notice) = if let Some(explicit_idx) = explicit_output_idx {
                (explicit_idx, explicit_notice)
            } else {
                let fg_idx = if matches!(mode, monitor::MonitorMode::AutoFocus) {
                    monitor::foreground_monitor_output_idx(&monitors)
                } else {
                    None
                };
                monitor::resolve_target_output_idx_localized(&mode, &monitors, fg_idx, &lang)
            };
            let is_auto = matches!(mode, monitor::MonitorMode::AutoFocus);
            let target_mon = monitors.iter().find(|m| m.output_idx == idx);
            let canvas_mon = if is_auto {
                monitor::select_auto_focus_canvas_monitor(&monitors).or(target_mon)
            } else {
                target_mon
            };
            let dims = target_mon.map(|m| (m.width, m.height));
            let canvas_ov = if is_auto {
                canvas_mon.and_then(|m| {
                    if m.native_width >= 64 && m.native_height >= 64 {
                        Some((m.native_width & !1, m.native_height & !1))
                    } else {
                        crate::native_capture::physical_monitor_size(m.output_idx)
                    }
                })
            } else {
                None
            };
            let refresh_hz = canvas_mon.map(|m| m.refresh_hz);
            let (eff_fps, capped_from) = effective_fps_for_monitor(settings.fps, refresh_hz);
            if let (Some(req_fps), Some(hz)) = (capped_from, refresh_hz) {
                if notice.is_none() {
                    let display_num = canvas_mon.map(|m| m.output_idx).unwrap_or(idx).saturating_add(1);
                    notice = Some(format!(
                        "{req_fps} FPS exceeds Display {display_num} refresh rate ({hz} Hz); capturing at {eff_fps} FPS."
                    ));
                }
            }
            (idx, dims, canvas_ov, eff_fps, notice)
        })
        .await
        .unwrap_or((0, None, None, crate::settings::sanitize_fps(settings.fps), None));

    state.set_active_capture_fps(capture_fps);
    state.set_monitor_notice(monitor_notice);

    if let Ok((st, app_settings)) = state.set_recording_status(RecordingStatus::Starting) {
        tray::sync_tray(app, st, app_settings.show_tray_status_badge);
    }
    if let Ok(snapshot) = state.snapshot(app) {
        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
    }

    let next_sig = CaptureSignature {
        output_idx: target_output_idx,
        resolution: monitor_resolution,
        fps: capture_fps,
        multi_track_audio: settings.multi_track_audio,
    };
    let effective_preserve = if from_recovery {
        preserve_buffer
            && should_preserve_buffer_on_recovery(
                recorder.last_capture_sig().as_ref(),
                &next_sig,
                recorder.consecutive_empty_failures(),
            )
    } else {
        preserve_buffer
    };

    let buffer_dir = recorder.temp_buffer_dir().to_path_buf();
    let clip_duration_secs = settings.clip_duration_secs;
    let max_completed = max_completed_segments_for(clip_duration_secs) as usize;
    let overlay_source = app
        .try_state::<crate::input_overlay::InputOverlayManager>()
        .map(|m| m.frame_source());
    let privacy_mask_state = Some(recorder.privacy_mask_state());
    let per_app_audio_state = Some(recorder.per_app_audio_state());

    if settings.per_app_audio_enabled && !recorder.per_app_audio_state().is_supported() {
        let _ = app.emit(
            RECORDER_NOTICE_EVENT,
            build_recorder_notice(
                "per_app_fallback",
                "Per-App Audio unsupported",
                "Windows 10 Build 19041+ required — using standard System Loopback.",
            ),
        );
    }

    let start_result = tokio::task::spawn_blocking(move || -> Result<RunningSession, String> {
        let req_codec = settings.video_codec;
        let mut attempts: Vec<(CaptureBackend, EncoderKind, crate::settings::VideoCodec)> = vec![
            (CaptureBackend::NativeWgc, encoder_kind, req_codec),
        ];
        if req_codec != crate::settings::VideoCodec::H264 {
            attempts.push((
                CaptureBackend::NativeWgc,
                encoder_kind,
                crate::settings::VideoCodec::H264,
            ));
        }
        attempts.push((CaptureBackend::Ddagrab, encoder_kind, req_codec));
        attempts.push((CaptureBackend::Gdigrab, encoder_kind, req_codec));
        if encoder_kind.is_hardware() {
            attempts.push((
                CaptureBackend::Ddagrab,
                EncoderKind::Libx264,
                crate::settings::VideoCodec::H264,
            ));
            attempts.push((
                CaptureBackend::Gdigrab,
                EncoderKind::Libx264,
                crate::settings::VideoCodec::H264,
            ));
        }
        let mut last_err = String::from("Failed to start capture.");

        for (backend, enc, codec) in attempts {
            if req_codec != crate::settings::VideoCodec::H264
                && codec == crate::settings::VideoCodec::H264
            {
                crate::logger::warn(&format!(
                    "Requested video codec {:?} unavailable on {:?}; falling back to H.264.",
                    req_codec, backend
                ));
            }
            let mut attempt_settings = settings.clone();
            attempt_settings.video_codec = codec;
            match spawn_session_target_with_canvas(
                &ffmpeg_path,
                backend,
                target_output_idx,
                monitor_resolution,
                canvas_override,
                enc,
                &attempt_settings,
                capture_fps,
                &buffer_dir,
                !effective_preserve,
                None,
                overlay_source.clone(),
                None,
                privacy_mask_state.clone(),
                per_app_audio_state.clone(),
            ) {
                Ok(mut session) => {
                    thread::sleep(STARTUP_HEALTH_CHECK);
                    let native_err = session.video_bridge.as_ref().and_then(|b| b.take_error());
                    let native_died = session.video_bridge.as_ref().is_some_and(|b| !b.is_alive());
                    if let Some(nerr) = native_err {
                        session.terminate_gracefully();
                        last_err = format!("{}: {nerr}", backend.display_label());
                        crate::logger::warn(&format!("Backend fallback after startup error: {last_err}"));
                        continue;
                    }
                    if native_died {
                        session.terminate_gracefully();
                        last_err = format!("{}: native capture thread exited early", backend.display_label());
                        crate::logger::warn(&format!("Backend fallback after startup error: {last_err}"));
                        continue;
                    }
                    match session.child.try_wait() {
                        Ok(None) => return Ok(session),
                        Ok(Some(status)) => {
                            let detail = session.format_stderr_tail().unwrap_or_default();
                            session.terminate_gracefully();
                            last_err = if detail.is_empty() {
                                format!("{} exit code: {status}", backend.display_label())
                            } else {
                                format!("{}: {detail}", backend.display_label())
                            };
                            crate::logger::warn(&format!("Backend fallback after exit: {last_err}"));
                        }
                        Err(err) => {
                            session.terminate_gracefully();
                            last_err = format!("{} status check error: {err}", backend.display_label());
                        }
                    }
                }
                Err(err) => {
                    last_err = format!("{}: {err}", backend.display_label());
                    crate::logger::warn(&format!("Backend unavailable, falling back: {last_err}"));
                }
            }
        }

        Err(last_err)
    })
    .await
    .map_err(|err| format!("Recording task error: {err}"))?;

    match start_result {
        Ok(session) => {
            let backend = session.backend;
            let active_idx = session.output_idx;
            let audio_mode = session.audio_mode;
            let pid = session.pid;
            let stop_rx = session.pruner_stop_tx.subscribe();

            if let Ok(mut guard) = recorder.session.lock() {
                *guard = Some(session);
            }
            recorder.set_last_capture_sig(Some(next_sig));

            let (init_count, init_bytes) = if effective_preserve {
                let segments = list_segments_sorted(recorder.temp_buffer_dir());
                let total_bytes: u64 = segments.iter().map(|(_, sz)| *sz).sum();
                (segments.len(), total_bytes)
            } else {
                (0, 0)
            };
            let init_completed = init_count.saturating_sub(1).min(max_completed);

            state.set_reconnecting(false, recorder.recovery_count(), None);
            let _ = state.update_recorder_metrics(
                init_count,
                init_completed,
                init_bytes,
                Some(backend),
                Some(active_idx),
                Some(audio_mode),
                true,
                Some(pid),
                None,
            );
            recorder.set_paused_tail_saved(false);
            if let Ok((st, app_settings)) = state.set_recording_status(RecordingStatus::Active) {
                tray::sync_tray(app, st, app_settings.show_tray_status_badge);
            }

            spawn_pruner_task(
                app.clone(),
                recorder.temp_buffer_dir().to_path_buf(),
                clip_duration_secs,
                effective_preserve && init_count > 0,
                stop_rx,
            );

            if let Ok(snapshot) = state.snapshot(app) {
                let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
            }
            Ok(())
        }
        Err(err_msg) => {
            crate::logger::error(&format!("Capture failed to start: {err_msg}"));
            let _ = state.update_recorder_metrics(
                0,
                0,
                0,
                None,
                None,
                Some(AudioMode::Muted),
                false,
                None,
                Some(err_msg.clone()),
            );
            if let Ok((st, app_settings)) = state.set_recording_status(RecordingStatus::Error) {
                tray::sync_tray(app, st, app_settings.show_tray_status_badge);
            }
            if let Ok(snapshot) = state.snapshot(app) {
                let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
            }
            Err(err_msg)
        }
    }
}

pub async fn pause_recording(app: &AppHandle, clear_segments: bool) {
    let recorder = app.state::<RecorderManager>();
    let op_guard = recorder.op_lock.lock().await;
    pause_recording_locked(app, clear_segments, &op_guard).await;
}

async fn pause_recording_locked(
    app: &AppHandle,
    clear_segments: bool,
    _op_guard: &tokio::sync::MutexGuard<'_, ()>,
) {
    let recorder = app.state::<RecorderManager>();
    let maybe_session = recorder.session.lock().ok().and_then(|mut guard| guard.take());
    let buffer_dir = recorder.temp_buffer_dir().to_path_buf();

    let (count, bytes) = tokio::task::spawn_blocking(move || {
        if let Some(session) = maybe_session {
            session.terminate_gracefully();
        }
        if clear_segments {
            clear_buffer_dir_sync(&buffer_dir, false);
            (0, 0)
        } else {
            let segments = list_segments_sorted(&buffer_dir);
            let total_bytes = segments.iter().map(|(_, sz)| *sz).sum();
            (segments.len(), total_bytes)
        }
    })
    .await
    .unwrap_or((0, 0));

    let state = app.state::<AppState>();
    let max_completed =
        max_completed_segments_for(state.current_settings().clip_duration_secs) as usize;
    let completed = count.min(max_completed);
    let _ = state.update_recorder_metrics(count, completed, bytes, None, None, None, false, None, None);
    state.set_reconnecting(false, 0, None);
    recorder.reset_recovery_count();
    recorder.reset_empty_failures();
    if let Ok((st, app_settings)) = state.set_recording_status(RecordingStatus::Paused) {
        tray::sync_tray(app, st, app_settings.show_tray_status_badge);
    }
    if let Ok(snapshot) = state.snapshot(app) {
        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
    }
}

pub async fn toggle_recording(app: &AppHandle) -> Result<(), String> {
    let recorder = app.state::<RecorderManager>();
    let op_guard = recorder.op_lock.lock().await;
    let state = app.state::<AppState>();
    let should_pause =
        recorder.is_running() || state.current_status() == RecordingStatus::Starting;

    if should_pause {
        recorder.set_user_paused(true);
        pause_recording_locked(app, false, &op_guard).await;
        Ok(())
    } else {
        recorder.set_user_paused(false);
        recorder.set_paused_tail_saved(false);
        start_recording_internal_locked(app, None, None, false, false, &op_guard).await
    }
}

pub async fn restart_if_running(app: &AppHandle) -> Result<(), String> {
    let recorder = app.state::<RecorderManager>();
    let op_guard = recorder.op_lock.lock().await;
    if !recorder.is_running() {
        return Ok(());
    }
    recorder.set_last_capture_sig(None);
    pause_recording_locked(app, true, &op_guard).await;
    start_recording_internal_locked(app, None, None, false, false, &op_guard).await
}

pub async fn switch_monitor_live_or_restart(
    app: &AppHandle,
    target_output_idx: u32,
    notice: Option<String>,
) -> Result<(), String> {
    let recorder = app.state::<RecorderManager>();
    let op_guard = recorder.op_lock.lock().await;
    let state = app.state::<AppState>();
    if recorder.try_hot_swap_native_monitor(target_output_idx) {
        state.set_active_output_idx(target_output_idx);
        state.set_monitor_notice(notice);
        drop(op_guard);
        crate::input_overlay::sync_from_settings(app);
        if let Ok(snapshot) = state.snapshot(app) {
            let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
        }
        return Ok(());
    }
    if recorder.is_running() {
        pause_recording_locked(app, false, &op_guard).await;
        let res = start_recording_internal_locked(
            app,
            Some(target_output_idx),
            notice,
            true,
            false,
            &op_guard,
        )
        .await;
        drop(op_guard);
        crate::input_overlay::sync_from_settings(app);
        return res;
    }
    Ok(())
}

pub async fn start_manual_recording(app: &AppHandle) -> Result<(), String> {
    let recorder = app.state::<RecorderManager>();
    let op_guard = recorder.op_lock.lock().await;
    if recorder.is_manual_recording() {
        return Ok(());
    }
    let state = app.state::<AppState>();
    let resume_buffer_after = recorder.is_running();
    if resume_buffer_after {
        pause_recording_locked(app, false, &op_guard).await;
    }
    let (ffmpeg_path, encoder_kind, settings) = state.capture_launch_params()?;
    let clips_root = PathBuf::from(&settings.clips_dir);
    let recordings_target = crate::library::recordings_subdir(&clips_root);
    std::fs::create_dir_all(&recordings_target)
        .map_err(|err| format!("Failed to create recordings folder: {err}"))?;
    let app_prefix = crate::clipper::foreground_app_prefix();
    let final_path = crate::clipper::generate_unique_clip_path(&recordings_target, &app_prefix);
    let part_path = final_path.with_extension("part.mp4");
    let buffer_dir = recorder.temp_buffer_dir().to_path_buf();

    let mode = settings.monitor_mode.clone();
    let lang = settings.language.clone();
    let (target_output_idx, monitor_resolution, canvas_override, capture_fps) =
        tokio::task::spawn_blocking(move || {
            let monitors = monitor::list_monitors();
            let is_auto = matches!(mode, monitor::MonitorMode::AutoFocus);
            let fg_idx = if is_auto {
                monitor::foreground_monitor_output_idx(&monitors)
            } else {
                None
            };
            let (idx, _) =
                monitor::resolve_target_output_idx_localized(&mode, &monitors, fg_idx, &lang);
            let target_mon = monitors.iter().find(|m| m.output_idx == idx);
            let canvas_mon = if is_auto {
                monitor::select_auto_focus_canvas_monitor(&monitors).or(target_mon)
            } else {
                target_mon
            };
            let dims = target_mon.map(|m| (m.width, m.height));
            let canvas_ov = if is_auto {
                canvas_mon.and_then(|m| {
                    if m.native_width >= 64 && m.native_height >= 64 {
                        Some((m.native_width & !1, m.native_height & !1))
                    } else {
                        crate::native_capture::physical_monitor_size(m.output_idx)
                    }
                })
            } else {
                None
            };
            let (eff_fps, _) = effective_fps_for_monitor(settings.fps, canvas_mon.map(|m| m.refresh_hz));
            (idx, dims, canvas_ov, eff_fps)
        })
        .await
        .unwrap_or((0, None, None, crate::settings::sanitize_fps(settings.fps)));

    let part_clone = part_path.clone();
    let overlay_source = app
        .try_state::<crate::input_overlay::InputOverlayManager>()
        .map(|m| m.frame_source());
    let privacy_masked = Some(recorder.privacy_masked_flag());
    let privacy_mask_state = Some(recorder.privacy_mask_state());
    let per_app_audio_state = Some(recorder.per_app_audio_state());
    recorder.set_privacy_masked(false);
    let start_result = tokio::task::spawn_blocking(move || -> Result<RunningSession, String> {
        let req_codec = settings.video_codec;
        let mut attempts: Vec<(CaptureBackend, EncoderKind, crate::settings::VideoCodec)> = vec![
            (CaptureBackend::NativeWgc, encoder_kind, req_codec),
        ];
        if req_codec != crate::settings::VideoCodec::H264 {
            attempts.push((
                CaptureBackend::NativeWgc,
                encoder_kind,
                crate::settings::VideoCodec::H264,
            ));
        }
        attempts.push((CaptureBackend::Ddagrab, encoder_kind, req_codec));
        attempts.push((CaptureBackend::Gdigrab, encoder_kind, req_codec));
        if encoder_kind.is_hardware() {
            attempts.push((
                CaptureBackend::Ddagrab,
                EncoderKind::Libx264,
                crate::settings::VideoCodec::H264,
            ));
            attempts.push((
                CaptureBackend::Gdigrab,
                EncoderKind::Libx264,
                crate::settings::VideoCodec::H264,
            ));
        }
        let mut last_err = String::from("Failed to start manual recording.");
        for (backend, enc, codec) in attempts {
            if req_codec != crate::settings::VideoCodec::H264
                && codec == crate::settings::VideoCodec::H264
            {
                crate::logger::warn(&format!(
                    "Manual recording: requested codec {:?} unavailable on {:?}; falling back to H.264.",
                    req_codec, backend
                ));
            }
            let mut attempt_settings = settings.clone();
            attempt_settings.video_codec = codec;
            match spawn_session_target_with_canvas(
                &ffmpeg_path,
                backend,
                target_output_idx,
                monitor_resolution,
                canvas_override,
                enc,
                &attempt_settings,
                capture_fps,
                &buffer_dir,
                false,
                Some(&part_clone),
                overlay_source.clone(),
                privacy_masked.clone(),
                privacy_mask_state.clone(),
                per_app_audio_state.clone(),
            ) {
                Ok(mut session) => {
                    thread::sleep(STARTUP_HEALTH_CHECK);
                    let native_err = session.video_bridge.as_ref().and_then(|b| b.take_error());
                    let native_died = session.video_bridge.as_ref().is_some_and(|b| !b.is_alive());
                    if let Some(nerr) = native_err {
                        session.terminate_gracefully();
                        let _ = std::fs::remove_file(&part_clone);
                        last_err = format!("{}: {nerr}", backend.display_label());
                        crate::logger::warn(&format!("Manual backend fallback after startup error: {last_err}"));
                        continue;
                    }
                    if native_died {
                        session.terminate_gracefully();
                        let _ = std::fs::remove_file(&part_clone);
                        last_err = format!("{}: native capture thread exited early", backend.display_label());
                        crate::logger::warn(&format!("Manual backend fallback after startup error: {last_err}"));
                        continue;
                    }
                    match session.child.try_wait() {
                        Ok(None) => return Ok(session),
                        Ok(Some(status)) => {
                            let detail = session.format_stderr_tail().unwrap_or_default();
                            session.terminate_gracefully();
                            let _ = std::fs::remove_file(&part_clone);
                            last_err = if detail.is_empty() {
                                format!("{} exit code: {status}", backend.display_label())
                            } else {
                                format!("{}: {detail}", backend.display_label())
                            };
                            crate::logger::warn(&format!("Manual backend fallback after exit: {last_err}"));
                        }
                        Err(err) => {
                            session.terminate_gracefully();
                            let _ = std::fs::remove_file(&part_clone);
                            last_err = format!("{} status check error: {err}", backend.display_label());
                        }
                    }
                }
                Err(err) => {
                    last_err = format!("{}: {err}", backend.display_label());
                    crate::logger::warn(&format!("Manual backend unavailable, falling back: {last_err}"));
                }
            }
        }
        Err(last_err)
    })
    .await
    .map_err(|err| format!("Manual recording task error: {err}"))?;

    match start_result {
        Ok(session) => {
            let started_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let manual_file_name = final_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Recording.mp4")
                .to_string();
            let active_idx = session.output_idx;
            if let Ok(mut guard) = recorder.manual_session.lock() {
                *guard = Some(ManualRecordingSession {
                    session,
                    part_path,
                    final_path,
                    started_instant: Instant::now(),
                    resume_buffer_after,
                    markers: Vec::new(),
                });
            }
            state.set_manual_recording_state(true, Some(started_unix), 0, Some(active_idx));
            crate::logger::info("Manual recording started.");
            let s_settings = state.current_settings();
            let loc = crate::i18n::strings(&s_settings.language);
            if s_settings.overlay_enabled {
                crate::overlay::show_overlay_badge(
                    active_idx,
                    s_settings.overlay_corner,
                    s_settings.overlay_scale_pct,
                    s_settings.overlay_custom_image_path,
                    loc.recording_started_title.to_string(),
                    manual_file_name.clone(),
                );
            }
            let _ = app.emit(
                RECORDER_NOTICE_EVENT,
                build_recorder_notice("recording_started", loc.recording_started_title, &manual_file_name),
            );
            if let Ok((st, s)) = state.set_recording_status(RecordingStatus::Active) {
                tray::sync_tray(app, st, s.show_tray_status_badge);
            }
            spawn_manual_watchdog_task(app.clone());
            if let Ok(snapshot) = state.snapshot(app) {
                let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
            }
            Ok(())
        }
        Err(err) => {
            let _ = std::fs::remove_file(&part_path);
            if resume_buffer_after && !state.is_privacy_buffer_paused() {
                let _ = start_recording_internal_locked(app, None, None, false, false, &op_guard).await;
            }
            Err(err)
        }
    }
}

fn spawn_manual_watchdog_task(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(500));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let state = app.state::<AppState>();
            if state.is_quitting() {
                break;
            }
            let recorder = app.state::<RecorderManager>();
            let crash_reason = {
                let Ok(mut guard) = recorder.manual_session.lock() else {
                    break;
                };
                let Some(ref mut manual) = *guard else {
                    break;
                };
                let exited = manual
                    .session
                    .child
                    .try_wait()
                    .ok()
                    .flatten()
                    .map(|st| format!("FFmpeg exited unexpectedly ({st})"));
                let native_err = manual
                    .session
                    .video_bridge
                    .as_ref()
                    .and_then(|b| b.take_error())
                    .map(|e| format!("Native capture error ({e})"));
                let native_died = manual
                    .session
                    .video_bridge
                    .as_ref()
                    .is_some_and(|b| !b.is_alive())
                    .then(|| "Native capture thread stopped unexpectedly".to_string());
                exited.or(native_err).or(native_died)
            };

            if let Some(reason) = crash_reason {
                crate::logger::error(&format!("Manual recording watchdog tripped: {reason}"));
                let _ = stop_manual_recording_with_notice(&app, Some(reason)).await;
                break;
            }
        }
    });
}

pub async fn stop_manual_recording(app: &AppHandle) -> Result<Option<crate::clipper::ClipSavePayload>, String> {
    stop_manual_recording_with_notice(app, None).await
}

/// Finalizes a crash-safe fragmented manual recording (`part_path`) into `final_path`.
///
/// 1. Attempts a lossless faststart remux (`-map 0 -map_metadata 0 -c copy -movflags +faststart`)
///    so WebView2, Discord, and Windows players get exact header duration and instant seeking with
///    zero re-encoding and no premature shutdown timeout.
/// 2. If the remux succeeds and produces a non-empty file, atomically renames it into `final_path`
///    and removes `part_path`.
/// 3. If the remux fails (e.g. tight free disk space on a multi-GB recording), cleans up the temp
///    file and atomically renames the already-playable fragmented `part_path` directly to
///    `final_path` so the user never loses their recording.
pub(crate) fn finalize_manual_recording_file(
    ffmpeg_path: Option<&Path>,
    part_path: &Path,
    final_path: &Path,
) -> Result<bool, String> {
    if !part_path.is_file()
        || std::fs::metadata(part_path)
            .map(|m| m.len() == 0)
            .unwrap_or(true)
    {
        let _ = std::fs::remove_file(part_path);
        return Ok(false);
    }

    if let Some(ff) = ffmpeg_path {
        let faststart_tmp = final_path.with_extension("faststart.mp4");
        let _ = std::fs::remove_file(&faststart_tmp);
        let mut cmd = Command::new(ff);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(part_path)
            .args([
                "-map",
                "0",
                "-map_metadata",
                "0",
                "-c",
                "copy",
                "-movflags",
                "+faststart",
            ])
            .arg(&faststart_tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        crate::ffmpeg::configure_background_command(&mut cmd);

        match cmd.output() {
            Ok(out)
                if out.status.success()
                    && faststart_tmp.is_file()
                    && std::fs::metadata(&faststart_tmp)
                        .map(|m| m.len() > 0)
                        .unwrap_or(false) =>
            {
                if std::fs::rename(&faststart_tmp, final_path).is_ok() {
                    let _ = std::fs::remove_file(part_path);
                    return Ok(true);
                }
                let _ = std::fs::remove_file(&faststart_tmp);
            }
            Ok(out) => {
                let err_txt = String::from_utf8_lossy(&out.stderr);
                crate::logger::warn(&format!(
                    "Manual recording faststart remux failed (keeping playable fragmented MP4): {}",
                    err_txt.trim()
                ));
                let _ = std::fs::remove_file(&faststart_tmp);
            }
            Err(err) => {
                crate::logger::warn(&format!(
                    "Manual recording faststart remux spawn error (keeping playable fragmented MP4): {err}"
                ));
                let _ = std::fs::remove_file(&faststart_tmp);
            }
        }
    }

    std::fs::rename(part_path, final_path).map_err(|err| {
        let _ = std::fs::remove_file(part_path);
        format!("Failed to finalize manual recording: {err}")
    })?;
    Ok(true)
}

async fn stop_manual_recording_with_notice(
    app: &AppHandle,
    crash_reason: Option<String>,
) -> Result<Option<crate::clipper::ClipSavePayload>, String> {
    let recorder = app.state::<RecorderManager>();
    let op_guard = recorder.op_lock.lock().await;
    let maybe_manual = recorder.manual_session.lock().ok().and_then(|mut g| g.take());
    let Some(manual) = maybe_manual else {
        return Ok(None);
    };

    let state = app.state::<AppState>();
    let resume_buffer_after = manual.resume_buffer_after;
    let markers = manual.markers;
    let part_path = manual.part_path;
    let final_path = manual.final_path;
    let elapsed_ms = manual.started_instant.elapsed().as_millis() as u64;
    let settings = state.current_settings();
    let clips_dir = PathBuf::from(&settings.clips_dir);
    let ffmpeg_path = state.ffmpeg_binary_path();

    let finalized = tokio::task::spawn_blocking(move || -> Result<Option<crate::library::ClipItem>, String> {
        manual.session.terminate_gracefully();
        if !finalize_manual_recording_file(ffmpeg_path.as_deref(), &part_path, &final_path)? {
            return Ok(None);
        }
        let Some(ff) = ffmpeg_path else {
            return Ok(None);
        };
        let item = crate::library::build_clip_item_fast(&ff, &clips_dir, &final_path)?;
        Ok(Some(item))
    })
    .await
    .map_err(|err| format!("Failed to finalize manual recording: {err}"))??;

    app.state::<RecorderManager>().set_privacy_masked(false);
    state.set_manual_recording_state(false, None, 0, None);
    crate::logger::info(&format!("Manual recording stopped (elapsed_ms={elapsed_ms})."));
    if let Ok((st, s)) = state.set_recording_status(RecordingStatus::Paused) {
        tray::sync_tray(app, st, s.show_tray_status_badge);
    }

    let mut payload_opt = None;
    if let Some(clip_item) = finalized {
        if !markers.is_empty() {
            if let Some(meta) = app.try_state::<crate::library_meta::LibraryMetaManager>() {
                let _ = meta.add_markers(&clip_item.id, markers);
                let _ = app.emit(crate::library_meta::LIBRARY_META_CHANGED_EVENT, ());
            }
        }
        let loc = crate::i18n::strings(&settings.language);
        if settings.overlay_enabled {
            let badge_sub = format!(
                "{} · {}",
                format_bookmark_timestamp(clip_item.duration_secs),
                clip_item.file_name
            );
            crate::overlay::show_overlay_badge(
                state.active_output_idx(),
                settings.overlay_corner,
                settings.overlay_scale_pct,
                settings.overlay_custom_image_path.clone(),
                loc.recording_saved_title.to_string(),
                badge_sub,
            );
        }
        let payload = crate::clipper::build_clip_saved_payload(clip_item.clone(), 0, elapsed_ms, 0);
        let _ = app.emit(crate::clipper::CLIP_SAVED_EVENT, &payload);
        let _ = app.emit(crate::library::CLIPS_CHANGED_EVENT, ());
        payload_opt = Some(payload);

        if let Some(ff) = state.ffmpeg_binary_path() {
            let app_bg = app.clone();
            let clips_root = PathBuf::from(&settings.clips_dir);
            let out_path = PathBuf::from(&clip_item.path);
            let thumb_id = clip_item.id.clone();
            let thumb_dur = clip_item.duration_secs;
            tauri::async_runtime::spawn(async move {
                if let Ok(Some(thumb)) = tokio::task::spawn_blocking(move || {
                    crate::library::ensure_thumbnail(&ff, &clips_root, &out_path, thumb_dur, true)
                })
                .await
                {
                    let _ = app_bg.emit(
                        crate::library::CLIP_THUMBNAIL_READY_EVENT,
                        crate::library::ClipThumbnailReadyPayload {
                            id: thumb_id,
                            path: clip_item.path,
                            thumbnail_path: thumb.to_string_lossy().into_owned(),
                        },
                    );
                }
            });
        }
    }

    if let Some(ref reason) = crash_reason {
        let _ = app.emit(
            RECORDER_NOTICE_EVENT,
            build_recorder_notice("manual_crashed", "Recording interrupted", reason),
        );
    }

    if let Ok(snapshot) = state.snapshot(app) {
        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
    }

    if should_restart_buffer_after_manual_stop(
        state.is_quitting(),
        state.is_privacy_buffer_paused(),
        resume_buffer_after,
        app.state::<RecorderManager>().is_user_paused(),
    ) {
        let _ = start_recording_internal_locked(app, None, None, false, false, &op_guard).await;
    }

    Ok(payload_opt)
}

pub fn add_manual_bookmark(app: &AppHandle) -> Result<f64, String> {
    let recorder = app.state::<RecorderManager>();
    let (secs, count, active_idx) = {
        let mut guard = recorder
            .manual_session
            .lock()
            .map_err(|_| "Failed to lock manual recording session.".to_string())?;
        let Some(manual) = guard.as_mut() else {
            return Err("No active manual recording.".to_string());
        };
        let elapsed = (manual.started_instant.elapsed().as_secs_f64() * 100.0).round() / 100.0;
        let is_dup = manual.markers.last().is_some_and(|&prev| (elapsed - prev).abs() < 0.2);
        if !is_dup {
            manual.markers.push(elapsed);
        }
        (elapsed, manual.markers.len(), manual.session.output_idx)
    };
    let state = app.state::<AppState>();
    state.set_manual_recording_markers_count(count);
    let s_settings = state.current_settings();
    let loc = crate::i18n::strings(&s_settings.language);
    let ts = format_bookmark_timestamp(secs);
    if s_settings.overlay_enabled {
        crate::overlay::show_overlay_badge(
            active_idx,
            s_settings.overlay_corner,
            s_settings.overlay_scale_pct,
            s_settings.overlay_custom_image_path,
            loc.bookmark_added_title.to_string(),
            ts.clone(),
        );
    }
    let _ = app.emit(
        RECORDER_NOTICE_EVENT,
        build_recorder_notice("bookmark_added", loc.bookmark_added_title, &ts),
    );
    if let Ok(snapshot) = state.snapshot(app) {
        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
    }
    Ok(secs)
}

fn should_restart_buffer_after_manual_stop(
    is_quitting: bool,
    is_privacy_buffer_paused: bool,
    resume_buffer_after: bool,
    user_paused: bool,
) -> bool {
    !is_quitting && !is_privacy_buffer_paused && (resume_buffer_after || !user_paused)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrivacyAction {
    None,
    PauseBuffer { app: String },
    ResumeBuffer,
    MaskManual { app: String },
    UnmaskManual,
    ClearPausedOnly,
}

fn decide_privacy_action(
    is_manual: bool,
    already_paused: bool,
    resume_on_leave: bool,
    matched_exe: Option<&str>,
) -> PrivacyAction {
    match matched_exe {
        Some(exe) if is_manual => {
            if already_paused {
                PrivacyAction::None
            } else {
                PrivacyAction::MaskManual {
                    app: exe.to_string(),
                }
            }
        }
        Some(exe) => {
            if already_paused {
                PrivacyAction::None
            } else {
                PrivacyAction::PauseBuffer {
                    app: exe.to_string(),
                }
            }
        }
        None if !already_paused => PrivacyAction::None,
        None if is_manual => PrivacyAction::UnmaskManual,
        None if resume_on_leave => PrivacyAction::ResumeBuffer,
        None => PrivacyAction::ClearPausedOnly,
    }
}

/// Lightweight privacy watcher:
/// - In Buffer mode: pauses capture (`Privacy Pause · <app.exe>`) while blacklisted apps are focused
///   and resumes automatically once focus leaves.
/// - In Manual mode (`NativeWgc`): masks the video stream to solid black frames (zero pixel &
///   keystroke leak) while keeping single-MP4 timeline and audio continuity intact.
pub fn spawn_privacy_watcher(app: AppHandle) {
    use crate::settings::PrivacyBlacklistMode;

    tauri::async_runtime::spawn(async move {
        let mut resume_on_leave = false;
        let mut last_masked_app: Option<String> = None;
        let mut cached_monitors: Vec<monitor::MonitorInfo> = Vec::new();
        let mut last_mon_refresh: Option<Instant> = None;
        let mut pid_cache = crate::privacy_mask::PidExeCache::new();
        let win_event_notify = Arc::new(tokio::sync::Notify::new());
        let mut hook_notifier: Option<crate::privacy_mask::WinEventNotifier> = None;
        let mut wait_ms: u64 = 400;

        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                _ = win_event_notify.notified() => {}
            }
            let state = app.state::<AppState>();
            if state.is_quitting() {
                break;
            }
            let recorder = app.state::<RecorderManager>();
            let is_manual = recorder.is_manual_recording();
            let settings = state.current_settings();

            if settings.privacy_blacklist.is_empty() {
                wait_ms = 400;
                if let Some(notifier) = hook_notifier.take() {
                    notifier.stop();
                }
                recorder.privacy_mask_state().clear();
                recorder.set_privacy_masked(false);
                if state.is_privacy_paused() {
                    let should_resume = resume_on_leave && !is_manual;
                    resume_on_leave = false;
                    last_masked_app = None;
                    state.set_privacy_paused(false, None);
                    if should_resume && !state.is_quitting() {
                        let _ = start_recording(&app).await;
                    } else if let Ok(snapshot) = state.snapshot(&app) {
                        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                    }
                }
                continue;
            }

            let active_backend = recorder.active_backend();
            let use_window_mask = settings.privacy_blacklist_mode == PrivacyBlacklistMode::Mask
                && (active_backend.is_none() || active_backend == Some(CaptureBackend::NativeWgc));

            if use_window_mask {
                // Lazily attach out-of-context WinEventHook only while Mask mode + blacklist are active.
                if hook_notifier.is_none() {
                    let stop = Arc::new(AtomicBool::new(false));
                    hook_notifier = crate::privacy_mask::spawn_win_event_notifier(
                        Arc::clone(&win_event_notify),
                        stop,
                    );
                }

                // Transitioning out of Pause mode resumes buffer automatically.
                if resume_on_leave || state.is_privacy_buffer_paused() {
                    resume_on_leave = false;
                    state.set_privacy_mask_badge(false, None);
                    last_masked_app = None;
                    if !is_manual
                        && !recorder.is_running()
                        && !recorder.is_user_paused()
                        && !state.is_quitting()
                    {
                        let _ = start_recording(&app).await;
                    }
                }
                recorder.set_privacy_masked(false);

                if cached_monitors.is_empty()
                    || last_mon_refresh.map_or(true, |t| t.elapsed() >= Duration::from_secs(1))
                {
                    cached_monitors = tokio::task::spawn_blocking(monitor::list_monitors)
                        .await
                        .unwrap_or_default();
                    last_mon_refresh = Some(Instant::now());
                }
                if cached_monitors.is_empty() {
                    wait_ms = 400;
                    recorder.privacy_mask_state().clear();
                    continue;
                }

                // Scan ALL connected monitors in one Z-order EnumWindows pass with PID cache.
                let mons_for_scan = cached_monitors.clone();
                let bl = settings.privacy_blacklist.clone();
                let mut cache_moved = std::mem::take(&mut pid_cache);
                let (snap, cache_back) = tokio::task::spawn_blocking(move || {
                    let s = crate::privacy_mask::scan_all_monitors_window_masks(
                        &mons_for_scan,
                        &bl,
                        &mut cache_moved,
                    );
                    (s, cache_moved)
                })
                .await
                .unwrap_or_else(|_| {
                    (
                        crate::privacy_mask::AllMonitorMaskSnapshot::default(),
                        crate::privacy_mask::PidExeCache::new(),
                    )
                });
                pid_cache = cache_back;

                let pm_state = recorder.privacy_mask_state();
                if snap.has_visible_blacklisted {
                    wait_ms = 16; // ~60 Hz fallback + instant WinEventHook wakeups
                    pm_state.set_all_monitors(snap.masks_by_monitor);
                    let app_label = snap.matched_apps.join(", ");
                    if !state.is_privacy_paused()
                        || state.is_privacy_buffer_paused()
                        || last_masked_app.as_deref() != Some(&app_label)
                    {
                        last_masked_app = Some(app_label.clone());
                        state.set_privacy_mask_badge(true, Some(app_label.clone()));
                        crate::logger::info(&format!(
                            "Privacy window mask active (buffer kept running): {app_label}"
                        ));
                        if let Ok(snapshot) = state.snapshot(&app) {
                            let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                        }
                    }
                } else {
                    wait_ms = 250; // light fallback + instant WinEventHook wakeup on SHOW/UNCLOAKED
                    pm_state.clear();
                    if state.is_privacy_paused() {
                        last_masked_app = None;
                        state.set_privacy_mask_badge(false, None);
                        if let Ok(snapshot) = state.snapshot(&app) {
                            let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                        }
                    }
                }
                continue;
            }

            // Explicit `Pause Buffer` mode (or fallback `ddagrab`/`gdigrab` backend).
            if let Some(notifier) = hook_notifier.take() {
                notifier.stop();
            }
            wait_ms = 400;
            recorder.privacy_mask_state().clear();

            let matched = tokio::task::spawn_blocking(foreground_exe_name)
                .await
                .ok()
                .flatten()
                .filter(|exe| is_process_blacklisted(exe, &settings.privacy_blacklist));

            let already_paused = state.is_privacy_paused();
            let action = decide_privacy_action(
                is_manual,
                already_paused,
                resume_on_leave,
                matched.as_deref(),
            );

            // Handle live app-switch / manual<->buffer transitions while focus stays blacklisted.
            if let Some(ref exe) = matched {
                if already_paused
                    && (last_masked_app.as_deref() != Some(exe.as_str())
                        || is_manual != recorder.privacy_masked.load(Ordering::Relaxed))
                {
                    state.set_privacy_paused(true, Some(exe.clone()));
                    last_masked_app = Some(exe.clone());
                    recorder.set_privacy_masked(is_manual);
                    if let Ok(snapshot) = state.snapshot(&app) {
                        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                    }
                    continue;
                }
            }

            match action {
                PrivacyAction::None => {}
                PrivacyAction::MaskManual { app: exe } => {
                    recorder.set_privacy_masked(true);
                    state.set_privacy_paused(true, Some(exe.clone()));
                    last_masked_app = Some(exe.clone());
                    crate::logger::info(&format!(
                        "Privacy mask engaged during manual recording: {exe}"
                    ));
                    if let Ok(snapshot) = state.snapshot(&app) {
                        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                    }
                }
                PrivacyAction::UnmaskManual => {
                    recorder.set_privacy_masked(false);
                    state.set_privacy_paused(false, None);
                    last_masked_app = None;
                    crate::logger::info("Privacy mask cleared during manual recording.");
                    if let Ok(snapshot) = state.snapshot(&app) {
                        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                    }
                }
                PrivacyAction::PauseBuffer { app: exe } => {
                    resume_on_leave = recorder.is_running();
                    recorder.set_privacy_masked(false);
                    state.set_privacy_paused(true, Some(exe.clone()));
                    last_masked_app = Some(exe.clone());
                    crate::logger::info(&format!(
                        "Privacy pause engaged: {exe} (buffer_was_running={resume_on_leave})"
                    ));
                    if resume_on_leave {
                        pause_recording(&app, false).await;
                    } else if let Ok(snapshot) = state.snapshot(&app) {
                        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                    }
                }
                PrivacyAction::ResumeBuffer => {
                    resume_on_leave = false;
                    recorder.set_privacy_masked(false);
                    state.set_privacy_paused(false, None);
                    last_masked_app = None;
                    crate::logger::info("Privacy pause cleared; resuming buffer recording.");
                    if !state.is_quitting() {
                        let _ = start_recording(&app).await;
                    } else if let Ok(snapshot) = state.snapshot(&app) {
                        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                    }
                }
                PrivacyAction::ClearPausedOnly => {
                    resume_on_leave = false;
                    recorder.set_privacy_masked(false);
                    state.set_privacy_paused(false, None);
                    last_masked_app = None;
                    if let Ok(snapshot) = state.snapshot(&app) {
                        let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
                    }
                }
            }
        }
        if let Some(notifier) = hook_notifier.take() {
            notifier.stop();
        }
    });
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn build_ffmpeg_args(
    backend: CaptureBackend,
    output_idx: u32,
    monitor_resolution: Option<(u32, u32)>,
    encoder_kind: EncoderKind,
    settings: &AppSettings,
    audio_bridges: &[AudioBridge],
    audio_inputs: &[AudioInputSpec],
    output_pattern: &Path,
    segment_start_number: u64,
) -> Vec<String> {
    build_ffmpeg_args_impl(
        backend,
        output_idx,
        monitor_resolution,
        None,
        encoder_kind,
        settings.video_codec,
        settings,
        settings.fps,
        None,
        audio_bridges,
        audio_inputs,
        output_pattern,
        segment_start_number,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn prunes_oldest_segments_keeping_max_count() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_prune_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();

        for i in 0..20 {
            let path = dir.join(format!("seg_{i:06}.ts"));
            std::fs::write(path, vec![0u8; 1024]).unwrap();
        }

        let (count, bytes) = prune_segments_sync(&dir, 15);
        assert_eq!(count, 15);
        assert_eq!(bytes, 15 * 1024);

        let remaining = list_segments_sorted(&dir);
        assert_eq!(remaining.first().unwrap().0.file_name().unwrap(), "seg_000005.ts");
        assert_eq!(remaining.last().unwrap().0.file_name().unwrap(), "seg_000019.ts");

        // Fresh segments younger than min_keep_age must NEVER be pruned.
        let (kept_count, _) =
            prune_segments_with_margin_sync(&dir, 5, Duration::from_secs(36));
        assert_eq!(kept_count, 15);
        assert_eq!(buffer_keep_segments_for(30), 37);

        clear_buffer_dir_sync(&dir, true);
        assert!(!dir.exists());
    }

    #[test]
    fn builds_native_wgc_stream_copy_args_with_bt709_and_multitrack_audio() {
        let settings = AppSettings {
            fps: 90,
            multi_track_audio: true,
            ..Default::default()
        };
        let out = PathBuf::from("C:\\temp\\seg_%06d.ts");
        let args = build_ffmpeg_args_impl(
            CaptureBackend::NativeWgc,
            0,
            Some((2560, 1440)),
            None,
            EncoderKind::Nvenc,
            crate::settings::VideoCodec::H264,
            &settings,
            90,
            Some("tcp://127.0.0.1:41234"),
            &[],
            &[AudioInputSpec::sys(100), AudioInputSpec::mic(100, false)],
            &out,
            7,
            None,
        );
        assert!(args.windows(2).any(|w| w == ["-f", "mpegts"]));
        assert!(args.windows(2).any(|w| w == ["-i", "tcp://127.0.0.1:41234"]));
        assert!(args.windows(2).any(|w| w == ["-c:v", "copy"]));
        assert!(args.windows(2).any(|w| w == ["-fps_mode", "passthrough"]));
        assert!(args.iter().any(|a| a.contains("h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=0:aud=insert")));
        assert!(!args.iter().any(|a| a.contains("setts=")));
        assert!(!args.windows(2).any(|w| w == ["-fps_mode", "cfr"]));
        assert!(!args.contains(&"-r".to_string()));
        assert!(!args.iter().any(|a| a.starts_with("ddagrab=")));
        assert!(!args.contains(&"h264_nvenc".to_string()));
        assert!(args.windows(2).any(|w| w == ["-metadata:s:a:0", "title=Mix"]));
        assert!(args.windows(2).any(|w| w == ["-metadata:s:a:1", "title=System"]));
        assert!(args.windows(2).any(|w| w == ["-metadata:s:a:2", "title=Microphone"]));
        assert!(args.windows(2).any(|w| w == ["-segment_start_number", "7"]));
        assert!(args.windows(2).any(|w| w == ["-reset_timestamps", "0"]));

        // Manual Recording MP4 output uses the exact same passthrough real-clock pipeline.
        let manual_mp4 = PathBuf::from("C:\\temp\\manual.mp4");
        let manual_args = build_ffmpeg_args_impl(
            CaptureBackend::NativeWgc,
            0,
            Some((2560, 1440)),
            None,
            EncoderKind::Nvenc,
            crate::settings::VideoCodec::H264,
            &settings,
            120,
            Some("tcp://127.0.0.1:41235"),
            &[],
            &[AudioInputSpec::sys(100), AudioInputSpec::mic(100, false)],
            &out,
            0,
            Some(&manual_mp4),
        );
        assert!(manual_args.windows(2).any(|w| w == ["-c:v", "copy"]));
        assert!(manual_args.windows(2).any(|w| w == ["-fps_mode", "passthrough"]));
        assert!(manual_args.windows(2).any(|w| w == ["-f", "mp4"]));
        assert!(manual_args
            .windows(2)
            .any(|w| w == ["-movflags", "+frag_keyframe+empty_moov+default_base_moof"]));
        assert!(!manual_args.windows(2).any(|w| w == ["-fps_mode", "cfr"]));
        assert!(!manual_args.contains(&"-r".to_string()));
    }

    #[test]
    fn finalizes_fragmented_mp4_to_faststart_and_falls_back_safely() {
        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        let dir = std::env::temp_dir().join(format!(
            "clipper_manual_finalize_unit_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let part1 = dir.join("rec1.part.mp4");
        let final1 = dir.join("rec1.mp4");
        let gen = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=2",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-f",
                "mp4",
                "-movflags",
                "+frag_keyframe+empty_moov+default_base_moof",
            ])
            .arg(&part1)
            .status()
            .expect("generate fragmented mp4");
        assert!(gen.success() && part1.is_file());

        // 1) With FFmpeg -> losslessly remuxes to +faststart (moov before mdat) and removes part1.
        assert!(finalize_manual_recording_file(Some(&ffmpeg), &part1, &final1).unwrap());
        assert!(!part1.exists(), "part file should be cleaned up after faststart remux");
        assert!(final1.is_file());
        let bytes = std::fs::read(&final1).unwrap();
        let moov_pos = bytes.windows(4).position(|w| w == b"moov").expect("moov atom");
        let mdat_pos = bytes.windows(4).position(|w| w == b"mdat").expect("mdat atom");
        assert!(moov_pos < mdat_pos, "faststart moov ({moov_pos}) must precede mdat ({mdat_pos})");

        // 2) Fallback without FFmpeg -> renames fragmented MP4 directly and preserves playability.
        let part2 = dir.join("rec2.part.mp4");
        let final2 = dir.join("rec2.mp4");
        std::fs::copy(&final1, &part2).unwrap();
        assert!(finalize_manual_recording_file(None, &part2, &final2).unwrap());
        assert!(!part2.exists());
        assert!(final2.is_file() && std::fs::metadata(&final2).unwrap().len() > 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_nvenc_zero_copy_command_for_ddagrab() {
        let settings = AppSettings::default();
        let out = PathBuf::from("C:\\temp\\seg_%06d.ts");
        let args = build_ffmpeg_args(
            CaptureBackend::Ddagrab,
            1,
            Some((1920, 1080)),
            EncoderKind::Nvenc,
            &settings,
            &[],
            &[],
            &out,
            0,
        );
        assert!(args.iter().any(|a| a.starts_with("ddagrab=") && a.contains("output_idx=1")));
        assert!(args.contains(&"h264_nvenc".to_string()));
        assert!(args.contains(&"p4".to_string()));
        assert!(args.contains(&"23".to_string()));
        assert!(args.contains(&"0".to_string()));
        assert!(args.contains(&"-fps_mode".to_string()));
        assert!(args.contains(&"cfr".to_string()));
        assert!(args.contains(&"-r".to_string()));
        assert!(args.windows(2).any(|w| w == ["-reset_timestamps", "0"]));
        assert!(args.contains(&"-spatial-aq".to_string()));
        assert!(args.contains(&"-forced-idr".to_string()));
        assert!(args.contains(&"-force_key_frames".to_string()));
        assert!(args.contains(&"expr:gte(t,n_forced*1)".to_string()));
        assert!(args.contains(&"mpegts".to_string()));
        assert!(!args.iter().any(|a| a.contains("hwdownload")));
        assert!(!args.iter().any(|a| a.contains("scale=")));
    }

    #[test]
    fn skips_volume_filters_at_100_percent_and_applies_gain_when_changed() {
        let (chains_single_default, map_single) =
            build_audio_filter_and_map(&[AudioInputSpec::sys(100)], true);
        assert!(chains_single_default.is_empty());
        assert_eq!(map_single, vec![("1:a".to_string(), None)]);

        let (chains_dual_default, map_dual_single) = build_audio_filter_and_map(
            &[AudioInputSpec::sys(100), AudioInputSpec::mic(100, false)],
            false,
        );
        assert_eq!(chains_dual_default.len(), 3);
        assert_eq!(chains_dual_default[0], "[1:a]aresample=async=1:first_pts=0[ar1]");
        assert_eq!(chains_dual_default[1], "[2:a]aresample=async=1:first_pts=0[ar2]");
        assert!(!chains_dual_default.iter().any(|c| c.contains("volume=")));
        assert!(chains_dual_default[2].contains("[ar1][ar2]amix=inputs=2"));
        assert_eq!(map_dual_single, vec![("[aout]".to_string(), None)]);

        let (chains_dual_boost, _) = build_audio_filter_and_map(
            &[AudioInputSpec::sys(100), AudioInputSpec::mic(150, false)],
            false,
        );
        assert_eq!(chains_dual_boost.len(), 3);
        assert!(chains_dual_boost[0].contains("[1:a]aresample=async=1:first_pts=0[ar1]"));
        assert!(chains_dual_boost[1]
            .contains("[2:a]aresample=async=1:first_pts=0,volume=1.50,alimiter=level=disabled:limit=0.95[a2]"));
        assert!(chains_dual_boost[2].contains("[ar1][a2]amix=inputs=2"));
    }

    #[test]
    fn builds_three_track_audio_graph_with_mix_system_and_mic_titles() {
        let (chains, maps) = build_audio_filter_and_map(
            &[AudioInputSpec::sys(100), AudioInputSpec::mic(100, false)],
            true,
        );
        assert_eq!(chains.len(), 3);
        assert_eq!(chains[0], "[1:a]aresample=async=1:first_pts=0,asplit=2[sys_m][sys_t]");
        assert_eq!(chains[1], "[2:a]aresample=async=1:first_pts=0,asplit=2[mic_m][mic_t]");
        assert!(chains[2].contains("amix=inputs=2:duration=longest:dropout_transition=0:normalize=0"));
        assert!(chains[2].contains("alimiter=level=disabled:limit=0.98:attack=2:release=40"));
        assert_eq!(
            maps,
            vec![
                ("[a_mix]".to_string(), Some("Mix")),
                ("[sys_t]".to_string(), Some("System")),
                ("[mic_t]".to_string(), Some("Microphone")),
            ]
        );

        let (chains_gain, _) = build_audio_filter_and_map(
            &[AudioInputSpec::sys(80), AudioInputSpec::mic(400, true)],
            true,
        );
        assert_eq!(
            chains_gain[0],
            "[1:a]aresample=async=1:first_pts=0,volume=0.80,asplit=2[sys_m][sys_t]"
        );
        assert!(chains_gain[1].contains("highpass=f=80"));
        assert!(chains_gain[1].contains("agate=threshold=-46dB:ratio=3:attack=8:release=260:makeup=1"));
        assert!(chains_gain[1].contains("acompressor=threshold=-28dB:ratio=3.5:attack=5:release=160:makeup=13dB"));
        assert!(!chains_gain[1].contains("dynaudnorm="));
        assert!(chains_gain[1].contains("volume=4.00"));
        assert!(chains_gain[1].contains("alimiter=level=disabled:limit=0.95,asplit=2[mic_m][mic_t]"));
        assert!(chains_gain[2].contains("alimiter=level=disabled:limit=0.98:attack=2:release=40"));

        // 90 / 120 FPS allowed on 180 Hz monitor, capped safely on 90 Hz / 60 Hz monitors.
        assert_eq!(effective_fps_for_monitor(120, Some(180)), (120, None));
        assert_eq!(effective_fps_for_monitor(90, Some(180)), (90, None));
        assert_eq!(effective_fps_for_monitor(120, Some(90)), (90, Some(120)));
        assert_eq!(effective_fps_for_monitor(120, Some(60)), (60, Some(120)));
        assert_eq!(effective_fps_for_monitor(90, Some(60)), (60, Some(90)));
        assert_eq!(effective_fps_for_monitor(60, Some(144)), (60, None));
    }

    #[test]
    fn matches_privacy_blacklist_case_insensitively_with_optional_exe_suffix() {
        let list = vec![
            "chrome.exe".to_string(),
            "DLSS.S.MANAGER.1.2.2.exe".to_string(),
            "Antigravity IDE".to_string(),
            "keepass.exe".to_string(),
            "Bitwarden".to_string(),
            "   ".to_string(),
        ];
        assert!(is_process_blacklisted("CHROME.EXE", &list));
        assert!(is_process_blacklisted("chrome", &list));
        assert!(is_process_blacklisted("dlss.s.manager.1.2.2.exe", &list));
        assert!(is_process_blacklisted("DLSS.S.MANAGER.1.2.2", &list));
        assert!(is_process_blacklisted("Antigravity IDE.exe", &list));
        assert!(is_process_blacklisted("  antigravity ide.exe  ", &list));
        assert!(is_process_blacklisted("KeePass.exe", &list));
        assert!(is_process_blacklisted("keepass", &list));
        assert!(is_process_blacklisted("BITWARDEN.EXE", &list));
        assert!(!is_process_blacklisted("chrome2.exe", &list));
        assert!(!is_process_blacklisted("valorant.exe", &list));
        assert!(!is_process_blacklisted("", &list));

        assert_eq!(
            decide_privacy_action(false, false, false, Some("chrome.exe")),
            PrivacyAction::PauseBuffer {
                app: "chrome.exe".to_string()
            }
        );
        assert_eq!(
            decide_privacy_action(false, true, true, None),
            PrivacyAction::ResumeBuffer
        );
        assert_eq!(
            decide_privacy_action(false, true, false, None),
            PrivacyAction::ClearPausedOnly
        );
        assert_eq!(
            decide_privacy_action(true, false, false, Some("Antigravity IDE.exe")),
            PrivacyAction::MaskManual {
                app: "Antigravity IDE.exe".to_string()
            }
        );
        assert_eq!(
            decide_privacy_action(true, true, false, None),
            PrivacyAction::UnmaskManual
        );
        // Stopping manual recording while a Mask-mode badge is visible (`is_privacy_buffer_paused=false`)
        // MUST restart buffer; only explicit user pause or true Privacy Pause mode keeps it stopped.
        assert!(should_restart_buffer_after_manual_stop(false, false, true, false));
        assert!(should_restart_buffer_after_manual_stop(false, false, false, false));
        assert!(!should_restart_buffer_after_manual_stop(false, true, true, false));
        assert!(!should_restart_buffer_after_manual_stop(false, false, false, true));
        assert!(!should_restart_buffer_after_manual_stop(true, false, true, false));

        #[cfg(windows)]
        {
            let self_exe = query_process_exe_name(std::process::id());
            assert!(self_exe.is_some(), "expected current process exe basename");
            let exe = self_exe.unwrap();
            assert!(is_process_blacklisted(&exe, &[exe.to_ascii_uppercase()]));
        }
    }

    #[test]
    fn builds_gdigrab_fallback_with_monitor_offset_and_full_size() {
        let settings = AppSettings::default();
        let out = PathBuf::from("C:\\temp\\seg_%06d.ts");
        let args = build_ffmpeg_args_impl(
            CaptureBackend::Gdigrab,
            1,
            Some((2560, 1440)),
            Some((1920, -180, 2560, 1440)),
            EncoderKind::Libx264,
            crate::settings::VideoCodec::H264,
            &settings,
            settings.fps,
            None,
            &[],
            &[],
            &out,
            0,
            None,
        );
        assert!(args.contains(&"gdigrab".to_string()));
        assert!(args.windows(2).any(|w| w == ["-offset_x", "1920"]));
        assert!(args.windows(2).any(|w| w == ["-offset_y", "-180"]));
        assert!(args.windows(2).any(|w| w == ["-video_size", "2560x1440"]));
        assert!(!args.iter().any(|a| a.contains("scale='min(1920,iw)':-2")));
        assert!(args.contains(&"libx264".to_string()));
        assert!(args.contains(&"superfast".to_string()));
    }

    #[test]
    fn continues_segment_numbering_without_clearing_preserved_buffer() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_continue_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();

        // Empty buffer starts at 0.
        assert_eq!(next_segment_start_number(&dir), 0);

        for i in [0u64, 1, 2, 14] {
            std::fs::write(dir.join(format!("seg_{i:06}.ts")), vec![1u8; 64]).unwrap();
        }
        // Non-segment files should be ignored.
        std::fs::write(dir.join("notes.tmp"), vec![0u8; 10]).unwrap();
        assert_eq!(next_segment_start_number(&dir), 15);
        assert_eq!(parse_segment_index(Path::new("seg_000042.ts")), Some(42));
        assert_eq!(parse_segment_index(Path::new("other.ts")), None);

        // Verify numerical sorting handles >6-digit rollover too.
        std::fs::write(dir.join("seg_1000000.ts"), vec![1u8; 64]).unwrap();
        let sorted = list_segments_sorted(&dir);
        assert_eq!(sorted.last().unwrap().0.file_name().unwrap(), "seg_1000000.ts");
        assert_eq!(next_segment_start_number(&dir), 1_000_001);

        // FFmpeg args include the resumed -segment_start_number.
        let settings = AppSettings::default();
        let out = dir.join("seg_%06d.ts");
        let args = build_ffmpeg_args(
            CaptureBackend::Ddagrab,
            1,
            Some((2560, 1440)),
            EncoderKind::Nvenc,
            &settings,
            &[],
            &[],
            &out,
            15,
        );
        let pos = args
            .iter()
            .position(|a| a == "-segment_start_number")
            .expect("missing -segment_start_number");
        assert_eq!(args[pos + 1], "15");

        // Preserved buffer prunes oldest seamlessly once new segments arrive.
        let _ = std::fs::remove_file(dir.join("seg_1000000.ts"));
        std::fs::write(dir.join("seg_000015.ts"), vec![1u8; 64]).unwrap();
        let (count, _) = prune_segments_sync(&dir, 4);
        assert_eq!(count, 4);
        let remaining = list_segments_sorted(&dir);
        assert_eq!(remaining.first().unwrap().0.file_name().unwrap(), "seg_000001.ts");
        assert_eq!(remaining.last().unwrap().0.file_name().unwrap(), "seg_000015.ts");

        clear_buffer_dir_sync(&dir, true);
    }

    #[test]
    fn detects_fatal_dxgi_and_capture_stderr_lines() {
        assert!(is_fatal_capture_stderr("DXGI_ERROR_ACCESS_LOST while acquiring frame"));
        assert!(is_fatal_capture_stderr("AcquireNextFrame failed: Access denied"));
        assert!(is_fatal_capture_stderr("ddagrab: OutputDuplication size changed"));
        assert!(is_fatal_capture_stderr("frame acquisition failed (0x887a0026)"));
        assert!(!is_fatal_capture_stderr("frame= 120 fps=60 q=23.0 size=1024kB"));
        assert!(!is_fatal_capture_stderr(""));
    }

    #[test]
    fn detects_stale_buffer_and_backoff_progression() {
        assert!(!is_buffer_stale(Duration::from_millis(4900), STALE_BUFFER_TIMEOUT));
        assert!(is_buffer_stale(Duration::from_secs(5), STALE_BUFFER_TIMEOUT));
        assert!(is_buffer_stale(Duration::from_secs(7), STALE_BUFFER_TIMEOUT));
        assert_eq!(recovery_backoff_ms(1), 200);
        assert_eq!(recovery_backoff_ms(2), 500);
        assert_eq!(recovery_backoff_ms(3), 1_000);
        assert_eq!(recovery_backoff_ms(4), 2_000);
        assert_eq!(recovery_backoff_ms(5), 4_000);
        assert_eq!(recovery_backoff_ms(6), 8_000);
        assert_eq!(recovery_backoff_ms(7), 10_000);
        assert_eq!(recovery_backoff_ms(25), 10_000);
        assert!(STALE_STARTUP_GRACE >= Duration::from_millis(4500));
        assert!(STALE_BUFFER_TIMEOUT >= Duration::from_secs(5));
    }

    #[test]
    fn preserves_completed_segments_on_transient_dxgi_reset_and_advances_seg_start() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_alttab_preserve_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        // Completed segments 0..=2 plus an interrupted trailing 0-byte segment 3.
        std::fs::write(dir.join("seg_000000.ts"), vec![1u8; 4096]).unwrap();
        std::fs::write(dir.join("seg_000001.ts"), vec![1u8; 4096]).unwrap();
        std::fs::write(dir.join("seg_000002.ts"), vec![1u8; 4096]).unwrap();
        std::fs::write(dir.join("seg_000003.ts"), Vec::<u8>::new()).unwrap();

        let sig = CaptureSignature {
            output_idx: 0,
            resolution: Some((2560, 1440)),
            fps: 90,
            multi_track_audio: true,
        };
        assert!(should_preserve_buffer_on_recovery(Some(&sig), &sig, 0));
        assert!(should_preserve_buffer_on_recovery(Some(&sig), &sig, 2));

        let (kept_count, kept_bytes, next_start) = prune_trailing_incomplete_segment_sync(&dir);
        assert_eq!(kept_count, 3);
        assert_eq!(kept_bytes, 4096 * 3);
        assert_eq!(next_start, 3);
        assert!(!dir.join("seg_000003.ts").exists());
        assert!(dir.join("seg_000002.ts").is_file());

        // Changing resolution, FPS, monitor, multi-track, or hitting >=3 empty failures forces clean flush.
        let diff_res = CaptureSignature { resolution: Some((1920, 1080)), ..sig.clone() };
        let diff_fps = CaptureSignature { fps: 60, ..sig.clone() };
        let diff_mon = CaptureSignature { output_idx: 1, ..sig.clone() };
        let diff_aud = CaptureSignature { multi_track_audio: false, ..sig.clone() };
        assert!(!should_preserve_buffer_on_recovery(Some(&sig), &diff_res, 0));
        assert!(!should_preserve_buffer_on_recovery(Some(&sig), &diff_fps, 0));
        assert!(!should_preserve_buffer_on_recovery(Some(&sig), &diff_mon, 0));
        assert!(!should_preserve_buffer_on_recovery(Some(&sig), &diff_aud, 0));
        assert!(!should_preserve_buffer_on_recovery(Some(&sig), &sig, 3));
        assert!(!should_preserve_buffer_on_recovery(None, &sig, 0));

        clear_buffer_dir_sync(&dir, true);
    }

    #[test]
    fn watchdog_tracks_zero_byte_trailing_segments_size_mtime_and_rollover() {
        // First 0-byte seg_000000.ts counts as initial progress.
        let s0 = BufferProgressSnapshot {
            count: 1,
            max_idx: Some(0),
            total_bytes: 0,
            newest_mtime_nanos: 100,
        };
        assert!(has_buffer_progressed(None, s0));
        assert!(!has_buffer_progressed(Some(s0), s0));

        // Windows NTFS pattern: previous segment flushes to ~2 MB while brand-new trailing segment is 0 bytes.
        let s1 = BufferProgressSnapshot {
            count: 2,
            max_idx: Some(1),
            total_bytes: 2_094_884,
            newest_mtime_nanos: 200,
        };
        assert!(has_buffer_progressed(Some(s0), s1));

        // Even if count & max_idx stay identical, a size-only bump counts as progress.
        let s1_size_bump = BufferProgressSnapshot {
            count: 2,
            max_idx: Some(1),
            total_bytes: 2_500_000,
            newest_mtime_nanos: 200,
        };
        assert!(has_buffer_progressed(Some(s1), s1_size_bump));

        // Even if count, max_idx, and size stay identical, an mtime-only bump counts as progress.
        let s1_mtime_bump = BufferProgressSnapshot {
            count: 2,
            max_idx: Some(1),
            total_bytes: 2_500_000,
            newest_mtime_nanos: 250,
        };
        assert!(has_buffer_progressed(Some(s1_size_bump), s1_mtime_bump));

        // Steady-state buffer with 6-digit rollover (seg_999999 -> seg_1000000) advances cleanly.
        let s_roll_prev = BufferProgressSnapshot {
            count: 37,
            max_idx: Some(999_999),
            total_bytes: 50_000_000,
            newest_mtime_nanos: 900,
        };
        let s_roll_next = BufferProgressSnapshot {
            count: 37,
            max_idx: Some(1_000_000),
            total_bytes: 49_500_000,
            newest_mtime_nanos: 950,
        };
        assert!(has_buffer_progressed(Some(s_roll_prev), s_roll_next));

        // Snapshot helper ignores zeroed emptiness when idle.
        assert!(!has_buffer_progressed(
            Some(s_roll_next),
            BufferProgressSnapshot::default()
        ));
    }

    #[test]
    fn stale_buffer_flush_clears_old_segments() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_stale_flush_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("seg_000010.ts"), b"old_frame").unwrap();
        std::fs::write(dir.join("seg_000011.ts"), b"old_frame").unwrap();
        let segs = list_segments_sorted(&dir);
        let snap = snapshot_buffer_progress(&segs);
        assert_eq!(snap.count, 2);
        assert_eq!(snap.max_idx, Some(11));
        assert_eq!(snap.total_bytes, 18);
        assert!(snap.newest_mtime_nanos > 0);

        let (count, bytes) = flush_stale_buffer_sync(&dir);
        assert_eq!((count, bytes), (0, 0));
        assert!(list_segments_sorted(&dir).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live end-to-end NativeWgc + 1s MPEG-TS + 3-track audio + concat -c copy verification"]
    fn live_native_wgc_segmented_multitrack_concat_verify() {
        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        for fps in [60u32, 90, 120] {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("clipper_live_wgc_seg_{fps}_{nonce}"));
            let out_mp4 = dir.join("merged.mp4");
            let settings = AppSettings {
                fps,
                multi_track_audio: true,
                system_audio_enabled: true,
                mic_enabled: true,
                quality_profile: crate::settings::QualityProfile::High,
                ..Default::default()
            };

            let session = spawn_session_target(
                &ffmpeg,
                CaptureBackend::NativeWgc,
                0,
                Some((2560, 1440)),
                EncoderKind::Nvenc,
                &settings,
                fps,
                &dir,
                true,
                None,
            )
            .expect("spawn NativeWgc session");

            thread::sleep(Duration::from_secs(6));
            let stderr_snapshot = session.format_stderr_tail();
            let audio_mode = session.audio_mode;
            let native_err = session.video_bridge.as_ref().and_then(|b| b.take_error());
            let enc_name = session
                .video_bridge
                .as_ref()
                .map(|b| b.encoder_name().to_string())
                .unwrap_or_default();
            session.terminate_gracefully();

            let mut segs = list_segments_sorted(&dir);
            if !segs.is_empty() {
                segs.pop();
            }
            segs.retain(|(_, sz)| *sz > 0);
            assert!(segs.len() >= 4, "fps={fps} produced too few segments: {}", segs.len());

            let list_path = dir.join("list.txt");
            let mut list_content = String::new();
            for (p, _) in &segs {
                let escaped = p.to_string_lossy().replace('\'', "'\\''");
                list_content.push_str(&format!("file '{}'\n", escaped));
            }
            std::fs::write(&list_path, list_content).expect("write concat list");
            let concat_out = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "warning", "-y", "-f", "concat", "-safe", "0", "-i"])
                .arg(&list_path)
                .args(["-map", "0:v:0", "-map", "0:a?", "-c", "copy", "-fflags", "+genpts", "-avoid_negative_ts", "make_zero", "-movflags", "+faststart"])
                .arg(&out_mp4)
                .output()
                .expect("concat mp4");
            let concat_stderr = String::from_utf8_lossy(&concat_out.stderr);
            assert!(concat_out.status.success(), "concat failed fps={fps}: {concat_stderr}");
            assert!(
                concat_stderr.trim().is_empty(),
                "unexpected concat warnings fps={fps}: {concat_stderr}"
            );

            let probe = Command::new(&ffmpeg)
                .args(["-hide_banner", "-i"])
                .arg(&out_mp4)
                .args(["-vf", "showinfo", "-an", "-f", "null", "-"])
                .output()
                .expect("probe video");
            let p_err = String::from_utf8_lossy(&probe.stderr);
            let mut pts_ms = Vec::new();
            let mut i_frames = 0usize;
            let mut p_frames = 0usize;
            for line in p_err.lines() {
                if line.contains("Parsed_showinfo") {
                    if line.contains("type:I") {
                        i_frames += 1;
                    } else if line.contains("type:P") {
                        p_frames += 1;
                    }
                    if let Some(pos) = line.find("pts_time:") {
                        let tok = line[pos + 9..].split_whitespace().next().unwrap_or("");
                        if let Ok(t) = tok.parse::<f64>() {
                            pts_ms.push(t * 1000.0);
                        }
                    }
                }
            }
            let mut deltas: Vec<f64> = pts_ms
                .windows(2)
                .map(|w| w[1] - w[0])
                .filter(|d| *d >= 0.0)
                .collect();
            deltas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let min_d = deltas.first().copied().unwrap_or(0.0);
            let med_d = deltas.get(deltas.len() / 2).copied().unwrap_or(0.0);
            let max_d = deltas.last().copied().unwrap_or(0.0);
            let v_line = p_err
                .lines()
                .find(|l| l.contains("Stream #0:0") && l.contains("Video:"))
                .unwrap_or("");
            assert!(v_line.contains("yuv420p(tv, bt709"), "missing BT.709 tag: {v_line}");

            let mut audio_durs = Vec::new();
            for a_idx in 0..3 {
                let ap = Command::new(&ffmpeg)
                    .args(["-hide_banner", "-i"])
                    .arg(&out_mp4)
                    .args(["-map", &format!("0:a:{a_idx}"), "-f", "null", "-"])
                    .output()
                    .expect("probe audio");
                let s = String::from_utf8_lossy(&ap.stderr);
                let last_time = s
                    .lines()
                    .filter_map(|l| {
                        l.find("time=").map(|i| {
                            l[i + 5..].split_whitespace().next().unwrap_or("").to_string()
                        })
                    })
                    .next_back()
                    .unwrap_or_else(|| "MISSING".to_string());
                assert!(
                    !last_time.starts_with("00:00:00") && !last_time.starts_with("00:00:01"),
                    "fps={fps} a:{a_idx} too short: {last_time}"
                );
                audio_durs.push(format!("a:{a_idx}={last_time}"));
            }

            let file_mb = std::fs::metadata(&out_mp4).map(|m| m.len()).unwrap_or(0) as f64 / 1_048_576.0;
            println!(
                "LIVE_WGC_OK fps={fps} enc='{enc_name}' audio={audio_mode:?} segs={} frames={} (I={i_frames}, P={p_frames}) size={file_mb:.2}MB delta_ms=[{min_d:.2}, {med_d:.2}, {max_d:.2}] {} rec_stderr={stderr_snapshot:?} native_err={native_err:?}\n  {v_line}",
                segs.len(),
                i_frames + p_frames,
                audio_durs.join(" "),
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live 10s real-clock NativeWgc verification suite (motion, stall/drop, static desktop, manual MP4, multi-monitor)"]
    fn live_native_wgc_real_clock_10s_suite() {
        use std::sync::atomic::AtomicBool;
        use windows::core::w;
        use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
        use windows::Win32::Graphics::Gdi::{
            BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect,
            PAINTSTRUCT,
        };
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
            PeekMessageW, RegisterClassW, ShowWindow, TranslateMessage, MSG, PM_REMOVE,
            SW_SHOWNOACTIVATE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_POPUP,
        };

        struct AnimatedWindowGuard {
            stop: Arc<AtomicBool>,
            handle: Option<thread::JoinHandle<()>>,
        }

        impl AnimatedWindowGuard {
            fn start() -> Self {
                let stop = Arc::new(AtomicBool::new(false));
                let stop_t = Arc::clone(&stop);
                let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
                let handle = thread::spawn(move || {
                    static FRAME_COUNTER: std::sync::atomic::AtomicUsize =
                        std::sync::atomic::AtomicUsize::new(0);
                    unsafe extern "system" fn wnd_proc(
                        hwnd: HWND,
                        msg: u32,
                        wparam: WPARAM,
                        lparam: LPARAM,
                    ) -> LRESULT {
                        if msg == WM_PAINT {
                            let mut ps = PAINTSTRUCT::default();
                            let hdc = BeginPaint(hwnd, &mut ps);
                            let mut rc = RECT::default();
                            let _ = GetClientRect(hwnd, &mut rc);
                            let bg = CreateSolidBrush(COLORREF(0x00241812));
                            let _ = FillRect(hdc, &rc, bg);
                            let _ = DeleteObject(bg.into());

                            let n = FRAME_COUNTER.fetch_add(1, Ordering::Relaxed) as i32;
                            let w = (rc.right - rc.left).max(1);
                            let x = (n * 11) % (w - 80).max(1);
                            let bar = RECT {
                                left: x,
                                top: 20,
                                right: x + 80,
                                bottom: (rc.bottom - 20).max(40),
                            };
                            let color = match (n / 30) % 3 {
                                0 => COLORREF(0x0038BDF8),
                                1 => COLORREF(0x0022C55E),
                                _ => COLORREF(0x00F59E0B),
                            };
                            let fg = CreateSolidBrush(color);
                            let _ = FillRect(hdc, &bar, fg);
                            let _ = DeleteObject(fg.into());

                            let _ = EndPaint(hwnd, &ps);
                            return LRESULT(0);
                        }
                        DefWindowProcW(hwnd, msg, wparam, lparam)
                    }

                    unsafe {
                        let _timer = HighResTimerGuard::acquire();
                        let hinst = GetModuleHandleW(None).unwrap_or_default();
                        let class_name = w!("ClipperTestMotionBar");
                        let wc = WNDCLASSW {
                            lpfnWndProc: Some(wnd_proc),
                            hInstance: hinst.into(),
                            lpszClassName: class_name,
                            ..Default::default()
                        };
                        let _ = RegisterClassW(&wc);
                        let hwnd = CreateWindowExW(
                            WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                            class_name,
                            w!("ClipperMotionTest"),
                            WS_POPUP,
                            80,
                            80,
                            960,
                            360,
                            None,
                            None,
                            Some(hinst.into()),
                            None,
                        )
                        .expect("create animated test window");
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        let _ = tx.send(());

                        let mut msg = MSG::default();
                        while !stop_t.load(Ordering::Relaxed) {
                            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                                let _ = TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                            let _ = InvalidateRect(Some(hwnd), None, false);
                            thread::sleep(Duration::from_millis(2));
                        }
                        let _ = DestroyWindow(hwnd);
                    }
                });
                let _ = rx.recv_timeout(Duration::from_secs(2));
                thread::sleep(Duration::from_millis(120));
                Self {
                    stop,
                    handle: Some(handle),
                }
            }
        }

        impl Drop for AnimatedWindowGuard {
            fn drop(&mut self) {
                self.stop.store(true, Ordering::SeqCst);
                if let Some(h) = self.handle.take() {
                    let _ = h.join();
                }
                thread::sleep(Duration::from_millis(250));
            }
        }

        fn parse_last_time_secs(stderr: &str) -> Option<f64> {
            let tok = stderr
                .lines()
                .filter_map(|l| l.find("time=").map(|i| &l[i + 5..]))
                .filter_map(|s| s.split_whitespace().next())
                .next_back()?;
            let mut parts = tok.split(':');
            let h: f64 = parts.next()?.parse().ok()?;
            let m: f64 = parts.next()?.parse().ok()?;
            let s: f64 = parts.next()?.parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + s)
        }

        fn run_scenario(
            ffmpeg: &Path,
            label: &str,
            output_idx: u32,
            fps: u32,
            duration_secs: u64,
            stall_cfg: Option<(u64, u64)>,
            is_manual: bool,
        ) {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("clipper_rc10s_{label}_{nonce}"));
            std::fs::create_dir_all(&dir).unwrap();
            let out_mp4 = if is_manual {
                dir.join("manual.mp4")
            } else {
                dir.join("merged.mp4")
            };
            let settings = AppSettings {
                fps,
                multi_track_audio: true,
                system_audio_enabled: true,
                mic_enabled: true,
                quality_profile: crate::settings::QualityProfile::High,
                ..Default::default()
            };

            let session_t0 = Arc::new(AtomicI64::new(0));
            let video_stop = Arc::new(AtomicBool::new(false));
            let cfg = crate::native_capture::NativeCaptureConfig {
                output_idx,
                canvas_override: None,
                fps,
                segment_duration_secs: SEGMENT_DURATION_SECS,
                quality_profile: settings.quality_profile,
                codec: settings.video_codec,
                draw_mouse: true,
                overlay_source: None,
                privacy_masked: None,
                privacy_mask_state: None,
            };
            let mut video_bridge = if let Some((every_n, stall_ms)) = stall_cfg {
                crate::native_capture::start_native_capture_bridge_with_test_stall(
                    cfg,
                    Arc::clone(&video_stop),
                    Arc::clone(&session_t0),
                    every_n,
                    stall_ms,
                )
                .expect("start native bridge with stall")
            } else {
                crate::native_capture::start_native_capture_bridge(
                    cfg,
                    Arc::clone(&video_stop),
                    Arc::clone(&session_t0),
                )
                .expect("start native bridge")
            };

            let audio_stop = Arc::new(AtomicBool::new(false));
            let mut audio_bridges = Vec::new();
            let mut audio_vols = Vec::new();
            if let Ok(b) =
                audio::start_system_audio_bridge(Arc::clone(&audio_stop), Arc::clone(&session_t0))
            {
                audio_bridges.push(b);
                audio_vols.push(AudioInputSpec::sys(100));
            }
            if let Ok(b) =
                audio::start_mic_audio_bridge(Arc::clone(&audio_stop), Arc::clone(&session_t0), None)
            {
                audio_bridges.push(b);
                audio_vols.push(AudioInputSpec::mic(100, false));
            }
            let output_pattern = dir.join("seg_%06d.ts");
            let args = build_ffmpeg_args_impl(
                CaptureBackend::NativeWgc,
                output_idx,
                Some((video_bridge.width(), video_bridge.height())),
                None,
                EncoderKind::Nvenc,
                settings.video_codec,
                &settings,
                fps,
                Some(video_bridge.url()),
                &audio_bridges,
                &audio_vols,
                &output_pattern,
                0,
                is_manual.then_some(out_mp4.as_path()),
            );

            let mut child = Command::new(ffmpeg)
                .args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn ffmpeg");
            let start_wall = Instant::now();
            let mut last_progress: Option<BufferProgressSnapshot> = None;
            let mut last_progress_at = Instant::now();
            let mut watchdog_trips = 0usize;
            while start_wall.elapsed() < Duration::from_secs(duration_secs) {
                if !is_manual {
                    let segs = list_segments_sorted(&dir);
                    let snap = snapshot_buffer_progress(&segs);
                    if has_buffer_progressed(last_progress, snap) {
                        last_progress = Some(snap);
                        last_progress_at = Instant::now();
                    } else if start_wall.elapsed() > STALE_STARTUP_GRACE
                        && is_buffer_stale(last_progress_at.elapsed(), STALE_BUFFER_TIMEOUT)
                    {
                        watchdog_trips += 1;
                    }
                }
                thread::sleep(Duration::from_millis(20));
            }
            // For segmented captures, wait briefly past the next 1s boundary so idle heartbeats
            // land right at the stop edge instead of leaving a 240 ms trailing gap before stop_qpc.
            if !is_manual {
                let target_segs = list_segments_sorted(&dir).len() + 1;
                let settle_deadline = Instant::now() + Duration::from_millis(350);
                while list_segments_sorted(&dir).len() < target_segs && Instant::now() < settle_deadline {
                    thread::sleep(Duration::from_millis(10));
                }
            }
            let stop_qpc = crate::power::qpc_now_100ns();
            let anchored_t0 = session_t0.load(Ordering::SeqCst);
            let wall_clock_dur_s = if anchored_t0 > 0 && stop_qpc > anchored_t0 {
                ((stop_qpc - anchored_t0) as f64) / 10_000_000.0
            } else {
                start_wall.elapsed().as_secs_f64()
            };

            video_stop.store(true, Ordering::SeqCst);
            audio_stop.store(true, Ordering::SeqCst);
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(b"q\n");
                let _ = stdin.flush();
            }
            let _ = child.wait();
            video_bridge.stop();
            for mut ab in audio_bridges {
                ab.stop();
            }
            let native_err = video_bridge.take_error();
            assert!(native_err.is_none(), "{label}: native error: {native_err:?}");

            let (seg_count, concat_warnings) = if is_manual {
                (1usize, 0usize)
            } else {
                let mut segs = list_segments_sorted(&dir);
                segs.retain(|(_, sz)| *sz > 0);
                let seg_paths: Vec<PathBuf> = segs.iter().map(|(p, _)| p.clone()).collect();
                let stream_ts_path = dir.join("merged_stream.ts");
                let use_cont_ts = crate::clipper::are_mpegts_segments_continuous(&seg_paths)
                    && crate::clipper::concat_mpegts_to_temp_file(&seg_paths, &stream_ts_path)
                        .is_ok();
                let list_path = dir.join("list.txt");
                let mut co_cmd = Command::new(ffmpeg);
                if use_cont_ts {
                    co_cmd
                        .args(["-hide_banner", "-loglevel", "warning", "-y", "-f", "mpegts", "-i"])
                        .arg(&stream_ts_path);
                } else {
                    let list_body = segs
                        .iter()
                        .map(|(p, _)| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''")))
                        .collect::<String>();
                    std::fs::write(&list_path, list_body).unwrap();
                    co_cmd
                        .args(["-hide_banner", "-loglevel", "warning", "-y", "-f", "concat", "-safe", "0", "-i"])
                        .arg(&list_path);
                }
                let co = co_cmd
                    .args(["-map", "0:v:0", "-map", "0:a?", "-c", "copy", "-fflags", "+genpts", "-avoid_negative_ts", "make_zero", "-movflags", "+faststart"])
                    .arg(&out_mp4)
                    .output()
                    .expect("concat");
                let _ = std::fs::remove_file(&stream_ts_path);
                let _ = std::fs::remove_file(&list_path);
                let cerr = String::from_utf8_lossy(&co.stderr);
                assert!(co.status.success(), "{label}: concat failed (cont_ts={use_cont_ts}): {cerr}");
                let warns = cerr.lines().filter(|l| !l.trim().is_empty()).count();
                if warns > 0 {
                    println!("  [{label}] CONCAT_WARNINGS ({warns}, cont_ts={use_cont_ts}):\n{}", cerr.trim());
                }
                (segs.len(), warns)
            };

            let probe = Command::new(ffmpeg)
                .args(["-hide_banner", "-i"])
                .arg(&out_mp4)
                .args(["-vf", "showinfo", "-an", "-f", "null", "-"])
                .output()
                .expect("probe video");
            let p_err = String::from_utf8_lossy(&probe.stderr);
            let mut pts_ms = Vec::new();
            let mut i_frames = 0usize;
            for line in p_err.lines() {
                if line.contains("Parsed_showinfo") {
                    if line.contains("type:I") {
                        i_frames += 1;
                    }
                    if let Some(pos) = line.find("pts_time:") {
                        let tok = line[pos + 9..].split_whitespace().next().unwrap_or("");
                        if let Ok(t) = tok.parse::<f64>() {
                            pts_ms.push(t * 1000.0);
                        }
                    }
                }
            }
            let total_frames = pts_ms.len();
            let mut deltas: Vec<f64> = pts_ms
                .windows(2)
                .map(|w| w[1] - w[0])
                .filter(|d| *d >= 0.0)
                .collect();
            deltas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let dt_min = deltas.first().copied().unwrap_or(0.0);
            let dt_med = deltas.get(deltas.len() / 2).copied().unwrap_or(0.0);
            let dt_p95 = deltas
                .get(((deltas.len() as f64) * 0.95) as usize)
                .copied()
                .unwrap_or(0.0);
            let dt_max = deltas.last().copied().unwrap_or(0.0);
            let video_dur_s = match (pts_ms.first(), pts_ms.last()) {
                (Some(&first), Some(&last)) if total_frames >= 2 => {
                    ((last - first) + dt_med) / 1000.0
                }
                _ => 0.0,
            };
            let v_line = p_err
                .lines()
                .find(|l| l.contains("Stream #0:0") && l.contains("Video:"))
                .unwrap_or("");
            assert!(v_line.contains("yuv420p(tv, bt709"), "{label}: missing BT.709 tag: {v_line}");

            let mut a_durs = Vec::new();
            for a_idx in 0..3 {
                let ap = Command::new(ffmpeg)
                    .args(["-hide_banner", "-i"])
                    .arg(&out_mp4)
                    .args(["-map", &format!("0:a:{a_idx}"), "-f", "null", "-"])
                    .output()
                    .expect("probe audio");
                let a_err = String::from_utf8_lossy(&ap.stderr);
                a_durs.push(parse_last_time_secs(&a_err).unwrap_or(0.0));
            }
            let max_av_drift_ms = a_durs
                .iter()
                .map(|&ad| ((ad - video_dur_s).abs()) * 1000.0)
                .fold(0.0f64, f64::max);

            let bytes = std::fs::metadata(&out_mp4).map(|m| m.len()).unwrap_or(0);
            let bitrate_kbps = if video_dur_s > 0.1 {
                ((bytes as f64) * 8.0 / 1000.0) / video_dur_s
            } else {
                0.0
            };
            let avg_fps = if video_dur_s > 0.1 {
                total_frames as f64 / video_dur_s
            } else {
                0.0
            };
            let dt_under_2ms = deltas.iter().filter(|&&d| d < 2.0).count();
            let speed_ratio = if wall_clock_dur_s > 0.1 {
                video_dur_s / wall_clock_dur_s
            } else {
                0.0
            };

            println!(
                "SUITE | {label:<16} | wall={wall_clock_dur_s:.2}s vid={video_dur_s:.2}s ratio={speed_ratio:.3} | aud={:.2}/{:.2}/{:.2}s drift={max_av_drift_ms:.0}ms | f={total_frames} I={i_frames} fps={avg_fps:.1} | dt=[{dt_min:.1}, {dt_med:.1}, p95={dt_p95:.1}, max={dt_max:.1}]ms (<2ms={dt_under_2ms}) | {bitrate_kbps:.0}kbps segs={seg_count} warn={concat_warnings} wd={watchdog_trips}",
                a_durs[0], a_durs[1], a_durs[2],
            );

            assert_eq!(concat_warnings, 0, "{label}: concat produced {concat_warnings} warnings");
            assert_eq!(watchdog_trips, 0, "{label}: watchdog tripped {watchdog_trips} times");
            assert!(
                (0.985..=1.015).contains(&speed_ratio),
                "{label}: speed_ratio={speed_ratio:.4} outside [0.985, 1.015] (wall={wall_clock_dur_s:.2}s vid={video_dur_s:.2}s)"
            );
            assert!(
                max_av_drift_ms < 120.0,
                "{label}: av_drift_ms={max_av_drift_ms:.1} >= 120 ms (vid={video_dur_s:.2}s aud={a_durs:?})"
            );

            let _ = std::fs::remove_dir_all(&dir);
        }

        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        let monitors = monitor::list_monitors();
        for m in &monitors {
            println!("  MON[{}]: {} {}x{} @ {}Hz primary={}", m.output_idx, m.display_name, m.width, m.height, m.refresh_hz, m.is_primary);
        }
        {
            let _anim = AnimatedWindowGuard::start();
            run_scenario(&ffmpeg, "motion_60", 0, 60, 10, None, false);
            run_scenario(&ffmpeg, "motion_90", 0, 90, 10, None, false);
            run_scenario(&ffmpeg, "motion_120", 0, 120, 10, None, false);
            run_scenario(&ffmpeg, "stall_drop_90", 0, 90, 10, Some((20, 60)), false);
            run_scenario(&ffmpeg, "stall_drop_120", 0, 120, 10, Some((20, 60)), false);
            run_scenario(&ffmpeg, "manual_mp4_60", 0, 60, 4, None, true);
        }
        // Static desktop (animated window destroyed above).
        run_scenario(&ffmpeg, "static_60", 0, 60, 10, None, false);
        // Auto-focus style Display 0 -> Display 1 -> Display 0 switch + idle secondary 10s check.
        if monitors.len() >= 2 {
            run_scenario(&ffmpeg, "static_idle_10s", monitors[1].output_idx, 60, 10, None, false);
            run_scenario(&ffmpeg, "mon1_switch_60", monitors[1].output_idx, 60, 4, None, false);
            run_scenario(&ffmpeg, "mon0_return_60", monitors[0].output_idx, 60, 4, None, false);
        }
    }

    #[test]
    fn formats_1_based_display_labels_consistently() {
        assert_eq!(
            crate::i18n::format_capture_backend("en", CaptureBackend::NativeWgc, 0),
            "WGC (DX11 · HW) · Display 1"
        );
        assert_eq!(
            crate::i18n::format_capture_backend("en", CaptureBackend::NativeWgc, 1),
            "WGC (DX11 · HW) · Display 2"
        );
        assert_eq!(
            crate::i18n::format_monitor_disconnected("tr", 1, 0),
            "Seçili monitör (Ekran 2) bağlantısı kesildi; otomatik olarak birincil monitöre (Ekran 1) geçildi."
        );
        let (eff, capped_from) = effective_fps_for_monitor(120, Some(60));
        assert_eq!((eff, capped_from), (60, Some(120)));
        let display_num = 1u32.saturating_add(1);
        let notice = format!(
            "{} FPS exceeds Display {display_num} refresh rate (60 Hz); capturing at {eff} FPS.",
            capped_from.unwrap()
        );
        assert!(notice.contains("Display 2 refresh rate (60 Hz)"));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live Display 2 (1920x1080 @ 60 Hz) direct 60 FPS, 120->60 clamp, and mixed-res concat verification"]
    fn live_display2_60hz_and_mixed_res_verify() {
        use windows::core::w;
        use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
        use windows::Win32::Graphics::Gdi::{
            BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect,
            PAINTSTRUCT,
        };
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
            PeekMessageW, RegisterClassW, ShowWindow, TranslateMessage, MSG, PM_REMOVE,
            SW_SHOWNOACTIVATE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_POPUP,
        };

        struct MotionWindowAt {
            stop: Arc<AtomicBool>,
            handle: Option<thread::JoinHandle<()>>,
        }

        impl MotionWindowAt {
            fn start(left: i32, top: i32) -> Self {
                let stop = Arc::new(AtomicBool::new(false));
                let stop_t = Arc::clone(&stop);
                let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
                let handle = thread::spawn(move || {
                    static COUNTER: std::sync::atomic::AtomicUsize =
                        std::sync::atomic::AtomicUsize::new(0);
                    unsafe extern "system" fn wnd_proc(
                        hwnd: HWND,
                        msg: u32,
                        wparam: WPARAM,
                        lparam: LPARAM,
                    ) -> LRESULT {
                        if msg == WM_PAINT {
                            let mut ps = PAINTSTRUCT::default();
                            let hdc = BeginPaint(hwnd, &mut ps);
                            let mut rc = RECT::default();
                            let _ = GetClientRect(hwnd, &mut rc);
                            let bg = CreateSolidBrush(COLORREF(0x00201812));
                            let _ = FillRect(hdc, &rc, bg);
                            let _ = DeleteObject(bg.into());
                            let n = COUNTER.fetch_add(1, Ordering::Relaxed) as i32;
                            let w = (rc.right - rc.left).max(1);
                            let x = (n * 11) % (w - 80).max(1);
                            let bar = RECT {
                                left: x,
                                top: 20,
                                right: x + 80,
                                bottom: (rc.bottom - 20).max(40),
                            };
                            let color = match (n / 30) % 3 {
                                0 => COLORREF(0x0038BDF8),
                                1 => COLORREF(0x0022C55E),
                                _ => COLORREF(0x00F59E0B),
                            };
                            let fg = CreateSolidBrush(color);
                            let _ = FillRect(hdc, &bar, fg);
                            let _ = DeleteObject(fg.into());
                            let _ = EndPaint(hwnd, &ps);
                            return LRESULT(0);
                        }
                        DefWindowProcW(hwnd, msg, wparam, lparam)
                    }

                    unsafe {
                        let _timer = HighResTimerGuard::acquire();
                        let hinst = GetModuleHandleW(None).unwrap_or_default();
                        let class_name = w!("ClipperTestMotionBarD2");
                        let wc = WNDCLASSW {
                            lpfnWndProc: Some(wnd_proc),
                            hInstance: hinst.into(),
                            lpszClassName: class_name,
                            ..Default::default()
                        };
                        let _ = RegisterClassW(&wc);
                        let hwnd = CreateWindowExW(
                            WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                            class_name,
                            w!("ClipperMotionD2"),
                            WS_POPUP,
                            left + 60,
                            top + 60,
                            960,
                            420,
                            None,
                            None,
                            Some(hinst.into()),
                            None,
                        )
                        .expect("create animated window on display 2");
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        let _ = tx.send(());
                        let mut msg = MSG::default();
                        while !stop_t.load(Ordering::Relaxed) {
                            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                                let _ = TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                            let _ = InvalidateRect(Some(hwnd), None, false);
                            thread::sleep(Duration::from_millis(2));
                        }
                        let _ = DestroyWindow(hwnd);
                    }
                });
                let _ = rx.recv_timeout(Duration::from_secs(2));
                thread::sleep(Duration::from_millis(120));
                Self {
                    stop,
                    handle: Some(handle),
                }
            }
        }

        impl Drop for MotionWindowAt {
            fn drop(&mut self) {
                self.stop.store(true, Ordering::SeqCst);
                if let Some(h) = self.handle.take() {
                    let _ = h.join();
                }
                thread::sleep(Duration::from_millis(200));
            }
        }

        fn parse_last_time_secs(stderr: &str) -> Option<f64> {
            let tok = stderr
                .lines()
                .filter_map(|l| l.find("time=").map(|i| &l[i + 5..]))
                .filter_map(|s| s.split_whitespace().next())
                .next_back()?;
            let mut parts = tok.split(':');
            let h: f64 = parts.next()?.parse().ok()?;
            let m: f64 = parts.next()?.parse().ok()?;
            let s: f64 = parts.next()?.parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + s)
        }

        fn count_audio_pts_jumps(ffmpeg: &Path, mp4: &Path) -> usize {
            let out = Command::new(ffmpeg)
                .args(["-hide_banner", "-i"])
                .arg(mp4)
                .args(["-map", "0:a:0", "-af", "ashowinfo", "-f", "null", "-"])
                .output()
                .expect("ashowinfo probe");
            let stderr = String::from_utf8_lossy(&out.stderr);
            let mut prev_pts: Option<i64> = None;
            let mut jumps = 0usize;
            for line in stderr.lines() {
                if !line.contains("Parsed_ashowinfo") {
                    continue;
                }
                if let Some(pos) = line.find("pts:") {
                    let tok = line[pos + 4..].split_whitespace().next().unwrap_or("");
                    if let Ok(pts) = tok.parse::<i64>() {
                        if let Some(prev) = prev_pts {
                            if ((pts - prev) - 1024).abs() > 2 {
                                jumps += 1;
                            }
                        }
                        prev_pts = Some(pts);
                    }
                }
            }
            jumps
        }

        fn inspect_mp4(ffmpeg: &Path, label: &str, mp4: &Path, wall_s: f64, warns: usize, wd: usize) {
            let probe = Command::new(ffmpeg)
                .args(["-hide_banner", "-i"])
                .arg(mp4)
                .args(["-vf", "showinfo", "-an", "-f", "null", "-"])
                .output()
                .expect("probe video");
            let p_err = String::from_utf8_lossy(&probe.stderr);
            let mut pts_ms = Vec::new();
            let mut i_frames = 0usize;
            for line in p_err.lines() {
                if line.contains("Parsed_showinfo") {
                    if line.contains("type:I") {
                        i_frames += 1;
                    }
                    if let Some(pos) = line.find("pts_time:") {
                        let tok = line[pos + 9..].split_whitespace().next().unwrap_or("");
                        if let Ok(t) = tok.parse::<f64>() {
                            pts_ms.push(t * 1000.0);
                        }
                    }
                }
            }
            let total_frames = pts_ms.len();
            let mut deltas: Vec<f64> = pts_ms
                .windows(2)
                .map(|w| w[1] - w[0])
                .filter(|d| *d >= 0.0)
                .collect();
            deltas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let dt_med = deltas.get(deltas.len() / 2).copied().unwrap_or(0.0);
            let dt_p95 = deltas
                .get(((deltas.len() as f64) * 0.95) as usize)
                .copied()
                .unwrap_or(0.0);
            let dt_max = deltas.last().copied().unwrap_or(0.0);
            let vid_dur = match (pts_ms.first(), pts_ms.last()) {
                (Some(&f), Some(&l)) if total_frames >= 2 => ((l - f) + dt_med) / 1000.0,
                _ => 0.0,
            };
            let v_line = p_err
                .lines()
                .find(|l| l.contains("Stream #0:0") && l.contains("Video:"))
                .unwrap_or("");
            assert!(v_line.contains("yuv420p(tv, bt709"), "{label}: missing BT.709 tag: {v_line}");

            let mut a_durs = Vec::new();
            for a_idx in 0..3 {
                let ap = Command::new(ffmpeg)
                    .args(["-hide_banner", "-i"])
                    .arg(mp4)
                    .args(["-map", &format!("0:a:{a_idx}"), "-f", "null", "-"])
                    .output()
                    .expect("probe audio");
                let a_err = String::from_utf8_lossy(&ap.stderr);
                a_durs.push(parse_last_time_secs(&a_err).unwrap_or(0.0));
            }
            let max_drift_ms = a_durs
                .iter()
                .map(|&ad| (ad - vid_dur).abs() * 1000.0)
                .fold(0.0f64, f64::max);
            let audio_jumps = count_audio_pts_jumps(ffmpeg, mp4);
            let ratio = if wall_s > 0.1 { vid_dur / wall_s } else { 0.0 };
            println!(
                "D2_SUITE | {label:<20} | wall={wall_s:.2}s vid={vid_dur:.2}s ratio={ratio:.3} | aud={:.2}/{:.2}/{:.2}s drift={max_drift_ms:.0}ms jumps={audio_jumps} | f={total_frames} I={i_frames} dt=[med={dt_med:.1}, p95={dt_p95:.1}, max={dt_max:.1}]ms | warn={warns} wd={wd}",
                a_durs[0], a_durs[1], a_durs[2],
            );
            assert_eq!(warns, 0, "{label}: concat warnings={warns}");
            assert_eq!(wd, 0, "{label}: watchdog trips={wd}");
            assert_eq!(audio_jumps, 0, "{label}: audio PTS jumps={audio_jumps}");
            if wall_s > 0.1 {
                assert!(
                    (0.985..=1.015).contains(&ratio),
                    "{label}: speed_ratio={ratio:.4} outside [0.985, 1.015]"
                );
            }
            assert!(
                max_drift_ms < 80.0,
                "{label}: av_drift_ms={max_drift_ms:.1} >= 80 ms"
            );
        }

        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        let monitors = monitor::list_monitors();
        assert!(monitors.len() >= 2, "Display 2 not connected; found {} monitors", monitors.len());
        let d1 = &monitors[0];
        let d2 = &monitors[1];
        println!(
            "D2_TEST monitors: D1={} {}x{}@{}Hz (idx={}), D2={} {}x{}@{}Hz (idx={})",
            d1.display_name, d1.width, d1.height, d1.refresh_hz, d1.output_idx,
            d2.display_name, d2.width, d2.height, d2.refresh_hz, d2.output_idx
        );
        let _anim = MotionWindowAt::start(d2.left, d2.top);

        for (label, requested_fps, dur_s) in [("d2_direct_60", 60u32, 12u64), ("d2_clamp_120_to_60", 120u32, 12u64)] {
            let (eff_fps, _) = effective_fps_for_monitor(requested_fps, Some(d2.refresh_hz));
            assert_eq!(eff_fps, 60);
            let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("clipper_{label}_{nonce}"));
            std::fs::create_dir_all(&dir).unwrap();
            let out_mp4 = dir.join("merged.mp4");
            let settings = AppSettings {
                fps: requested_fps,
                multi_track_audio: true,
                system_audio_enabled: true,
                mic_enabled: true,
                quality_profile: crate::settings::QualityProfile::High,
                ..Default::default()
            };
            let session_t0 = Arc::new(AtomicI64::new(0));
            let video_stop = Arc::new(AtomicBool::new(false));
            let mut video_bridge = crate::native_capture::start_native_capture_bridge(
                crate::native_capture::NativeCaptureConfig {
                    output_idx: d2.output_idx,
                    canvas_override: None,
                    fps: eff_fps,
                    segment_duration_secs: SEGMENT_DURATION_SECS,
                    quality_profile: settings.quality_profile,
                    codec: settings.video_codec,
                    draw_mouse: true,
                    overlay_source: None,
                    privacy_masked: None,
                    privacy_mask_state: None,
                },
                Arc::clone(&video_stop),
                Arc::clone(&session_t0),
            )
            .expect("start D2 bridge");
            let audio_stop = Arc::new(AtomicBool::new(false));
            let mut audio_bridges = Vec::new();
            let mut audio_vols = Vec::new();
            if let Ok(b) = audio::start_system_audio_bridge(Arc::clone(&audio_stop), Arc::clone(&session_t0)) {
                audio_bridges.push(b);
                audio_vols.push(AudioInputSpec::sys(100));
            }
            if let Ok(b) = audio::start_mic_audio_bridge(Arc::clone(&audio_stop), Arc::clone(&session_t0), None) {
                audio_bridges.push(b);
                audio_vols.push(AudioInputSpec::mic(100, false));
            }
            let out_pat = dir.join("seg_%06d.ts");
            let args = build_ffmpeg_args_impl(
                CaptureBackend::NativeWgc,
                d2.output_idx,
                Some((video_bridge.width(), video_bridge.height())),
                None,
                EncoderKind::Nvenc,
                settings.video_codec,
                &settings,
                eff_fps,
                Some(video_bridge.url()),
                &audio_bridges,
                &audio_vols,
                &out_pat,
                0,
                None,
            );
            let mut child = Command::new(&ffmpeg)
                .args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn ffmpeg");
            let wall_t0 = Instant::now();
            let mut last_prog: Option<BufferProgressSnapshot> = None;
            let mut last_prog_at = Instant::now();
            let mut wd = 0usize;
            while wall_t0.elapsed() < Duration::from_secs(dur_s) {
                let segs = list_segments_sorted(&dir);
                let snap = snapshot_buffer_progress(&segs);
                if has_buffer_progressed(last_prog, snap) {
                    last_prog = Some(snap);
                    last_prog_at = Instant::now();
                } else if wall_t0.elapsed() > STALE_STARTUP_GRACE
                    && is_buffer_stale(last_prog_at.elapsed(), STALE_BUFFER_TIMEOUT)
                {
                    wd += 1;
                }
                thread::sleep(Duration::from_millis(20));
            }
            let stop_qpc = crate::power::qpc_now_100ns();
            let anchored_t0 = session_t0.load(Ordering::SeqCst);
            let wall_s = if anchored_t0 > 0 && stop_qpc > anchored_t0 {
                (stop_qpc - anchored_t0) as f64 / 10_000_000.0
            } else {
                wall_t0.elapsed().as_secs_f64()
            };
            video_stop.store(true, Ordering::SeqCst);
            audio_stop.store(true, Ordering::SeqCst);
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(b"q\n");
                let _ = stdin.flush();
            }
            let _ = child.wait();
            video_bridge.stop();
            for mut ab in audio_bridges {
                ab.stop();
            }
            assert!(video_bridge.take_error().is_none(), "{label} native error");

            let mut segs = list_segments_sorted(&dir);
            segs.retain(|(_, sz)| *sz > 0);
            let seg_paths: Vec<PathBuf> = segs.iter().map(|(p, _)| p.clone()).collect();
            let stream_ts = dir.join("stream.ts");
            assert!(crate::clipper::are_mpegts_segments_continuous(&seg_paths), "{label}: TS not continuous");
            crate::clipper::concat_mpegts_to_temp_file(&seg_paths, &stream_ts).expect("concat ts");
            let co = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "warning", "-y", "-f", "mpegts", "-i"])
                .arg(&stream_ts)
                .args(["-map", "0:v:0", "-map", "0:a?", "-c", "copy", "-fflags", "+genpts", "-avoid_negative_ts", "make_zero", "-movflags", "+faststart"])
                .arg(&out_mp4)
                .output()
                .expect("mux mp4");
            let cerr = String::from_utf8_lossy(&co.stderr);
            let warns = cerr.lines().filter(|l| !l.trim().is_empty()).count();
            assert!(co.status.success(), "{label}: mux failed: {cerr}");
            inspect_mp4(&ffmpeg, label, &out_mp4, wall_s, warns, wd);
            let _ = std::fs::remove_dir_all(&dir);
        }

        // Mixed-resolution D1 (4s) -> D2 (6s) unified filter_complex concat test
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let mix_dir = std::env::temp_dir().join(format!("clipper_d1_d2_mixed_{nonce}"));
        std::fs::create_dir_all(&mix_dir).unwrap();
        let settings = AppSettings {
            fps: 60,
            multi_track_audio: true,
            system_audio_enabled: true,
            mic_enabled: true,
            quality_profile: crate::settings::QualityProfile::High,
            ..Default::default()
        };
        let s1 = spawn_session_target(
            &ffmpeg,
            CaptureBackend::NativeWgc,
            d1.output_idx,
            Some((d1.width, d1.height)),
            EncoderKind::Nvenc,
            &settings,
            60,
            &mix_dir,
            true,
            None,
        )
        .expect("spawn D1");
        thread::sleep(Duration::from_secs(4));
        s1.terminate_gracefully();
        let s2 = spawn_session_target(
            &ffmpeg,
            CaptureBackend::NativeWgc,
            d2.output_idx,
            Some((d2.width, d2.height)),
            EncoderKind::Nvenc,
            &settings,
            60,
            &mix_dir,
            false,
            None,
        )
        .expect("spawn D2");
        thread::sleep(Duration::from_secs(6));
        s2.terminate_gracefully();
        let mut all_segs = list_segments_sorted(&mix_dir);
        all_segs.retain(|(_, sz)| *sz > 0);
        let seg_paths: Vec<PathBuf> = all_segs.into_iter().map(|(p, _)| p).collect();
        let infos = crate::clipper::probe_segments_info_for_test(&ffmpeg, &seg_paths);
        let mixed_mp4 = mix_dir.join("mixed_d1_d2.mp4");
        crate::clipper::run_mixed_res_for_test(
            &ffmpeg,
            &seg_paths,
            &infos,
            d2.width,
            d2.height,
            EncoderKind::Nvenc,
            60,
            settings.quality_profile,
            &mix_dir,
            &mixed_mp4,
        )
        .expect("mixed res concat");
        inspect_mp4(&ffmpeg, "mixed_d1_to_d2_60", &mixed_mp4, 0.0, 0, 0);
        let _ = std::fs::remove_dir_all(&mix_dir);
    }

    #[test]
    fn formats_bookmark_timestamps_and_notice_payloads() {
        assert_eq!(format_bookmark_timestamp(0.0), "00:00");
        assert_eq!(format_bookmark_timestamp(42.8), "00:42");
        assert_eq!(format_bookmark_timestamp(125.0), "02:05");
        assert_eq!(format_bookmark_timestamp(3723.4), "1:02:03");
        assert_eq!(format_bookmark_timestamp(-5.0), "00:00");
        let n = build_recorder_notice("bookmark_added", "Bookmark Added", "00:42");
        assert_eq!(n.kind, "bookmark_added");
        assert_eq!(n.title, "Bookmark Added");
        assert_eq!(n.body, "00:42");
    }

    #[test]
    fn escapes_percent_in_segment_pattern_directory() {
        let pat = format_ffmpeg_segment_pattern(Path::new(r"C:\Users\100%Test\buf"));
        assert!(pat.contains("100%%Test"));
        assert!(pat.ends_with("seg_%06d.ts"));
    }

    #[test]
    fn prunes_excess_segments_even_when_file_timestamp_is_in_future() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_prune_rollback_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let future_time = std::time::SystemTime::now() + Duration::from_secs(3600);
        for idx in 0..20 {
            let path = dir.join(format!("seg_{idx:06}.ts"));
            std::fs::write(&path, vec![0x47u8; 188]).unwrap();
            if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&path) {
                let _ = file.set_modified(future_time);
            }
        }
        let (left, _) = prune_segments_with_margin_sync(&dir, 5, Duration::from_secs(30));
        // Should tolerate backward clock jumps and cap backlog at keep + 10 = 15.
        assert_eq!(left, 15);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mic_boost_suppresses_noise_floor_and_lifts_speech_without_clipping() {
        let ffmpeg = crate::ffmpeg::verify_ffmpeg()
            .binary_path()
            .expect("bundled FFmpeg sidecar");
        let chain = format!("{MIC_BOOST_FILTER_CHAIN},alimiter=level=disabled:limit=0.95");

        let measure_rms_and_peak = |amp: f64| -> (f64, f64) {
            let src = format!("aevalsrc={amp}*sin(2*PI*440*t):d=2:s=48000");
            let filter = format!("[0:a]{chain},atrim=0.5:1.8,astats=metadata=0:reset=0[out]");
            let out = Command::new(&ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "info",
                    "-f",
                    "lavfi",
                    "-i",
                    &src,
                    "-filter_complex",
                    &filter,
                    "-map",
                    "[out]",
                    "-f",
                    "null",
                    "-",
                ])
                .output()
                .expect("run ffmpeg astats");
            let stderr = String::from_utf8_lossy(&out.stderr);
            let mut rms = None;
            let mut peak = None;
            for line in stderr.lines() {
                if let Some(rest) = line.split("RMS level dB:").nth(1) {
                    rms = rest.trim().parse::<f64>().ok();
                } else if let Some(rest) = line.split("Peak level dB:").nth(1) {
                    peak = rest.trim().parse::<f64>().ok();
                }
            }
            (rms.expect("RMS dB parsed"), peak.expect("Peak dB parsed"))
        };

        let (silence_rms, silence_peak) = measure_rms_and_peak(0.001); // -60 dBFS peak
        let (quiet_rms, quiet_peak) = measure_rms_and_peak(0.0398); // -28 dBFS peak
        let (speech_rms, speech_peak) = measure_rms_and_peak(0.0631); // -24 dBFS peak
        eprintln!(
            "MIC_BOOST_MEASURED: silence(-60dBFS) -> rms={silence_rms:.2}dB peak={silence_peak:.2}dB | quiet(-28dBFS) -> rms={quiet_rms:.2}dB peak={quiet_peak:.2}dB | speech(-24dBFS) -> rms={speech_rms:.2}dB peak={speech_peak:.2}dB"
        );
        assert!(
            silence_rms < -45.0,
            "noise floor must stay suppressed below -45 dBFS, got {silence_rms:.2} dB"
        );
        assert!(
            quiet_rms > -28.0 && quiet_peak < -0.4,
            "quiet speech (-28dBFS) must lift cleanly without clipping, got rms={quiet_rms:.2} peak={quiet_peak:.2}"
        );
        assert!(
            speech_rms > -22.0 && speech_peak < -0.4,
            "speech (-24dBFS) must lift cleanly without clipping, got rms={speech_rms:.2} peak={speech_peak:.2}"
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live hardware zero-drop hot-swap verification (Buffer + Manual Auto Focus D1<->D2x4)"]
    fn live_hotswap_auto_focus_buffer_and_manual_verify() {
        let ffmpeg = crate::ffmpeg::verify_ffmpeg()
            .binary_path()
            .expect("bundled FFmpeg sidecar");
        let monitors = monitor::list_monitors();
        let d1 = monitors.iter().find(|m| m.output_idx == 0).expect("Display 1");
        let d2 = monitors.iter().find(|m| m.output_idx == 1).expect("Display 2");
        let d1_phys = crate::native_capture::physical_monitor_size(d1.output_idx).unwrap_or((d1.width, d1.height));
        let d2_phys = crate::native_capture::physical_monitor_size(d2.output_idx).unwrap_or((d2.width, d2.height));
        eprintln!("FIX_VERIFY_MONS | d1={}x{} (phys {}x{} @ {}Hz) | d2={}x{} (phys {}x{} @ {}Hz)", d1.width, d1.height, d1_phys.0, d1_phys.1, d1.refresh_hz, d2.width, d2.height, d2_phys.0, d2_phys.1, d2.refresh_hz);
        let canvas_size = crate::native_capture::physical_monitor_size(d1.output_idx).unwrap_or((2560, 1440));
        let settings = AppSettings {
            fps: 60,
            multi_track_audio: true,
            system_audio_enabled: true,
            mic_enabled: true,
            mic_boost_enabled: true,
            quality_profile: crate::settings::QualityProfile::High,
            ..Default::default()
        };

        for is_manual in [false, true] {
            let label = if is_manual { "hotswap_manual_60" } else { "hotswap_buffer_60" };
            let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("clipper_{label}_{nonce}"));
            std::fs::create_dir_all(&dir).unwrap();
            let out_mp4 = dir.join("out.mp4");
            let manual_part = dir.join("manual.part.mp4");

            let session = spawn_session_target_with_canvas(
                &ffmpeg,
                CaptureBackend::NativeWgc,
                d1.output_idx,
                Some(canvas_size),
                Some(canvas_size),
                EncoderKind::Nvenc,
                &settings,
                60,
                &dir,
                true,
                is_manual.then_some(manual_part.as_path()),
                None,
                None,
                None,
                None,
            )
            .expect("spawn hot-swap session");
            let initial_pid = session.pid;
            let wall_t0 = Instant::now();

            // 4 rapid switches: D1 -> D2 -> D1 -> D2 -> D1 inside ~10.5 seconds
            let sequence = [d2.output_idx, d1.output_idx, d2.output_idx, d1.output_idx];
            thread::sleep(Duration::from_secs(2));
            for target in sequence {
                session
                    .video_bridge
                    .as_ref()
                    .expect("native bridge")
                    .switch_monitor(target)
                    .expect("switch_monitor");
                thread::sleep(Duration::from_millis(2100));
            }
            let switches = session
                .video_bridge
                .as_ref()
                .map(|b| b.monitor_switches())
                .unwrap_or(0);
            if let Some(ref b) = session.video_bridge {
                b.request_force_idr();
            }
            thread::sleep(Duration::from_millis(80));
            assert_eq!(session.pid, initial_pid, "{label}: FFmpeg PID must never change");
            assert!(
                session.video_bridge.as_ref().and_then(|b| b.take_error()).is_none(),
                "{label}: unexpected native capture error during hot-swap"
            );
            let wall_s = wall_t0.elapsed().as_secs_f64();
            session.terminate_gracefully();

            if is_manual {
                std::fs::rename(&manual_part, &out_mp4).expect("rename manual mp4");
            } else {
                let mut segs = list_segments_sorted(&dir);
                segs.retain(|(_, sz)| *sz > 0);
                let paths: Vec<PathBuf> = segs.into_iter().map(|(p, _)| p).collect();
                assert!(
                    crate::clipper::are_mpegts_segments_continuous(&paths),
                    "{label}: MPEG-TS segments must stay continuous across hot-swap"
                );
                let stream_ts = dir.join("stream.ts");
                crate::clipper::concat_mpegts_to_temp_file(&paths, &stream_ts).expect("concat ts");
                let co = Command::new(&ffmpeg)
                    .args(["-hide_banner", "-loglevel", "warning", "-y", "-f", "mpegts", "-i"])
                    .arg(&stream_ts)
                    .args(["-map", "0:v:0", "-map", "0:a?", "-c", "copy", "-fflags", "+genpts", "-avoid_negative_ts", "make_zero", "-movflags", "+faststart"])
                    .arg(&out_mp4)
                    .output()
                    .expect("mux mp4");
                let warn_count = String::from_utf8_lossy(&co.stderr)
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .count();
                assert!(co.status.success(), "{label}: mux failed: {}", String::from_utf8_lossy(&co.stderr));
                assert_eq!(warn_count, 0, "{label}: expected 0 concat warnings, got {warn_count}");
            }

            let dec = Command::new(&ffmpeg)
                .args(["-hide_banner", "-v", "error", "-err_detect", "explode", "-i"])
                .arg(&out_mp4)
                .args(["-fps_mode", "passthrough", "-enc_time_base", "demux", "-f", "null", "-"])
                .output()
                .expect("decode check");
            let dec_err = String::from_utf8_lossy(&dec.stderr);
            assert!(
                dec.status.success() && dec_err.trim().is_empty(),
                "{label}: decode errors: {dec_err}"
            );

            assert_eq!(switches, 4, "{label}: expected 4 in-session hot-swaps, got {switches}");
            let parse_ts = |raw: &str| -> Option<f64> {
                let mut parts = raw.trim().split(':');
                let h: f64 = parts.next()?.parse().ok()?;
                let m: f64 = parts.next()?.parse().ok()?;
                let s: f64 = parts.next()?.parse().ok()?;
                Some(h * 3600.0 + m * 60.0 + s)
            };
            let vo = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "info", "-i"])
                .arg(&out_mp4)
                .args(["-map", "0:v:0", "-c:v", "copy", "-f", "null", "-"])
                .output()
                .expect("probe video dur");
            let vid_s = String::from_utf8_lossy(&vo.stderr)
                .lines()
                .rev()
                .find_map(|l| l.split("time=").nth(1))
                .and_then(|s| s.split_whitespace().next())
                .and_then(parse_ts)
                .unwrap_or(0.0);
            let mut aud_starts = Vec::new();
            let mut aud_durs = Vec::new();
            for t in 0..3 {
                let ao = Command::new(&ffmpeg)
                    .args(["-hide_banner", "-loglevel", "info", "-i"])
                    .arg(&out_mp4)
                    .args(["-map", &format!("0:a:{t}"), "-c:a", "copy", "-f", "null", "-"])
                    .output()
                    .expect("probe audio dur");
                if ao.status.success() {
                    let s_err = String::from_utf8_lossy(&ao.stderr);
                    if let Some(d) = s_err
                        .lines()
                        .rev()
                        .find_map(|l| l.split("time=").nth(1))
                        .and_then(|s| s.split_whitespace().next())
                        .and_then(parse_ts)
                    {
                        aud_durs.push(d);
                    }
                    let st = s_err
                        .lines()
                        .find(|l| l.contains("Audio:") && l.contains("Stream #0:"))
                        .and_then(|l| l.split("start ").nth(1))
                        .and_then(|s| s.split(',').next())
                        .unwrap_or("?");
                    aud_starts.push(st.to_string());
                }
            }
            let drift_ms = aud_durs
                .iter()
                .map(|&ad| ((vid_s - ad).abs() * 1000.0).round() as u64)
                .max()
                .unwrap_or(0);
            let ratio = vid_s / wall_s.max(0.001);
            eprintln!(
                "HOTSWAP | {label} | wall={wall_s:.2}s vid={vid_s:.2}s ratio={ratio:.3} | aud={aud_durs:.2?} starts={aud_starts:?} drift={drift_ms}ms | switches={switches} restarts=0 decode_err=0 warn=0"
            );
            assert_eq!(aud_durs.len(), 3, "{label}: expected 3 audio tracks");
            assert!(
                (0.985..=1.015).contains(&ratio),
                "{label}: speed ratio out of bounds: {ratio:.3}"
            );
            assert!(
                drift_ms <= 65,
                "{label}: av_drift_ms too high: {drift_ms}ms"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live hardware verification for D1->D2->D1 mixed-res concat, 60->120 settings wipe + IDR, and 30s F9 tail latency"]
    fn live_v030_four_critical_fixes_verify() {
        let ffmpeg = crate::ffmpeg::verify_ffmpeg()
            .binary_path()
            .expect("bundled FFmpeg sidecar");
        let monitors = monitor::list_monitors();
        let d1 = monitors.iter().find(|m| m.output_idx == 0).expect("Display 1");
        let d2 = monitors.iter().find(|m| m.output_idx == 1).expect("Display 2");

        let verify_decode_and_first_idr = |mp4: &Path, label: &str| {
            let dec = Command::new(&ffmpeg)
                .args(["-hide_banner", "-v", "error", "-err_detect", "explode", "-i"])
                .arg(mp4)
                .args(["-fps_mode", "passthrough", "-enc_time_base", "demux", "-f", "null", "-"])
                .output()
                .expect("ffmpeg decode check");
            let dec_err = String::from_utf8_lossy(&dec.stderr);
            assert!(
                dec.status.success() && dec_err.trim().is_empty(),
                "{label}: decode errors: {dec_err}"
            );
            let show = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "info", "-i"])
                .arg(mp4)
                .args(["-vf", "showinfo", "-frames:v", "1", "-f", "null", "-"])
                .output()
                .expect("ffmpeg showinfo frame 0");
            let show_err = String::from_utf8_lossy(&show.stderr);
            let f0 = show_err
                .lines()
                .find(|l| l.contains("n:   0") && l.contains("iskey:"))
                .unwrap_or("");
            assert!(
                f0.contains("iskey:1") && f0.contains("type:I"),
                "{label}: frame 0 must be IDR keyframe, got: {f0}"
            );
        };

        let measure_av_drift_ms = |mp4: &Path| -> (f64, Vec<f64>, u64) {
            let parse_ts = |raw: &str| -> Option<f64> {
                let mut parts = raw.trim().split(':');
                let h: f64 = parts.next()?.parse().ok()?;
                let m: f64 = parts.next()?.parse().ok()?;
                let s: f64 = parts.next()?.parse().ok()?;
                Some(h * 3600.0 + m * 60.0 + s)
            };
            let out = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "info", "-i"])
                .arg(mp4)
                .args(["-map", "0:v:0", "-vf", "showinfo", "-an", "-f", "null", "-"])
                .output()
                .expect("probe video dur");
            let v_err = String::from_utf8_lossy(&out.stderr);
            let mut v_pts = Vec::new();
            for line in v_err.lines() {
                if line.contains("Parsed_showinfo") {
                    if let Some(pos) = line.find("pts_time:") {
                        let tok = line[pos + 9..].split_whitespace().next().unwrap_or("");
                        if let Ok(t) = tok.parse::<f64>() {
                            v_pts.push(t);
                        }
                    }
                }
            }
            let v_dur = match (v_pts.first(), v_pts.last()) {
                (Some(&first), Some(&last)) if v_pts.len() >= 2 => {
                    let mut dts: Vec<f64> = v_pts.windows(2).map(|w| w[1] - w[0]).filter(|d| *d >= 0.0).collect();
                    dts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    let dt_med = dts.get(dts.len() / 2).copied().unwrap_or(0.0);
                    (last - first) + dt_med.min(0.25)
                }
                _ => v_err
                    .lines()
                    .rev()
                    .find_map(|l| l.split("time=").nth(1))
                    .and_then(|s| s.split_whitespace().next())
                    .and_then(parse_ts)
                    .unwrap_or(0.0),
            };
            let mut a_durs = Vec::new();
            for t in 0..3 {
                let ao = Command::new(&ffmpeg)
                    .args(["-hide_banner", "-loglevel", "info", "-i"])
                    .arg(mp4)
                    .args(["-map", &format!("0:a:{t}"), "-c:a", "copy", "-f", "null", "-"])
                    .output()
                    .expect("probe audio dur");
                if ao.status.success() {
                    if let Some(d) = String::from_utf8_lossy(&ao.stderr)
                        .lines()
                        .rev()
                        .find_map(|l| l.split("time=").nth(1))
                        .and_then(|s| s.split_whitespace().next())
                        .and_then(parse_ts)
                    {
                        a_durs.push(d);
                    }
                }
            }
            let max_drift = a_durs
                .iter()
                .map(|&ad| ((v_dur - ad).abs() * 1000.0).round() as u64)
                .max()
                .unwrap_or(0);
            (v_dur, a_durs, max_drift)
        };

        let base_settings = AppSettings {
            fps: 60,
            multi_track_audio: true,
            system_audio_enabled: true,
            mic_enabled: true,
            mic_boost_enabled: true,
            quality_profile: crate::settings::QualityProfile::High,
            ..Default::default()
        };

        // 1) Multi-switch D1 (3s) -> D2 (1.5s short switch!) -> D1 (3s) mixed-res concat
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let d_switch = std::env::temp_dir().join(format!("clipper_d1d2d1_{nonce}"));
        std::fs::create_dir_all(&d_switch).unwrap();

        let d1_phys = crate::native_capture::physical_monitor_size(d1.output_idx).unwrap_or((d1.width, d1.height));
        let d2_phys = crate::native_capture::physical_monitor_size(d2.output_idx).unwrap_or((d2.width, d2.height));
        let s1 = spawn_session_target(
            &ffmpeg, CaptureBackend::NativeWgc, d1.output_idx, Some(d1_phys),
            EncoderKind::Nvenc, &base_settings, 60, &d_switch, true, None,
        ).expect("D1 leg 1");
        thread::sleep(Duration::from_secs(3));
        s1.terminate_gracefully();

        let s2 = spawn_session_target(
            &ffmpeg, CaptureBackend::NativeWgc, d2.output_idx, Some(d2_phys),
            EncoderKind::Nvenc, &base_settings, 60, &d_switch, false, None,
        ).expect("D2 short switch");
        thread::sleep(Duration::from_millis(1500));
        s2.terminate_gracefully();

        let s3 = spawn_session_target(
            &ffmpeg, CaptureBackend::NativeWgc, d1.output_idx, Some(d1_phys),
            EncoderKind::Nvenc, &base_settings, 60, &d_switch, false, None,
        ).expect("D1 leg 2");
        thread::sleep(Duration::from_secs(3));
        s3.terminate_gracefully();

        let mut sw_segs = list_segments_sorted(&d_switch);
        sw_segs.retain(|(_, sz)| *sz > 0);
        let sw_paths: Vec<PathBuf> = sw_segs.into_iter().map(|(p, _)| p).collect();
        let sw_infos = crate::clipper::probe_segments_info_for_test(&ffmpeg, &sw_paths);
        let sw_mp4 = d_switch.join("d1_d2_d1.mp4");
        crate::clipper::run_mixed_res_for_test(
            &ffmpeg, &sw_paths, &sw_infos, d1_phys.0, d1_phys.1, EncoderKind::Nvenc,
            60, base_settings.quality_profile, &d_switch, &sw_mp4,
        ).expect("D1->D2->D1 mixed-res concat failed");
        verify_decode_and_first_idr(&sw_mp4, "d1_d2_d1_multiswitch");
        let (sw_dur, sw_adurs, sw_drift) = measure_av_drift_ms(&sw_mp4);
        eprintln!("FIX_VERIFY | d1_d2_d1 | vid={sw_dur:.2}s aud={sw_adurs:.2?} drift={sw_drift}ms tracks={} decode_err=0 first_idr=true", sw_adurs.len());
        assert_eq!(sw_adurs.len(), 3, "expected 3 audio tracks, got {}", sw_adurs.len());
        assert!(sw_drift <= 250, "d1_d2_d1 av_drift too high: {sw_drift}ms");
        let _ = std::fs::remove_dir_all(&d_switch);

        // 2) Settings change (60 -> 120 FPS + buffer wipe) -> immediate clip
        let d_cfg = std::env::temp_dir().join(format!("clipper_cfg_wipe_{nonce}"));
        std::fs::create_dir_all(&d_cfg).unwrap();
        let old_s = spawn_session_target(
            &ffmpeg, CaptureBackend::NativeWgc, d1.output_idx, Some(d1_phys),
            EncoderKind::Nvenc, &base_settings, 60, &d_cfg, true, None,
        ).expect("60fps session");
        thread::sleep(Duration::from_secs(3));
        old_s.terminate_gracefully();
        // Simulate restart_if_running wiping temp_buffer completely!
        clear_buffer_dir_sync(&d_cfg, false);
        assert!(list_segments_sorted(&d_cfg).is_empty(), "buffer must be completely empty after settings wipe");

        let mut s120_cfg = base_settings.clone();
        s120_cfg.fps = 120;
        let new_s = spawn_session_target(
            &ffmpeg, CaptureBackend::NativeWgc, d1.output_idx, Some(d1_phys),
            EncoderKind::Nvenc, &s120_cfg, 120, &d_cfg, true, None,
        ).expect("120fps session");
        thread::sleep(Duration::from_millis(3200));
        new_s.terminate_gracefully();

        let mut cfg_segs = list_segments_sorted(&d_cfg);
        cfg_segs.retain(|(_, sz)| *sz > 0);
        let cfg_paths: Vec<PathBuf> = cfg_segs.into_iter().map(|(p, _)| p).collect();
        let cfg_ts = d_cfg.join("cfg120.ts");
        let cfg_mp4 = d_cfg.join("cfg120.mp4");
        assert!(
            crate::clipper::are_mpegts_segments_continuous(&cfg_paths),
            "120fps post-wipe TS must be continuous (segs={})",
            cfg_paths.len()
        );
        crate::clipper::concat_mpegts_to_temp_file(&cfg_paths, &cfg_ts).expect("concat cfg120");
        let co = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-analyzeduration",
                "5000000",
                "-probesize",
                "10000000",
                "-f",
                "mpegts",
                "-i",
            ])
            .arg(&cfg_ts)
            .args(["-map", "0:v:0", "-map", "0:a?", "-c", "copy", "-fflags", "+genpts", "-avoid_negative_ts", "make_zero", "-movflags", "+faststart"])
            .arg(&cfg_mp4)
            .output()
            .unwrap();
        assert!(co.status.success(), "cfg120 mux failed: {}", String::from_utf8_lossy(&co.stderr));
        verify_decode_and_first_idr(&cfg_mp4, "settings_60_to_120_wipe");
        let (v_dur, cfg_adurs, cfg_drift) = measure_av_drift_ms(&cfg_mp4);
        eprintln!("FIX_VERIFY | settings_60_to_120_wipe | vid={v_dur:.2}s aud={cfg_adurs:.2?} drift={cfg_drift}ms segs={} decode_err=0 first_idr=true", cfg_paths.len());
        assert!(cfg_drift <= 250, "settings_60_to_120_wipe av_drift too high: {cfg_drift}ms");
        let _ = std::fs::remove_dir_all(&d_cfg);

        // 3) F9 exact tail latency on a real 30s window (~32.25s capture, trigger off-boundary!)
        let d_tail = std::env::temp_dir().join(format!("clipper_f9_tail_{nonce}"));
        std::fs::create_dir_all(&d_tail).unwrap();
        let tail_session = spawn_session_target(
            &ffmpeg, CaptureBackend::NativeWgc, d1.output_idx, Some(d1_phys),
            EncoderKind::Nvenc, &base_settings, 60, &d_tail, true, None,
        ).expect("30s tail session");
        thread::sleep(Duration::from_millis(32_250));

        // Measure OLD-behavior tail lag before force-IDR flush (popping trailing segment blindly)
        let f9_wall = SystemTime::now();
        let f9_instant = Instant::now();
        let pre_segs = list_segments_sorted(&d_tail);
        let pre_completed = crate::clipper::select_completed_segments(pre_segs.clone(), true, 0);
        let old_lag_ms = pre_completed
            .last()
            .and_then(|p| std::fs::metadata(p).ok()?.modified().ok())
            .and_then(|m| f9_wall.duration_since(m).ok())
            .map(|d| d.as_millis())
            .unwrap_or(9999);
        let initial_last_idx = pre_segs.last().and_then(|(p, _)| parse_segment_index(p));

        // Trigger force-IDR flush + 40ms poll loop (identical to save_instant_clip)
        if let Some(ref bridge) = tail_session.video_bridge {
            bridge.request_force_idr();
        }
        let flush_deadline = f9_instant + Duration::from_millis(1400);
        let mut next_retry = f9_instant + Duration::from_millis(380);
        let mut retries = 2u8;
        while Instant::now() < flush_deadline {
            thread::sleep(Duration::from_millis(40));
            let now = Instant::now();
            if retries > 0 && now >= next_retry {
                if let Some(ref bridge) = tail_session.video_bridge {
                    bridge.request_force_idr();
                }
                retries -= 1;
                next_retry = now + Duration::from_millis(380);
            }
            let cur = list_segments_sorted(&d_tail);
            let advanced = match initial_last_idx {
                Some(init_idx) => {
                    let newest_idx = cur.last().and_then(|(p, _)| parse_segment_index(p));
                    let init_nonempty = cur
                        .iter()
                        .find(|(p, _)| parse_segment_index(p) == Some(init_idx))
                        .is_some_and(|(_, sz)| *sz > 0);
                    newest_idx.is_some_and(|n| n > init_idx) && init_nonempty
                }
                None => cur.len() >= 2 && cur[0].1 > 0,
            };
            if advanced {
                break;
            }
        }
        let flush_ms = f9_instant.elapsed().as_millis();
        let post_segs = list_segments_sorted(&d_tail);
        let post_completed = crate::clipper::select_completed_segments(post_segs, true, 0);
        let post_mtime = post_completed
            .last()
            .and_then(|p| std::fs::metadata(p).ok()?.modified().ok())
            .expect("post segment mtime");
        // Distance between trigger wall-clock and the flushed final frame's write time.
        let new_lag_ms = match f9_wall.duration_since(post_mtime) {
            Ok(behind) => behind.as_millis(),
            Err(ahead) => ahead.duration().as_millis(),
        };

        let tail_infos = crate::clipper::probe_segments_info_for_test(&ffmpeg, &post_completed);
        let durs: Vec<f64> = tail_infos.iter().map(|i| i.duration_secs()).collect();
        let picked = crate::clipper::select_segments_for_target_duration(&post_completed, &durs, 30.0);
        let picked_paths: Vec<PathBuf> = picked.iter().map(|&i| post_completed[i].clone()).collect();
        let tail_ts = d_tail.join("tail30.ts");
        let tail_mp4 = d_tail.join("tail30.mp4");
        crate::clipper::concat_mpegts_to_temp_file(&picked_paths, &tail_ts).expect("concat tail30");
        let tco = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "mpegts", "-i"])
            .arg(&tail_ts)
            .args(["-map", "0:v:0", "-map", "0:a?", "-c", "copy", "-fflags", "+genpts", "-avoid_negative_ts", "make_zero", "-movflags", "+faststart"])
            .arg(&tail_mp4)
            .output()
            .unwrap();
        assert!(tco.status.success());
        tail_session.terminate_gracefully();

        verify_decode_and_first_idr(&tail_mp4, "f9_exact_tail_30s");
        let tprobe = Command::new(&ffmpeg).args(["-hide_banner", "-i"]).arg(&tail_mp4).output().unwrap();
        let terr = String::from_utf8_lossy(&tprobe.stderr);
        let tail_dur = crate::library::parse_duration_secs(&terr).unwrap_or(0.0);
        eprintln!(
            "FIX_VERIFY | f9_exact_tail_30s | old_lag={old_lag_ms}ms -> new_lag={new_lag_ms}ms (flush_wait={flush_ms}ms) | dur={tail_dur:.2}s segs={} decode_err=0 first_idr=true",
            picked_paths.len()
        );
        assert!(
            new_lag_ms <= 800,
            "F9 tail lag must be <= 800ms, got {new_lag_ms}ms"
        );
        assert!(
            (29.0..=32.5).contains(&tail_dur),
            "expected ~30s clip duration in 29.0..=32.5s, got {tail_dur:.2}s"
        );
        let _ = std::fs::remove_dir_all(&d_tail);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live manual recording integrity test: Per-App Audio ON + mid-recording F10 screenshot & F9 guard + clean stop + abrupt kill crash resilience"]
    fn live_manual_recording_integrity_with_per_app_f9_f10_verify() {
        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        let ffprobe_candidate = ffmpeg.with_file_name(
            ffmpeg
                .file_name()
                .unwrap()
                .to_string_lossy()
                .replace("ffmpeg", "ffprobe"),
        );
        let ffprobe = if ffprobe_candidate.is_file() {
            ffprobe_candidate
        } else {
            PathBuf::from("ffprobe")
        };

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_manual_integrity_{nonce}"));
        let buf_dir = dir.join("buf");
        let shots_dir = dir.join("screenshots");
        std::fs::create_dir_all(&buf_dir).unwrap();
        std::fs::create_dir_all(&shots_dir).unwrap();

        let monitors = monitor::list_monitors();
        assert!(!monitors.is_empty(), "expected at least one monitor");
        let d1 = &monitors[0];
        let d1_phys = crate::native_capture::physical_monitor_size(d1.output_idx)
            .unwrap_or((d1.width, d1.height));

        let settings = AppSettings {
            fps: 60,
            multi_track_audio: true,
            system_audio_enabled: true,
            mic_enabled: true,
            per_app_audio_enabled: true,
            per_app_auto_include_new_apps: true,
            ..AppSettings::default()
        };
        let per_app_state = Arc::new(crate::per_app_audio::PerAppAudioMixerState::new(
            Vec::new(),
            true,
        ));

        // --- PART 1: Clean 9.5s manual recording with Per-App Audio ON + mid-recording F10 & F9 ---
        let part_path = dir.join("manual_clean.part.mp4");
        let final_path = dir.join("manual_clean.mp4");
        let session = spawn_session_target_with_canvas(
            &ffmpeg,
            CaptureBackend::NativeWgc,
            d1.output_idx,
            Some(d1_phys),
            None,
            EncoderKind::Nvenc,
            &settings,
            60,
            &buf_dir,
            false,
            Some(&part_path),
            None,
            None,
            None,
            Some(Arc::clone(&per_app_state)),
        )
        .expect("spawn manual NativeWgc + Per-App Audio session");

        thread::sleep(Duration::from_millis(4500));

        // Simulate mid-recording F10 screenshot (real Win32 GDI BitBlt -> PNG) and F9 guard check.
        let (shot_w, shot_h, shot_path) =
            crate::screenshot::capture_active_monitor_png_for_test(&shots_dir)
                .expect("F10 screenshot during manual recording");
        assert!(shot_w > 0 && shot_h > 0 && shot_path.is_file());
        assert_eq!(
            crate::library::parse_png_dimensions(&shot_path),
            Some((shot_w, shot_h))
        );
        assert!(
            !crate::clipper::should_allow_instant_clip_trigger_ex(false, true, false),
            "F9 must be blocked cleanly during active manual recording"
        );

        thread::sleep(Duration::from_millis(5000));

        let stop_t0 = Instant::now();
        session.terminate_gracefully();
        let stop_ms = stop_t0.elapsed().as_millis();
        let fin_t0 = Instant::now();
        let finalized = finalize_manual_recording_file(Some(&ffmpeg), &part_path, &final_path)
            .expect("finalize manual recording");
        let finalize_ms = fin_t0.elapsed().as_millis();
        assert!(finalized && final_path.is_file() && !part_path.exists());

        // Check faststart atom ordering (moov before mdat).
        let raw_head = std::fs::read(&final_path).unwrap();
        let moov_pos = raw_head.windows(4).position(|w| w == b"moov").expect("moov atom missing!");
        let mdat_pos = raw_head.windows(4).position(|w| w == b"mdat").expect("mdat atom missing!");
        assert!(moov_pos < mdat_pos, "moov ({moov_pos}) must precede mdat ({mdat_pos})");

        // Probe streams, durations, audio titles, and A/V drift.
        let probe = Command::new(&ffprobe)
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type,codec_name,duration:stream_tags=title",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(&final_path)
            .output()
            .expect("ffprobe final manual mp4");
        assert!(probe.status.success());
        let probe_text = String::from_utf8_lossy(&probe.stdout);
        let mut vid_dur = 0.0f64;
        let mut aud_durs = Vec::new();
        let mut cur_type = String::new();
        for line in probe_text.lines() {
            if let Some(t) = line.strip_prefix("codec_type=") {
                cur_type = t.trim().to_string();
            } else if let Some(d) = line.strip_prefix("duration=") {
                if let Ok(v) = d.trim().parse::<f64>() {
                    if cur_type == "video" {
                        vid_dur = v;
                    } else if cur_type == "audio" {
                        aud_durs.push(v);
                    }
                }
            }
        }
        let max_drift_ms = aud_durs
            .iter()
            .map(|&a| ((vid_dur - a).abs() * 1000.0).round() as u64)
            .max()
            .unwrap_or(0);

        // Full decode error check.
        let dec = Command::new(&ffmpeg)
            .args(["-hide_banner", "-v", "error", "-i"])
            .arg(&final_path)
            .args(["-fps_mode", "passthrough", "-f", "null", "-"])
            .output()
            .expect("full decode check");
        let dec_stderr = String::from_utf8_lossy(&dec.stderr);
        let dec_err: Vec<&str> = dec_stderr
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.contains("non monotonically increasing dts to muxer"))
            .collect();

        // Mid-file seek test.
        let seek_dec = Command::new(&ffmpeg)
            .args(["-hide_banner", "-v", "error", "-ss", "4.0", "-i"])
            .arg(&final_path)
            .args(["-t", "2.0", "-fps_mode", "passthrough", "-f", "null", "-"])
            .output()
            .expect("seek decode check");
        let seek_stderr = String::from_utf8_lossy(&seek_dec.stderr);
        let seek_err: Vec<&str> = seek_stderr
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.contains("non monotonically increasing dts to muxer"))
            .collect();

        println!(
            "MANUAL_INTEGRITY | stop={stop_ms}ms finalize={finalize_ms}ms vid={vid_dur:.2}s aud={aud_durs:.2?} tracks={} drift={max_drift_ms}ms decode_err={} seek_err={} shot={}x{} faststart=true",
            aud_durs.len(),
            dec_err.len(),
            seek_err.len(),
            shot_w,
            shot_h
        );

        assert!(vid_dur >= 7.5, "manual duration must be >= 7.5s, got {vid_dur:.2}s");
        assert!(!aud_durs.is_empty(), "expected at least 1 audio track (3 when mic present)");
        assert!(max_drift_ms < 80, "A/V drift too high: {max_drift_ms}ms");
        assert!(dec.status.success() && dec_err.is_empty(), "decode_err: {dec_err:?}");
        assert!(seek_dec.status.success() && seek_err.is_empty(), "seek_err: {seek_err:?}");

        // --- PART 2: Abrupt crash / sudden kill resilience (fragmented MP4 must remain playable > 0s) ---
        let crash_part = dir.join("manual_crash.part.mp4");
        let crash_final = dir.join("manual_crash.mp4");
        let mut crash_session = spawn_session_target_with_canvas(
            &ffmpeg,
            CaptureBackend::NativeWgc,
            d1.output_idx,
            Some(d1_phys),
            None,
            EncoderKind::Nvenc,
            &settings,
            60,
            &buf_dir,
            false,
            Some(&crash_part),
            None,
            None,
            None,
            Some(Arc::clone(&per_app_state)),
        )
        .expect("spawn crash-test manual session");

        thread::sleep(Duration::from_millis(4200));

        // Simulate abrupt power loss / process crash by hard-killing FFmpeg WITHOUT sending `q`!
        let _ = crash_session.child.kill();
        let _ = crash_session.child.wait();
        crash_session.terminate_gracefully();

        assert!(
            crash_part.is_file() && std::fs::metadata(&crash_part).unwrap().len() > 0,
            "crashed fragmented mp4 must exist on disk"
        );
        let crash_probe = Command::new(&ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
            ])
            .arg(&crash_part)
            .output()
            .expect("ffprobe crashed fragmented mp4");
        let crash_raw_dur: f64 = String::from_utf8_lossy(&crash_probe.stdout)
            .trim()
            .parse()
            .unwrap_or(0.0);
        let safe_check_secs = format!("{:.2}", (crash_raw_dur - 1.5).max(1.0));
        let crash_dec = Command::new(&ffmpeg)
            .args(["-hide_banner", "-v", "error", "-i"])
            .arg(&crash_part)
            .args(["-t", &safe_check_secs, "-fps_mode", "passthrough", "-f", "null", "-"])
            .output()
            .expect("decode completed fragments of crashed fragmented mp4");
        let crash_dec_stderr = String::from_utf8_lossy(&crash_dec.stderr);
        let crash_dec_err: Vec<&str> = crash_dec_stderr
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.contains("non monotonically increasing dts to muxer"))
            .collect();

        // Also confirm finalize_manual_recording_file cleanly rescues crashed fragmented MP4 too.
        let crash_fin_ok =
            finalize_manual_recording_file(Some(&ffmpeg), &crash_part, &crash_final).unwrap();
        assert!(crash_fin_ok && crash_final.is_file());
        let rescued_probe = Command::new(&ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
            ])
            .arg(&crash_final)
            .output()
            .expect("ffprobe rescued mp4");
        let rescued_dur: f64 = String::from_utf8_lossy(&rescued_probe.stdout)
            .trim()
            .parse()
            .unwrap_or(0.0);
        let rescued_dec = Command::new(&ffmpeg)
            .args(["-hide_banner", "-v", "error", "-i"])
            .arg(&crash_final)
            .args(["-t", &safe_check_secs, "-fps_mode", "passthrough", "-f", "null", "-"])
            .output()
            .expect("decode rescued mp4");
        let rescued_dec_stderr = String::from_utf8_lossy(&rescued_dec.stderr);
        let rescued_dec_err: Vec<&str> = rescued_dec_stderr
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.contains("non monotonically increasing dts to muxer"))
            .collect();

        println!(
            "MANUAL_CRASH_RESILIENCE | raw_frag_dur={crash_raw_dur:.2}s rescued_dur={rescued_dur:.2}s verified_head={safe_check_secs}s raw_decode_err={} rescued_decode_err={}",
            crash_dec_err.len(),
            rescued_dec_err.len()
        );
        assert!(
            crash_raw_dur >= 1.5,
            "hard-killed fragmented MP4 must still have playable duration >= 1.5s, got {crash_raw_dur:.2}s"
        );
        assert!(
            crash_dec.status.success() && crash_dec_err.is_empty(),
            "crashed fragmented MP4 decode error in completed fragments: {crash_dec_err:?}"
        );
        assert!(
            rescued_dur >= 1.5,
            "rescued MP4 must have duration >= 1.5s, got {rescued_dur:.2}s"
        );
        assert!(
            rescued_dec.status.success() && rescued_dec_err.is_empty(),
            "rescued MP4 decode error in completed fragments: {rescued_dec_err:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
