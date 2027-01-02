use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::library::{self, MediaKind};
use crate::settings::{self, BackupMode, CloudBackupSettings};
use crate::state::AppState;

pub const BACKUP_STATUS_EVENT: &str = "backup-status-changed";
const BACKUP_SUBDIR_NAME: &str = "Clipper Backup";
const MTIME_MATCH_TOLERANCE_SECS: u64 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedCloudFolder {
    pub provider_id: String,
    pub display_name: String,
    pub root_path: String,
    pub suggested_target_dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupFileOutcome {
    Copied,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSyncReport {
    pub copied: usize,
    pub skipped: usize,
    pub errors: usize,
    pub last_error: Option<String>,
    pub last_sync_unix_secs: u64,
}

#[derive(Default)]
pub struct BackupManager {
    last_report: Mutex<Option<BackupSyncReport>>,
}

impl BackupManager {
    pub fn set_last_report(&self, report: BackupSyncReport) {
        if let Ok(mut guard) = self.last_report.lock() {
            *guard = Some(report);
        }
    }

    pub fn last_report(&self) -> Option<BackupSyncReport> {
        self.last_report.lock().ok().and_then(|g| g.clone())
    }
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn normalize_comparable_path(path: &Path) -> PathBuf {
    let resolved = if path.exists() {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    } else {
        // Resolve the nearest existing ancestor so `..` or symlinked parents are caught even
        // when `<CloudRoot>\Clipper Backup` does not exist yet.
        let mut tail: Vec<std::ffi::OsString> = Vec::new();
        let mut cur = path;
        let base = loop {
            if cur.exists() {
                break cur.canonicalize().unwrap_or_else(|_| cur.to_path_buf());
            }
            if let Some(name) = cur.file_name() {
                tail.push(name.to_os_string());
            }
            match cur.parent() {
                Some(p) if !p.as_os_str().is_empty() && p != cur => cur = p,
                _ => break path.to_path_buf(),
            }
        };
        let mut out = base;
        for part in tail.into_iter().rev() {
            out.push(part);
        }
        out
    };

    let raw = resolved.to_string_lossy();
    let stripped = raw.strip_prefix("\\\\?\\").unwrap_or(&raw);
    let cleaned = stripped.replace('/', "\\");
    let trimmed = if cleaned.len() > 3 {
        cleaned.trim_end_matches('\\')
    } else {
        cleaned.as_str()
    };
    PathBuf::from(trimmed.to_ascii_lowercase())
}

fn paths_overlap_or_match(a: &Path, b: &Path) -> bool {
    let na = normalize_comparable_path(a);
    let nb = normalize_comparable_path(b);
    na == nb || na.starts_with(&nb) || nb.starts_with(&na)
}

/// Validates a user-selected backup folder:
/// - rejects empty strings, UNC network shares, drive roots (`C:\`), and Windows system folders
/// - rejects any folder identical to, inside, or an ancestor of `clips_dir` (loop prevention)
pub fn validate_backup_target_dir(clips_dir: &Path, raw_target: &str) -> Result<PathBuf, String> {
    let trimmed = raw_target.trim();
    if trimmed.is_empty() {
        return Err("Backup folder cannot be empty.".to_string());
    }
    if settings::is_unc_path(trimmed) {
        return Err("Network UNC paths are not allowed for backup.".to_string());
    }
    // Reuse core storage-dir checks (drive root, Windows/Program Files/ProgramData).
    settings::validate_clips_dir_path(trimmed)
        .map_err(|_| "Backup folder cannot be a drive root or system directory.".to_string())?;

    let cleaned = trimmed.strip_prefix("\\\\?\\").unwrap_or(trimmed);
    let target = PathBuf::from(cleaned);
    if !clips_dir.as_os_str().is_empty() && paths_overlap_or_match(&target, clips_dir) {
        return Err(
            "Backup folder cannot be the same as, inside, or a parent of your storage folder."
                .to_string(),
        );
    }

    Ok(target)
}

fn unique_backup_nonce() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn file_mtime_secs(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

fn is_allowed_backup_file(clips_dir: &Path, canonical_src: &Path) -> Result<PathBuf, String> {
    if !canonical_src.is_file() {
        return Err("Source path is not a file.".to_string());
    }
    let canonical_root = clips_dir
        .canonicalize()
        .map_err(|err| format!("Failed to access storage folder: {err}"))?;
    let rel = canonical_src
        .strip_prefix(&canonical_root)
        .map_err(|_| "Security violation: file is outside the storage folder.".to_string())?;

    if rel.components().any(|c| match c {
        Component::Normal(name) => name
            .to_string_lossy()
            .eq_ignore_ascii_case(library::THUMBS_DIR_NAME),
        _ => false,
    }) {
        return Err("Thumbnail cache files are not backed up.".to_string());
    }

    let name_lower = canonical_src
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if name_lower.ends_with(".part.mp4")
        || name_lower.ends_with(".part.png")
        || name_lower.ends_with(".part.gif")
    {
        return Err("Incomplete temporary files are not backed up.".to_string());
    }

    let ext = canonical_src
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(ext.as_str(), "mp4" | "png" | "gif") {
        return Err("Only .mp4, .png, and .gif files can be backed up.".to_string());
    }

    Ok(rel.to_path_buf())
}

/// Evaluates whether a media item should be copied according to the user's backup settings.
pub fn should_backup_media(
    cfg: &CloudBackupSettings,
    media_kind: MediaKind,
    is_favorite: bool,
    for_sync_now: bool,
) -> bool {
    if cfg.target_dir.trim().is_empty() {
        return false;
    }
    if !for_sync_now && !cfg.enabled {
        return false;
    }

    let category_allowed = match media_kind {
        MediaKind::Recording => cfg.include_recordings,
        MediaKind::Screenshot => cfg.include_screenshots,
        MediaKind::Gif => cfg.include_gifs,
        MediaKind::Video => cfg.include_clips,
    };
    if !category_allowed {
        return false;
    }

    match cfg.mode {
        BackupMode::FavoritesOnly => is_favorite,
        BackupMode::AllNew => true,
        BackupMode::ManualOnly => for_sync_now,
    }
}

/// Maps legacy `exports/<file>.gif` relative paths onto the new `gifs/<file>.gif` backup folder.
fn map_backup_dest_rel_path(rel_path: &Path) -> PathBuf {
    let mut components = rel_path.components();
    if let Some(Component::Normal(first)) = components.next() {
        let is_legacy_exports = first
            .to_string_lossy()
            .eq_ignore_ascii_case(library::EXPORTS_SUBDIR);
        let is_gif = rel_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("gif"))
            .unwrap_or(false);
        if is_legacy_exports && is_gif {
            let mut mapped = PathBuf::from(library::GIFS_SUBDIR);
            for rest in components {
                mapped.push(rest);
            }
            return mapped;
        }
    }
    rel_path.to_path_buf()
}

/// Atomically copies a single media file from `clips_dir` into `target_dir` preserving its
/// subfolder (`clips/`, `recordings/`, `screenshots/`, `gifs/`). Legacy `exports/*.gif` files
/// are mapped into `gifs/` on the backup destination.
///
/// - Skips files whose size and mtime (within 2s tolerance) already match (`Skipped`).
/// - Writes to a sibling `.part` file, calls `sync_all()`, then atomically renames.
/// - One-way safe: never removes files from `target_dir`.
pub fn backup_single_file(
    clips_dir: &Path,
    target_dir_raw: &str,
    source_path: &Path,
) -> Result<BackupFileOutcome, String> {
    let target_dir = validate_backup_target_dir(clips_dir, target_dir_raw)?;
    let canonical_src = library::ensure_path_within_dir(clips_dir, source_path)?;
    let rel_path = is_allowed_backup_file(clips_dir, &canonical_src)?;
    let dest_rel_path = map_backup_dest_rel_path(&rel_path);
    let src_meta = std::fs::metadata(&canonical_src)
        .map_err(|err| format!("Failed to read source file metadata: {err}"))?;

    let dest_path = target_dir.join(&dest_rel_path);
    if dest_path.is_file() {
        if let Ok(dst_meta) = std::fs::metadata(&dest_path) {
            let same_size = src_meta.len() == dst_meta.len();
            let same_mtime = match (file_mtime_secs(&src_meta), file_mtime_secs(&dst_meta)) {
                (Some(s), Some(d)) => s.abs_diff(d) <= MTIME_MATCH_TOLERANCE_SECS,
                _ => false,
            };
            if same_size && same_mtime {
                return Ok(BackupFileOutcome::Skipped);
            }
        }
    }

    let parent = dest_path
        .parent()
        .ok_or_else(|| "Invalid backup destination path.".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|err| format!("Failed to create backup subfolder: {err}"))?;

    let stem = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("backup");
    let nonce = unique_backup_nonce();
    let part_path = parent.join(format!(".{stem}.{nonce}.part"));

    let copy_res = (|| -> Result<(), String> {
        let mut src = std::fs::File::open(&canonical_src)
            .map_err(|err| format!("Failed to open source file: {err}"))?;
        let mut dst = std::fs::File::create(&part_path)
            .map_err(|err| format!("Failed to create temporary backup file: {err}"))?;
        std::io::copy(&mut src, &mut dst)
            .map_err(|err| format!("Failed to copy media file to backup folder: {err}"))?;
        dst.sync_all()
            .map_err(|err| format!("Failed to flush backup file: {err}"))?;
        Ok(())
    })();

    if let Err(err) = copy_res {
        let _ = std::fs::remove_file(&part_path);
        return Err(err);
    }

    if let Err(err) = std::fs::rename(&part_path, &dest_path) {
        let _ = std::fs::remove_file(&part_path);
        return Err(format!("Failed to finalize backup file: {err}"));
    }

    Ok(BackupFileOutcome::Copied)
}

fn collect_backup_candidates(clips_dir: &Path) -> Vec<(PathBuf, String, MediaKind)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let scan_dirs = [
        (clips_dir.to_path_buf(), false),
        (library::clips_subdir(clips_dir), false),
        (library::recordings_subdir(clips_dir), false),
        (library::screenshots_subdir(clips_dir), false),
        (library::gifs_subdir(clips_dir), true),
        (library::exports_subdir(clips_dir), true),
    ];

    for (dir, is_gif_dir) in scan_dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if let Ok(canon) = path.canonicalize() {
                if !seen.insert(canon) {
                    continue;
                }
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".part.mp4")
                || lower.ends_with(".part.png")
                || lower.ends_with(".part.gif")
            {
                continue;
            }
            let kind = if lower.ends_with(".mp4") {
                library::video_media_kind_for_path(clips_dir, &path)
            } else if lower.ends_with(".png") {
                MediaKind::Screenshot
            } else if is_gif_dir && lower.ends_with(".gif") {
                MediaKind::Gif
            } else {
                continue;
            };
            let id = library::media_item_id(clips_dir, &path);
            out.push((path, id, kind));
        }
    }
    out
}

