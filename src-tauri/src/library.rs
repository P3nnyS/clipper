use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::ffmpeg::configure_background_command;

pub const CLIPS_CHANGED_EVENT: &str = "clips-changed";
pub const CLIP_THUMBNAIL_READY_EVENT: &str = "clip-thumbnail-ready";
pub const THUMBS_DIR_NAME: &str = ".thumbs";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    #[default]
    Video,
    Screenshot,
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

#[derive(Debug, Clone, Copy, Default)]
struct MediaMetadata {
    duration_secs: f64,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<f32>,
}

#[derive(Debug, Clone, Copy)]
struct CachedMediaEntry {
    size_bytes: u64,
    modified_nanos: u128,
    metadata: MediaMetadata,
}

fn metadata_cache() -> &'static Mutex<HashMap<PathBuf, CachedMediaEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedMediaEntry>>> = OnceLock::new();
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
    if let Ok(cache) = metadata_cache().lock() {
        if let Some(entry) = cache.get(clip_path) {
            if entry.size_bytes == size_bytes && entry.modified_nanos == modified_nanos {
                return entry.metadata;
            }
        }
    }

    let metadata = probe_media_metadata(ffmpeg_path, clip_path);
    if let Ok(mut cache) = metadata_cache().lock() {
        cache.insert(
            clip_path.to_path_buf(),
            CachedMediaEntry {
                size_bytes,
                modified_nanos,
                metadata,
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

/// Ensures the requested file resides inside `clips_dir` to prevent path traversal operations.
pub fn ensure_path_within_dir(clips_dir: &Path, target: &Path) -> Result<PathBuf, String> {
    let canonical_base = clips_dir
        .canonicalize()
        .map_err(|err| format!("Klip klasörüne erişilemedi: {err}"))?;
    let canonical_target = target
        .canonicalize()
        .map_err(|err| format!("Hedef dosya bulunamadı: {err}"))?;

    if !canonical_target.starts_with(&canonical_base) {
        return Err("Güvenlik ihlali: dosya klip klasörünün dışında.".to_string());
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
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    clips_dir.join(THUMBS_DIR_NAME).join(format!("{stem}.jpg"))
}

fn ensure_thumbs_dir(clips_dir: &Path) -> Result<PathBuf, String> {
    let thumbs_dir = clips_dir.join(THUMBS_DIR_NAME);
    let newly_created = !thumbs_dir.exists();
    std::fs::create_dir_all(&thumbs_dir)
        .map_err(|err| format!("Küçük resim klasörü oluşturulamadı: {err}"))?;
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

pub(crate) fn probe_duration_secs(ffmpeg_path: &Path, media_path: &Path) -> f64 {
    probe_media_metadata(ffmpeg_path, media_path).duration_secs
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
    MediaMetadata {
        duration_secs,
        width,
        height,
        fps,
    }
}

pub fn ensure_thumbnail(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    clip_path: &Path,
    duration_secs: f64,
    force_regenerate: bool,
) -> Option<PathBuf> {
    let thumbs_dir = ensure_thumbs_dir(clips_dir).ok()?;
    let stem = clip_path.file_stem()?.to_str()?;
    let thumb_path = thumbs_dir.join(format!("{stem}.jpg"));

    if !force_regenerate && thumb_path.is_file() {
        return Some(thumb_path);
    }

    let seek_str = if duration_secs > 0.3 { "0.2" } else { "0.0" };

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-ss", seek_str, "-i"])
        .arg(clip_path)
        .args(["-frames:v", "1", "-vf", "scale=640:-2", "-q:v", "4"])
        .arg(&thumb_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_background_command(&mut cmd);

    if cmd.status().ok().is_some_and(|st| st.success()) && thumb_path.is_file() {
        Some(thumb_path)
    } else {
        None
    }
}

pub fn build_screenshot_item(screenshot_path: &Path, width: u32, height: u32) -> Result<ClipItem, String> {
    let file_name = screenshot_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Geçersiz dosya adı.".to_string())?
        .to_string();
    let meta = std::fs::metadata(screenshot_path)
        .map_err(|err| format!("Dosya bilgisi okunamadı: {err}"))?;
    let created_at_unix_secs = meta
        .created()
        .or_else(|_| meta.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path_str = screenshot_path.to_string_lossy().into_owned();

    Ok(ClipItem {
        id: file_name.clone(),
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

/// Builds a `ClipItem` immediately without blocking on thumbnail generation.
pub fn build_clip_item_fast(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    clip_path: &Path,
) -> Result<ClipItem, String> {
    let file_name = clip_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Geçersiz dosya adı.".to_string())?
        .to_string();

    let meta = std::fs::metadata(clip_path)
        .map_err(|err| format!("Dosya bilgisi okunamadı: {err}"))?;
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
        id: file_name.clone(),
        file_name,
        path: clip_path.to_string_lossy().into_owned(),
        media_kind: MediaKind::Video,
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
        .ok_or_else(|| "Geçersiz dosya adı.".to_string())?
        .to_string();

    let meta = std::fs::metadata(clip_path)
        .map_err(|err| format!("Dosya bilgisi okunamadı: {err}"))?;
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
    let thumb = ensure_thumbnail(
        ffmpeg_path,
        clips_dir,
        clip_path,
        media.duration_secs,
        force_thumbnail,
    );

    Ok(ClipItem {
        id: file_name.clone(),
        file_name,
        path: clip_path.to_string_lossy().into_owned(),
        media_kind: MediaKind::Video,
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

    let Ok(entries) = std::fs::read_dir(clips_dir) else {
        return Vec::new();
    };

    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_lowercase();
        if lower.ends_with(".part.mp4") || lower.ends_with(".part.png") {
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
                    id: name.to_string(),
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
                id: name.to_string(),
                file_name: name.to_string(),
                path: path.to_string_lossy().into_owned(),
                media_kind: MediaKind::Video,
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

    items.sort_by(|a, b| {
        b.created_at_unix_secs
            .cmp(&a.created_at_unix_secs)
            .then_with(|| b.file_name.cmp(&a.file_name))
    });
    items
}

pub fn delete_clip(clips_dir: &Path, target_path: &Path) -> Result<(), String> {
    let canonical = ensure_path_within_dir(clips_dir, target_path)?;
    let thumb = thumbnail_path_for(clips_dir, &canonical);
    std::fs::remove_file(&canonical)
        .map_err(|err| format!("Klip silinemedi: {err}"))?;
    if thumb.is_file() {
        let _ = std::fs::remove_file(thumb);
    }
    if let Ok(mut cache) = metadata_cache().lock() {
        cache.remove(&canonical);
        cache.remove(target_path);
    }
    Ok(())
}

/// Removes the oldest clips (and matching `.thumbs/*.jpg` files) until total folder size
/// fits within `max_storage_gb` (`0` = disabled). Never removes `protected_path`.
pub fn enforce_storage_limit(
    clips_dir: &Path,
    max_storage_gb: u32,
    protected_path: Option<&Path>,
) -> usize {
    if max_storage_gb == 0 {
        return 0;
    }
    let limit_bytes = u64::from(max_storage_gb) * 1024 * 1024 * 1024;
    enforce_storage_limit_bytes(clips_dir, limit_bytes, protected_path)
}

pub fn enforce_storage_limit_bytes(
    clips_dir: &Path,
    limit_bytes: u64,
    protected_path: Option<&Path>,
) -> usize {
    if !clips_dir.exists() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(clips_dir) else {
        return 0;
    };

    let protected_canon = protected_path.and_then(|p| p.canonicalize().ok());
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_lowercase();
        if !lower.ends_with(".mp4") || lower.ends_with(".part.mp4") {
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

    if total_bytes <= limit_bytes {
        return 0;
    }

    // Oldest first so we prune aged clips while preserving recent highlights.
    files.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.file_name().cmp(&b.0.file_name())));

    let mut removed = 0usize;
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
        let thumb = thumbnail_path_for(clips_dir, &path);
        if std::fs::remove_file(&path).is_ok() {
            if thumb.is_file() {
                let _ = std::fs::remove_file(thumb);
            }
            total_bytes = total_bytes.saturating_sub(size);
            removed += 1;
        }
    }

    removed
}

pub fn reveal_in_explorer(target_path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        if !target_path.exists() {
            return Err("Dosya veya klasör bulunamadı.".to_string());
        }
        let mut cmd = Command::new("explorer.exe");
        if target_path.is_file() {
            cmd.arg(format!("/select,{}", target_path.display()));
        } else {
            cmd.arg(target_path);
        }
        cmd.spawn()
            .map_err(|err| format!("Dosya Gezgini açılamadı: {err}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = target_path;
        Err("Dosya Gezgini yalnızca Windows üzerinde desteklenir.".to_string())
    }
}

fn generate_trimmed_path(clips_dir: &Path, source_path: &Path) -> PathBuf {
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Clip");
    let first = clips_dir.join(format!("{stem}_trim.mp4"));
    if !first.exists() {
        return first;
    }
    for idx in 2..=999 {
        let candidate = clips_dir.join(format!("{stem}_trim_{idx}.mp4"));
        if !candidate.exists() {
            return candidate;
        }
    }
    clips_dir.join(format!("{stem}_trim_new.mp4"))
}

/// Losslessly trims a clip (`-c copy`) to `[start_secs, end_secs]`.
pub fn trim_clip(
    ffmpeg_path: &Path,
    clips_dir: &Path,
    source_path: &Path,
    start_secs: f64,
    end_secs: f64,
    overwrite: bool,
) -> Result<ClipItem, String> {
    if !start_secs.is_finite() || !end_secs.is_finite() || start_secs < 0.0 || end_secs - start_secs < 0.2 {
        return Err("Geçersiz kırpma aralığı (en az 0.2 saniye seçilmelidir).".to_string());
    }

    let canonical_source = ensure_path_within_dir(clips_dir, source_path)?;
    let dest_path = if overwrite {
        canonical_source.clone()
    } else {
        generate_trimmed_path(clips_dir, &canonical_source)
    };

    let tmp_output = clips_dir.join(format!(
        "{}.trim.part.mp4",
        dest_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("clip")
    ));

    let start_str = format!("{start_secs:.3}");
    let end_str = format!("{end_secs:.3}");

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-ss",
        &start_str,
        "-to",
        &end_str,
        "-i",
    ])
    .arg(&canonical_source)
    .args([
        "-c",
        "copy",
        "-avoid_negative_ts",
        "make_zero",
        "-movflags",
        "+faststart",
    ])
    .arg(&tmp_output)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let output = cmd.output().map_err(|err| {
        let _ = std::fs::remove_file(&tmp_output);
        format!("Kırpma işlemi başlatılamadı: {err}")
    })?;

    if !output.status.success() {
        let _ = std::fs::remove_file(&tmp_output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("FFmpeg kırpma hatası: {}", output.status)
        } else {
            format!("FFmpeg kırpma hatası: {detail}")
        });
    }

    if overwrite {
        // Windows requires removing existing destination before renaming on some FS drivers.
        let backup = dest_path.with_extension("old.bak");
        let _ = std::fs::remove_file(&backup);
        std::fs::rename(&dest_path, &backup)
            .map_err(|err| format!("Orijinal klip yedeklenemedi: {err}"))?;
        if let Err(err) = std::fs::rename(&tmp_output, &dest_path) {
            let _ = std::fs::rename(&backup, &dest_path);
            let _ = std::fs::remove_file(&tmp_output);
            return Err(format!("Kırpılmış klip kaydedilemedi: {err}"));
        }
        let _ = std::fs::remove_file(&backup);
    } else {
        std::fs::rename(&tmp_output, &dest_path).map_err(|err| {
            let _ = std::fs::remove_file(&tmp_output);
            format!("Kırpılmış klip taşınamadı: {err}")
        })?;
    }

    build_clip_item(ffmpeg_path, clips_dir, &dest_path, true)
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
}
