use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::clipper::{self, AudioMixOptions, CropRegion, TimeRange, TrimMode};
use crate::encoder::EncoderKind;
use crate::ffmpeg::configure_background_command;
use crate::settings::QualityProfile;

pub const CLIPS_CHANGED_EVENT: &str = "clips-changed";
pub const CLIP_THUMBNAIL_READY_EVENT: &str = "clip-thumbnail-ready";
pub const CLIPS_SUBDIR: &str = "clips";
pub const SCREENSHOTS_SUBDIR: &str = "screenshots";
pub const RECORDINGS_SUBDIR: &str = "recordings";
pub const GIFS_SUBDIR: &str = "gifs";
/// Legacy read-only GIF folder retained for backward compatibility.
pub const EXPORTS_SUBDIR: &str = "exports";
pub const THUMBS_DIR_NAME: &str = ".thumbs";
pub const WAVEFORM_POINTS: usize = 120;
const FILMSTRIP_FRAMES: usize = 10;

pub fn clips_subdir(root_dir: &Path) -> PathBuf {
    root_dir.join(CLIPS_SUBDIR)
}

pub fn screenshots_subdir(root_dir: &Path) -> PathBuf {
    root_dir.join(SCREENSHOTS_SUBDIR)
}

pub fn recordings_subdir(root_dir: &Path) -> PathBuf {
    root_dir.join(RECORDINGS_SUBDIR)
}

pub fn gifs_subdir(root_dir: &Path) -> PathBuf {
    root_dir.join(GIFS_SUBDIR)
}

pub fn exports_subdir(root_dir: &Path) -> PathBuf {
    root_dir.join(EXPORTS_SUBDIR)
}

/// Creates the root storage folder alongside `clips/`, `screenshots/`, `recordings/`, and `gifs/`.
pub fn ensure_media_subdirs(root_dir: &Path) -> Result<(PathBuf, PathBuf), String> {
    let clips = clips_subdir(root_dir);
    let shots = screenshots_subdir(root_dir);
    let recs = recordings_subdir(root_dir);
    let gifs = gifs_subdir(root_dir);
    std::fs::create_dir_all(&clips)
        .map_err(|err| format!("Failed to create clips subfolder: {err}"))?;
    std::fs::create_dir_all(&shots)
        .map_err(|err| format!("Failed to create screenshots subfolder: {err}"))?;
    std::fs::create_dir_all(&recs)
        .map_err(|err| format!("Failed to create recordings subfolder: {err}"))?;
    std::fs::create_dir_all(&gifs)
        .map_err(|err| format!("Failed to create gifs subfolder: {err}"))?;
    Ok((clips, shots))
}

/// Determines whether an MP4 belongs to `recordings/` (`MediaKind::Recording`) or
/// `clips/` / legacy root (`MediaKind::Video`).
pub fn video_media_kind_for_path(root_dir: &Path, media_path: &Path) -> MediaKind {
    let id = media_item_id(root_dir, media_path);
    if id.starts_with("recordings/") {
        MediaKind::Recording
    } else {
        MediaKind::Video
    }
}

/// Resolves the output category folder for a new edited/compressed MP4 (`overwrite == false`):
/// sources inside `recordings/` stay in `recordings/`; sources inside `clips/` or the legacy
/// root folder write into `clips/`.
pub fn video_output_dir_for_source(root_dir: &Path, source_path: &Path) -> PathBuf {
    match video_media_kind_for_path(root_dir, source_path) {
        MediaKind::Recording => recordings_subdir(root_dir),
        _ => clips_subdir(root_dir),
    }
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let raw = path.to_string_lossy();
        if let Some(stripped) = raw.strip_prefix("\\\\?\\") {
            return PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

fn media_base_dir(root_dir: &Path, media_path: &Path) -> PathBuf {
    media_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root_dir.to_path_buf())
}

/// Builds a stable, collision-free relative ID (`clips/foo.mp4`, `screenshots/bar.png`,
/// or `legacy.mp4` for files sitting directly in `root_dir`).
pub fn media_item_id(root_dir: &Path, media_path: &Path) -> String {
    if let Ok(rel_path) = media_path.strip_prefix(root_dir) {
        return rel_path.to_string_lossy().replace('\\', "/");
    }
    if let (Ok(canon_root), Ok(canon_media)) = (root_dir.canonicalize(), media_path.canonicalize()) {
        if let Ok(rel_path) = canon_media.strip_prefix(&canon_root) {
            return rel_path.to_string_lossy().replace('\\', "/");
        }
    }
    media_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("media")
        .to_string()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorTimelineAssets {
    pub filmstrip_path: Option<String>,
    pub waveform_peaks: Vec<f32>,
    pub audio_track_count: u32,
    pub audio_track_titles: Vec<String>,
    pub system_waveform_peaks: Vec<f32>,
    pub mic_waveform_peaks: Vec<f32>,
    pub system_audio_path: Option<String>,
    pub mic_audio_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WaveformCacheFile {
    size_bytes: u64,
    modified_nanos: u128,
    has_strip: bool,
    waveform_peaks: Vec<f32>,
    #[serde(default)]
    audio_track_count: u32,
    #[serde(default)]
    audio_track_titles: Vec<String>,
    #[serde(default)]
    has_split_audio: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    #[default]
    Video,
    Recording,
    Screenshot,
    Gif,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipItem {
    pub id: String,
    pub file_name: String,
    pub path: String,
    pub media_kind: MediaKind,
    pub thumbnail_path: Option<String>,
    pub size_bytes: u64,
    pub duration_secs: f64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f32>,
    pub created_at_unix_secs: u64,
    #[serde(default)]
    pub is_processing: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipThumbnailReadyPayload {
    pub id: String,
    pub path: String,
    pub thumbnail_path: String,
}

#[derive(Debug, Clone, Default)]
struct MediaMetadata {
    duration_secs: f64,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<f32>,
    has_audio: bool,
    audio_track_count: u32,
    audio_track_titles: Vec<String>,
}

#[derive(Debug, Clone)]
struct CachedMediaEntry {
    size_bytes: u64,
    modified_nanos: u128,
    metadata: MediaMetadata,
}

fn unique_temp_nonce() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{ns}_{seq}")
}

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last_err = None;
    for attempt in 0..5 {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(40));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("rename failed")))
}

struct MetadataCacheState {
    entries: HashMap<PathBuf, CachedMediaEntry>,
    last_sweep: Instant,
}

const METADATA_CACHE_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

fn metadata_cache() -> &'static Mutex<MetadataCacheState> {
    static CACHE: OnceLock<Mutex<MetadataCacheState>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(MetadataCacheState {
            entries: HashMap::new(),
            last_sweep: Instant::now(),
        })
    })
}

fn remove_metadata_cache_path(cache: &mut MetadataCacheState, target: &Path) {
    let norm = strip_verbatim_prefix(target);
    let needle = crate::library_meta::normalize_media_id_key(&norm.to_string_lossy());
    cache
        .entries
        .retain(|k, _| crate::library_meta::normalize_media_id_key(&k.to_string_lossy()) != needle);
}

struct FailedThumbEntry {
    size_bytes: u64,
    modified_nanos: u128,
    failed_at: Instant,
}

const FAILED_THUMB_TTL: Duration = Duration::from_secs(60);

fn failed_thumbnail_cache() -> &'static Mutex<HashMap<PathBuf, FailedThumbEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, FailedThumbEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn file_modified_nanos(meta: &std::fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn probe_media_metadata_cached(
    ffmpeg_path: &Path,
    clip_path: &Path,
    size_bytes: u64,
    modified_nanos: u128,
) -> MediaMetadata {
    let norm_key = strip_verbatim_prefix(clip_path);
    if let Ok(cache) = metadata_cache().lock() {
        if let Some(entry) = cache.entries.get(&norm_key) {
            if entry.size_bytes == size_bytes && entry.modified_nanos == modified_nanos {
                return entry.metadata.clone();
            }
        }
    }

    let metadata = probe_media_metadata(ffmpeg_path, clip_path);
    if let Ok(mut cache) = metadata_cache().lock() {
        if cache.entries.len() > 256 && cache.last_sweep.elapsed() >= METADATA_CACHE_SWEEP_INTERVAL {
            cache.entries.retain(|path, _| path.exists());
            cache.last_sweep = Instant::now();
        }
        cache.entries.insert(
            norm_key,
            CachedMediaEntry {
                size_bytes,
                modified_nanos,
                metadata: metadata.clone(),
            },
        );
    }
    metadata
}

/// Reads width and height from a PNG file's 24-byte IHDR header without decoding pixel data.
pub fn parse_png_dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut header = [0u8; 24];
    file.read_exact(&mut header).ok()?;
    if &header[0..8] != b"\x89PNG\r\n\x1a\n" || &header[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([header[16], header[17], header[18], header[19]]);
    let height = u32::from_be_bytes([header[20], header[21], header[22], header[23]]);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

/// Reads width and height from a GIF file's 10-byte logical screen descriptor header.
pub fn parse_gif_dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut header = [0u8; 10];
    file.read_exact(&mut header).ok()?;
    if &header[0..6] != b"GIF87a" && &header[0..6] != b"GIF89a" {
        return None;
    }
    let width = u16::from_le_bytes([header[6], header[7]]) as u32;
    let height = u16::from_le_bytes([header[8], header[9]]) as u32;
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

/// Ensures the requested file resides inside `clips_dir` to prevent path traversal operations.
pub fn ensure_path_within_dir(clips_dir: &Path, target: &Path) -> Result<PathBuf, String> {
    let canonical_base = clips_dir
        .canonicalize()
        .map_err(|err| format!("Failed to access clips folder: {err}"))?;
    let canonical_target = target
        .canonicalize()
        .map_err(|err| format!("Target file not found: {err}"))?;

    if !canonical_target.starts_with(&canonical_base) {
        return Err("Security violation: file is outside the clips folder.".to_string());
    }
    Ok(canonical_target)
}

#[cfg(windows)]
fn set_hidden_attribute(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN};

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    unsafe {
        let _ = SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_ATTRIBUTE_HIDDEN);
    }
}

#[cfg(not(windows))]
fn set_hidden_attribute(_path: &Path) {}

pub fn thumbnail_path_for(clips_dir: &Path, clip_path: &Path) -> PathBuf {
    let base = media_base_dir(clips_dir, clip_path);
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    base.join(THUMBS_DIR_NAME).join(format!("{stem}.jpg"))
}

pub fn filmstrip_path_for(clips_dir: &Path, clip_path: &Path) -> PathBuf {
    let base = media_base_dir(clips_dir, clip_path);
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    base.join(THUMBS_DIR_NAME).join(format!("{stem}_strip.jpg"))
}

pub fn waveform_cache_path_for(clips_dir: &Path, clip_path: &Path) -> PathBuf {
    let base = media_base_dir(clips_dir, clip_path);
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    base.join(THUMBS_DIR_NAME).join(format!("{stem}_wave.json"))
}

pub fn system_waveform_cache_path_for(clips_dir: &Path, clip_path: &Path) -> PathBuf {
    let base = media_base_dir(clips_dir, clip_path);
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    base.join(THUMBS_DIR_NAME)
        .join(format!("{stem}_wave_sys.json"))
}

pub fn mic_waveform_cache_path_for(clips_dir: &Path, clip_path: &Path) -> PathBuf {
    let base = media_base_dir(clips_dir, clip_path);
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    base.join(THUMBS_DIR_NAME)
        .join(format!("{stem}_wave_mic.json"))
}

pub fn system_audio_cache_path_for(clips_dir: &Path, clip_path: &Path) -> PathBuf {
    let base = media_base_dir(clips_dir, clip_path);
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    base.join(THUMBS_DIR_NAME).join(format!("{stem}_sys.m4a"))
}

pub fn mic_audio_cache_path_for(clips_dir: &Path, clip_path: &Path) -> PathBuf {
    let base = media_base_dir(clips_dir, clip_path);
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    base.join(THUMBS_DIR_NAME).join(format!("{stem}_mic.m4a"))
}

pub fn mix_audio_cache_path_for(clips_dir: &Path, clip_path: &Path) -> PathBuf {
    let base = media_base_dir(clips_dir, clip_path);
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    base.join(THUMBS_DIR_NAME).join(format!("{stem}_mix.m4a"))
}

pub fn mic_effect_audio_cache_path_for(
    clips_dir: &Path,
    clip_path: &Path,
    effect: clipper::MicEffect,
) -> Option<PathBuf> {
    let suffix = match effect {
        clipper::MicEffect::Off => return None,
        clipper::MicEffect::Headset2009 => "_mic_hs2009.m4a",
        clipper::MicEffect::DogshitMic => "_mic_dogshit.m4a",
    };
    let base = media_base_dir(clips_dir, clip_path);
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    Some(base.join(THUMBS_DIR_NAME).join(format!("{stem}{suffix}")))
}

pub(crate) fn remove_cached_sidecars(clips_dir: &Path, clip_path: &Path) {
    // Only video files (.mp4) own `.thumbs/<stem>.*` sidecars; deleting `Foo.png` or `Foo.gif`
    // must never delete `Foo.mp4`'s cached thumbnail, filmstrip, or waveform files.
    let ext = clip_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    if matches!(ext.as_deref(), Some("png") | Some("gif")) {
        return;
    }
    for candidate in [
        thumbnail_path_for(clips_dir, clip_path),
        filmstrip_path_for(clips_dir, clip_path),
        waveform_cache_path_for(clips_dir, clip_path),
        system_waveform_cache_path_for(clips_dir, clip_path),
        mic_waveform_cache_path_for(clips_dir, clip_path),
        system_audio_cache_path_for(clips_dir, clip_path),
        mic_audio_cache_path_for(clips_dir, clip_path),
        mix_audio_cache_path_for(clips_dir, clip_path),
    ]
    .into_iter()
    .chain(
        [
            clipper::MicEffect::Headset2009,
            clipper::MicEffect::DogshitMic,
        ]
        .into_iter()
        .filter_map(|fx| mic_effect_audio_cache_path_for(clips_dir, clip_path, fx)),
    ) {
        if candidate.is_file() {
            let _ = std::fs::remove_file(candidate);
        }
    }
    if let Ok(mut cache) = failed_thumbnail_cache().lock() {
        cache.remove(&strip_verbatim_prefix(clip_path));
    }
}