pub fn sync_backup_now(
    clips_dir: &Path,
    cfg: &CloudBackupSettings,
    favorite_ids: &HashSet<String>,
) -> Result<BackupSyncReport, String> {
    let _ = validate_backup_target_dir(clips_dir, &cfg.target_dir)?;
    let candidates = collect_backup_candidates(clips_dir);
    let mut copied = 0usize;
    let mut skipped = 0usize;
    let mut errors = 0usize;
    let mut last_error: Option<String> = None;

    for (path, id, kind) in candidates {
        let is_fav = favorite_ids.contains(&id);
        if !should_backup_media(cfg, kind, is_fav, true) {
            continue;
        }
        match backup_single_file(clips_dir, &cfg.target_dir, &path) {
            Ok(BackupFileOutcome::Copied) => copied += 1,
            Ok(BackupFileOutcome::Skipped) => skipped += 1,
            Err(err) => {
                errors += 1;
                last_error = Some(err);
            }
        }
    }

    Ok(BackupSyncReport {
        copied,
        skipped,
        errors,
        last_error,
        last_sync_unix_secs: unix_now_secs(),
    })
}

pub fn backup_selected_files(
    clips_dir: &Path,
    cfg: &CloudBackupSettings,
    paths: &[PathBuf],
) -> Result<BackupSyncReport, String> {
    let _ = validate_backup_target_dir(clips_dir, &cfg.target_dir)?;
    let mut copied = 0usize;
    let mut skipped = 0usize;
    let mut errors = 0usize;
    let mut last_error: Option<String> = None;

    for path in paths {
        match backup_single_file(clips_dir, &cfg.target_dir, path) {
            Ok(BackupFileOutcome::Copied) => copied += 1,
            Ok(BackupFileOutcome::Skipped) => skipped += 1,
            Err(err) => {
                errors += 1;
                last_error = Some(err);
            }
        }
    }

    Ok(BackupSyncReport {
        copied,
        skipped,
        errors,
        last_error,
        last_sync_unix_secs: unix_now_secs(),
    })
}

