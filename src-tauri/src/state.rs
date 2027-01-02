use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::audio::AudioAvailability;
use crate::encoder::{EncoderKind, EncoderReport};
use crate::error::AppError;
use crate::ffmpeg::{self, FfmpegStatus};
use crate::i18n;
use crate::recorder::{self, AudioMode, CaptureBackend, RecorderSnapshot};
use crate::settings::{self, AppSettings, SettingsPatch, SEGMENT_DURATION_SECS};

pub const APP_STATE_CHANGED_EVENT: &str = "app-state-changed";
pub const WINDOW_HIDDEN_TO_TRAY_EVENT: &str = "window-hidden-to-tray";
pub const CURRENT_PHASE: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingStatus {
    Starting,
    Active,
    Paused,
    Error,
}

impl RecordingStatus {
    pub fn tray_menu_label(self, lang: &str) -> &'static str {
        let s = i18n::strings(lang);
        match self {
            Self::Active | Self::Starting => s.pause_recording,
            Self::Paused | Self::Error => s.resume_recording,
        }
    }

    pub fn tooltip(self, lang: &str) -> &'static str {
        let s = i18n::strings(lang);
        match self {
            Self::Starting => s.tooltip_starting,
            Self::Active => s.tooltip_active,
            Self::Paused => s.tooltip_paused,
            Self::Error => s.tooltip_error,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    pub recording_status: RecordingStatus,
    pub settings: AppSettings,
    pub settings_file: String,
    pub hotkey_registered: bool,
    pub screenshot_hotkey_registered: bool,
    pub manual_record_hotkey_registered: bool,
    pub bookmark_hotkey_registered: bool,
    pub privacy_paused: bool,
    pub privacy_paused_app: Option<String>,
    pub manual_recording: bool,
    pub manual_recording_started_at_secs: Option<u64>,
    pub manual_recording_markers_count: usize,
    pub manual_recording_output_idx: Option<u32>,
    pub is_saving_clip: bool,
    pub efficiency_mode_active: bool,
    pub clips_dir_exists: bool,
    pub ffmpeg_status: FfmpegStatus,
    pub encoder_report: EncoderReport,
    pub recorder: RecorderSnapshot,
    pub app_version: String,
    pub platform: String,
    pub phase: u8,
    pub tray_active: bool,
    pub started_at_unix_secs: u64,
}

struct RecorderRuntimeState {
    capture_backend: Option<CaptureBackend>,
    active_output_idx: u32,
    active_capture_fps: u32,
    monitor_notice: Option<String>,
    audio_mode: AudioMode,
    segment_count: usize,
    completed_segment_count: usize,
    buffer_bytes: u64,
    is_ffmpeg_running: bool,
    ffmpeg_pid: Option<u32>,
    last_error: Option<String>,
    is_reconnecting: bool,
    reconnecting_hint: Option<String>,
    recovery_count: u32,
    audio_availability: AudioAvailability,
    privacy_paused_app: Option<String>,
    manual_recording: bool,
    manual_recording_started_at_secs: Option<u64>,
    manual_recording_markers_count: usize,
    manual_recording_output_idx: Option<u32>,
}

impl Default for RecorderRuntimeState {
    fn default() -> Self {
        Self {
            capture_backend: None,
            active_output_idx: 0,
            active_capture_fps: 0,
            monitor_notice: None,
            audio_mode: AudioMode::Preparing,
            segment_count: 0,
            completed_segment_count: 0,
            buffer_bytes: 0,
            is_ffmpeg_running: false,
            ffmpeg_pid: None,
            last_error: None,
            is_reconnecting: false,
            reconnecting_hint: None,
            recovery_count: 0,
            audio_availability: AudioAvailability::default(),
            privacy_paused_app: None,
            manual_recording: false,
            manual_recording_started_at_secs: None,
            manual_recording_markers_count: 0,
            manual_recording_output_idx: None,
        }
    }
}

struct InnerState {
    recording_status: RecordingStatus,
    settings: AppSettings,
    settings_file: PathBuf,
    ffmpeg_status: FfmpegStatus,
    encoder_report: EncoderReport,
    recorder: RecorderRuntimeState,
}