fn extract_audio_track_preview_and_wave(
    ffmpeg_path: &Path,
    canonical: &Path,
    track_idx: usize,
    out_m4a: &Path,
    out_wave_json: &Path,
) -> (Vec<f32>, bool) {
    let nonce = unique_temp_nonce();
    let part_m4a = out_m4a.with_extension(format!("{nonce}.part.m4a"));
    let map_spec = format!("0:a:{track_idx}");
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(canonical)
        .args([
            "-map",
            &map_spec,
            "-vn",
            "-c:a",
            "copy",
            "-movflags",
            "+faststart",
        ])
        .arg(&part_m4a)
        .args([
            "-map",
            &map_spec,
            "-vn",
            "-ac",
            "1",
            "-ar",
            "8000",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    configure_background_command(&mut cmd);

    let Ok(output) = cmd.output() else {
        let _ = std::fs::remove_file(&part_m4a);
        return (Vec::new(), false);
    };
    if !output.status.success() {
        let _ = std::fs::remove_file(&part_m4a);
        return (Vec::new(), false);
    }

    let ok_m4a = part_m4a.is_file()
        && std::fs::metadata(&part_m4a).map(|m| m.len() > 0).unwrap_or(false)
        && std::fs::rename(&part_m4a, out_m4a).is_ok();
    if !ok_m4a {
        let _ = std::fs::remove_file(&part_m4a);
    }

    let peaks = normalize_waveform_peaks(&output.stdout, WAVEFORM_POINTS);
    if let Ok(json) = serde_json::to_string(&peaks) {
        let tmp = out_wave_json.with_extension(format!("{nonce}.json.tmp"));
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, out_wave_json);
        }
    }
    (peaks, ok_m4a)
}

/// Downsamples raw 16-bit little-endian mono PCM bytes into `buckets` normalized peaks (`0.0..=1.0`).
/// Returns all zeros cleanly for empty or silent audio streams.
pub fn normalize_waveform_peaks(pcm_bytes: &[u8], buckets: usize) -> Vec<f32> {
    if buckets == 0 {
        return Vec::new();
    }
    let sample_count = pcm_bytes.len() / 2;
    if sample_count == 0 {
        return vec![0.0; buckets];
    }

    let mut raw_peaks = vec![0.0f32; buckets];
    let mut max_peak = 0.0f32;

    for sample_idx in 0..sample_count {
        let byte_idx = sample_idx * 2;
        let sample = i16::from_le_bytes([pcm_bytes[byte_idx], pcm_bytes[byte_idx + 1]]);
        let abs = (sample as f32).abs();
        let bucket = (sample_idx * buckets) / sample_count;
        if abs > raw_peaks[bucket] {
            raw_peaks[bucket] = abs;
        }
        if abs > max_peak {
            max_peak = abs;
        }
    }

    if max_peak <= f32::EPSILON {
        return vec![0.0; buckets];
    }

    for value in &mut raw_peaks {
        *value = (*value / max_peak).clamp(0.0, 1.0);
    }
    raw_peaks
}

/// Returns cached or freshly generated 10-frame horizontal filmstrip JPEG (`.thumbs/<stem>_strip.jpg`)
/// and 120-point normalized audio waveform peaks (`.thumbs/<stem>_wave.json`) using a single FFmpeg pass.
pub fn get_or_build_editor_timeline_assets(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    source_path: &Path,
) -> Result<EditorTimelineAssets, String> {
    let canonical = ensure_path_within_dir(clips_dir, source_path)?;
    let meta = std::fs::metadata(&canonical)
        .map_err(|err| format!("Failed to read file metadata: {err}"))?;
    let size_bytes = meta.len();
    let modified_nanos = file_modified_nanos(&meta);

    let base_dir = media_base_dir(clips_dir, &canonical);
    let thumbs_dir = ensure_thumbs_dir(&base_dir)?;
    let strip_path = strip_verbatim_prefix(&filmstrip_path_for(clips_dir, &canonical));
    let wave_cache_path = waveform_cache_path_for(clips_dir, &canonical);
    let sys_wave_path = system_waveform_cache_path_for(clips_dir, &canonical);
    let mic_wave_path = mic_waveform_cache_path_for(clips_dir, &canonical);
    let sys_audio_path = strip_verbatim_prefix(&system_audio_cache_path_for(clips_dir, &canonical));
    let mic_audio_path = strip_verbatim_prefix(&mic_audio_cache_path_for(clips_dir, &canonical));

    if let Ok(raw) = std::fs::read_to_string(&wave_cache_path) {
        if let Ok(cached) = serde_json::from_str::<WaveformCacheFile>(&raw) {
            let strip_ok = !cached.has_strip || strip_path.is_file();
            let split_ok = !cached.has_split_audio
                || (sys_wave_path.is_file()
                    && mic_wave_path.is_file()
                    && sys_audio_path.is_file()
                    && mic_audio_path.is_file());
            let track_meta_ok = cached.audio_track_count > 0 || cached.waveform_peaks.iter().all(|&v| v == 0.0);
            if cached.size_bytes == size_bytes
                && cached.modified_nanos == modified_nanos
                && cached.waveform_peaks.len() == WAVEFORM_POINTS
                && strip_ok
                && split_ok
                && track_meta_ok
            {
                let (sys_peaks, mic_peaks) = if cached.has_split_audio {
                    let s = std::fs::read_to_string(&sys_wave_path)
                        .ok()
                        .and_then(|j| serde_json::from_str::<Vec<f32>>(&j).ok())
                        .unwrap_or_default();
                    let m = std::fs::read_to_string(&mic_wave_path)
                        .ok()
                        .and_then(|j| serde_json::from_str::<Vec<f32>>(&j).ok())
                        .unwrap_or_default();
                    (s, m)
                } else {
                    (Vec::new(), Vec::new())
                };
                return Ok(EditorTimelineAssets {
                    filmstrip_path: cached
                        .has_strip
                        .then(|| strip_path.to_string_lossy().into_owned()),
                    waveform_peaks: cached.waveform_peaks,
                    audio_track_count: cached.audio_track_count,
                    audio_track_titles: cached.audio_track_titles,
                    system_waveform_peaks: sys_peaks,
                    mic_waveform_peaks: mic_peaks,
                    system_audio_path: cached
                        .has_split_audio
                        .then(|| sys_audio_path.to_string_lossy().into_owned()),
                    mic_audio_path: cached
                        .has_split_audio
                        .then(|| mic_audio_path.to_string_lossy().into_owned()),
                });
            }
        }
    }

    let media = probe_media_metadata_cached(ffmpeg_path, &canonical, size_bytes, modified_nanos);
    let safe_dur = media.duration_secs.max(0.5);
    let fps_expr = ((FILMSTRIP_FRAMES as f64) / safe_dur).clamp(0.05, 30.0);
    let strip_filter = format!(
        "fps={fps_expr:.4},scale=160:90:force_original_aspect_ratio=increase,crop=160:90,tile={FILMSTRIP_FRAMES}x1,format=yuvj420p"
    );
    let nonce = unique_temp_nonce();
    let strip_part = thumbs_dir.join(format!(
        "{}_strip.{nonce}.part.jpg",
        canonical
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("clip")
    ));

    // Single FFmpeg invocation decodes once: writes tiled JPEG filmstrip and, when an audio
    // track is present, pipes 8 kHz mono PCM to stdout in the same pass.
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&canonical)
        .args([
            "-map",
            "0:v:0",
            "-vf",
            &strip_filter,
            "-frames:v",
            "1",
            "-q:v",
            "5",
        ])
        .arg(&strip_part);

    if media.has_audio {
        cmd.args([
            "-map",
            "0:a:0",
            "-vn",
            "-ac",
            "1",
            "-ar",
            "8000",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .stdout(Stdio::piped());
    } else {
        cmd.stdout(Stdio::null());
    }

    cmd.stdin(Stdio::null()).stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let output = cmd.output().map_err(|err| {
        let _ = std::fs::remove_file(&strip_part);
        format!("Failed to build timeline preview: {err}")
    })?;

    if !output.status.success() {
        let _ = std::fs::remove_file(&strip_part);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("FFmpeg timeline preview error: {}", output.status)
        } else {
            format!("FFmpeg timeline preview error: {detail}")
        });
    }

    let has_strip = if strip_part.is_file()
        && std::fs::metadata(&strip_part).map(|m| m.len() > 0).unwrap_or(false)
    {
        if std::fs::rename(&strip_part, &strip_path).is_ok() {
            true
        } else {
            let _ = std::fs::remove_file(&strip_part);
            false
        }
    } else {
        let _ = std::fs::remove_file(&strip_part);
        false
    };

    let waveform_peaks = normalize_waveform_peaks(&output.stdout, WAVEFORM_POINTS);
    let (sys_peaks, mic_peaks, has_split_audio) = if media.audio_track_count >= 3 {
        let (sp, s_ok) = extract_audio_track_preview_and_wave(
            ffmpeg_path,
            &canonical,
            1,
            &sys_audio_path,
            &sys_wave_path,
        );
        let (mp, m_ok) = extract_audio_track_preview_and_wave(
            ffmpeg_path,
            &canonical,
            2,
            &mic_audio_path,
            &mic_wave_path,
        );
        (sp, mp, s_ok && m_ok)
    } else {
        (Vec::new(), Vec::new(), false)
    };
    let cache_entry = WaveformCacheFile {
        size_bytes,
        modified_nanos,
        has_strip,
        waveform_peaks: waveform_peaks.clone(),
        audio_track_count: media.audio_track_count,
        audio_track_titles: media.audio_track_titles.clone(),
        has_split_audio,
    };
    if let Ok(json) = serde_json::to_string(&cache_entry) {
        let tmp_wave = wave_cache_path.with_extension(format!("{nonce}.json.tmp"));
        if std::fs::write(&tmp_wave, json).is_ok() {
            let _ = std::fs::rename(&tmp_wave, &wave_cache_path);
        }
    }

    Ok(EditorTimelineAssets {
        filmstrip_path: has_strip.then(|| strip_path.to_string_lossy().into_owned()),
        waveform_peaks,
        audio_track_count: media.audio_track_count,
        audio_track_titles: media.audio_track_titles,
        system_waveform_peaks: sys_peaks,
        mic_waveform_peaks: mic_peaks,
        system_audio_path: has_split_audio.then(|| sys_audio_path.to_string_lossy().into_owned()),
        mic_audio_path: has_split_audio.then(|| mic_audio_path.to_string_lossy().into_owned()),
    })
}

/// Ensures a lightweight cached `.thumbs/<stem>_mix.m4a` exists for single-track live Web Audio
/// previews (so `blob:` URLs avoid WebView2 `asset://` CORS silence).
pub fn ensure_single_track_audio_preview(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    source_path: &Path,
) -> Result<PathBuf, String> {
    let canonical = ensure_path_within_dir(clips_dir, source_path)?;
    let out_m4a = strip_verbatim_prefix(&mix_audio_cache_path_for(clips_dir, &canonical));
    if let Some(parent) = out_m4a.parent() {
        let _ = std::fs::create_dir_all(parent);
        set_hidden_attribute(parent);
    }
    let src_mtime = std::fs::metadata(&canonical).and_then(|m| m.modified()).ok();
    let cache_fresh = out_m4a.is_file()
        && std::fs::metadata(&out_m4a)
            .map(|m| {
                m.len() > 0
                    && src_mtime.map_or(true, |sm| m.modified().ok().is_some_and(|cm| cm >= sm))
            })
            .unwrap_or(false);
    if cache_fresh {
        return Ok(out_m4a);
    }

    let nonce = unique_temp_nonce();
    let part_m4a = out_m4a.with_extension(format!("{nonce}.part.m4a"));
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&canonical)
        .args([
            "-map",
            "0:a:0",
            "-vn",
            "-c:a",
            "copy",
            "-movflags",
            "+faststart",
        ])
        .arg(&part_m4a)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let out = cmd.output().map_err(|err| {
        let _ = std::fs::remove_file(&part_m4a);
        format!("Failed to extract audio preview: {err}")
    })?;
    if !out.status.success()
        || !part_m4a.is_file()
        || std::fs::metadata(&part_m4a).map(|m| m.len() == 0).unwrap_or(true)
    {
        let _ = std::fs::remove_file(&part_m4a);
        return Err("Source clip has no extractable audio track.".to_string());
    }
    std::fs::rename(&part_m4a, &out_m4a).map_err(|err| {
        let _ = std::fs::remove_file(&part_m4a);
        format!("Failed to store audio preview: {err}")
    })?;
    Ok(out_m4a)
}