/// Spawns a non-blocking background backup for a newly finalized media item (`F9`/`F7`/`F10`)
/// when `cloud_backup.enabled` and `mode == AllNew`.
pub fn maybe_auto_backup_on_save(app: &AppHandle, media_path: &Path, media_kind: MediaKind) {
    let settings = app.state::<AppState>().current_settings();
    let cfg = settings.cloud_backup;
    if !cfg.enabled || cfg.mode != BackupMode::AllNew {
        return;
    }
    if !should_backup_media(&cfg, media_kind, false, false) {
        return;
    }
    let clips_dir = PathBuf::from(settings.clips_dir);
    let source = media_path.to_path_buf();
    let app_bg = app.clone();
    tauri::async_runtime::spawn(async move {
        let res = tokio::task::spawn_blocking(move || {
            backup_single_file(&clips_dir, &cfg.target_dir, &source)
        })
        .await;
        match res {
            Ok(Ok(outcome)) => {
                let report = BackupSyncReport {
                    copied: usize::from(outcome == BackupFileOutcome::Copied),
                    skipped: usize::from(outcome == BackupFileOutcome::Skipped),
                    errors: 0,
                    last_error: None,
                    last_sync_unix_secs: unix_now_secs(),
                };
                if let Some(mgr) = app_bg.try_state::<BackupManager>() {
                    mgr.set_last_report(report.clone());
                }
                let _ = app_bg.emit(BACKUP_STATUS_EVENT, report);
            }
            Ok(Err(err)) => {
                crate::logger::warn(&format!("Auto backup failed: {err}"));
                let report = BackupSyncReport {
                    copied: 0,
                    skipped: 0,
                    errors: 1,
                    last_error: Some(err),
                    last_sync_unix_secs: unix_now_secs(),
                };
                if let Some(mgr) = app_bg.try_state::<BackupManager>() {
                    mgr.set_last_report(report.clone());
                }
                let _ = app_bg.emit(BACKUP_STATUS_EVENT, report);
            }
            Err(_) => {}
        }
    });
}

