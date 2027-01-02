use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::i18n;
use crate::monitor::MonitorMode;

pub const SETTINGS_FILE_NAME: &str = "settings.json";
pub const DEFAULT_HOTKEY: &str = "Ctrl+Shift+F10";
pub const DEFAULT_SCREENSHOT_HOTKEY: &str = "Ctrl+Shift+F11";
pub const DEFAULT_CLIP_DURATION_SECS: u32 = 30;
pub const SEGMENT_DURATION_SECS: u32 = 1;
pub const OVERLAY_SCALE_MIN_PCT: u32 = 60;
pub const OVERLAY_SCALE_MAX_PCT: u32 = 180;
pub const OVERLAY_SCALE_DEFAULT_PCT: u32 = 100;
pub const OVERLAY_ICONS_DIR_NAME: &str = "overlay_icons";
pub const INPUT_OVERLAY_SCALE_MIN_PCT: u32 = 60;
pub const INPUT_OVERLAY_SCALE_MAX_PCT: u32 = 150;
pub const INPUT_OVERLAY_SCALE_DEFAULT_PCT: u32 = 100;
pub const INPUT_OVERLAY_OPACITY_MIN_PCT: u32 = 40;
pub const INPUT_OVERLAY_OPACITY_MAX_PCT: u32 = 100;
pub const INPUT_OVERLAY_OPACITY_DEFAULT_PCT: u32 = 85;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InputOverlayPosition {
    #[serde(rename = "top-left")]
    TopLeft,
    #[serde(rename = "top-right")]
    TopRight,
    #[default]
    #[serde(rename = "bottom-left")]
    BottomLeft,
    #[serde(rename = "bottom-right")]
    BottomRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PrivacyBlacklistMode {
    #[default]
    #[serde(rename = "mask")]
    Mask,
    #[serde(rename = "pause")]
    Pause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InputOverlayVisibility {
    #[default]
    #[serde(rename = "clip-only")]
    ClipOnly,
    #[serde(rename = "screen-and-clip")]
    ScreenAndClip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OverlayCorner {
    #[default]
    #[serde(rename = "top-right")]
    TopRight,
    #[serde(rename = "top-left")]
    TopLeft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppAudioRule {
    pub exe: String,
    #[serde(default = "default_app_audio_volume")]
    pub volume: u32,
    #[serde(default)]
    pub muted: bool,
}

fn default_app_audio_volume() -> u32 {
    100
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    #[default]
    H264,
    Hevc,
    Av1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum QualityProfile {
    Balanced,
    #[default]
    High,
    Ultra,
}

impl QualityProfile {
    pub fn audio_bitrate(self) -> &'static str {
        match self {
            Self::Ultra => "256k",
            Self::Balanced | Self::High => "192k",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BackupMode {
    #[default]
    FavoritesOnly,
    AllNew,
    ManualOnly,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CloudBackupSettings {
    pub enabled: bool,
    pub target_dir: String,
    pub provider_hint: String,
    pub mode: BackupMode,
    #[serde(default = "default_true")]
    pub include_clips: bool,
    pub include_recordings: bool,
    #[serde(default = "default_true")]
    pub include_screenshots: bool,
    #[serde(default = "default_true")]
    pub include_gifs: bool,
}

impl Default for CloudBackupSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            target_dir: String::new(),
            provider_hint: String::new(),
            mode: BackupMode::FavoritesOnly,
            include_clips: true,
            include_recordings: false,
            include_screenshots: true,
            include_gifs: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    /// UI / tray / overlay language code (default `"en"`, validated against 22 supported locales).
    pub language: String,
    /// Target clip length in seconds (e.g., 15, 30, 60).
    pub clip_duration_secs: u32,
    /// Capture frame rate (30 or 60 FPS).
    pub fps: u32,
    /// Global shortcut string (default: "Ctrl+Shift+F10").
    pub hotkey: String,
    /// Global shortcut string for active-monitor PNG screenshots (default: "Ctrl+Shift+F11").
    pub screenshot_hotkey: String,
    /// Optional global shortcut for manual full-session recording (default: "" = unassigned).
    pub manual_record_hotkey: String,
    /// Optional global shortcut to drop a bookmark marker during manual recording (default: "").
    pub bookmark_hotkey: String,
    /// Process executable names that automatically trigger Privacy Mask / Pause.
    pub privacy_blacklist: Vec<String>,
    /// `"mask"` blacks out exposed windows in NativeWgc (keeps buffer running); `"pause"` stops buffer.
    pub privacy_blacklist_mode: PrivacyBlacklistMode,
    /// Automatically copies newly taken screenshots to the Windows clipboard (`CF_DIB`).
    pub copy_screenshot_to_clipboard: bool,
    pub mic_enabled: bool,
    pub system_audio_enabled: bool,
    /// Records 3 separate AAC tracks when both System and Mic are active (`Mix`, `System`, `Microphone`).
    pub multi_track_audio: bool,
    /// Isolated per-app WASAPI Process Loopback mixer (default false = standard system loopback).
    pub per_app_audio_enabled: bool,
    /// Per-application volume (`0..=200`) and mute rules for the Per-App Audio Mixer.
    pub per_app_audio_rules: Vec<AppAudioRule>,
    /// Auto-capture newly launched audio sessions not listed in `per_app_audio_rules` (default true).
    pub per_app_auto_include_new_apps: bool,
    /// Per-channel volume gain in percent (system: 0..=200, mic: 0..=400, default 100 = zero filter overhead).
    pub system_audio_volume_pct: u32,
    pub mic_volume_pct: u32,
    /// Optional microphone auto-leveling & highpass + limiter boost (default false).
    pub mic_boost_enabled: bool,
    /// Optional specific WASAPI capture device ID; empty string uses system default.
    pub mic_device_id: String,
    /// Quality profile (Balanced / High / Ultra, default High).
    pub quality_profile: QualityProfile,
    /// Video codec for NativeWgc/FFmpeg capture (`"h264"` default, optional `"hevc"` / `"av1"`).
    pub video_codec: VideoCodec,
    /// Auto storage cap in GB (0 = disabled; 10, 25, 50).
    pub max_storage_gb: u32,
    /// When true, `Auto Storage Limit` also includes screenshots and GIFs in its size budget.
    pub storage_limit_include_screenshots: bool,
    /// Absolute path where saved `.mp4` clips are stored.
    pub clips_dir: String,
    pub minimize_to_tray: bool,
    pub show_tray_status_badge: bool,
    pub sound_enabled: bool,
    /// Clip confirmation sound gain (0..=200%, default 100%).
    pub sound_volume_pct: u32,
    /// Optional custom `.wav` file path; empty means built-in 2-note chime.
    pub custom_sound_path: String,
    /// Ultra-light Win32 layered corner badge (`WDA_EXCLUDEFROMCAPTURE`).
    pub overlay_enabled: bool,
    pub overlay_corner: OverlayCorner,
    /// Overlay scale percentage (60..=180, default 100).
    pub overlay_scale_pct: u32,
    /// Optional custom image path copied into `overlay_icons/`; empty uses default Clipper logo.
    pub overlay_custom_image_path: String,
    /// Optional zero-hook keyboard & mouse HUD (`GetAsyncKeyState`, Clip Only via D3D11 or Screen & Clip).
    pub input_overlay_enabled: bool,
    pub input_overlay_visibility: InputOverlayVisibility,
    pub input_overlay_position: InputOverlayPosition,
    /// Input overlay scale percentage (60..=150, default 100).
    pub input_overlay_scale: u32,
    /// Input overlay opacity percentage (40..=100, default 85).
    pub input_overlay_opacity: u32,
    pub autostart_enabled: bool,
    pub monitor_mode: MonitorMode,
    /// Zero-login local folder cloud backup (default off, backward compatible).
    pub cloud_backup: CloudBackupSettings,
    /// Opt-in startup update check against the public GitHub Releases API (default off).
    #[serde(default)]
    pub check_updates_on_startup: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: i18n::DEFAULT_LANGUAGE.to_string(),
            clip_duration_secs: DEFAULT_CLIP_DURATION_SECS,
            fps: 30,
            hotkey: DEFAULT_HOTKEY.to_string(),
            screenshot_hotkey: DEFAULT_SCREENSHOT_HOTKEY.to_string(),
            manual_record_hotkey: String::new(),
            bookmark_hotkey: String::new(),
            privacy_blacklist: Vec::new(),
            privacy_blacklist_mode: PrivacyBlacklistMode::default(),
            copy_screenshot_to_clipboard: true,
            mic_enabled: true,
            system_audio_enabled: true,
            multi_track_audio: true,
            per_app_audio_enabled: false,
            per_app_audio_rules: Vec::new(),
            per_app_auto_include_new_apps: true,
            system_audio_volume_pct: 100,
            mic_volume_pct: 100,
            mic_boost_enabled: false,
            mic_device_id: String::new(),
            quality_profile: QualityProfile::default(),
            video_codec: VideoCodec::default(),
            max_storage_gb: 0,
            storage_limit_include_screenshots: false,
            clips_dir: String::new(),
            minimize_to_tray: true,
            show_tray_status_badge: true,
            sound_enabled: true,
            sound_volume_pct: 100,
            custom_sound_path: String::new(),
            overlay_enabled: true,
            overlay_corner: OverlayCorner::default(),
            overlay_scale_pct: OVERLAY_SCALE_DEFAULT_PCT,
            overlay_custom_image_path: String::new(),
            input_overlay_enabled: false,
            input_overlay_visibility: InputOverlayVisibility::default(),
            input_overlay_position: InputOverlayPosition::default(),
            input_overlay_scale: INPUT_OVERLAY_SCALE_DEFAULT_PCT,
            input_overlay_opacity: INPUT_OVERLAY_OPACITY_DEFAULT_PCT,
            autostart_enabled: false,
            monitor_mode: MonitorMode::default(),
            cloud_backup: CloudBackupSettings::default(),
            check_updates_on_startup: false,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPatch {
    pub language: Option<String>,
    pub clip_duration_secs: Option<u32>,
    pub fps: Option<u32>,
    pub hotkey: Option<String>,
    pub screenshot_hotkey: Option<String>,
    pub manual_record_hotkey: Option<String>,
    pub bookmark_hotkey: Option<String>,
    pub privacy_blacklist: Option<Vec<String>>,
    pub privacy_blacklist_mode: Option<PrivacyBlacklistMode>,
    pub copy_screenshot_to_clipboard: Option<bool>,
    pub mic_enabled: Option<bool>,
    pub system_audio_enabled: Option<bool>,
    pub multi_track_audio: Option<bool>,
    pub per_app_audio_enabled: Option<bool>,
    pub per_app_audio_rules: Option<Vec<AppAudioRule>>,
    pub per_app_auto_include_new_apps: Option<bool>,
    pub system_audio_volume_pct: Option<u32>,
    pub mic_volume_pct: Option<u32>,
    pub mic_boost_enabled: Option<bool>,
    pub mic_device_id: Option<String>,
    pub quality_profile: Option<QualityProfile>,
    pub video_codec: Option<VideoCodec>,
    pub max_storage_gb: Option<u32>,
    pub storage_limit_include_screenshots: Option<bool>,
    pub clips_dir: Option<String>,
    pub minimize_to_tray: Option<bool>,
    pub show_tray_status_badge: Option<bool>,
    pub sound_enabled: Option<bool>,
    pub sound_volume_pct: Option<u32>,
    pub custom_sound_path: Option<String>,
    pub overlay_enabled: Option<bool>,
    pub overlay_corner: Option<OverlayCorner>,
    pub overlay_scale_pct: Option<u32>,
    pub overlay_custom_image_path: Option<String>,
    pub input_overlay_enabled: Option<bool>,
    pub input_overlay_visibility: Option<InputOverlayVisibility>,
    pub input_overlay_position: Option<InputOverlayPosition>,
    pub input_overlay_scale: Option<u32>,
    pub input_overlay_opacity: Option<u32>,
    pub autostart_enabled: Option<bool>,
    pub monitor_mode: Option<MonitorMode>,
    pub cloud_backup: Option<CloudBackupSettings>,
    pub check_updates_on_startup: Option<bool>,
}

impl SettingsPatch {
    pub fn requires_recorder_restart(&self) -> bool {
        self.requires_buffer_reset() || self.monitor_mode.is_some()
    }

    pub fn requires_buffer_reset(&self) -> bool {
        self.clip_duration_secs.is_some()
            || self.fps.is_some()
            || self.mic_enabled.is_some()
            || self.system_audio_enabled.is_some()
            || self.multi_track_audio.is_some()
            || self.per_app_audio_enabled.is_some()
            || self.system_audio_volume_pct.is_some()
            || self.mic_volume_pct.is_some()
            || self.mic_boost_enabled.is_some()
            || self.mic_device_id.is_some()
            || self.quality_profile.is_some()
            || self.video_codec.is_some()
    }
}

pub fn default_clips_dir(app: &AppHandle) -> PathBuf {
    if let Ok(video_dir) = app.path().video_dir() {
        return video_dir.join("Clipper");
    }
    if let Ok(home_dir) = app.path().home_dir() {
        return home_dir.join("Videos").join("Clipper");
    }
    PathBuf::from("Clipper")
}

pub fn settings_file_path(app: &AppHandle) -> PathBuf {
    if let Ok(config_dir) = app.path().app_config_dir() {
        return config_dir.join(SETTINGS_FILE_NAME);
    }
    if let Ok(data_dir) = app.path().app_data_dir() {
        return data_dir.join(SETTINGS_FILE_NAME);
    }
    PathBuf::from(SETTINGS_FILE_NAME)
}

pub fn sanitize_clip_duration(secs: u32) -> u32 {
    let clamped = secs.clamp(10, 120);
    (clamped / SEGMENT_DURATION_SECS) * SEGMENT_DURATION_SECS
}

#[cfg(test)]
pub const SUPPORTED_FPS: [u32; 4] = [30, 60, 90, 120];

pub fn sanitize_fps(fps: u32) -> u32 {
    if fps >= 105 {
        120
    } else if fps >= 75 {
        90
    } else if fps >= 45 {
        60
    } else {
        30
    }
}

/// Returns supported FPS options (`30 / 60 / 90 / 120`) that evenly divide `refresh_hz`
/// without pulldown judder (e.g., `180 Hz -> [30, 60, 90]`, `120 Hz -> [30, 60, 120]`).
#[cfg(test)]
pub fn smooth_fps_divisors(refresh_hz: u32) -> Vec<u32> {
    if refresh_hz == 0 {
        return Vec::new();
    }
    SUPPORTED_FPS
        .iter()
        .copied()
        .filter(|&fps| fps <= refresh_hz && refresh_hz % fps == 0)
        .collect()
}

/// Returns `true` when `fps` is within `refresh_hz` but does not divide it evenly (3:2 pulldown risk).
#[cfg(test)]
pub fn is_non_divisor_fps(fps: u32, refresh_hz: u32) -> bool {
    refresh_hz > 0 && fps <= refresh_hz && refresh_hz % fps != 0
}

pub fn overlay_icons_dir(app: &AppHandle) -> PathBuf {
    if let Ok(config_dir) = app.path().app_config_dir() {
        return config_dir.join(OVERLAY_ICONS_DIR_NAME);
    }
    if let Ok(data_dir) = app.path().app_data_dir() {
        return data_dir.join(OVERLAY_ICONS_DIR_NAME);
    }
    PathBuf::from(OVERLAY_ICONS_DIR_NAME)
}

pub fn grant_overlay_icons_asset_scope(app: &AppHandle, dir: &Path) {
    let _ = app.asset_protocol_scope().allow_directory(dir, false);
}

pub fn sanitize_overlay_scale_pct(pct: u32) -> u32 {
    pct.clamp(OVERLAY_SCALE_MIN_PCT, OVERLAY_SCALE_MAX_PCT)
}

pub fn sanitize_input_overlay_scale(pct: u32) -> u32 {
    pct.clamp(INPUT_OVERLAY_SCALE_MIN_PCT, INPUT_OVERLAY_SCALE_MAX_PCT)
}

pub fn sanitize_input_overlay_opacity(pct: u32) -> u32 {
    pct.clamp(INPUT_OVERLAY_OPACITY_MIN_PCT, INPUT_OVERLAY_OPACITY_MAX_PCT)
}

pub fn sanitize_volume_pct(pct: u32) -> u32 {
    pct.min(200)
}

pub fn sanitize_mic_volume_pct(pct: u32) -> u32 {
    pct.min(400)
}

pub fn sanitize_app_audio_rules(list: Vec<AppAudioRule>) -> Vec<AppAudioRule> {
    let mut out: Vec<AppAudioRule> = Vec::new();
    for rule in list {
        let display = crate::per_app_audio::canonical_exe_name(&rule.exe);
        let key = crate::per_app_audio::normalize_exe_key(&display);
        if key.is_empty() {
            continue;
        }
        let cleaned = AppAudioRule {
            exe: display,
            volume: rule.volume.min(200),
            muted: rule.muted,
        };
        if let Some(existing) = out
            .iter_mut()
            .find(|r| crate::per_app_audio::normalize_exe_key(&r.exe) == key)
        {
            *existing = cleaned;
        } else {
            out.push(cleaned);
            if out.len() >= 128 {
                break;
            }
        }
    }
    out
}

pub fn sanitize_privacy_blacklist(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in list {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower_norm = trimmed.to_ascii_lowercase();
        let norm = lower_norm.strip_suffix(".exe").unwrap_or(&lower_norm);
        if norm.is_empty() {
            continue;
        }
        let display = if lower_norm.ends_with(".exe") {
            trimmed.to_string()
        } else {
            format!("{trimmed}.exe")
        };
        if out.iter().any(|existing| {
            let ex = existing.to_ascii_lowercase();
            ex.strip_suffix(".exe").unwrap_or(&ex) == norm
        }) {
            continue;
        }
        out.push(display);
        if out.len() >= 64 {
            break;
        }
    }
    out
}

pub fn normalize_settings(mut settings: AppSettings, fallback_clips_dir: &Path) -> AppSettings {
    settings.language = i18n::normalize_language(&settings.language).to_string();
    settings.clip_duration_secs = sanitize_clip_duration(settings.clip_duration_secs);
    settings.fps = sanitize_fps(settings.fps);
    settings.system_audio_volume_pct = sanitize_volume_pct(settings.system_audio_volume_pct);
    settings.mic_volume_pct = sanitize_mic_volume_pct(settings.mic_volume_pct);
    settings.mic_device_id = settings.mic_device_id.trim().to_string();
    settings.sound_volume_pct = sanitize_volume_pct(settings.sound_volume_pct);
    settings.custom_sound_path = settings.custom_sound_path.trim().to_string();
    settings.overlay_scale_pct = sanitize_overlay_scale_pct(settings.overlay_scale_pct);
    settings.overlay_custom_image_path = settings.overlay_custom_image_path.trim().to_string();
    settings.input_overlay_scale = sanitize_input_overlay_scale(settings.input_overlay_scale);
    settings.input_overlay_opacity = sanitize_input_overlay_opacity(settings.input_overlay_opacity);
    settings.max_storage_gb = settings.max_storage_gb.min(500);
    if settings.hotkey.trim().is_empty() {
        settings.hotkey = DEFAULT_HOTKEY.to_string();
    } else {
        settings.hotkey = settings.hotkey.trim().to_string();
    }
    if settings.screenshot_hotkey.trim().is_empty() {
        settings.screenshot_hotkey = DEFAULT_SCREENSHOT_HOTKEY.to_string();
    } else {
        settings.screenshot_hotkey = settings.screenshot_hotkey.trim().to_string();
    }
    settings.manual_record_hotkey = settings.manual_record_hotkey.trim().to_string();
    settings.bookmark_hotkey = settings.bookmark_hotkey.trim().to_string();
    settings.privacy_blacklist = sanitize_privacy_blacklist(settings.privacy_blacklist);
    settings.per_app_audio_rules = sanitize_app_audio_rules(settings.per_app_audio_rules);
    settings.cloud_backup.target_dir = settings.cloud_backup.target_dir.trim().to_string();
    settings.cloud_backup.provider_hint = settings.cloud_backup.provider_hint.trim().to_string();
    if settings.clips_dir.trim().is_empty() {
        settings.clips_dir = fallback_clips_dir.to_string_lossy().into_owned();
    } else {
        settings.clips_dir = settings.clips_dir.trim().to_string();
    }
    settings
}

fn backup_corrupt_settings(path: &Path, reason: &str) {
    let backup_path = path.with_extension("json.bak");
    if let Err(err) = std::fs::rename(path, &backup_path) {
        if std::fs::copy(path, &backup_path).is_err() {
            crate::logger::warn(&format!(
                "Failed to load settings.json ({reason}) and failed to back it up: {err}"
            ));
            return;
        }
    }
    crate::logger::warn(&format!(
        "Corrupt or unreadable settings.json ({reason}); backed up to {} and reverted to defaults.",
        backup_path.display()
    ));
}

pub fn load_settings(path: &Path, fallback_clips_dir: &Path) -> AppSettings {
    let loaded = match std::fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<AppSettings>(raw.trim_start_matches('\u{feff}')) {
            Ok(parsed) => parsed,
            Err(err) => {
                backup_corrupt_settings(path, &format!("parse error: {err}"));
                AppSettings::default()
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => AppSettings::default(),
        Err(err) => {
            backup_corrupt_settings(path, &format!("read error: {err}"));
            AppSettings::default()
        }
    };
    normalize_settings(loaded, fallback_clips_dir)
}

/// Atomically persists settings JSON via write + sync_all + rename so crashes never corrupt user prefs.
pub fn save_settings(path: &Path, settings: &AppSettings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("Failed to create settings folder: {err}"))?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|err| format!("Failed to serialize settings: {err}"))?;

    let tmp_path = path.with_extension("json.tmp");
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp_path)
            .map_err(|err| format!("Failed to write temporary settings file: {err}"))?;
        file.write_all(json.as_bytes())
            .map_err(|err| format!("Failed to write temporary settings file: {err}"))?;
        file.sync_all()
            .map_err(|err| format!("Failed to flush temporary settings file: {err}"))?;
    }

    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("Failed to update settings.json: {err}"));
    }

    Ok(())
}

/// Returns true for UNC network paths (`\\server\share`, `//server/share`, `\\?\UNC\...`).
/// Local verbatim paths (`\\?\C:\...`) return false.
pub fn is_unc_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let normalized = trimmed.replace('/', "\\");
    let upper = normalized.to_ascii_uppercase();
    if upper.starts_with("\\\\?\\UNC\\") {
        return true;
    }
    if upper.starts_with("\\\\?\\") || upper.starts_with("\\\\.\\") {
        return false;
    }
    normalized.starts_with("\\\\")
}

/// Validates a user-selected `clipsDir`, rejecting UNC shares, drive roots (`C:\`),
/// and sensitive Windows system directories (`Windows`, `System32`, `Program Files`, `ProgramData`).
pub fn validate_clips_dir_path(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Storage directory cannot be empty.".to_string());
    }
    if is_unc_path(trimmed) {
        return Err("Network UNC paths are not allowed for the storage folder.".to_string());
    }
    let cleaned = trimmed.strip_prefix("\\\\?\\").unwrap_or(trimmed);
    let path = Path::new(cleaned);
    let has_normal_segment = path
        .components()
        .any(|c| matches!(c, std::path::Component::Normal(_)));
    if !has_normal_segment {
        return Err("Drive root directories (e.g. C:\\) cannot be used as the storage folder.".to_string());
    }

    let norm = cleaned
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    let mut forbidden_prefixes: Vec<String> = vec![
        "c:\\windows".to_string(),
        "c:\\program files".to_string(),
        "c:\\program files (x86)".to_string(),
        "c:\\programdata".to_string(),
    ];
    for var in ["WINDIR", "SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
        if let Ok(val) = std::env::var(var) {
            let v = val
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase();
            if !v.is_empty() && !forbidden_prefixes.contains(&v) {
                forbidden_prefixes.push(v);
            }
        }
    }
    for prefix in forbidden_prefixes {
        if norm == prefix || norm.starts_with(&format!("{prefix}\\")) {
            return Err("System directories cannot be used as the storage folder.".to_string());
        }
    }
    Ok(())
}

/// Ensures the configured clips directory is allowed by Tauri's asset protocol for video playback.
pub fn grant_clips_dir_asset_scope(app: &AppHandle, clips_dir: &Path) {
    let _ = app.asset_protocol_scope().allow_directory(clips_dir, true);
}

/// Revokes a previously granted clips directory unless it is identical to or an ancestor of `new_dir`.
pub fn revoke_old_clips_dir_asset_scope(app: &AppHandle, old_dir: &Path, new_dir: &Path) {
    if old_dir == new_dir || new_dir.starts_with(old_dir) {
        return;
    }
    let _ = app.asset_protocol_scope().forbid_directory(old_dir, true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn saves_and_reloads_settings_json_atomically() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_settings_test_{nonce}"));
        let file = dir.join("settings.json");
        let fallback = PathBuf::from("C:\\Videos\\Clipper");

        let prefs = AppSettings {
            language: "tr".to_string(),
            clip_duration_secs: 61,
            fps: 60,
            hotkey: "Ctrl+Shift+F9".to_string(),
            screenshot_hotkey: "Ctrl+Shift+F12".to_string(),
            manual_record_hotkey: "Ctrl+Shift+F8".to_string(),
            bookmark_hotkey: "Ctrl+Shift+B".to_string(),
            privacy_blacklist: vec!["KeePass.exe".to_string(), "bitwarden".to_string()],
            privacy_blacklist_mode: PrivacyBlacklistMode::Pause,
            copy_screenshot_to_clipboard: false,
            mic_enabled: false,
            system_audio_enabled: true,
            multi_track_audio: false,
            per_app_audio_enabled: true,
            per_app_audio_rules: vec![AppAudioRule {
                exe: "chrome.exe".to_string(),
                volume: 50,
                muted: true,
            }],
            per_app_auto_include_new_apps: false,
            system_audio_volume_pct: 125,
            mic_volume_pct: 250,
            mic_boost_enabled: true,
            mic_device_id: " {0.0.1.00000000}.{abc} ".to_string(),
            quality_profile: QualityProfile::Ultra,
            video_codec: VideoCodec::Hevc,
            max_storage_gb: 25,
            storage_limit_include_screenshots: true,
            clips_dir: "D:\\MyClips".to_string(),
            minimize_to_tray: false,
            show_tray_status_badge: true,
            sound_enabled: false,
            sound_volume_pct: 140,
            custom_sound_path: "C:\\Sounds\\pop.wav".to_string(),
            overlay_enabled: false,
            overlay_corner: OverlayCorner::TopLeft,
            overlay_scale_pct: 250,
            overlay_custom_image_path: "C:\\Icons\\badge.png".to_string(),
            input_overlay_enabled: true,
            input_overlay_visibility: InputOverlayVisibility::ScreenAndClip,
            input_overlay_position: InputOverlayPosition::BottomRight,
            input_overlay_scale: 220,
            input_overlay_opacity: 10,
            autostart_enabled: true,
            monitor_mode: MonitorMode::Fixed { output_idx: 1 },
            cloud_backup: CloudBackupSettings {
                enabled: true,
                target_dir: " E:\\OneDrive\\Clipper Backup ".to_string(),
                provider_hint: " onedrive ".to_string(),
                mode: BackupMode::AllNew,
                include_clips: true,
                include_recordings: true,
                include_screenshots: false,
                include_gifs: false,
            },
            check_updates_on_startup: true,
        };
        let normalized = normalize_settings(prefs, &fallback);
        save_settings(&file, &normalized).unwrap();
        assert!(file.exists());

        let reloaded = load_settings(&file, &fallback);
        assert!(reloaded.check_updates_on_startup);
        assert!(reloaded.cloud_backup.enabled);
        assert_eq!(reloaded.cloud_backup.target_dir, "E:\\OneDrive\\Clipper Backup");
        assert_eq!(reloaded.cloud_backup.provider_hint, "onedrive");
        assert_eq!(reloaded.cloud_backup.mode, BackupMode::AllNew);
        assert!(reloaded.cloud_backup.include_clips);
        assert!(reloaded.cloud_backup.include_recordings);
        assert!(!reloaded.cloud_backup.include_screenshots);
        assert!(!reloaded.cloud_backup.include_gifs);

        // Legacy cloudBackup JSON without includeGifs defaults include_gifs to true.
        let legacy: CloudBackupSettings =
            serde_json::from_str(r#"{"enabled":true,"targetDir":"D:\\Bk","includeScreenshots":false}"#)
                .unwrap();
        assert!(legacy.include_gifs);
        assert!(!legacy.include_screenshots);
        assert_eq!(reloaded.language, "tr");
        assert_eq!(reloaded.clip_duration_secs, 61);
        assert_eq!(reloaded.fps, 60);
        assert_eq!(reloaded.hotkey, "Ctrl+Shift+F9");
        assert_eq!(reloaded.screenshot_hotkey, "Ctrl+Shift+F12");
        assert!(!reloaded.copy_screenshot_to_clipboard);
        assert!(!reloaded.mic_enabled);
        assert!(!reloaded.multi_track_audio);
        assert_eq!(reloaded.clips_dir, "D:\\MyClips");
        assert!(!reloaded.minimize_to_tray);
        assert!(!reloaded.sound_enabled);
        assert!(reloaded.autostart_enabled);
        assert_eq!(reloaded.system_audio_volume_pct, 125);
        assert_eq!(reloaded.mic_volume_pct, 250);
        assert!(reloaded.mic_boost_enabled);
        assert_eq!(reloaded.mic_device_id, "{0.0.1.00000000}.{abc}");
        assert_eq!(sanitize_mic_volume_pct(0), 0);
        assert_eq!(sanitize_mic_volume_pct(100), 100);
        assert_eq!(sanitize_mic_volume_pct(400), 400);
        assert_eq!(sanitize_mic_volume_pct(650), 400);
        assert_eq!(reloaded.quality_profile, QualityProfile::Ultra);
        assert_eq!(reloaded.max_storage_gb, 25);
        assert_eq!(reloaded.sound_volume_pct, 140);
        assert_eq!(reloaded.custom_sound_path, "C:\\Sounds\\pop.wav");
        assert!(!reloaded.overlay_enabled);
        assert_eq!(reloaded.overlay_corner, OverlayCorner::TopLeft);
        assert_eq!(reloaded.overlay_scale_pct, OVERLAY_SCALE_MAX_PCT);
        assert_eq!(reloaded.overlay_custom_image_path, "C:\\Icons\\badge.png");
        assert!(reloaded.input_overlay_enabled);
        assert_eq!(reloaded.input_overlay_visibility, InputOverlayVisibility::ScreenAndClip);
        assert_eq!(reloaded.input_overlay_position, InputOverlayPosition::BottomRight);
        assert_eq!(reloaded.input_overlay_scale, INPUT_OVERLAY_SCALE_MAX_PCT);
        assert_eq!(reloaded.input_overlay_opacity, INPUT_OVERLAY_OPACITY_MIN_PCT);
        assert_eq!(reloaded.monitor_mode, MonitorMode::Fixed { output_idx: 1 });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_safely_when_settings_file_missing_or_corrupt() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_settings_corrupt_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        std::fs::write(&file, "{ not valid json").unwrap();
        let fallback = PathBuf::from("C:\\Users\\Demo\\Videos\\Clipper");

        let loaded = load_settings(&file, &fallback);
        assert_eq!(loaded.clip_duration_secs, 30);
        assert_eq!(loaded.fps, 30);
        assert_eq!(loaded.hotkey, "Ctrl+Shift+F10");
        assert_eq!(loaded.screenshot_hotkey, "Ctrl+Shift+F11");
        assert!(!loaded.autostart_enabled);
        assert_eq!(loaded.clips_dir, "C:\\Users\\Demo\\Videos\\Clipper");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn defaults_screenshot_hotkey_for_legacy_settings_json() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_settings_legacy_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        std::fs::write(
            &file,
            r#"{"clipDurationSecs":30,"fps":60,"hotkey":"Ctrl+Shift+F10","clipsDir":"C:\\Clips"}"#,
        )
        .unwrap();
        let fallback = PathBuf::from("C:\\Users\\Demo\\Videos\\Clipper");

        let loaded = load_settings(&file, &fallback);
        assert_eq!(loaded.language, "en");
        assert_eq!(loaded.hotkey, "Ctrl+Shift+F10");
        assert_eq!(loaded.screenshot_hotkey, DEFAULT_SCREENSHOT_HOTKEY);
        assert!(loaded.copy_screenshot_to_clipboard);
        assert!(loaded.multi_track_audio);
        assert!(!loaded.check_updates_on_startup);
        assert_eq!(loaded.overlay_scale_pct, OVERLAY_SCALE_DEFAULT_PCT);
        assert_eq!(loaded.overlay_custom_image_path, "");
        assert_eq!(sanitize_overlay_scale_pct(10), OVERLAY_SCALE_MIN_PCT);
        assert_eq!(sanitize_overlay_scale_pct(135), 135);
        assert_eq!(sanitize_overlay_scale_pct(999), OVERLAY_SCALE_MAX_PCT);
        assert!(!loaded.input_overlay_enabled);
        assert_eq!(loaded.input_overlay_visibility, InputOverlayVisibility::ClipOnly);
        assert_eq!(loaded.input_overlay_position, InputOverlayPosition::BottomLeft);
        assert_eq!(loaded.input_overlay_scale, INPUT_OVERLAY_SCALE_DEFAULT_PCT);
        assert_eq!(loaded.input_overlay_opacity, INPUT_OVERLAY_OPACITY_DEFAULT_PCT);
        assert_eq!(loaded.fps, 60);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitizes_90_fps_and_computes_monitor_hz_divisors() {
        assert_eq!(sanitize_fps(24), 30);
        assert_eq!(sanitize_fps(60), 60);
        assert_eq!(sanitize_fps(90), 90);
        assert_eq!(sanitize_fps(120), 120);

        assert_eq!(smooth_fps_divisors(180), vec![30, 60, 90]);
        assert_eq!(smooth_fps_divisors(120), vec![30, 60, 120]);
        assert_eq!(smooth_fps_divisors(60), vec![30, 60]);
        assert!(!is_non_divisor_fps(90, 180));
        assert!(is_non_divisor_fps(120, 180));
        assert!(!is_non_divisor_fps(120, 60)); // exceeds Hz (handled by separate cap warning)
    }

    #[test]
    fn rejects_unc_drive_root_and_system_dirs_for_clips_dir_and_sound() {
        assert!(is_unc_path("\\\\server\\share\\clips"));
        assert!(is_unc_path("//server/share/clips"));
        assert!(is_unc_path("\\\\?\\UNC\\server\\share\\clips"));
        assert!(!is_unc_path("\\\\?\\C:\\Videos\\Clipper"));

        assert!(validate_clips_dir_path("\\\\server\\share\\clips").is_err());
        assert!(validate_clips_dir_path("C:\\").is_err());
        assert!(validate_clips_dir_path("D:\\").is_err());
        assert!(validate_clips_dir_path("C:\\Windows\\System32").is_err());
        assert!(validate_clips_dir_path("C:\\Program Files\\Clipper").is_err());
        assert!(validate_clips_dir_path("C:\\Users\\Demo\\Videos\\Clipper").is_ok());

        assert!(crate::sound::validate_custom_sound_path("\\\\server\\share\\chime.wav").is_err());
        assert!(crate::sound::validate_custom_sound_path("C:\\Sounds\\not_wav.exe").is_err());
        assert!(crate::sound::validate_custom_sound_path("C:\\Sounds\\chime.wav").is_ok());
        assert!(crate::sound::validate_custom_sound_path("").is_ok());
    }
}