/// Generates (or returns cached) FFmpeg-processed preview audio (`_mic_hs2009.m4a` or
/// `_mic_dogshit.m4a`) using the exact same filter chain as MP4 export so native HTML5 `<audio>`
/// playback matches export 100% with zero WebView2 `AudioContext` stuttering.
pub fn ensure_mic_effect_preview(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    source_path: &Path,
    effect: clipper::MicEffect,
) -> Result<PathBuf, String> {
    let filter_chain = clipper::mic_effect_filter_chain(effect)
        .ok_or_else(|| "Effect is Off; use original audio track.".to_string())?;
    let canonical = ensure_path_within_dir(clips_dir, source_path)?;
    let out_m4a = strip_verbatim_prefix(
        &mic_effect_audio_cache_path_for(clips_dir, &canonical, effect)
            .ok_or_else(|| "Invalid mic effect.".to_string())?,
    );
    if let Some(parent) = out_m4a.parent() {
        let _ = std::fs::create_dir_all(parent);
        set_hidden_attribute(parent);
    }

    let meta = std::fs::metadata(&canonical)
        .map_err(|err| format!("Failed to read clip metadata: {err}"))?;
    let src_mtime = meta.modified().ok();
    let cache_fresh = out_m4a.is_file()
        && std::fs::metadata(&out_m4a)
            .map(|m| {
                m.len() > 0
                    && src_mtime.map_or(true, |sm| m.modified().ok().is_some_and(|cm| cm >= sm))
            })
            .unwrap_or(false);
    if cache_fresh {
        return Ok(out_m4a);
    }

    let media = probe_media_metadata_cached(
        ffmpeg_path,
        &canonical,
        meta.len(),
        file_modified_nanos(&meta),
    );
    let input_path = if media.audio_track_count >= 3 {
        let cached_mic = strip_verbatim_prefix(&mic_audio_cache_path_for(clips_dir, &canonical));
        let mic_ok = cached_mic.is_file()
            && std::fs::metadata(&cached_mic)
                .map(|m| {
                    m.len() > 0
                        && src_mtime.map_or(true, |sm| m.modified().ok().is_some_and(|cm| cm >= sm))
                })
                .unwrap_or(false);
        if mic_ok {
            cached_mic
        } else {
            let nonce = unique_temp_nonce();
            let part = cached_mic.with_extension(format!("{nonce}.part.m4a"));
            let mut extract = Command::new(ffmpeg_path);
            extract
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&canonical)
                .args(["-map", "0:a:2", "-vn", "-c:a", "copy", "-movflags", "+faststart"])
                .arg(&part)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            configure_background_command(&mut extract);
            let ex_out = extract
                .output()
                .map_err(|err| format!("Failed to extract mic track: {err}"))?;
            if !ex_out.status.success() || !part.is_file() {
                let _ = std::fs::remove_file(&part);
                return Err("Failed to extract Track 3 (Microphone) for preview.".to_string());
            }
            std::fs::rename(&part, &cached_mic).map_err(|err| {
                let _ = std::fs::remove_file(&part);
                format!("Failed to save cached mic track: {err}")
            })?;
            cached_mic
        }
    } else {
        ensure_single_track_audio_preview(ffmpeg_path, clips_dir, &canonical)?
    };

    let nonce = unique_temp_nonce();
    let part_m4a = out_m4a.with_extension(format!("{nonce}.part.m4a"));
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&input_path)
        .args([
            "-vn",
            "-af",
            filter_chain,
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-movflags",
            "+faststart",
        ])
        .arg(&part_m4a)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let out = cmd.output().map_err(|err| {
        let _ = std::fs::remove_file(&part_m4a);
        format!("Failed to render mic effect preview: {err}")
    })?;
    if !out.status.success()
        || !part_m4a.is_file()
        || std::fs::metadata(&part_m4a).map(|m| m.len() == 0).unwrap_or(true)
    {
        let _ = std::fs::remove_file(&part_m4a);
        let detail = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "FFmpeg mic effect preview error: {}",
            detail.trim()
        ));
    }
    std::fs::rename(&part_m4a, &out_m4a).map_err(|err| {
        let _ = std::fs::remove_file(&part_m4a);
        format!("Failed to store mic effect preview: {err}")
    })?;
    Ok(out_m4a)
}

/// Extracts a lossless PNG frame at `time_secs` from `source_path` into `clips_dir`.
pub fn save_video_frame_png(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    source_path: &Path,
    time_secs: f64,
) -> Result<ClipItem, String> {
    let canonical = ensure_path_within_dir(clips_dir, source_path)?;
    let safe_time = if time_secs.is_finite() {
        time_secs.max(0.0)
    } else {
        0.0
    };
    let stem = canonical
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Frame");
    let prefix = clipper::sanitize_app_prefix(stem);

    let shots_dir = screenshots_subdir(clips_dir);
    std::fs::create_dir_all(&shots_dir)
        .map_err(|err| format!("Failed to create screenshots folder: {err}"))?;
    let output_path = clipper::generate_unique_media_path(&shots_dir, &prefix, "png");
    let part_path = output_path.with_extension("part.png");
    let time_str = format!("{safe_time:.3}");

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-ss",
        &time_str,
        "-i",
    ])
    .arg(&canonical)
    .args(["-frames:v", "1", "-compression_level", "3"])
    .arg(&part_path)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let output = cmd.output().map_err(|err| {
        let _ = std::fs::remove_file(&part_path);
        format!("Failed to extract video frame: {err}")
    })?;

    if !output.status.success() {
        let _ = std::fs::remove_file(&part_path);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("FFmpeg frame export error: {}", output.status)
        } else {
            format!("FFmpeg frame export error: {detail}")
        });
    }

    std::fs::rename(&part_path, &output_path).map_err(|err| {
        let _ = std::fs::remove_file(&part_path);
        format!("Failed to save PNG frame: {err}")
    })?;

    let (width, height) = parse_png_dimensions(&output_path).unwrap_or((0, 0));
    build_screenshot_item_in_root(clips_dir, &output_path, width, height)
}

fn ensure_thumbs_dir(clips_dir: &Path) -> Result<PathBuf, String> {
    let thumbs_dir = clips_dir.join(THUMBS_DIR_NAME);
    let newly_created = !thumbs_dir.exists();
    std::fs::create_dir_all(&thumbs_dir)
        .map_err(|err| format!("Failed to create thumbnails folder: {err}"))?;
    if newly_created {
        set_hidden_attribute(&thumbs_dir);
    }
    Ok(thumbs_dir)
}

pub(crate) fn parse_duration_secs(text: &str) -> Option<f64> {
    let marker = "Duration: ";
    let idx = text.find(marker)?;
    let rest = &text[idx + marker.len()..];
    let stamp = rest.split(',').next()?.trim();
    let mut parts = stamp.split(':');
    let hours: f64 = parts.next()?.parse().ok()?;
    let mins: f64 = parts.next()?.parse().ok()?;
    let secs: f64 = parts.next()?.parse().ok()?;
    Some(hours * 3600.0 + mins * 60.0 + secs)
}

pub(crate) fn parse_video_stream_info(text: &str) -> (Option<u32>, Option<u32>, Option<f32>) {
    for line in text.lines() {
        if !line.contains("Video:") {
            continue;
        }
        let mut width = None;
        let mut height = None;
        let mut fps = None;

        for token in line.split(',').map(str::trim) {
            if width.is_none() {
                if let Some((w_str, h_part)) = token.split_once('x') {
                    let w_clean = w_str.split_whitespace().last().unwrap_or("");
                    let h_clean = h_part.split_whitespace().next().unwrap_or("");
                    if let (Ok(w), Ok(h)) = (w_clean.parse::<u32>(), h_clean.parse::<u32>()) {
                        if w >= 64 && h >= 64 {
                            width = Some(w);
                            height = Some(h);
                        }
                    }
                }
            }
            if fps.is_none() && token.ends_with(" fps") {
                if let Some(val) = token.strip_suffix(" fps") {
                    fps = val.trim().parse::<f32>().ok();
                }
            }
        }
        return (width, height, fps);
    }
    (None, None, None)
}

fn probe_media_metadata(ffmpeg_path: &Path, clip_path: &Path) -> MediaMetadata {
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-i"])
        .arg(clip_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let Ok(output) = cmd.output() else {
        return MediaMetadata::default();
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    let duration_secs = parse_duration_secs(&stderr).unwrap_or(0.0);
    let (width, height, fps) = parse_video_stream_info(&stderr);
    let (audio_track_count, audio_track_titles) = parse_audio_streams_info(&stderr);
    let has_audio = audio_track_count > 0;
    MediaMetadata {
        duration_secs,
        width,
        height,
        fps,
        has_audio,
        audio_track_count,
        audio_track_titles,
    }
}

pub(crate) fn parse_audio_streams_info(stderr: &str) -> (u32, Vec<String>) {
    let mut count = 0u32;
    let mut titles: Vec<String> = Vec::new();
    let mut in_audio_stream = false;

    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Stream #") {
            if trimmed.contains("Audio:") {
                count = count.saturating_add(1);
                titles.push(format!("Track {count}"));
                in_audio_stream = true;
            } else {
                in_audio_stream = false;
            }
            continue;
        }
        if in_audio_stream {
            if let Some(rest) = trimmed.strip_prefix("title") {
                if let Some(val) = rest.trim_start().strip_prefix(':') {
                    let clean = val.trim();
                    if !clean.is_empty() {
                        if let Some(last) = titles.last_mut() {
                            *last = clean.to_string();
                        }
                    }
                }
            } else if trimmed.starts_with("Duration:")
                || trimmed.starts_with("Input #")
                || trimmed.starts_with("At least one output")
            {
                in_audio_stream = false;
            }
        }
    }
    (count, titles)
}