/// Spawns a non-blocking background backup for media IDs newly marked as Favorite when
/// `cloud_backup.enabled` and `mode == FavoritesOnly`.
pub fn maybe_auto_backup_on_favorites(app: &AppHandle, ids: Vec<String>) {
    if ids.is_empty() {
        return;
    }
    let settings = app.state::<AppState>().current_settings();
    let cfg = settings.cloud_backup;
    if !cfg.enabled || cfg.mode != BackupMode::FavoritesOnly || cfg.target_dir.trim().is_empty() {
        return;
    }
    let clips_dir = PathBuf::from(settings.clips_dir);
    let mut paths = Vec::new();
    for id in ids {
        let candidate = clips_dir.join(id.replace('/', std::path::MAIN_SEPARATOR_STR));
        let lower = id.to_ascii_lowercase();
        let kind = if lower.ends_with(".mp4") {
            library::video_media_kind_for_path(&clips_dir, &candidate)
        } else if lower.ends_with(".png") {
            MediaKind::Screenshot
        } else if lower.ends_with(".gif") {
            MediaKind::Gif
        } else {
            continue;
        };
        if should_backup_media(&cfg, kind, true, false) {
            paths.push(candidate);
        }
    }
    if paths.is_empty() {
        return;
    }

    let app_bg = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Ok(Ok(report)) = tokio::task::spawn_blocking(move || {
            backup_selected_files(&clips_dir, &cfg, &paths)
        })
        .await
        {
            if let Some(mgr) = app_bg.try_state::<BackupManager>() {
                mgr.set_last_report(report.clone());
            }
            let _ = app_bg.emit(BACKUP_STATUS_EVENT, report);
        }
    });
}

fn parse_dropbox_info_paths(json_text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_text) else {
        return out;
    };
    for key in ["personal", "business"] {
        if let Some(p) = val
            .get(key)
            .and_then(|o| o.get("path"))
            .and_then(|v| v.as_str())
        {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                out.push(PathBuf::from(trimmed));
            }
        }
    }
    out
}