pub struct AppState {
    inner: Mutex<InnerState>,
    is_quitting: AtomicBool,
    tray_active: AtomicBool,
    hotkey_registered: AtomicBool,
    screenshot_hotkey_registered: AtomicBool,
    manual_record_hotkey_registered: AtomicBool,
    bookmark_hotkey_registered: AtomicBool,
    privacy_paused: AtomicBool,
    privacy_buffer_paused: AtomicBool,
    efficiency_mode_active: AtomicBool,
    pub is_saving_clip: AtomicBool,
    started_at_unix_secs: u64,
}

impl AppState {
    pub fn initialize(settings_file: PathBuf, initial_settings: AppSettings) -> Self {
        let started_at_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let ffmpeg_status = ffmpeg::verify_ffmpeg();

        Self {
            inner: Mutex::new(InnerState {
                recording_status: RecordingStatus::Paused,
                settings: initial_settings,
                settings_file,
                ffmpeg_status,
                encoder_report: EncoderReport::default(),
                recorder: RecorderRuntimeState::default(),
            }),
            is_quitting: AtomicBool::new(false),
            tray_active: AtomicBool::new(false),
            hotkey_registered: AtomicBool::new(false),
            screenshot_hotkey_registered: AtomicBool::new(false),
            manual_record_hotkey_registered: AtomicBool::new(false),
            bookmark_hotkey_registered: AtomicBool::new(false),
            privacy_paused: AtomicBool::new(false),
            privacy_buffer_paused: AtomicBool::new(false),
            efficiency_mode_active: AtomicBool::new(false),
            is_saving_clip: AtomicBool::new(false),
            started_at_unix_secs,
        }
    }

    pub fn mark_quitting(&self) {
        self.is_quitting.store(true, Ordering::SeqCst);
    }

    pub fn is_quitting(&self) -> bool {
        self.is_quitting.load(Ordering::SeqCst)
    }

    pub fn set_tray_active(&self, active: bool) {
        self.tray_active.store(active, Ordering::SeqCst);
    }

    pub fn set_hotkey_registered(&self, registered: bool) {
        self.hotkey_registered.store(registered, Ordering::SeqCst);
    }

    pub fn set_screenshot_hotkey_registered(&self, registered: bool) {
        self.screenshot_hotkey_registered
            .store(registered, Ordering::SeqCst);
    }

    pub fn set_manual_record_hotkey_registered(&self, registered: bool) {
        self.manual_record_hotkey_registered
            .store(registered, Ordering::SeqCst);
    }

    pub fn set_bookmark_hotkey_registered(&self, registered: bool) {
        self.bookmark_hotkey_registered
            .store(registered, Ordering::SeqCst);
    }

    pub fn is_privacy_paused(&self) -> bool {
        self.privacy_paused.load(Ordering::SeqCst)
    }

    /// True ONLY when Buffer Recording was explicitly stopped by Privacy Pause (`"pause"` mode).
    /// Window masking (`"mask"` mode) sets the UI badge via `set_privacy_mask_badge` while keeping
    /// this `false` so buffer restarts/watchdog/manual-stop never mistake a mask badge for a pause.
    pub fn is_privacy_buffer_paused(&self) -> bool {
        self.privacy_buffer_paused.load(Ordering::SeqCst)
    }

    pub fn set_privacy_paused(&self, paused: bool, app_name: Option<String>) {
        self.privacy_paused.store(paused, Ordering::SeqCst);
        self.privacy_buffer_paused.store(paused, Ordering::SeqCst);
        if let Ok(mut guard) = self.inner.lock() {
            guard.recorder.privacy_paused_app = app_name;
        }
    }

    pub fn set_privacy_mask_badge(&self, active: bool, app_name: Option<String>) {
        self.privacy_paused.store(active, Ordering::SeqCst);
        self.privacy_buffer_paused.store(false, Ordering::SeqCst);
        if let Ok(mut guard) = self.inner.lock() {
            guard.recorder.privacy_paused_app = app_name;
        }
    }