pub fn ensure_thumbnail(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    clip_path: &Path,
    duration_secs: f64,
    force_regenerate: bool,
) -> Option<PathBuf> {
    let base_dir = media_base_dir(clips_dir, clip_path);
    let thumbs_dir = ensure_thumbs_dir(&base_dir).ok()?;
    let stem = clip_path.file_stem()?.to_str()?;
    let thumb_path = thumbs_dir.join(format!("{stem}.jpg"));

    if !force_regenerate && thumb_path.is_file() {
        let thumb_fresh = match (std::fs::metadata(&thumb_path), std::fs::metadata(clip_path)) {
            (Ok(tm), Ok(cm)) if tm.len() > 0 => {
                file_modified_nanos(&cm) <= file_modified_nanos(&tm)
            }
            (Ok(tm), Err(_)) => tm.len() > 0,
            _ => false,
        };
        if thumb_fresh {
            return Some(thumb_path);
        }
    }

    let norm_key = strip_verbatim_prefix(clip_path);
    let (size_bytes, modified_nanos) = std::fs::metadata(clip_path)
        .map(|m| (m.len(), file_modified_nanos(&m)))
        .unwrap_or((0, 0));
    if size_bytes == 0 {
        return None;
    }

    if !force_regenerate {
        if let Ok(mut failed) = failed_thumbnail_cache().lock() {
            if let Some(entry) = failed.get(&norm_key) {
                if entry.size_bytes == size_bytes
                    && entry.modified_nanos == modified_nanos
                    && entry.failed_at.elapsed() < FAILED_THUMB_TTL
                {
                    return None;
                }
                failed.remove(&norm_key);
            }
        }
    }

    let seek_str = if duration_secs > 0.3 { "0.2" } else { "0.0" };
    let nonce = unique_temp_nonce();
    let part_path = thumbs_dir.join(format!("{stem}.{nonce}.part.jpg"));

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-ss", seek_str, "-i"])
        .arg(clip_path)
        .args(["-frames:v", "1", "-vf", "scale=640:-2", "-q:v", "4"])
        .arg(&part_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_background_command(&mut cmd);

    let ok = cmd.status().ok().is_some_and(|st| st.success())
        && part_path.is_file()
        && std::fs::metadata(&part_path).map(|m| m.len() > 0).unwrap_or(false)
        && rename_with_retry(&part_path, &thumb_path).is_ok();

    if ok {
        if let Ok(mut failed) = failed_thumbnail_cache().lock() {
            failed.remove(&norm_key);
        }
        Some(thumb_path)
    } else {
        let _ = std::fs::remove_file(&part_path);
        if let Ok(mut failed) = failed_thumbnail_cache().lock() {
            if failed.len() > 64 {
                failed.retain(|_, v| v.failed_at.elapsed() < FAILED_THUMB_TTL);
            }
            failed.insert(
                norm_key,
                FailedThumbEntry {
                    size_bytes,
                    modified_nanos,
                    failed_at: Instant::now(),
                },
            );
        }
        None
    }
}

pub fn build_screenshot_item_in_root(
    root_dir: &Path,
    screenshot_path: &Path,
    width: u32,
    height: u32,
) -> Result<ClipItem, String> {
    let file_name = screenshot_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid file name.".to_string())?
        .to_string();
    let meta = std::fs::metadata(screenshot_path)
        .map_err(|err| format!("Failed to read file metadata: {err}"))?;
    let created_at_unix_secs = meta
        .created()
        .or_else(|_| meta.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path_str = screenshot_path.to_string_lossy().into_owned();

    Ok(ClipItem {
        id: media_item_id(root_dir, screenshot_path),
        file_name,
        path: path_str.clone(),
        media_kind: MediaKind::Screenshot,
        thumbnail_path: Some(path_str),
        size_bytes: meta.len(),
        duration_secs: 0.0,
        width: Some(width),
        height: Some(height),
        fps: None,
        created_at_unix_secs,
        is_processing: false,
    })
}

#[cfg(test)]
pub fn build_screenshot_item(screenshot_path: &Path, width: u32, height: u32) -> Result<ClipItem, String> {
    let root = screenshot_path.parent().unwrap_or_else(|| Path::new(""));
    build_screenshot_item_in_root(root, screenshot_path, width, height)
}

/// Builds a `ClipItem` immediately without blocking on thumbnail generation.
pub fn build_clip_item_fast(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    clip_path: &Path,
) -> Result<ClipItem, String> {
    let file_name = clip_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid file name.".to_string())?
        .to_string();

    let meta = std::fs::metadata(clip_path)
        .map_err(|err| format!("Failed to read file metadata: {err}"))?;
    let size_bytes = meta.len();
    let modified_nanos = file_modified_nanos(&meta);
    let created_at_unix_secs = meta
        .created()
        .or_else(|_| meta.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let media = probe_media_metadata_cached(ffmpeg_path, clip_path, size_bytes, modified_nanos);
    let existing_thumb = thumbnail_path_for(clips_dir, clip_path);

    Ok(ClipItem {
        id: media_item_id(clips_dir, clip_path),
        file_name,
        path: clip_path.to_string_lossy().into_owned(),
        media_kind: video_media_kind_for_path(clips_dir, clip_path),
        thumbnail_path: existing_thumb
            .is_file()
            .then(|| existing_thumb.to_string_lossy().into_owned()),
        size_bytes,
        duration_secs: media.duration_secs,
        width: media.width,
        height: media.height,
        fps: media.fps,
        created_at_unix_secs,
        is_processing: false,
    })
}

pub fn build_clip_item(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    clip_path: &Path,
    force_thumbnail: bool,
) -> Result<ClipItem, String> {
    let file_name = clip_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid file name.".to_string())?
        .to_string();

    let meta = std::fs::metadata(clip_path)
        .map_err(|err| format!("Failed to read file metadata: {err}"))?;
    let size_bytes = meta.len();
    let modified_nanos = file_modified_nanos(&meta);
    let created_at_unix_secs = meta
        .created()
        .or_else(|_| meta.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let media = probe_media_metadata_cached(ffmpeg_path, clip_path, size_bytes, modified_nanos);
    // Avoid repeatedly spawning thumbnail FFmpeg on unreadable/corrupted 0:00 files.
    let thumb = if media.duration_secs <= 0.0 && media.width.is_none() {
        None
    } else {
        ensure_thumbnail(
            ffmpeg_path,
            clips_dir,
            clip_path,
            media.duration_secs,
            force_thumbnail,
        )
    };

    Ok(ClipItem {
        id: media_item_id(clips_dir, clip_path),
        file_name,
        path: clip_path.to_string_lossy().into_owned(),
        media_kind: video_media_kind_for_path(clips_dir, clip_path),
        thumbnail_path: thumb.map(|p| p.to_string_lossy().into_owned()),
        size_bytes,
        duration_secs: media.duration_secs,
        width: media.width,
        height: media.height,
        fps: media.fps,
        created_at_unix_secs,
        is_processing: false,
    })
}

pub fn list_clips(ffmpeg_path: Option<&Path>, clips_dir: &Path) -> Vec<ClipItem> {
    if !clips_dir.exists() {
        return Vec::new();
    }

    let gifs_dir = gifs_subdir(clips_dir);
    let legacy_exports_dir = exports_subdir(clips_dir);
    let scan_dirs = [
        clips_dir.to_path_buf(),
        clips_subdir(clips_dir),
        screenshots_subdir(clips_dir),
        recordings_subdir(clips_dir),
        gifs_dir.clone(),
        legacy_exports_dir.clone(),
    ];

    let mut seen_paths = std::collections::HashSet::new();
    let mut items = Vec::new();
    for dir in scan_dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let is_gif_dir = dir == gifs_dir || dir == legacy_exports_dir;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if let Ok(canon) = path.canonicalize() {
                if !seen_paths.insert(canon) {
                    continue;
                }
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_lowercase();
            if lower.ends_with(".part.mp4")
                || lower.ends_with(".part.png")
                || lower.ends_with(".part.gif")
            {
                continue;
            }

            if is_gif_dir && lower.ends_with(".gif") {
                let (width, height) = parse_gif_dimensions(&path)
                    .map(|(w, h)| (Some(w), Some(h)))
                    .unwrap_or((None, None));
                if let Ok(meta) = entry.metadata() {
                    let created_at_unix_secs = meta
                        .created()
                        .or_else(|_| meta.modified())
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let path_str = path.to_string_lossy().into_owned();
                    items.push(ClipItem {
                        id: media_item_id(clips_dir, &path),
                        file_name: name.to_string(),
                        path: path_str.clone(),
                        media_kind: MediaKind::Gif,
                        thumbnail_path: Some(path_str),
                        size_bytes: meta.len(),
                        duration_secs: 0.0,
                        width,
                        height,
                        fps: None,
                        created_at_unix_secs,
                        is_processing: false,
                    });
                }
                continue;
            }

            if lower.ends_with(".png") {
                let (width, height) = parse_png_dimensions(&path)
                    .map(|(w, h)| (Some(w), Some(h)))
                    .unwrap_or((None, None));
                if let Ok(meta) = entry.metadata() {
                    let created_at_unix_secs = meta
                        .created()
                        .or_else(|_| meta.modified())
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let path_str = path.to_string_lossy().into_owned();
                    items.push(ClipItem {
                        id: media_item_id(clips_dir, &path),
                        file_name: name.to_string(),
                        path: path_str.clone(),
                        media_kind: MediaKind::Screenshot,
                        thumbnail_path: Some(path_str),
                        size_bytes: meta.len(),
                        duration_secs: 0.0,
                        width,
                        height,
                        fps: None,
                        created_at_unix_secs,
                        is_processing: false,
                    });
                }
                continue;
            }

            if !lower.ends_with(".mp4") {
                continue;
            }

            if let Some(ff) = ffmpeg_path {
                if let Ok(item) = build_clip_item(ff, clips_dir, &path, false) {
                    items.push(item);
                }
            } else if let Ok(meta) = entry.metadata() {
                let thumb = thumbnail_path_for(clips_dir, &path);
                let created_at_unix_secs = meta
                    .created()
                    .or_else(|_| meta.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                items.push(ClipItem {
                    id: media_item_id(clips_dir, &path),
                    file_name: name.to_string(),
                    path: path.to_string_lossy().into_owned(),
                    media_kind: video_media_kind_for_path(clips_dir, &path),
                    thumbnail_path: thumb.is_file().then(|| thumb.to_string_lossy().into_owned()),
                    size_bytes: meta.len(),
                    duration_secs: 0.0,
                    width: None,
                    height: None,
                    fps: None,
                    created_at_unix_secs,
                    is_processing: false,
                });
            }
        }
    }

    items.sort_by(|a, b| {
        b.created_at_unix_secs
            .cmp(&a.created_at_unix_secs)
            .then_with(|| b.file_name.cmp(&a.file_name))
    });
    items
}

fn encode_shfileop_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let clean = strip_verbatim_prefix(path);
    let mut wide: Vec<u16> = clean.as_os_str().encode_wide().collect();
    wide.push(0);
    wide.push(0);
    wide
}

/// Moves a file to the Windows Recycle Bin via `SHFileOperationW` (`FO_DELETE` + `FOF_ALLOWUNDO`).
/// Strips the `\\?\` verbatim prefix first because Shell APIs reject extended-length paths.
#[cfg(windows)]
pub fn move_to_recycle_bin(target: &Path) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
        SHFILEOPSTRUCTW,
    };

    let wide = encode_shfileop_path(target);
    let flags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16;
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_ptr()),
        fFlags: flags,
        ..Default::default()
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 {
        return Err(format!("Failed to move file to Recycle Bin (code {rc})."));
    }
    if op.fAnyOperationsAborted.as_bool() {
        return Err("Move to Recycle Bin was aborted.".to_string());
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn move_to_recycle_bin(target: &Path) -> Result<(), String> {
    std::fs::remove_file(target).map_err(|err| format!("Failed to delete clip: {err}"))
}

pub fn is_allowed_media_delete_path(clips_dir: &Path, canonical_path: &Path) -> Result<(), String> {
    if !canonical_path.is_file() {
        return Err("Refusing to delete a directory or non-file path.".to_string());
    }
    let ext = canonical_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if !matches!(ext.as_deref(), Some("mp4" | "png" | "gif")) {
        return Err("Refusing to delete unsupported file type (only .mp4, .png, .gif allowed).".to_string());
    }
    if let Ok(canon_root) = clips_dir.canonicalize() {
        if let Ok(rel) = canonical_path.strip_prefix(&canon_root) {
            if let Some(first) = rel.components().next() {
                if first.as_os_str().to_string_lossy().eq_ignore_ascii_case(THUMBS_DIR_NAME) {
                    return Err("Refusing to delete files inside .thumbs cache.".to_string());
                }
            }
        }
    }
    Ok(())
}

pub fn delete_clip(clips_dir: &Path, target_path: &Path) -> Result<(), String> {
    let canonical = ensure_path_within_dir(clips_dir, target_path)?;
    is_allowed_media_delete_path(clips_dir, &canonical)?;
    move_to_recycle_bin(&canonical)?;
    remove_cached_sidecars(clips_dir, &canonical);
    if let Ok(mut cache) = metadata_cache().lock() {
        remove_metadata_cache_path(&mut cache, &canonical);
        remove_metadata_cache_path(&mut cache, target_path);
    }
    Ok(())
}

/// Removes the oldest non-favorite clips (and matching `.thumbs/*.jpg` + `metadata_cache` entries)
/// until total folder size fits within `max_storage_gb` (`0` = disabled). Never removes
/// `protected_path` or IDs present in `favorite_ids`.
#[allow(dead_code)]
pub fn enforce_storage_limit_with_ids(
    clips_dir: &Path,
    max_storage_gb: u32,
    protected_path: Option<&Path>,
) -> Vec<String> {
    enforce_storage_limit_with_favorites(clips_dir, max_storage_gb, false, protected_path, None)
}

#[allow(dead_code)]
pub fn enforce_storage_limit_with_options(
    clips_dir: &Path,
    max_storage_gb: u32,
    include_screenshots: bool,
    protected_path: Option<&Path>,
) -> Vec<String> {
    enforce_storage_limit_with_favorites(
        clips_dir,
        max_storage_gb,
        include_screenshots,
        protected_path,
        None,
    )
}

pub fn enforce_storage_limit_with_favorites(
    clips_dir: &Path,
    max_storage_gb: u32,
    include_screenshots: bool,
    protected_path: Option<&Path>,
    favorite_ids: Option<&std::collections::HashSet<String>>,
) -> Vec<String> {
    if max_storage_gb == 0 {
        return Vec::new();
    }
    let limit_bytes = u64::from(max_storage_gb) * 1024 * 1024 * 1024;
    enforce_storage_limit_bytes_with_favorites(
        clips_dir,
        limit_bytes,
        include_screenshots,
        protected_path,
        favorite_ids,
    )
}

#[cfg(test)]
pub fn enforce_storage_limit_bytes(
    clips_dir: &Path,
    limit_bytes: u64,
    protected_path: Option<&Path>,
) -> usize {
    enforce_storage_limit_bytes_with_ids(clips_dir, limit_bytes, protected_path).len()
}

#[cfg(test)]
pub fn enforce_storage_limit_bytes_with_ids(
    clips_dir: &Path,
    limit_bytes: u64,
    protected_path: Option<&Path>,
) -> Vec<String> {
    enforce_storage_limit_bytes_with_options(clips_dir, limit_bytes, false, protected_path)
}

#[cfg(test)]
pub fn enforce_storage_limit_bytes_with_options(
    clips_dir: &Path,
    limit_bytes: u64,
    include_screenshots: bool,
    protected_path: Option<&Path>,
) -> Vec<String> {
    enforce_storage_limit_bytes_with_favorites(
        clips_dir,
        limit_bytes,
        include_screenshots,
        protected_path,
        None,
    )
}

pub fn enforce_storage_limit_bytes_with_favorites(
    clips_dir: &Path,
    limit_bytes: u64,
    include_screenshots: bool,
    protected_path: Option<&Path>,
    favorite_ids: Option<&std::collections::HashSet<String>>,
) -> Vec<String> {
    if !clips_dir.exists() {
        return Vec::new();
    }
    let mut scan_dirs = vec![
        clips_dir.to_path_buf(),
        clips_subdir(clips_dir),
        recordings_subdir(clips_dir),
    ];
    if include_screenshots {
        scan_dirs.push(screenshots_subdir(clips_dir));
        scan_dirs.push(gifs_subdir(clips_dir));
        scan_dirs.push(exports_subdir(clips_dir));
    }
    let protected_canon = protected_path.and_then(|p| p.canonicalize().ok());
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;

    for dir in scan_dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_lowercase();
            if lower.contains(".part.") {
                continue;
            }
            let eligible = if include_screenshots {
                lower.ends_with(".mp4") || lower.ends_with(".png") || lower.ends_with(".gif")
            } else {
                lower.ends_with(".mp4")
            };
            if !eligible {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                let size = meta.len();
                let stamp = meta
                    .created()
                    .or_else(|_| meta.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                total_bytes = total_bytes.saturating_add(size);
                files.push((path, size, stamp));
            }
        }
    }

    if total_bytes <= limit_bytes {
        return Vec::new();
    }

    // Oldest first so we prune aged clips while preserving recent highlights.
    files.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.file_name().cmp(&b.0.file_name())));

    let mut removed_ids = Vec::new();
    for (path, size, _) in files {
        if total_bytes <= limit_bytes {
            break;
        }
        if let Some(ref protected) = protected_canon {
            if let Ok(canon) = path.canonicalize() {
                if &canon == protected {
                    continue;
                }
            }
        }
        let id = media_item_id(clips_dir, &path);
        if let Some(favs) = favorite_ids {
            if favs.contains(&crate::library_meta::normalize_media_id_key(&id)) {
                continue;
            }
        }
        if std::fs::remove_file(&path).is_ok() {
            remove_cached_sidecars(clips_dir, &path);
            if let Ok(mut cache) = metadata_cache().lock() {
                remove_metadata_cache_path(&mut cache, &path);
            }
            total_bytes = total_bytes.saturating_sub(size);
            removed_ids.push(id);
        }
    }

    removed_ids
}