#[cfg(windows)]
fn fixed_drive_roots() -> Vec<PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};

    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    let mut roots = Vec::new();
    for idx in 0..26u8 {
        if (mask & (1u32 << idx)) == 0 {
            continue;
        }
        let letter = (b'A' + idx) as char;
        let root_str = format!("{letter}:\\");
        let wide: Vec<u16> = root_str.encode_utf16().chain(std::iter::once(0)).collect();
        // Never touch DRIVE_REMOTE (network shares) so detection can never stall.
        if unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) } == DRIVE_FIXED {
            roots.push(PathBuf::from(root_str));
        }
    }
    roots
}

#[cfg(not(windows))]
fn fixed_drive_roots() -> Vec<PathBuf> {
    Vec::new()
}

/// Scans standard local desktop cloud-sync directories (read-only, zero network calls)
/// and returns clickable suggestions pointing to `<CloudRoot>\Clipper Backup`.
pub fn detect_cloud_folders() -> Vec<DetectedCloudFolder> {
    let mut found = Vec::new();
    let mut seen_roots = HashSet::new();

    let mut push_candidate = |provider_id: &str, display_name: &str, root: PathBuf| {
        let raw = root.to_string_lossy();
        if raw.trim().is_empty() || settings::is_unc_path(&raw) || !root.is_dir() {
            return;
        }
        let key = normalize_comparable_path(&root)
            .to_string_lossy()
            .into_owned();
        if !seen_roots.insert(key) {
            return;
        }
        let suggested = root.join(BACKUP_SUBDIR_NAME);
        found.push(DetectedCloudFolder {
            provider_id: provider_id.to_string(),
            display_name: display_name.to_string(),
            root_path: root.to_string_lossy().into_owned(),
            suggested_target_dir: suggested.to_string_lossy().into_owned(),
        });
    };

    let home = std::env::var("USERPROFILE").ok().map(PathBuf::from);

    // OneDrive
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                push_candidate("onedrive", "OneDrive", PathBuf::from(trimmed));
            }
        }
    }

    // Google Drive
    if let Some(ref h) = home {
        push_candidate("gdrive", "Google Drive", h.join("Google Drive"));
    }
    for drive in fixed_drive_roots() {
        for sub in ["My Drive", "Drive'ım"] {
            push_candidate("gdrive", "Google Drive", drive.join(sub));
        }
    }

    // Dropbox
    for env_var in ["APPDATA", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(env_var) {
            let info_path = PathBuf::from(base).join("Dropbox").join("info.json");
            if let Ok(text) = std::fs::read_to_string(&info_path) {
                for p in parse_dropbox_info_paths(&text) {
                    push_candidate("dropbox", "Dropbox", p);
                }
            }
        }
    }
    if let Some(ref h) = home {
        push_candidate("dropbox", "Dropbox", h.join("Dropbox"));
    }

    // iCloud Drive
    if let Some(ref h) = home {
        push_candidate("icloud", "iCloud Drive", h.join("iCloudDrive"));
    }

    // MEGA
    if let Some(ref h) = home {
        push_candidate("mega", "MEGA", h.join("MEGA"));
    }

    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_dir(prefix: &str) -> PathBuf {
        let nonce = unique_backup_nonce();
        let dir = std::env::temp_dir().join(format!("{prefix}_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rejects_unsafe_and_overlapping_backup_target_dirs() {
        let root = unique_dir("clipper_backup_val_root");
        let clips = library::clips_subdir(&root);
        let safe_target = unique_dir("clipper_backup_val_safe");
        std::fs::create_dir_all(&clips).unwrap();

        // Reject empty, UNC, drive root, system directories.
        assert!(validate_backup_target_dir(&root, "").is_err());
        assert!(validate_backup_target_dir(&root, "   ").is_err());
        assert!(validate_backup_target_dir(&root, r"\\server\share\backup").is_err());
        assert!(validate_backup_target_dir(&root, r"C:\").is_err());
        assert!(validate_backup_target_dir(&root, r"C:\Windows\Temp").is_err());
        assert!(validate_backup_target_dir(&root, r"C:\Program Files\ClipperBackup").is_err());

        // Reject identical, inside, and ancestor of clips_dir (prevents infinite copy loops).
        assert!(validate_backup_target_dir(&root, &root.to_string_lossy()).is_err());
        assert!(validate_backup_target_dir(&root, &clips.to_string_lossy()).is_err());
        assert!(
            validate_backup_target_dir(&root, &root.join("nested").join("backup").to_string_lossy())
                .is_err()
        );
        if let Some(parent) = root.parent() {
            assert!(validate_backup_target_dir(&root, &parent.to_string_lossy()).is_err());
        }

        // Accept separate local target folder (including not-yet-created child).
        assert!(validate_backup_target_dir(&root, &safe_target.to_string_lossy()).is_ok());
        assert!(
            validate_backup_target_dir(
                &root,
                &safe_target.join("Clipper Backup").to_string_lossy()
            )
            .is_ok()
        );

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&safe_target);
    }

    #[test]
    fn backs_up_atomically_skips_unchanged_and_preserves_subfolders() {
        let root = unique_dir("clipper_backup_copy_root");
        let target = unique_dir("clipper_backup_copy_dst");
        let clips = library::clips_subdir(&root);
        let recs = library::recordings_subdir(&root);
        let shots = library::screenshots_subdir(&root);
        let thumbs = clips.join(library::THUMBS_DIR_NAME);
        std::fs::create_dir_all(&thumbs).unwrap();
        std::fs::create_dir_all(&recs).unwrap();
        std::fs::create_dir_all(&shots).unwrap();

        let clip_file = clips.join("Game_2027-01-02_00-00-01.mp4");
        let rec_file = recs.join("Session_2027-01-02_00-00-02.mp4");
        let shot_file = shots.join("Desk_2027-01-02_00-00-03.png");
        let thumb_file = thumbs.join("Game_2027-01-02_00-00-01.jpg");
        std::fs::write(&clip_file, b"video-clip-bytes").unwrap();
        std::fs::write(&rec_file, b"recording-bytes").unwrap();
        std::fs::write(&shot_file, b"png-bytes").unwrap();
        std::fs::write(&thumb_file, b"thumb-bytes").unwrap();

        let target_str = target.to_string_lossy().into_owned();
        // First copy succeeds and writes inside preserved subfolder structure.
        assert_eq!(
            backup_single_file(&root, &target_str, &clip_file).unwrap(),
            BackupFileOutcome::Copied
        );
        let dst_clip = target.join("clips").join("Game_2027-01-02_00-00-01.mp4");
        assert!(dst_clip.is_file());
        assert_eq!(std::fs::read(&dst_clip).unwrap(), b"video-clip-bytes");

        // Second copy of unchanged file is skipped (zero duplicate writes).
        assert_eq!(
            backup_single_file(&root, &target_str, &clip_file).unwrap(),
            BackupFileOutcome::Skipped
        );

        // .thumbs files are rejected.
        assert!(backup_single_file(&root, &target_str, &thumb_file).is_err());

        // One-way guarantee: deleting local clip never deletes the backup copy.
        std::fs::remove_file(&clip_file).unwrap();
        assert!(dst_clip.is_file());

        // Sync skips remaining non-favorite when mode == FavoritesOnly, copies when favorited.
        std::fs::write(&clip_file, b"video-clip-bytes").unwrap();
        let cfg_fav = CloudBackupSettings {
            enabled: true,
            target_dir: target_str.clone(),
            provider_hint: "custom".to_string(),
            mode: BackupMode::FavoritesOnly,
            include_clips: true,
            include_recordings: false,
            include_screenshots: true,
            include_gifs: true,
        };
        let mut favs = HashSet::new();
        favs.insert(library::media_item_id(&root, &shot_file));
        let report_fav = sync_backup_now(&root, &cfg_fav, &favs).unwrap();
        assert_eq!(report_fav.copied, 1); // only favorite screenshot
        assert_eq!(report_fav.errors, 0);
        assert!(target.join("screenshots").join("Desk_2027-01-02_00-00-03.png").is_file());
        assert!(!target.join("recordings").join("Session_2027-01-02_00-00-02.mp4").exists());

        // Second sync with same favorites skips cleanly.
        let report_fav2 = sync_backup_now(&root, &cfg_fav, &favs).unwrap();
        assert_eq!(report_fav2.copied, 0);
        assert_eq!(report_fav2.skipped, 1);

        // GIF exports (new gifs/ and legacy exports/) both back up into target\gifs\,
        // obey include_gifs, and skip duplicates.
        let gifs = library::gifs_subdir(&root);
        let legacy_exports = library::exports_subdir(&root);
        std::fs::create_dir_all(&gifs).unwrap();
        std::fs::create_dir_all(&legacy_exports).unwrap();
        let gif_file = gifs.join("Highlight_2027-01-02_00-00-04.gif");
        let legacy_gif = legacy_exports.join("Legacy_2026-12-30_00-00-01.gif");
        std::fs::write(&gif_file, b"GIF89a-demo").unwrap();
        std::fs::write(&legacy_gif, b"GIF89a-legacy").unwrap();
        favs.insert(library::media_item_id(&root, &gif_file));
        favs.insert(library::media_item_id(&root, &legacy_gif));

        let mut cfg_no_gif = cfg_fav.clone();
        cfg_no_gif.include_gifs = false;
        let rep_no_gif = sync_backup_now(&root, &cfg_no_gif, &favs).unwrap();
        assert_eq!(rep_no_gif.copied, 0);
        assert!(!target.join("gifs").join("Highlight_2027-01-02_00-00-04.gif").exists());
        assert!(!target.join("gifs").join("Legacy_2026-12-30_00-00-01.gif").exists());
        assert!(!target.join("exports").join("Legacy_2026-12-30_00-00-01.gif").exists());

        let rep_gif = sync_backup_now(&root, &cfg_fav, &favs).unwrap();
        assert_eq!(rep_gif.copied, 2);
        assert_eq!(rep_gif.skipped, 1); // previous favorite screenshot skipped
        let dst_gif = target.join("gifs").join("Highlight_2027-01-02_00-00-04.gif");
        let dst_legacy = target.join("gifs").join("Legacy_2026-12-30_00-00-01.gif");
        assert!(dst_gif.is_file());
        assert!(dst_legacy.is_file());
        assert!(!target.join("exports").exists());
        assert_eq!(std::fs::read(&dst_gif).unwrap(), b"GIF89a-demo");
        assert_eq!(std::fs::read(&dst_legacy).unwrap(), b"GIF89a-legacy");

        let rep_gif_dup = sync_backup_now(&root, &cfg_fav, &favs).unwrap();
        assert_eq!(rep_gif_dup.copied, 0);
        assert_eq!(rep_gif_dup.skipped, 3);

        // Dropbox info.json parsing helper.
        let parsed = parse_dropbox_info_paths(
            r#"{"personal":{"path":"C:\\Users\\demo\\Dropbox"},"business":{"path":"D:\\WorkDropbox"}}"#,
        );
        assert_eq!(parsed.len(), 2);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn filters_backup_media_by_mode_and_category() {
        let base = CloudBackupSettings {
            enabled: true,
            target_dir: r"D:\Backup".to_string(),
            provider_hint: "custom".to_string(),
            mode: BackupMode::FavoritesOnly,
            include_clips: true,
            include_recordings: false,
            include_screenshots: true,
            include_gifs: true,
        };

        assert!(should_backup_media(&base, MediaKind::Video, true, false));
        assert!(!should_backup_media(&base, MediaKind::Video, false, false));
        assert!(!should_backup_media(&base, MediaKind::Recording, true, false));
        assert!(should_backup_media(&base, MediaKind::Screenshot, true, false));
        assert!(should_backup_media(&base, MediaKind::Gif, true, false));
        assert!(!should_backup_media(&base, MediaKind::Gif, false, false));

        // Disabling include_gifs blocks GIFs independently of include_screenshots.
        let mut no_gifs = base.clone();
        no_gifs.include_gifs = false;
        assert!(should_backup_media(&no_gifs, MediaKind::Screenshot, true, false));
        assert!(!should_backup_media(&no_gifs, MediaKind::Gif, true, false));
        assert!(!should_backup_media(&no_gifs, MediaKind::Gif, true, true));

        let mut all_new = base.clone();
        all_new.mode = BackupMode::AllNew;
        assert!(should_backup_media(&all_new, MediaKind::Video, false, false));
        assert!(!should_backup_media(&all_new, MediaKind::Recording, false, false));
        assert!(should_backup_media(&all_new, MediaKind::Gif, false, false));

        let mut manual = base.clone();
        manual.mode = BackupMode::ManualOnly;
        assert!(!should_backup_media(&manual, MediaKind::Video, true, false));
        assert!(should_backup_media(&manual, MediaKind::Video, false, true));

        let mut disabled = all_new;
        disabled.enabled = false;
        assert!(!should_backup_media(&disabled, MediaKind::Video, true, false));
    }
}