    pub fn set_manual_recording_state(
        &self,
        active: bool,
        started_at_secs: Option<u64>,
        markers_count: usize,
        output_idx: Option<u32>,
    ) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.recorder.manual_recording = active;
            guard.recorder.manual_recording_started_at_secs = started_at_secs;
            guard.recorder.manual_recording_markers_count = markers_count;
            guard.recorder.manual_recording_output_idx = output_idx;
        }
    }

    pub fn set_manual_recording_markers_count(&self, markers_count: usize) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.recorder.manual_recording_markers_count = markers_count;
        }
    }

    pub fn set_efficiency_mode(&self, active: bool) {
        self.efficiency_mode_active.store(active, Ordering::SeqCst);
    }

    pub fn active_output_idx(&self) -> u32 {
        self.inner
            .lock()
            .map(|guard| guard.recorder.active_output_idx)
            .unwrap_or(0)
    }

    pub fn set_active_output_idx(&self, output_idx: u32) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.recorder.active_output_idx = output_idx;
            if guard.recorder.manual_recording {
                guard.recorder.manual_recording_output_idx = Some(output_idx);
            }
        }
    }

    pub fn active_capture_fps(&self) -> u32 {
        self.inner
            .lock()
            .map(|guard| guard.recorder.active_capture_fps)
            .unwrap_or(0)
    }

    pub fn set_active_capture_fps(&self, fps: u32) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.recorder.active_capture_fps = fps;
        }
    }

    pub fn set_monitor_notice(&self, notice: Option<String>) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.recorder.monitor_notice = notice;
        }
    }

    pub fn set_reconnecting(
        &self,
        is_reconnecting: bool,
        recovery_count: u32,
        reconnecting_hint: Option<String>,
    ) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.recorder.is_reconnecting = is_reconnecting;
            guard.recorder.recovery_count = recovery_count;
            guard.recorder.reconnecting_hint = reconnecting_hint;
        }
    }

    pub fn should_minimize_to_tray(&self) -> bool {
        self.inner
            .lock()
            .map(|guard| guard.settings.minimize_to_tray)
            .unwrap_or(true)
    }

    pub fn current_status(&self) -> RecordingStatus {
        self.inner
            .lock()
            .map(|guard| guard.recording_status)
            .unwrap_or(RecordingStatus::Paused)
    }

    pub fn current_settings(&self) -> AppSettings {
        self.inner
            .lock()
            .map(|guard| guard.settings.clone())
            .unwrap_or_default()
    }

    pub fn ffmpeg_binary_path(&self) -> Option<PathBuf> {
        self.inner
            .lock()
            .ok()
            .and_then(|guard| guard.ffmpeg_status.binary_path())
    }

    pub fn set_ffmpeg_status(&self, status: FfmpegStatus) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.ffmpeg_status = status;
        }
    }

    pub fn set_encoder_report(&self, report: EncoderReport) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.encoder_report = report;
        }
    }

    pub fn set_audio_availability(&self, availability: AudioAvailability) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.recorder.audio_availability = availability;
        }
    }

    pub fn set_recording_status(
        &self,
        status: RecordingStatus,
    ) -> Result<(RecordingStatus, AppSettings), AppError> {
        let mut guard = self.inner.lock().map_err(|_| AppError::StatePoisoned)?;
        guard.recording_status = status;
        Ok((guard.recording_status, guard.settings.clone()))
    }

    pub fn capture_launch_params(&self) -> Result<(PathBuf, EncoderKind, AppSettings), String> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| "Failed to lock application state.".to_string())?;
        let ffmpeg_path = guard
            .ffmpeg_status
            .binary_path()
            .ok_or_else(|| "Bundled FFmpeg sidecar not found.".to_string())?;
        let encoder_kind = guard
            .encoder_report
            .active_kind()
            .ok_or_else(|| "No usable H.264 encoder found.".to_string())?;
        Ok((ffmpeg_path, encoder_kind, guard.settings.clone()))
    }

    pub fn update_buffer_usage(&self, segment_count: usize, completed_count: usize, buffer_bytes: u64) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.recorder.segment_count = segment_count;
            guard.recorder.completed_segment_count = completed_count;
            guard.recorder.buffer_bytes = buffer_bytes;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_recorder_metrics(
        &self,
        segment_count: usize,
        completed_count: usize,
        buffer_bytes: u64,
        capture_backend: Option<CaptureBackend>,
        active_output_idx: Option<u32>,
        audio_mode: Option<AudioMode>,
        is_ffmpeg_running: bool,
        ffmpeg_pid: Option<u32>,
        last_error: Option<String>,
    ) -> Result<(), AppError> {
        let mut guard = self.inner.lock().map_err(|_| AppError::StatePoisoned)?;
        guard.recorder.segment_count = segment_count;
        guard.recorder.completed_segment_count = completed_count;
        guard.recorder.buffer_bytes = buffer_bytes;
        if let Some(backend) = capture_backend {
            guard.recorder.capture_backend = Some(backend);
        }
        if let Some(idx) = active_output_idx {
            guard.recorder.active_output_idx = idx;
        }
        if let Some(mode) = audio_mode {
            guard.recorder.audio_mode = mode;
        }
        guard.recorder.is_ffmpeg_running = is_ffmpeg_running;
        guard.recorder.ffmpeg_pid = ffmpeg_pid;
        guard.recorder.last_error = last_error;
        Ok(())
    }

    pub fn apply_settings_patch(
        &self,
        patch: SettingsPatch,
        fallback_clips_dir: &std::path::Path,
    ) -> Result<(RecordingStatus, AppSettings), AppError> {
        let mut guard = self.inner.lock().map_err(|_| AppError::StatePoisoned)?;
        let mut next = guard.settings.clone();

        if let Some(language) = patch.language {
            next.language = language;
        }
        if let Some(value) = patch.minimize_to_tray {
            next.minimize_to_tray = value;
        }
        if let Some(value) = patch.show_tray_status_badge {
            next.show_tray_status_badge = value;
        }
        if let Some(secs) = patch.clip_duration_secs {
            next.clip_duration_secs = secs;
        }
        if let Some(fps) = patch.fps {
            next.fps = fps;
        }
        if let Some(hotkey) = patch.hotkey {
            next.hotkey = hotkey;
        }
        if let Some(screenshot_hotkey) = patch.screenshot_hotkey {
            next.screenshot_hotkey = screenshot_hotkey;
        }
        if let Some(manual_hotkey) = patch.manual_record_hotkey {
            next.manual_record_hotkey = manual_hotkey;
        }
        if let Some(bm_hotkey) = patch.bookmark_hotkey {
            next.bookmark_hotkey = bm_hotkey;
        }
        if let Some(blacklist) = patch.privacy_blacklist {
            next.privacy_blacklist = blacklist;
        }
        if let Some(privacy_mode) = patch.privacy_blacklist_mode {
            next.privacy_blacklist_mode = privacy_mode;
        }
        if let Some(copy_cb) = patch.copy_screenshot_to_clipboard {
            next.copy_screenshot_to_clipboard = copy_cb;
        }
        if let Some(value) = patch.mic_enabled {
            next.mic_enabled = value;
        }
        if let Some(value) = patch.system_audio_enabled {
            next.system_audio_enabled = value;
        }
        if let Some(value) = patch.multi_track_audio {
            next.multi_track_audio = value;
        }
        if let Some(value) = patch.per_app_audio_enabled {
            next.per_app_audio_enabled = value;
        }
        if let Some(rules) = patch.per_app_audio_rules {
            next.per_app_audio_rules = rules;
        }
        if let Some(value) = patch.per_app_auto_include_new_apps {
            next.per_app_auto_include_new_apps = value;
        }
        if let Some(vol) = patch.system_audio_volume_pct {
            next.system_audio_volume_pct = vol;
        }
        if let Some(vol) = patch.mic_volume_pct {
            next.mic_volume_pct = vol;
        }
        if let Some(boost) = patch.mic_boost_enabled {
            next.mic_boost_enabled = boost;
        }
        if let Some(dev_id) = patch.mic_device_id {
            next.mic_device_id = dev_id;
        }
        if let Some(profile) = patch.quality_profile {
            next.quality_profile = profile;
        }
        if let Some(codec) = patch.video_codec {
            next.video_codec = codec;
        }
        if let Some(limit) = patch.max_storage_gb {
            next.max_storage_gb = limit;
        }
        if let Some(include_shots) = patch.storage_limit_include_screenshots {
            next.storage_limit_include_screenshots = include_shots;
        }
        if let Some(clips_dir) = patch.clips_dir {
            next.clips_dir = clips_dir;
        }
        if let Some(sound) = patch.sound_enabled {
            next.sound_enabled = sound;
        }
        if let Some(vol) = patch.sound_volume_pct {
            next.sound_volume_pct = vol;
        }
        if let Some(path) = patch.custom_sound_path {
            next.custom_sound_path = path;
        }
        if let Some(overlay) = patch.overlay_enabled {
            next.overlay_enabled = overlay;
        }
        if let Some(corner) = patch.overlay_corner {
            next.overlay_corner = corner;
        }
        if let Some(scale_pct) = patch.overlay_scale_pct {
            next.overlay_scale_pct = scale_pct;
        }
        if let Some(custom_img) = patch.overlay_custom_image_path {
            next.overlay_custom_image_path = custom_img;
        }
        if let Some(enabled) = patch.input_overlay_enabled {
            next.input_overlay_enabled = enabled;
        }
        if let Some(vis) = patch.input_overlay_visibility {
            next.input_overlay_visibility = vis;
        }
        if let Some(pos) = patch.input_overlay_position {
            next.input_overlay_position = pos;
        }
        if let Some(scale) = patch.input_overlay_scale {
            next.input_overlay_scale = scale;
        }
        if let Some(opacity) = patch.input_overlay_opacity {
            next.input_overlay_opacity = opacity;
        }
        if let Some(autostart) = patch.autostart_enabled {
            next.autostart_enabled = autostart;
        }
        if let Some(mode) = patch.monitor_mode {
            next.monitor_mode = mode;
            guard.recorder.monitor_notice = None;
        }
        if let Some(backup_cfg) = patch.cloud_backup {
            next.cloud_backup = backup_cfg;
        }
        if let Some(check_updates) = patch.check_updates_on_startup {
            next.check_updates_on_startup = check_updates;
        }

        let normalized = settings::normalize_settings(next, fallback_clips_dir);
        settings::save_settings(&guard.settings_file, &normalized).map_err(AppError::Settings)?;
        guard.settings = normalized.clone();
        Ok((guard.recording_status, normalized))
    }

    pub fn snapshot(&self, app: &AppHandle) -> Result<AppSnapshot, AppError> {
        let guard = self.inner.lock().map_err(|_| AppError::StatePoisoned)?;
        let clips_path = PathBuf::from(&guard.settings.clips_dir);
        let clips_dir_exists = clips_path.exists();
        let buffer_dir = recorder::resolve_temp_buffer_dir(app);
        let max_segments = recorder::max_completed_segments_for(guard.settings.clip_duration_secs);

        let lang = &guard.settings.language;
        let recorder_snapshot = RecorderSnapshot {
            capture_backend: guard.recorder.capture_backend,
            capture_backend_label: guard
                .recorder
                .capture_backend
                .map(|b| i18n::format_capture_backend(lang, b, guard.recorder.active_output_idx)),
            active_output_idx: guard.recorder.active_output_idx,
            monitor_notice: guard.recorder.monitor_notice.clone(),
            audio_mode: guard.recorder.audio_mode,
            audio_mode_label: guard.recorder.audio_mode.localized_label(lang).to_string(),
            temp_buffer_dir: buffer_dir.to_string_lossy().into_owned(),
            segment_duration_secs: SEGMENT_DURATION_SECS,
            max_segments,
            segment_count: guard.recorder.segment_count,
            completed_segment_count: guard.recorder.completed_segment_count,
            buffer_bytes: guard.recorder.buffer_bytes,
            is_ffmpeg_running: guard.recorder.is_ffmpeg_running,
            ffmpeg_pid: guard.recorder.ffmpeg_pid,
            last_error: guard.recorder.last_error.clone(),
            is_reconnecting: guard.recorder.is_reconnecting,
            reconnecting_hint: guard.recorder.reconnecting_hint.clone(),
            recovery_count: guard.recorder.recovery_count,
            audio_availability: guard.recorder.audio_availability.clone(),
        };

        Ok(AppSnapshot {
            recording_status: guard.recording_status,
            settings: guard.settings.clone(),
            settings_file: guard.settings_file.to_string_lossy().into_owned(),
            hotkey_registered: self.hotkey_registered.load(Ordering::SeqCst),
            screenshot_hotkey_registered: self.screenshot_hotkey_registered.load(Ordering::SeqCst),
            manual_record_hotkey_registered: self
                .manual_record_hotkey_registered
                .load(Ordering::SeqCst),
            bookmark_hotkey_registered: self.bookmark_hotkey_registered.load(Ordering::SeqCst),
            privacy_paused: self.privacy_paused.load(Ordering::SeqCst),
            privacy_paused_app: guard.recorder.privacy_paused_app.clone(),
            manual_recording: guard.recorder.manual_recording,
            manual_recording_started_at_secs: guard.recorder.manual_recording_started_at_secs,
            manual_recording_markers_count: guard.recorder.manual_recording_markers_count,
            manual_recording_output_idx: guard.recorder.manual_recording_output_idx,
            is_saving_clip: self.is_saving_clip.load(Ordering::SeqCst),
            efficiency_mode_active: self.efficiency_mode_active.load(Ordering::SeqCst),
            clips_dir_exists,
            ffmpeg_status: guard.ffmpeg_status.clone(),
            encoder_report: guard.encoder_report.clone(),
            recorder: recorder_snapshot,
            app_version: app.package_info().version.to_string(),
            platform: format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
            phase: CURRENT_PHASE,
            tray_active: self.tray_active.load(Ordering::SeqCst),
            started_at_unix_secs: self.started_at_unix_secs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_status_updates_localized_tray_labels() {
        assert_eq!(RecordingStatus::Active.tray_menu_label("en"), "Pause Recording");
        assert_eq!(RecordingStatus::Paused.tray_menu_label("en"), "Resume Recording");
        assert_eq!(RecordingStatus::Active.tray_menu_label("tr"), "Kaydı Duraklat");
        assert_eq!(RecordingStatus::Starting.tray_menu_label("tr"), "Kaydı Duraklat");
        assert_eq!(RecordingStatus::Paused.tray_menu_label("tr"), "Kayda Devam Et");
        assert_eq!(RecordingStatus::Error.tray_menu_label("tr"), "Kayda Devam Et");
    }

    #[test]
    fn app_state_persists_settings_patch_and_detects_restart_flag() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_state_test_{nonce}"));
        let settings_file = dir.join("settings.json");
        let fallback = dir.join("Clips");

        let state = AppState::initialize(
            settings_file.clone(),
            settings::load_settings(&settings_file, &fallback),
        );
        assert!(state.should_minimize_to_tray());

        let tray_only = SettingsPatch {
            minimize_to_tray: Some(false),
            ..Default::default()
        };
        assert!(!tray_only.requires_recorder_restart());

        let capture_change = SettingsPatch {
            clip_duration_secs: Some(61),
            fps: Some(60),
            mic_enabled: Some(false),
            ..Default::default()
        };
        assert!(capture_change.requires_recorder_restart());
        assert!(capture_change.requires_buffer_reset());

        let monitor_only = SettingsPatch {
            monitor_mode: Some(crate::monitor::MonitorMode::AutoFocus),
            ..Default::default()
        };
        assert!(monitor_only.requires_recorder_restart());
        assert!(!monitor_only.requires_buffer_reset());

        let (_status, updated) = state.apply_settings_patch(capture_change, &fallback).unwrap();
        assert_eq!(updated.clip_duration_secs, 61);
        assert_eq!(updated.fps, 60);
        assert!(!updated.mic_enabled);
        assert!(settings_file.exists());

        // Mask badge must NOT flip `is_privacy_buffer_paused()` (which previously blocked manual-stop resume).
        state.set_privacy_mask_badge(true, Some("Notepad.exe".to_string()));
        assert!(state.is_privacy_paused());
        assert!(!state.is_privacy_buffer_paused());

        // True Privacy Pause mode flips BOTH flags; switching back to mask badge clears buffer pause.
        state.set_privacy_paused(true, Some("chrome.exe".to_string()));
        assert!(state.is_privacy_paused());
        assert!(state.is_privacy_buffer_paused());
        state.set_privacy_mask_badge(false, None);
        assert!(!state.is_privacy_paused());
        assert!(!state.is_privacy_buffer_paused());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