pub fn reveal_in_explorer(target_path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let clean_path = strip_verbatim_prefix(target_path);
        if !clean_path.exists() {
            return Err("File or folder not found.".to_string());
        }
        if clean_path.is_file() && reveal_file_with_shell(&clean_path).is_ok() {
            return Ok(());
        }
        let mut cmd = Command::new("explorer.exe");
        if clean_path.is_file() {
            cmd.arg(format!("/select,{}", clean_path.display()));
        } else {
            cmd.arg(&clean_path);
        }
        cmd.spawn()
            .map_err(|err| format!("Failed to open File Explorer: {err}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = target_path;
        Err("File Explorer is only supported on Windows.".to_string())
    }
}

#[cfg(windows)]
fn reveal_file_with_shell(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};

    struct StaGuard(bool);
    impl Drop for StaGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let should_uninit = if hr == S_OK || hr == S_FALSE {
        true
    } else if hr == RPC_E_CHANGED_MODE {
        false
    } else {
        return Err(format!("CoInitializeEx failed: {hr:?}"));
    };
    let _sta = StaGuard(should_uninit);

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let pidl = unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())) };
    if pidl.is_null() {
        return Err("ILCreateFromPathW returned null.".to_string());
    }

    let res = unsafe { SHOpenFolderAndSelectItems(pidl, None, 0) };
    unsafe { ILFree(Some(pidl)) };
    res.map_err(|err| format!("SHOpenFolderAndSelectItems failed: {err}"))
}

fn generate_trimmed_path(clips_dir: &Path, source_path: &Path, target_size_mb: Option<f64>) -> PathBuf {
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Clip");
    let suffix = match target_size_mb {
        Some(mb) => {
            let rounded = mb.round().max(1.0) as u32;
            format!("_{rounded}mb")
        }
        None => "_trim".to_string(),
    };
    let first = clips_dir.join(format!("{stem}{suffix}.mp4"));
    if !first.exists() {
        return first;
    }
    for idx in 2..=999 {
        let candidate = clips_dir.join(format!("{stem}{suffix}_{idx}.mp4"));
        if !candidate.exists() {
            return candidate;
        }
    }
    clips_dir.join(format!("{stem}{suffix}_new.mp4"))
}

fn generate_gif_export_path(exports_dir: &Path, source_path: &Path) -> PathBuf {
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Clip");
    let first = exports_dir.join(format!("{stem}.gif"));
    if !first.exists() {
        return first;
    }
    for idx in 2..=999 {
        let candidate = exports_dir.join(format!("{stem}_{idx}.gif"));
        if !candidate.exists() {
            return candidate;
        }
    }
    exports_dir.join(format!("{stem}_new.gif"))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GifExportResult {
    pub path: String,
    pub file_name: String,
    pub size_bytes: u64,
}

#[allow(clippy::too_many_arguments)]
pub fn export_gif(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    source_path: &Path,
    start_secs: f64,
    end_secs: f64,
    segments: Option<Vec<TimeRange>>,
    crop_region: Option<CropRegion>,
    export_speed: f64,
    width_px: u32,
    fps: u32,
) -> Result<GifExportResult, String> {
    let valid_segments: Option<Vec<TimeRange>> = segments.map(|list| {
        list.into_iter()
            .filter(|s| {
                s.start_secs.is_finite()
                    && s.end_secs.is_finite()
                    && s.start_secs >= 0.0
                    && s.end_secs - s.start_secs >= 0.15
            })
            .collect()
    });
    let canonical_source = ensure_path_within_dir(clips_dir, source_path)?;
    let gifs_dir = gifs_subdir(clips_dir);
    std::fs::create_dir_all(&gifs_dir)
        .map_err(|err| format!("Failed to create gifs folder: {err}"))?;
    let dest_path = strip_verbatim_prefix(&generate_gif_export_path(&gifs_dir, &canonical_source));
    let part_path = dest_path.with_extension("part.gif");

    let resolution = std::fs::metadata(&canonical_source)
        .ok()
        .and_then(|meta| {
            let info = probe_media_metadata_cached(
                ffmpeg_path,
                &canonical_source,
                meta.len(),
                file_modified_nanos(&meta),
            );
            info.width.zip(info.height)
        });

    let args = clipper::build_gif_export_ffmpeg_args(
        &canonical_source,
        &part_path,
        start_secs,
        end_secs,
        valid_segments.as_deref(),
        resolution,
        crop_region,
        export_speed,
        width_px,
        fps,
    )?;

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    crate::ffmpeg::configure_offline_export_command(&mut cmd);

    let output = cmd.output().map_err(|err| {
        let _ = std::fs::remove_file(&part_path);
        format!("Failed to start GIF export: {err}")
    })?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&part_path);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("FFmpeg GIF export error: {}", output.status)
        } else {
            format!("FFmpeg GIF export error: {detail}")
        });
    }

    std::fs::rename(&part_path, &dest_path).map_err(|err| {
        let _ = std::fs::remove_file(&part_path);
        format!("Failed to save GIF file: {err}")
    })?;
    let size_bytes = std::fs::metadata(&dest_path).map(|m| m.len()).unwrap_or(0);
    let file_name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("export.gif")
        .to_string();

    Ok(GifExportResult {
        path: dest_path.to_string_lossy().into_owned(),
        file_name,
        size_bytes,
    })
}

/// Trims a clip to `[start_secs, end_secs]` using either fast lossless copy (`-c copy`)
/// or frame-accurate re-encoding (active GPU encoder with `libx264` fallback).
/// Clamps ranges to `[0, max_duration_secs]` (when known), drops segments shorter than `0.15 s`,
/// sorts chronologically by `start_secs`, and merges overlapping or touching ranges.
pub fn normalize_trim_segments(raw: Vec<TimeRange>, max_duration_secs: f64) -> Vec<TimeRange> {
    let has_cap = max_duration_secs.is_finite() && max_duration_secs > 0.0;
    let mut cleaned: Vec<TimeRange> = raw
        .into_iter()
        .filter(|s| s.start_secs.is_finite() && s.end_secs.is_finite())
        .map(|s| {
            let start = s.start_secs.max(0.0);
            let end = if has_cap {
                s.end_secs.min(max_duration_secs)
            } else {
                s.end_secs
            };
            TimeRange {
                start_secs: start,
                end_secs: end,
            }
        })
        .filter(|s| s.end_secs - s.start_secs >= 0.15)
        .collect();

    cleaned.sort_by(|a, b| {
        a.start_secs
            .partial_cmp(&b.start_secs)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.end_secs
                    .partial_cmp(&b.end_secs)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    let mut merged: Vec<TimeRange> = Vec::with_capacity(cleaned.len());
    for seg in cleaned {
        if let Some(last) = merged.last_mut() {
            if seg.start_secs <= last.end_secs + 0.001 {
                if seg.end_secs > last.end_secs {
                    last.end_secs = seg.end_secs;
                }
                continue;
            }
        }
        merged.push(seg);
    }
    merged
}

#[allow(clippy::too_many_arguments)]
pub fn trim_clip_with_mode(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    source_path: &Path,
    start_secs: f64,
    end_secs: f64,
    overwrite: bool,
    trim_mode: TrimMode,
    encoder_kind: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    segments: Option<Vec<TimeRange>>,
    mute_audio: bool,
    crop_region: Option<CropRegion>,
    audio_mix: Option<AudioMixOptions>,
    export_speed: f64,
    target_size_mb: Option<f64>,
    downscale_720p_30fps: bool,
) -> Result<ClipItem, String> {
    let canonical_source = ensure_path_within_dir(clips_dir, source_path)?;
    let (resolution, has_audio, audio_track_count, source_duration) = std::fs::metadata(&canonical_source)
        .ok()
        .map(|meta| {
            let info = probe_media_metadata_cached(
                ffmpeg_path,
                &canonical_source,
                meta.len(),
                file_modified_nanos(&meta),
            );
            (
                info.width.zip(info.height),
                info.has_audio,
                info.audio_track_count,
                info.duration_secs,
            )
        })
        .unwrap_or((None, true, 1, 0.0));

    let valid_segments: Option<Vec<TimeRange>> =
        segments.map(|list| normalize_trim_segments(list, source_duration));

    if let Some(ref segs) = valid_segments {
        if segs.is_empty() {
            return Err("No remaining segments to export.".to_string());
        }
    } else if !start_secs.is_finite()
        || !end_secs.is_finite()
        || start_secs < 0.0
        || end_secs - start_secs < 0.2
    {
        return Err("Invalid trim range (select at least 0.2 seconds).".to_string());
    }

    let is_multi_segment = valid_segments
        .as_ref()
        .is_some_and(|segs| segs.len() > 1);
    let (single_start, single_end) = match valid_segments.as_deref() {
        Some([only]) => (only.start_secs, only.end_secs),
        _ => {
            let s = start_secs.max(0.0);
            let e = if source_duration > 0.0 {
                end_secs.min(source_duration)
            } else {
                end_secs
            };
            (s, e)
        }
    };

    // Never overwrite the original clip when exporting with a Target Size preset.
    let actual_overwrite = overwrite && target_size_mb.is_none();
    let dest_path = if actual_overwrite {
        // Keep caller's display path format (without Windows `\\?\` verbatim prefix).
        strip_verbatim_prefix(source_path)
    } else {
        let target_dir = video_output_dir_for_source(clips_dir, &canonical_source);
        std::fs::create_dir_all(&target_dir)
            .map_err(|err| format!("Failed to create output folder: {err}"))?;
        generate_trimmed_path(&target_dir, &canonical_source, target_size_mb)
    };

    let tmp_dir = dest_path.parent().unwrap_or(clips_dir);
    let nonce = unique_temp_nonce();
    let tmp_output = tmp_dir.join(format!(
        "{}.trim.{nonce}.part.mp4",
        dest_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("clip")
    ));

    let is_multi_track = audio_track_count >= 3;
    let use_custom_audio = audio_mix
        .is_some_and(|opts| clipper::has_custom_audio_mix(opts, is_multi_track));
    let effective_mute =
        clipper::is_audio_effectively_muted(mute_audio, audio_mix, is_multi_track) || !has_audio;
    let custom_speed = clipper::is_custom_export_speed(export_speed);
    let effective_mode = if is_multi_segment
        || crop_region.is_some()
        || use_custom_audio
        || custom_speed
        || target_size_mb.is_some()
        || downscale_720p_30fps
    {
        TrimMode::FrameAccurate
    } else {
        trim_mode
    };

    if let (Some(region), Some((sw, sh))) = (crop_region, resolution) {
        // Validate crop dimensions early before launching FFmpeg.
        let _ = clipper::resolve_even_crop_pixels(region, sw, sh)?;
    }

    let is_single_whole_spotlight = !is_multi_segment
        && !custom_speed
        && !downscale_720p_30fps
        && crop_region.is_some_and(|r| {
            matches!(r.effect, crate::clipper::CropEffect::Spotlight)
                && matches!(r.scope, crate::clipper::CropScope::WholeClip)
        });

    let candidates = clipper::trim_encoder_candidates(effective_mode, encoder_kind);
    let mut last_err: Option<String> = None;
    let mut succeeded = false;

    'enc_loop: for candidate in candidates {
        let mut attempts: Vec<(Option<&'static str>, clipper::FilterAccel)> = Vec::new();
        if matches!(effective_mode, TrimMode::FrameAccurate) {
            if is_single_whole_spotlight && matches!(candidate, EncoderKind::Nvenc) {
                attempts.push((Some("cuda"), clipper::FilterAccel::CudaHybrid4Strip));
            }
            for hw in clipper::hwaccel_decode_candidates(candidate) {
                attempts.push((hw, clipper::FilterAccel::Cpu));
            }
        } else {
            attempts.push((None, clipper::FilterAccel::Cpu));
        }

        for (hwaccel, filter_accel) in attempts {
            let args = if let Some(ref segs) = valid_segments {
                if segs.len() > 1 {
                    clipper::build_multi_segment_trim_ffmpeg_args_full(
                        &canonical_source,
                        &tmp_output,
                        segs,
                        has_audio,
                        effective_mute,
                        candidate,
                        fps,
                        profile,
                        resolution,
                        crop_region,
                        hwaccel,
                        audio_track_count,
                        audio_mix,
                        export_speed,
                        target_size_mb,
                        downscale_720p_30fps,
                    )?
                } else {
                    clipper::build_trim_ffmpeg_args_full(
                        &canonical_source,
                        &tmp_output,
                        single_start,
                        single_end,
                        effective_mode,
                        effective_mute,
                        candidate,
                        fps,
                        profile,
                        resolution,
                        crop_region,
                        hwaccel,
                        filter_accel,
                        audio_track_count,
                        audio_mix,
                        export_speed,
                        target_size_mb,
                        downscale_720p_30fps,
                    )?
                }
            } else {
                clipper::build_trim_ffmpeg_args_full(
                    &canonical_source,
                    &tmp_output,
                    single_start,
                    single_end,
                    effective_mode,
                    effective_mute,
                    candidate,
                    fps,
                    profile,
                    resolution,
                    crop_region,
                    hwaccel,
                    filter_accel,
                    audio_track_count,
                    audio_mix,
                    export_speed,
                    target_size_mb,
                    downscale_720p_30fps,
                )?
            };

            let mut cmd = Command::new(ffmpeg_path);
            cmd.args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            // Keep exports at BELOW_NORMAL_PRIORITY_CLASS so desktop/UI stay responsive.
            crate::ffmpeg::configure_offline_export_command(&mut cmd);

            match cmd.output() {
                Ok(output) if output.status.success() => {
                    succeeded = true;
                    break 'enc_loop;
                }
                Ok(output) => {
                    let _ = std::fs::remove_file(&tmp_output);
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let detail = stderr.trim();
                    last_err = Some(if detail.is_empty() {
                        format!("FFmpeg trim error: {}", output.status)
                    } else {
                        format!("FFmpeg trim error: {detail}")
                    });
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&tmp_output);
                    return Err(format!("Failed to start trim: {err}"));
                }
            }
        }
    }

    if !succeeded {
        let _ = std::fs::remove_file(&tmp_output);
        return Err(last_err.unwrap_or_else(|| "FFmpeg trim failed.".to_string()));
    }

    if actual_overwrite {
        // Windows requires moving existing destination out of the way; retry briefly for sharing locks.
        let backup = dest_path.with_extension(format!("old.{nonce}.bak"));
        let _ = std::fs::remove_file(&backup);
        rename_with_retry(&dest_path, &backup)
            .map_err(|err| format!("Failed to back up original clip: {err}"))?;
        if let Err(err) = rename_with_retry(&tmp_output, &dest_path) {
            let _ = rename_with_retry(&backup, &dest_path);
            let _ = std::fs::remove_file(&tmp_output);
            return Err(format!("Failed to save trimmed clip: {err}"));
        }
        let _ = std::fs::remove_file(&backup);
        remove_cached_sidecars(clips_dir, &dest_path);
        if let Ok(mut cache) = metadata_cache().lock() {
            remove_metadata_cache_path(&mut cache, &dest_path);
            remove_metadata_cache_path(&mut cache, source_path);
        }
    } else {
        rename_with_retry(&tmp_output, &dest_path).map_err(|err| {
            let _ = std::fs::remove_file(&tmp_output);
            format!("Failed to move trimmed clip: {err}")
        })?;
    }

    build_clip_item(ffmpeg_path, clips_dir, &dest_path, true)
}

#[cfg(test)]
pub fn trim_clip(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    source_path: &Path,
    start_secs: f64,
    end_secs: f64,
    overwrite: bool,
) -> Result<ClipItem, String> {
    trim_clip_with_mode(
        ffmpeg_path,
        clips_dir,
        source_path,
        start_secs,
        end_secs,
        overwrite,
        TrimMode::LosslessCopy,
        EncoderKind::Libx264,
        30,
        QualityProfile::High,
        None,
        false,
        None,
        None,
        1.0,
        None,
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffmpeg_duration_and_stream_dimensions() {
        let sample = "  Duration: 00:00:30.04, start: 0.000000, bitrate: 3120 kb/s\n  Stream #0:0(und): Video: h264 (High), yuv420p, 2560x1440 [SAR 1:1 DAR 16:9], 30 fps, 30 tbr";
        assert!((parse_duration_secs(sample).unwrap() - 30.04).abs() < 0.01);
        let (w, h, fps) = parse_video_stream_info(sample);
        assert_eq!(w, Some(2560));
        assert_eq!(h, Some(1440));
        assert_eq!(fps, Some(30.0));
    }

    #[test]
    fn enforces_storage_limit_removing_oldest_clips_and_thumbs() {
        let nonce = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_storage_test_{nonce}"));
        let thumbs = dir.join(THUMBS_DIR_NAME);
        std::fs::create_dir_all(&thumbs).unwrap();

        let old_clip = dir.join("Clip_2026-01-01_00-00-00.mp4");
        let mid_clip = dir.join("Clip_2026-01-02_00-00-00.mp4");
        let new_clip = dir.join("Clip_2026-01-03_00-00-00.mp4");

        std::fs::write(&old_clip, vec![0u8; 4000]).unwrap();
        std::fs::write(thumbs.join("Clip_2026-01-01_00-00-00.jpg"), vec![0u8; 10]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&mid_clip, vec![0u8; 4000]).unwrap();
        std::fs::write(thumbs.join("Clip_2026-01-02_00-00-00.jpg"), vec![0u8; 10]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&new_clip, vec![0u8; 4000]).unwrap();

        let removed = enforce_storage_limit_bytes(&dir, 8500, Some(&new_clip));
        assert_eq!(removed, 1);
        assert!(!old_clip.exists());
        assert!(!thumbs.join("Clip_2026-01-01_00-00-00.jpg").exists());
        assert!(mid_clip.exists());
        assert!(new_clip.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalizes_120_point_waveform_and_handles_silent_audio() {
        // Empty audio yields 120 zeros.
        let empty = normalize_waveform_peaks(&[], WAVEFORM_POINTS);
        assert_eq!(empty.len(), WAVEFORM_POINTS);
        assert!(empty.iter().all(|&v| v == 0.0));

        // Silent PCM yields 120 zeros.
        let silent = vec![0u8; 2400];
        let silent_peaks = normalize_waveform_peaks(&silent, WAVEFORM_POINTS);
        assert_eq!(silent_peaks.len(), WAVEFORM_POINTS);
        assert!(silent_peaks.iter().all(|&v| v == 0.0));

        // 240 samples (2 per bucket): bucket 0 has half-scale, bucket 60 has full i16::MIN.
        let mut pcm = Vec::with_capacity(480);
        for i in 0..240 {
            let sample: i16 = if i == 120 {
                i16::MIN
            } else if i == 0 {
                16_384
            } else {
                0
            };
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
        let peaks = normalize_waveform_peaks(&pcm, WAVEFORM_POINTS);
        assert_eq!(peaks.len(), WAVEFORM_POINTS);
        assert!(peaks.iter().all(|&v| (0.0..=1.0).contains(&v)));
        assert!((peaks[60] - 1.0).abs() < 0.001);
        assert!((peaks[0] - 0.5).abs() < 0.001);
        assert_eq!(peaks[10], 0.0);
    }

    #[test]
    fn builds_and_caches_filmstrip_and_waveform_for_silent_and_audio_mp4() {
        let Some(ffmpeg_path) = crate::ffmpeg::verify_ffmpeg().binary_path() else {
            return;
        };
        let nonce = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_editor_assets_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();

        // Generate a tiny silent (no audio track) 2s video clip.
        let silent_mp4 = dir.join("SilentClip.mp4");
        let status = Command::new(&ffmpeg_path)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=320x180:r=15:d=2",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&silent_mp4)
            .status()
            .unwrap();
        assert!(status.success());

        let assets = get_or_build_editor_timeline_assets(&ffmpeg_path, &dir, &silent_mp4).unwrap();
        assert_eq!(assets.waveform_peaks.len(), WAVEFORM_POINTS);
        assert!(assets.waveform_peaks.iter().all(|&v| v == 0.0));
        assert!(assets.filmstrip_path.is_some());
        let strip = PathBuf::from(assets.filmstrip_path.unwrap());
        assert!(strip.is_file());
        assert!(waveform_cache_path_for(&dir, &silent_mp4).is_file());

        // Second call hits cache cleanly.
        let cached = get_or_build_editor_timeline_assets(&ffmpeg_path, &dir, &silent_mp4).unwrap();
        assert_eq!(cached.waveform_peaks.len(), WAVEFORM_POINTS);
        assert!(cached.filmstrip_path.is_some());

        // Frame PNG export produces a valid PNG inside clips_dir.
        let frame = save_video_frame_png(&ffmpeg_path, &dir, &silent_mp4, 0.5).unwrap();
        assert_eq!(frame.media_kind, MediaKind::Screenshot);
        assert_eq!(frame.width, Some(320));
        assert_eq!(frame.height, Some(180));
        assert!(PathBuf::from(&frame.path).is_file());

        // Deleting clip removes cached strip & waveform JSON too.
        delete_clip(&dir, &silent_mp4).unwrap();
        assert!(!strip.exists());
        assert!(!waveform_cache_path_for(&dir, &silent_mp4).exists());

        // Generate a tiny 2s clip WITH a 440 Hz sine audio track and verify real waveform peaks.
        let audio_mp4 = dir.join("AudioClip.mp4");
        let audio_status = Command::new(&ffmpeg_path)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=green:s=320x180:r=15:d=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-shortest",
            ])
            .arg(&audio_mp4)
            .status()
            .unwrap();
        assert!(audio_status.success());

        let audio_assets = get_or_build_editor_timeline_assets(&ffmpeg_path, &dir, &audio_mp4).unwrap();
        assert_eq!(audio_assets.waveform_peaks.len(), WAVEFORM_POINTS);
        assert!(audio_assets.waveform_peaks.iter().any(|&v| v > 0.9));
        assert!(audio_assets.filmstrip_path.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exports_cut_out_middle_segment_on_real_audio_and_silent_mp4() {
        let Some(ffmpeg_path) = crate::ffmpeg::verify_ffmpeg().binary_path() else {
            return;
        };
        let nonce = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_multiseg_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();

        let audio_mp4 = dir.join("SourceAudio.mp4");
        assert!(Command::new(&ffmpeg_path)
            .args([
                "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "color=c=red:s=320x180:r=15:d=3",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=3",
                "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
                "-c:a", "aac", "-ar", "48000", "-ac", "2", "-shortest",
            ])
            .arg(&audio_mp4)
            .status()
            .unwrap()
            .success());

        let silent_mp4 = dir.join("SourceSilent.mp4");
        assert!(Command::new(&ffmpeg_path)
            .args([
                "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "color=c=black:s=320x180:r=15:d=3",
                "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
            ])
            .arg(&silent_mp4)
            .status()
            .unwrap()
            .success());

        let keep = vec![
            TimeRange { start_secs: 0.0, end_secs: 1.0 },
            TimeRange { start_secs: 2.0, end_secs: 3.0 },
        ];

        // Audio clip cut middle -> ~2.0s output with audio intact.
        let out_audio = trim_clip_with_mode(
            &ffmpeg_path,
            &dir,
            &audio_mp4,
            0.0,
            3.0,
            false,
            TrimMode::FrameAccurate,
            EncoderKind::Libx264,
            15,
            QualityProfile::Balanced,
            Some(keep.clone()),
            false,
            None,
            None,
            1.0,
            None,
            false,
        )
        .unwrap();
        assert!(out_audio.duration_secs >= 1.7 && out_audio.duration_secs <= 2.4);
        assert!(probe_media_metadata(&ffmpeg_path, Path::new(&out_audio.path)).has_audio);

        // Silent clip cut middle -> ~2.0s output without crashing on missing audio.
        let out_silent = trim_clip_with_mode(
            &ffmpeg_path,
            &dir,
            &silent_mp4,
            0.0,
            3.0,
            false,
            TrimMode::FrameAccurate,
            EncoderKind::Libx264,
            15,
            QualityProfile::Balanced,
            Some(keep.clone()),
            false,
            None,
            None,
            1.0,
            None,
            false,
        )
        .unwrap();
        assert!(out_silent.duration_secs >= 1.7 && out_silent.duration_secs <= 2.4);
        assert!(!probe_media_metadata(&ffmpeg_path, Path::new(&out_silent.path)).has_audio);

        // Mute audio option strips audio track cleanly.
        let out_muted = trim_clip_with_mode(
            &ffmpeg_path,
            &dir,
            &audio_mp4,
            0.0,
            3.0,
            false,
            TrimMode::FrameAccurate,
            EncoderKind::Libx264,
            15,
            QualityProfile::Balanced,
            Some(keep),
            true,
            None,
            None,
            1.0,
            None,
            false,
        )
        .unwrap();
        assert!(out_muted.duration_secs >= 1.7 && out_muted.duration_secs <= 2.4);
        assert!(!probe_media_metadata(&ffmpeg_path, Path::new(&out_muted.path)).has_audio);

        // Crop 320×180 center 50% -> exact 160×90 output with audio preserved.
        let cropped = trim_clip_with_mode(
            &ffmpeg_path,
            &dir,
            &audio_mp4,
            0.0,
            2.0,
            false,
            TrimMode::FrameAccurate,
            EncoderKind::Libx264,
            15,
            QualityProfile::Balanced,
            None,
            false,
            Some(CropRegion {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
                effect: crate::clipper::CropEffect::Crop,
                ..Default::default()
            }),
            None,
            1.0,
            None,
            false,
        )
        .unwrap();
        assert_eq!(cropped.width, Some(160));
        assert_eq!(cropped.height, Some(90));
        assert!(cropped.duration_secs >= 1.7 && cropped.duration_secs <= 2.3);
        assert!(probe_media_metadata(&ffmpeg_path, Path::new(&cropped.path)).has_audio);

        // Spotlight keeps original 320×180 resolution.
        let focused = trim_clip_with_mode(
            &ffmpeg_path,
            &dir,
            &audio_mp4,
            0.0,
            2.0,
            false,
            TrimMode::FrameAccurate,
            EncoderKind::Libx264,
            15,
            QualityProfile::Balanced,
            None,
            false,
            Some(CropRegion {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
                effect: crate::clipper::CropEffect::Spotlight,
                ..Default::default()
            }),
            None,
            1.0,
            None,
            false,
        )
        .unwrap();
        assert_eq!(focused.width, Some(320));
        assert_eq!(focused.height, Some(180));
        assert!(probe_media_metadata(&ffmpeg_path, Path::new(&focused.path)).has_audio);

        // Selected-range Spotlight (downscale gblur + fade + enable) preserves resolution & audio.
        let scoped_spot = trim_clip_with_mode(
            &ffmpeg_path,
            &dir,
            &audio_mp4,
            0.0,
            3.0,
            false,
            TrimMode::FrameAccurate,
            EncoderKind::Libx264,
            15,
            QualityProfile::Balanced,
            None,
            false,
            Some(CropRegion {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
                effect: crate::clipper::CropEffect::Spotlight,
                strength: crate::clipper::SpotlightStrength::Soft,
                scope: crate::clipper::CropScope::SelectedRange,
                range_start_secs: Some(0.5),
                range_end_secs: Some(2.0),
            }),
            None,
            1.0,
            None,
            false,
        )
        .unwrap();
        assert_eq!(scoped_spot.width, Some(320));
        assert_eq!(scoped_spot.height, Some(180));
        assert!(scoped_spot.duration_secs >= 2.7 && scoped_spot.duration_secs <= 3.3);
        assert!(probe_media_metadata(&ffmpeg_path, Path::new(&scoped_spot.path)).has_audio);

        // Selected-range Focus Zoom (Crop + SelectedRange) preserves original 320×180 resolution & audio.
        let focus_zoom = trim_clip_with_mode(
            &ffmpeg_path,
            &dir,
            &audio_mp4,
            0.0,
            3.0,
            false,
            TrimMode::FrameAccurate,
            EncoderKind::Libx264,
            15,
            QualityProfile::Balanced,
            None,
            false,
            Some(CropRegion {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
                effect: crate::clipper::CropEffect::Crop,
                scope: crate::clipper::CropScope::SelectedRange,
                range_start_secs: Some(0.5),
                range_end_secs: Some(2.0),
                ..Default::default()
            }),
            None,
            1.0,
            None,
            false,
        )
        .unwrap();
        assert_eq!(focus_zoom.width, Some(320));
        assert_eq!(focus_zoom.height, Some(180));
        assert!(focus_zoom.duration_secs >= 2.7 && focus_zoom.duration_secs <= 3.3);
        assert!(probe_media_metadata(&ffmpeg_path, Path::new(&focus_zoom.path)).has_audio);

        // Target Size real output check (0.6 MB cap on 3s clip).
        let sized = trim_clip_with_mode(
            &ffmpeg_path,
            &dir,
            &audio_mp4,
            0.0,
            3.0,
            false,
            TrimMode::FrameAccurate,
            EncoderKind::Libx264,
            15,
            QualityProfile::Balanced,
            None,
            false,
            None,
            None,
            1.0,
            Some(0.6),
            false,
        )
        .unwrap();
        assert!(sized.size_bytes <= (0.6 * 1024.0 * 1024.0) as u64);
        assert!(sized.file_name.contains("_1mb"));

        // Verify GIF export writes valid GIF inside gifs/.
        let gif = export_gif(&ffmpeg_path, &dir, &audio_mp4, 0.0, 1.5, None, None, 1.0, 480, 15).unwrap();
        assert!(PathBuf::from(&gif.path).is_file());
        assert!(gif.path.contains("gifs"));
        assert!(gif.size_bytes > 0);

        // Verify Spotlight outer area Y luma matches multiplicative brightness (~0.72, NOT crushed to black!).
        let dark_mp4 = dir.join("DarkSource.mp4");
        assert!(Command::new(&ffmpeg_path)
            .args([
                "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "color=c=#383838:s=320x180:r=15:d=1",
                "-c:v", "libx264", "-preset", "ultrafast", "-crf", "0", "-pix_fmt", "yuv420p",
                "-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
            ])
            .arg(&dark_mp4)
            .status()
            .unwrap()
            .success());

        let dark_spot = trim_clip_with_mode(
            &ffmpeg_path,
            &dir,
            &dark_mp4,
            0.0,
            1.0,
            false,
            TrimMode::FrameAccurate,
            EncoderKind::Libx264,
            15,
            QualityProfile::Ultra,
            None,
            true,
            Some(CropRegion {
                x: 0.4,
                y: 0.4,
                width: 0.2,
                height: 0.2,
                effect: crate::clipper::CropEffect::Spotlight,
                strength: crate::clipper::SpotlightStrength::Balanced,
                ..Default::default()
            }),
            None,
            1.0,
            None,
            false,
        )
        .unwrap();

        let y_out = Command::new(&ffmpeg_path)
            .args([
                "-hide_banner", "-loglevel", "info", "-i", &dark_spot.path,
                "-vf", "crop=80:80:0:0,signalstats,metadata=print:file=-",
                "-frames:v", "1", "-f", "null", "-",
            ])
            .output()
            .unwrap();
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&y_out.stdout),
            String::from_utf8_lossy(&y_out.stderr)
        );
        let y_avg: f64 = combined
            .lines()
            .find_map(|line| line.split("YAVG=").nth(1))
            .and_then(|rest| rest.trim().parse().ok())
            .expect("expected YAVG from signalstats");
        // Original #383838 TV-range Y≈63 -> 16 + (63-16)*0.72 ≈ 49.8 (eq crushed it to ~1!).
        assert!(
            (40.0..=58.0).contains(&y_avg),
            "expected multiplicative lutyuv luma near ~50, got {y_avg}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scans_and_prunes_legacy_root_alongside_clips_and_screenshots_subdirs() {
        let nonce = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("clipper_subdirs_test_{nonce}"));
        let (clips_dir, shots_dir) = ensure_media_subdirs(&root).unwrap();
        let legacy_thumbs = root.join(THUMBS_DIR_NAME);
        let new_thumbs = clips_dir.join(THUMBS_DIR_NAME);
        std::fs::create_dir_all(&legacy_thumbs).unwrap();
        std::fs::create_dir_all(&new_thumbs).unwrap();

        let legacy_mp4 = root.join("Legacy_2026-01-01_00-00-00.mp4");
        let legacy_png = root.join("Legacy_2026-01-01_00-00-01.png");
        let new_mp4 = clips_dir.join("New_2026-01-02_00-00-00.mp4");
        let new_png = shots_dir.join("New_2026-01-02_00-00-01.png");
        let dup_named_new_mp4 = clips_dir.join("Legacy_2026-01-01_00-00-00.mp4");

        std::fs::write(&legacy_mp4, vec![0u8; 4000]).unwrap();
        std::fs::write(legacy_thumbs.join("Legacy_2026-01-01_00-00-00.jpg"), vec![0u8; 10])
            .unwrap();
        std::fs::write(&legacy_png, vec![0u8; 50]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&new_mp4, vec![0u8; 4000]).unwrap();
        std::fs::write(new_thumbs.join("New_2026-01-02_00-00-00.jpg"), vec![0u8; 10]).unwrap();
        std::fs::write(&new_png, vec![0u8; 50]).unwrap();
        std::fs::write(&dup_named_new_mp4, vec![0u8; 4000]).unwrap();

        let listed = list_clips(None, &root);
        assert_eq!(listed.len(), 5);
        let ids: std::collections::HashSet<&str> =
            listed.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids.len(), 5);
        assert!(ids.contains("Legacy_2026-01-01_00-00-00.mp4"));
        assert!(ids.contains("clips/Legacy_2026-01-01_00-00-00.mp4"));
        assert!(ids.contains("Legacy_2026-01-01_00-00-01.png"));
        assert!(ids.contains("clips/New_2026-01-02_00-00-00.mp4"));
        assert!(ids.contains("screenshots/New_2026-01-02_00-00-01.png"));

        // Pruning removes oldest legacy MP4 + its legacy .thumbs file while keeping PNGs & newer clips.
        let removed = enforce_storage_limit_bytes(&root, 8500, Some(&new_mp4));
        assert_eq!(removed, 1);
        assert!(!legacy_mp4.exists());
        assert!(!legacy_thumbs.join("Legacy_2026-01-01_00-00-00.jpg").exists());
        assert!(legacy_png.exists());
        assert!(new_mp4.exists());
        assert!(new_png.exists());
        assert!(dup_named_new_mp4.exists());

        // Deleting a clip inside `clips/` removes its own `clips/.thumbs/` sidecar cleanly.
        delete_clip(&root, &new_mp4).unwrap();
        assert!(!new_mp4.exists());
        assert!(!new_thumbs.join("New_2026-01-02_00-00-00.jpg").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scans_and_prunes_recordings_subdir_with_thumbs_and_kind() {
        let nonce = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("clipper_recordings_test_{nonce}"));
        let (clips_dir, shots_dir) = ensure_media_subdirs(&root).unwrap();
        let recs_dir = recordings_subdir(&root);
        let gifs_dir = gifs_subdir(&root);
        assert!(clips_dir.is_dir() && shots_dir.is_dir() && recs_dir.is_dir() && gifs_dir.is_dir());

        let rec_thumbs = recs_dir.join(THUMBS_DIR_NAME);
        std::fs::create_dir_all(&rec_thumbs).unwrap();
        let rec_old = recs_dir.join("Manual_2026-01-01_00-00-00.mp4");
        let rec_old_thumb = rec_thumbs.join("Manual_2026-01-01_00-00-00.jpg");
        let rec_new = recs_dir.join("Manual_2026-01-02_00-00-00.mp4");
        let clip_one = clips_dir.join("Clip_2026-01-02_00-00-01.mp4");

        std::fs::write(&rec_old, vec![0u8; 5000]).unwrap();
        std::fs::write(&rec_old_thumb, vec![0u8; 32]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&rec_new, vec![0u8; 5000]).unwrap();
        std::fs::write(&clip_one, vec![0u8; 5000]).unwrap();

        let listed = list_clips(None, &root);
        assert_eq!(listed.len(), 3);
        let rec_item = listed
            .iter()
            .find(|i| i.id == "recordings/Manual_2026-01-02_00-00-00.mp4")
            .expect("recording item missing");
        assert_eq!(rec_item.media_kind, MediaKind::Recording);
        let clip_item = listed
            .iter()
            .find(|i| i.id == "clips/Clip_2026-01-02_00-00-01.mp4")
            .expect("clip item missing");
        assert_eq!(clip_item.media_kind, MediaKind::Video);

        // Storage limit prunes oldest recording + its recordings/.thumbs file cleanly.
        let removed_ids = enforce_storage_limit_bytes_with_ids(&root, 10_500, Some(&clip_one));
        assert_eq!(removed_ids, vec!["recordings/Manual_2026-01-01_00-00-00.mp4".to_string()]);
        assert!(!rec_old.exists());
        assert!(!rec_old_thumb.exists());
        assert!(rec_new.exists());
        assert!(clip_one.exists());

        // Manual deletion removes sidecar thumbnail inside recordings/.thumbs/.
        let rec_new_thumb = rec_thumbs.join("Manual_2026-01-02_00-00-00.jpg");
        std::fs::write(&rec_new_thumb, vec![0u8; 32]).unwrap();
        delete_clip(&root, &rec_new).unwrap();
        assert!(!rec_new.exists());
        assert!(!rec_new_thumb.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scans_gifs_and_legacy_exports_with_dimensions_and_skips_part_files() {
        let nonce = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("clipper_gifs_scan_{nonce}"));
        let gifs_dir = gifs_subdir(&root);
        let legacy_exports_dir = exports_subdir(&root);
        std::fs::create_dir_all(&gifs_dir).unwrap();
        std::fs::create_dir_all(&legacy_exports_dir).unwrap();

        // Valid GIF89a 480x270 header
        let mut gif_bytes = b"GIF89a".to_vec();
        gif_bytes.extend_from_slice(&480u16.to_le_bytes());
        gif_bytes.extend_from_slice(&270u16.to_le_bytes());
        gif_bytes.extend_from_slice(&[0u8; 4]);

        let current_good = gifs_dir.join("Valorant_2027-01-02.gif");
        let legacy_good = legacy_exports_dir.join("Valorant_2026-12-30.gif");
        let part = gifs_dir.join("Valorant_2027-01-02.part.gif");
        std::fs::write(&current_good, &gif_bytes).unwrap();
        std::fs::write(&legacy_good, &gif_bytes).unwrap();
        std::fs::write(&part, &gif_bytes).unwrap();

        let listed = list_clips(None, &root);
        assert_eq!(listed.len(), 2);
        let new_item = listed
            .iter()
            .find(|i| i.id == "gifs/Valorant_2027-01-02.gif")
            .expect("gifs/ item missing");
        assert_eq!(new_item.media_kind, MediaKind::Gif);
        assert_eq!(new_item.width, Some(480));
        assert_eq!(new_item.height, Some(270));
        assert!(new_item.thumbnail_path.is_some());

        let legacy_item = listed
            .iter()
            .find(|i| i.id == "exports/Valorant_2026-12-30.gif")
            .expect("legacy exports/ item missing");
        assert_eq!(legacy_item.media_kind, MediaKind::Gif);
        assert_eq!(legacy_item.width, Some(480));
        assert_eq!(legacy_item.height, Some(270));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn export_gif_appears_immediately_in_list_clips() {
        let Some(ffmpeg) = crate::ffmpeg::resolve_sidecar_path() else {
            return;
        };
        let nonce = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("clipper_export_gif_scan_{nonce}"));
        let clips_dir = clips_subdir(&root);
        std::fs::create_dir_all(&clips_dir).unwrap();
        let src_mp4 = clips_dir.join("Sample_2026-12-31_15-00-00.mp4");

        let mk = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x180:rate=30:duration=1",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&src_mp4)
            .status()
            .expect("create synthetic mp4");
        assert!(mk.success());

        let exported = export_gif(
            &ffmpeg,
            &root,
            &src_mp4,
            0.0,
            0.8,
            None,
            None,
            1.0,
            320,
            12,
        )
        .expect("export_gif");
        assert!(exported.size_bytes > 500);

        let listed = list_clips(Some(&ffmpeg), &root);
        let gifs: Vec<_> = listed.iter().filter(|i| i.media_kind == MediaKind::Gif).collect();
        assert_eq!(gifs.len(), 1, "expected exported GIF in list_clips, got {gifs:?}");
        assert_eq!(gifs[0].file_name, exported.file_name);
        assert_eq!(gifs[0].width, Some(320));
        assert!(gifs[0].height.unwrap_or(0) > 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn caches_mic_effect_previews_and_cleans_sidecars() {
        let Some(ffmpeg) = crate::ffmpeg::resolve_sidecar_path() else {
            return;
        };
        let nonce = unique_temp_nonce();
        let root = std::env::temp_dir().join(format!("clipper_mic_fx_cache_{nonce}"));
        let clips = clips_subdir(&root);
        std::fs::create_dir_all(&clips).unwrap();
        let src_mp4 = clips.join("Voice_2026-12-31_18-00-00.mp4");

        let mk = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x180:rate=30:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=2",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-shortest",
            ])
            .arg(&src_mp4)
            .status()
            .expect("create synthetic mp4");
        assert!(mk.success());

        for fx in [clipper::MicEffect::Headset2009, clipper::MicEffect::DogshitMic] {
            let t0 = std::time::Instant::now();
            let first = ensure_mic_effect_preview(&ffmpeg, &root, &src_mp4, fx)
                .expect("render mic fx preview");
            let cold_ms = t0.elapsed().as_millis();
            assert!(first.is_file() && std::fs::metadata(&first).unwrap().len() > 500);

            let t1 = std::time::Instant::now();
            let second = ensure_mic_effect_preview(&ffmpeg, &root, &src_mp4, fx)
                .expect("cache hit mic fx preview");
            let warm_ms = t1.elapsed().as_millis();
            assert_eq!(first, second);
            println!("MIC_FX_PREVIEW_CACHE fx={fx:?} cold_ms={cold_ms} warm_ms={warm_ms}");
        }

        let hs_path = mic_effect_audio_cache_path_for(&root, &src_mp4, clipper::MicEffect::Headset2009).unwrap();
        let ds_path = mic_effect_audio_cache_path_for(&root, &src_mp4, clipper::MicEffect::DogshitMic).unwrap();
        let mix_path = mix_audio_cache_path_for(&root, &src_mp4);
        assert!(hs_path.is_file() && ds_path.is_file() && mix_path.is_file());

        remove_cached_sidecars(&root, &src_mp4);
        assert!(!hs_path.exists() && !ds_path.exists() && !mix_path.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn encodes_shfileop_path_without_verbatim_prefix_and_double_null_terminated() {
        let raw = PathBuf::from(r"\\?\E:\Clipper\clips\Test Clip.mp4");
        let wide = encode_shfileop_path(&raw);
        let len = wide.len();
        assert!(len >= 2);
        assert_eq!(wide[len - 1], 0);
        assert_eq!(wide[len - 2], 0);
        let decoded = String::from_utf16_lossy(&wide[..len - 2]);
        assert_eq!(decoded, r"E:\Clipper\clips\Test Clip.mp4");
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Moves a tiny temp file to Windows Recycle Bin to verify SHFileOperationW"]
    fn live_move_to_recycle_bin_verify() {
        let nonce = unique_temp_nonce();
        let root = std::env::temp_dir().join(format!("clipper_recycle_verify_{nonce}"));
        let clips = clips_subdir(&root);
        let thumbs = clips.join(THUMBS_DIR_NAME);
        std::fs::create_dir_all(&thumbs).unwrap();
        let file = clips.join(format!("clipper_recycle_test_{nonce}.mp4"));
        let thumb = thumbs.join(format!("clipper_recycle_test_{nonce}.jpg"));
        std::fs::write(&file, b"recycle-me").unwrap();
        std::fs::write(&thumb, b"thumb").unwrap();

        delete_clip(&root, &file).expect("delete_clip via Recycle Bin");
        assert!(!file.exists(), "source file should be moved out to Recycle Bin");
        assert!(!thumb.exists(), "cached sidecar thumb should be cleaned");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deleting_png_does_not_remove_mp4_sidecars() {
        let nonce = unique_temp_nonce();
        let root = std::env::temp_dir().join(format!("clipper_sidecar_ext_{nonce}"));
        let thumbs = root.join(THUMBS_DIR_NAME);
        std::fs::create_dir_all(&thumbs).unwrap();
        let mp4 = root.join("Shared.mp4");
        let png = root.join("Shared.png");
        let mp4_thumb = thumbs.join("Shared.jpg");
        let mp4_strip = thumbs.join("Shared_strip.jpg");
        std::fs::write(&mp4, b"vid").unwrap();
        std::fs::write(&png, b"img").unwrap();
        std::fs::write(&mp4_thumb, b"jpg").unwrap();
        std::fs::write(&mp4_strip, b"strip").unwrap();

        remove_cached_sidecars(&root, &png);
        assert!(mp4_thumb.is_file());
        assert!(mp4_strip.is_file());

        remove_cached_sidecars(&root, &mp4);
        assert!(!mp4_thumb.exists());
        assert!(!mp4_strip.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn normalizes_overlapping_and_out_of_order_trim_segments() {
        let merged = normalize_trim_segments(
            vec![
                TimeRange { start_secs: 5.0, end_secs: 10.0 },
                TimeRange { start_secs: 1.0, end_secs: 3.0 },
                TimeRange { start_secs: 2.5, end_secs: 4.0 },
                TimeRange { start_secs: 9.0, end_secs: 20.0 },
                TimeRange { start_secs: 4.5, end_secs: 4.55 }, // too short (<0.15s)
            ],
            12.0,
        );
        assert_eq!(merged.len(), 2);
        assert!((merged[0].start_secs - 1.0).abs() < 1e-6);
        assert!((merged[0].end_secs - 4.0).abs() < 1e-6);
        assert!((merged[1].start_secs - 5.0).abs() < 1e-6);
        assert!((merged[1].end_secs - 12.0).abs() < 1e-6);
    }

    #[test]
    fn storage_limit_respects_include_screenshots_flag() {
        let nonce = unique_temp_nonce();
        let root = std::env::temp_dir().join(format!("clipper_storage_scope_{nonce}"));
        let clips = clips_subdir(&root);
        let shots = screenshots_subdir(&root);
        let exports = exports_subdir(&root);
        std::fs::create_dir_all(&clips).unwrap();
        std::fs::create_dir_all(&shots).unwrap();
        std::fs::create_dir_all(&exports).unwrap();

        let old_shot = shots.join("Old_Shot.png");
        let old_gif = exports.join("Old_Clip.gif");
        let new_mp4 = clips.join("New_Clip.mp4");
        std::fs::write(&old_shot, vec![1u8; 5_000]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&old_gif, vec![2u8; 5_000]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&new_mp4, vec![3u8; 5_000]).unwrap();

        // When disabled, screenshots and GIFs are excluded from the budget.
        let removed_off = enforce_storage_limit_bytes_with_options(&root, 6_000, false, Some(&new_mp4));
        assert!(removed_off.is_empty());
        assert!(old_shot.is_file());
        assert!(old_gif.is_file());

        // When enabled, oldest PNG/GIF files are pruned to fit the 6 KB budget while protecting new_mp4.
        let removed_on = enforce_storage_limit_bytes_with_options(&root, 6_000, true, Some(&new_mp4));
        assert_eq!(removed_on.len(), 2);
        assert!(!old_shot.exists());
        assert!(!old_gif.exists());
        assert!(new_mp4.is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn storage_limit_protects_favorites_and_cleans_sidecars_and_cache() {
        let nonce = unique_temp_nonce();
        let root = std::env::temp_dir().join(format!("clipper_storage_fav_{nonce}"));
        let clips = clips_subdir(&root);
        let thumbs = clips.join(THUMBS_DIR_NAME);
        std::fs::create_dir_all(&thumbs).unwrap();

        let fav_clip = clips.join("Old_Favorite.mp4");
        let old_clip = clips.join("Old_Regular.mp4");
        let new_clip = clips.join("New_Regular.mp4");
        let old_thumb = thumbs.join("Old_Regular.jpg");
        let fav_thumb = thumbs.join("Old_Favorite.jpg");
        std::fs::write(&fav_clip, vec![1u8; 5_000]).unwrap();
        std::fs::write(&fav_thumb, b"fav_thumb").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&old_clip, vec![2u8; 5_000]).unwrap();
        std::fs::write(&old_thumb, b"old_thumb").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&new_clip, vec![3u8; 5_000]).unwrap();

        // Seed metadata_cache for old_clip and verify eviction on storage cap pruning.
        if let Ok(mut cache) = metadata_cache().lock() {
            cache.entries.insert(
                strip_verbatim_prefix(&old_clip),
                CachedMediaEntry {
                    size_bytes: 5_000,
                    modified_nanos: 1,
                    metadata: MediaMetadata::default(),
                },
            );
        }

        let mut favs = std::collections::HashSet::new();
        favs.insert(crate::library_meta::normalize_media_id_key(
            &media_item_id(&root, &fav_clip),
        ));

        let removed = enforce_storage_limit_bytes_with_favorites(
            &root,
            10_500,
            false,
            Some(&new_clip),
            Some(&favs),
        );
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0], media_item_id(&root, &old_clip));
        assert!(fav_clip.is_file(), "favorite clip must be preserved");
        assert!(fav_thumb.is_file(), "favorite thumbnail must be preserved");
        assert!(!old_clip.exists(), "oldest non-favorite clip must be pruned");
        assert!(!old_thumb.exists(), "pruned clip thumbnail must be removed");
        assert!(new_clip.is_file());
        if let Ok(cache) = metadata_cache().lock() {
            assert!(
                !cache.entries.contains_key(&strip_verbatim_prefix(&old_clip)),
                "pruned clip must be removed from metadata_cache"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_clip_rejects_directories_non_media_and_thumbs() {
        let nonce = unique_temp_nonce();
        let root = std::env::temp_dir().join(format!("clipper_delete_guard_{nonce}"));
        let clips = clips_subdir(&root);
        let thumbs = root.join(THUMBS_DIR_NAME);
        std::fs::create_dir_all(&clips).unwrap();
        std::fs::create_dir_all(&thumbs).unwrap();

        let txt = clips.join("notes.txt");
        let thumb_png = thumbs.join("shot.png");
        let valid_mp4 = clips.join("clip.mp4");
        std::fs::write(&txt, b"hello").unwrap();
        std::fs::write(&thumb_png, b"png").unwrap();
        std::fs::write(&valid_mp4, b"mp4").unwrap();

        assert!(delete_clip(&root, &root).is_err());
        assert!(delete_clip(&root, &clips).is_err());
        assert!(delete_clip(&root, &thumbs).is_err());
        assert!(delete_clip(&root, &txt).is_err());
        assert!(delete_clip(&root, &thumb_png).is_err());
        assert!(is_allowed_media_delete_path(&root, &valid_mp4.canonicalize().unwrap()).is_ok());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn saves_edited_and_compressed_videos_into_source_category_folder() {
        let nonce = unique_temp_nonce();
        let root = std::env::temp_dir().join(format!("clipper_category_out_{nonce}"));
        let clips = clips_subdir(&root);
        let recs = recordings_subdir(&root);
        std::fs::create_dir_all(&clips).unwrap();
        std::fs::create_dir_all(&recs).unwrap();

        let rec_src = recs.join("javaw_2027-01-01_20-51-18.mp4");
        let clip_src = clips.join("cs2_2027-01-01_20-51-18.mp4");
        let legacy_src = root.join("legacy_clip.mp4");

        // Pure path resolution checks for normal trim & Target Size exports.
        let rec_out_dir = video_output_dir_for_source(&root, &rec_src);
        assert_eq!(rec_out_dir, recs);
        let rec_trim = generate_trimmed_path(&rec_out_dir, &rec_src, None);
        let rec_20mb = generate_trimmed_path(&rec_out_dir, &rec_src, Some(20.0));
        assert_eq!(rec_trim.parent(), Some(recs.as_path()));
        assert_eq!(rec_20mb.parent(), Some(recs.as_path()));
        assert!(rec_20mb.file_name().unwrap().to_string_lossy().ends_with("_20mb.mp4"));
        assert_eq!(video_media_kind_for_path(&root, &rec_trim), MediaKind::Recording);
        assert_eq!(video_media_kind_for_path(&root, &rec_20mb), MediaKind::Recording);

        let clip_out_dir = video_output_dir_for_source(&root, &clip_src);
        assert_eq!(clip_out_dir, clips);
        let clip_trim = generate_trimmed_path(&clip_out_dir, &clip_src, None);
        assert_eq!(clip_trim.parent(), Some(clips.as_path()));
        assert_eq!(video_media_kind_for_path(&root, &clip_trim), MediaKind::Video);

        let legacy_out_dir = video_output_dir_for_source(&root, &legacy_src);
        assert_eq!(legacy_out_dir, clips);
        let legacy_trim = generate_trimmed_path(&legacy_out_dir, &legacy_src, Some(10.0));
        assert_eq!(legacy_trim.parent(), Some(clips.as_path()));
        assert_eq!(video_media_kind_for_path(&root, &legacy_trim), MediaKind::Video);

        // End-to-end FFmpeg trim check for both recordings/ and clips/ sources.
        if let Some(ffmpeg_path) = crate::ffmpeg::resolve_sidecar_path() {
            let gen = Command::new(&ffmpeg_path)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=green:s=320x180:r=15:d=2",
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-pix_fmt",
                    "yuv420p",
                ])
                .arg(&rec_src)
                .status()
                .unwrap();
            assert!(gen.success());
            std::fs::copy(&rec_src, &clip_src).unwrap();

            let rec_item = trim_clip_with_mode(
                &ffmpeg_path,
                &root,
                &rec_src,
                0.0,
                1.0,
                false,
                TrimMode::LosslessCopy,
                EncoderKind::Libx264,
                30,
                QualityProfile::Balanced,
                None,
                true,
                None,
                None,
                1.0,
                None,
                false,
            )
            .unwrap();
            assert_eq!(rec_item.media_kind, MediaKind::Recording);
            assert_eq!(Path::new(&rec_item.path).parent(), Some(recs.as_path()));

            let clip_item = trim_clip_with_mode(
                &ffmpeg_path,
                &root,
                &clip_src,
                0.0,
                1.0,
                false,
                TrimMode::LosslessCopy,
                EncoderKind::Libx264,
                30,
                QualityProfile::Balanced,
                None,
                true,
                None,
                None,
                1.0,
                None,
                false,
            )
            .unwrap();
            assert_eq!(clip_item.media_kind, MediaKind::Video);
            assert_eq!(Path::new(&clip_item.path).parent(), Some(clips.as_path()));
        }

        let _ = std::fs::remove_dir_all(&root);
    }
}
