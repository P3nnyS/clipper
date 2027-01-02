use std::collections::HashMap;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;

use crate::audio;
use crate::backup::{self, BackupManager, BackupSyncReport, DetectedCloudFolder};
use crate::clipboard;
use crate::clipper::{
    self, AudioMixOptions, ClipSavePayload, CropRegion, TimeRange, TrimMode, CLIP_SAVED_EVENT,
};
use crate::encoder::{self, EncoderKind, EncoderReport};
use crate::error::AppError;
use crate::ffmpeg;
use crate::hotkey;
use crate::library::{self, ClipItem, EditorTimelineAssets, GifExportResult, CLIPS_CHANGED_EVENT};
use crate::library_meta::{Album, LibraryMetaManager, MediaMetaEntry, LIBRARY_META_CHANGED_EVENT};
use crate::monitor::{self, MonitorInfo};
use crate::overlay;
use crate::recorder;
use crate::screenshot;
use crate::settings::{self, SettingsPatch};
use crate::sound;
use crate::state::{AppSnapshot, AppState, RecordingStatus, APP_STATE_CHANGED_EVENT};
use crate::tray;
use crate::window;

#[tauri::command]
pub fn get_app_snapshot(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppSnapshot, AppError> {
    state.snapshot(&app)
}

#[tauri::command]
pub async fn set_recording_status(
    app: AppHandle,
    status: RecordingStatus,
) -> Result<AppSnapshot, AppError> {
    match status {
        RecordingStatus::Active | RecordingStatus::Starting => {
            app.state::<recorder::RecorderManager>().set_user_paused(false);
            app.state::<recorder::RecorderManager>().set_paused_tail_saved(false);
            if let Err(err) = recorder::start_recording(&app).await {
                return Err(AppError::Recorder(err));
            }
        }
        RecordingStatus::Paused | RecordingStatus::Error => {
            if status == RecordingStatus::Paused {
                app.state::<recorder::RecorderManager>().set_user_paused(true);
            }
            recorder::pause_recording(&app, false).await;
        }
    }
    app.state::<AppState>().snapshot(&app)
}

#[tauri::command]
pub async fn toggle_recording_status(app: AppHandle) -> Result<AppSnapshot, AppError> {
    if let Err(err) = recorder::toggle_recording(&app).await {
        return Err(AppError::Recorder(err));
    }
    app.state::<AppState>().snapshot(&app)
}

#[tauri::command]
pub async fn toggle_manual_recording(app: AppHandle) -> Result<AppSnapshot, AppError> {
    let is_manual = app.state::<recorder::RecorderManager>().is_manual_recording();
    if is_manual {
        recorder::stop_manual_recording(&app)
            .await
            .map_err(AppError::Recorder)?;
    } else {
        recorder::start_manual_recording(&app)
            .await
            .map_err(AppError::Recorder)?;
    }
    app.state::<AppState>().snapshot(&app)
}

#[tauri::command]
pub fn add_manual_bookmark(app: AppHandle) -> Result<f64, AppError> {
    recorder::add_manual_bookmark(&app).map_err(AppError::Recorder)
}

#[tauri::command]
pub async fn update_settings(
    app: AppHandle,
    patch: SettingsPatch,
) -> Result<AppSnapshot, AppError> {
    let prev = app.state::<AppState>().current_settings();
    let needs_restart = patch.requires_recorder_restart();
    let reset_buffer = patch.requires_buffer_reset();
    let new_hotkey = patch.hotkey.clone();
    let new_screenshot_hotkey = patch.screenshot_hotkey.clone();
    let new_manual_hotkey = patch.manual_record_hotkey.clone();
    let new_bookmark_hotkey = patch.bookmark_hotkey.clone();
    let new_clips_dir = patch.clips_dir.clone();
    if let Some(ref dir_str) = new_clips_dir {
        settings::validate_clips_dir_path(dir_str).map_err(AppError::Settings)?;
    }
    let effective_clips_dir = PathBuf::from(new_clips_dir.as_deref().unwrap_or(&prev.clips_dir));
    if let Some(ref backup_cfg) = patch.cloud_backup {
        let trimmed_target = backup_cfg.target_dir.trim();
        if backup_cfg.enabled && trimmed_target.is_empty() {
            return Err(AppError::Settings(
                "Select a backup folder before enabling backup.".to_string(),
            ));
        }
        if !trimmed_target.is_empty() {
            backup::validate_backup_target_dir(&effective_clips_dir, trimmed_target)
                .map_err(AppError::Settings)?;
        }
    } else if prev.cloud_backup.enabled && !prev.cloud_backup.target_dir.trim().is_empty() {
        if let Some(ref dir_str) = new_clips_dir {
            backup::validate_backup_target_dir(
                Path::new(dir_str),
                &prev.cloud_backup.target_dir,
            )
            .map_err(AppError::Settings)?;
        }
    }
    if let Some(ref snd) = patch.custom_sound_path {
        if !snd.trim().is_empty() {
            sound::validate_custom_sound_path(snd).map_err(AppError::Settings)?;
        }
    }
    if let Some(ref img) = patch.overlay_custom_image_path {
        if !img.trim().is_empty() {
            overlay::validate_overlay_image_path(img, &["png"]).map_err(AppError::Settings)?;
        }
    }
    let cleared_overlay_image = patch
        .overlay_custom_image_path
        .as_deref()
        .is_some_and(|p| p.trim().is_empty());
    let new_autostart = patch.autostart_enabled;

    let mut changed_autostart = false;
    let mut changed_hotkey = false;
    let mut changed_shot_hotkey = false;
    let mut changed_manual_hotkey = false;
    let mut changed_bookmark_hotkey = false;

    let rollback = |app: &AppHandle,
                    changed_autostart: bool,
                    changed_hotkey: bool,
                    changed_shot_hotkey: bool,
                    changed_manual_hotkey: bool,
                    changed_bookmark_hotkey: bool| {
        if changed_autostart {
            let autolaunch = app.autolaunch();
            let _ = if prev.autostart_enabled {
                autolaunch.enable()
            } else {
                autolaunch.disable()
            };
        }
        let st = app.state::<AppState>();
        if changed_hotkey {
            let ok = hotkey::apply_hotkey(app, &prev.hotkey).is_ok();
            st.set_hotkey_registered(ok);
        }
        if changed_shot_hotkey {
            let ok = hotkey::apply_screenshot_hotkey(app, &prev.screenshot_hotkey).is_ok();
            st.set_screenshot_hotkey_registered(ok);
        }
        if changed_manual_hotkey {
            let reg = hotkey::apply_manual_record_hotkey(app, &prev.manual_record_hotkey)
                .unwrap_or(false);
            st.set_manual_record_hotkey_registered(reg);
        }
        if changed_bookmark_hotkey {
            let reg = hotkey::apply_bookmark_hotkey(app, &prev.bookmark_hotkey).unwrap_or(false);
            st.set_bookmark_hotkey_registered(reg);
        }
    };

    if let Some(enabled) = new_autostart {
        let autolaunch = app.autolaunch();
        let res = if enabled {
            autolaunch.enable()
        } else {
            autolaunch.disable()
        };
        if let Err(err) = res {
            return Err(AppError::Settings(format!(
                "Failed to update autostart: {err}"
            )));
        }
        changed_autostart = true;
    }

    if let Some(ref spec) = new_hotkey {
        match hotkey::apply_hotkey(&app, spec) {
            Ok(_) => {
                app.state::<AppState>().set_hotkey_registered(true);
                changed_hotkey = true;
            }
            Err(err) => {
                rollback(
                    &app,
                    changed_autostart,
                    changed_hotkey,
                    changed_shot_hotkey,
                    changed_manual_hotkey,
                    changed_bookmark_hotkey,
                );
                return Err(AppError::Hotkey(err));
            }
        }
    }

    if let Some(ref spec) = new_screenshot_hotkey {
        match hotkey::apply_screenshot_hotkey(&app, spec) {
            Ok(_) => {
                app.state::<AppState>().set_screenshot_hotkey_registered(true);
                changed_shot_hotkey = true;
            }
            Err(err) => {
                rollback(
                    &app,
                    changed_autostart,
                    changed_hotkey,
                    changed_shot_hotkey,
                    changed_manual_hotkey,
                    changed_bookmark_hotkey,
                );
                return Err(AppError::Hotkey(err));
            }
        }
    }

    if let Some(ref spec) = new_manual_hotkey {
        match hotkey::apply_manual_record_hotkey(&app, spec) {
            Ok(reg) => {
                app.state::<AppState>().set_manual_record_hotkey_registered(reg);
                changed_manual_hotkey = true;
            }
            Err(err) => {
                rollback(
                    &app,
                    changed_autostart,
                    changed_hotkey,
                    changed_shot_hotkey,
                    changed_manual_hotkey,
                    changed_bookmark_hotkey,
                );
                return Err(AppError::Hotkey(err));
            }
        }
    }

    if let Some(ref spec) = new_bookmark_hotkey {
        match hotkey::apply_bookmark_hotkey(&app, spec) {
            Ok(reg) => {
                app.state::<AppState>().set_bookmark_hotkey_registered(reg);
                changed_bookmark_hotkey = true;
            }
            Err(err) => {
                rollback(
                    &app,
                    changed_autostart,
                    changed_hotkey,
                    changed_shot_hotkey,
                    changed_manual_hotkey,
                    changed_bookmark_hotkey,
                );
                return Err(AppError::Hotkey(err));
            }
        }
    }

    let new_privacy_mode = patch.privacy_blacklist_mode;
    let new_privacy_blacklist_empty = patch
        .privacy_blacklist
        .as_ref()
        .is_some_and(|list| list.iter().all(|s| s.trim().is_empty()));
    let fallback = settings::default_clips_dir(&app);
    let (status, updated) = match app.state::<AppState>().apply_settings_patch(patch, &fallback) {
        Ok(res) => res,
        Err(err) => {
            rollback(
                &app,
                changed_autostart,
                changed_hotkey,
                changed_shot_hotkey,
                changed_manual_hotkey,
                changed_bookmark_hotkey,
            );
            return Err(err);
        }
    };

    if changed_hotkey || changed_shot_hotkey || changed_manual_hotkey || changed_bookmark_hotkey {
        let (clip_ok, shot_ok, manual_ok, bm_ok) = hotkey::ensure_all_registered(&app);
        let st = app.state::<AppState>();
        st.set_hotkey_registered(clip_ok);
        st.set_screenshot_hotkey_registered(shot_ok);
        st.set_manual_record_hotkey_registered(manual_ok);
        st.set_bookmark_hotkey_registered(bm_ok);
    }

    if new_clips_dir.is_some() {
        let old_path = PathBuf::from(&prev.clips_dir);
        let path = PathBuf::from(&updated.clips_dir);
        let _ = library::ensure_media_subdirs(&path);
        settings::revoke_old_clips_dir_asset_scope(&app, &old_path, &path);
        settings::grant_clips_dir_asset_scope(&app, &path);
        let _ = app.emit(CLIPS_CHANGED_EVENT, ());
    }

    if cleared_overlay_image {
        let icons_dir = settings::overlay_icons_dir(&app);
        overlay::clear_managed_overlay_icons(&icons_dir);
    }

    tray::sync_tray(&app, status, updated.show_tray_status_badge);

    // Keep live Per-App Audio rules synchronized instantly with ZERO FFmpeg/WGC restart.
    app.state::<recorder::RecorderManager>()
        .per_app_audio_state()
        .update(
            updated.per_app_audio_rules.clone(),
            updated.per_app_auto_include_new_apps,
        );

    if needs_restart {
        // User-initiated settings changes (including monitorMode) always wipe temp_buffer
        // so stale SPS/PPS headers or audio layouts never bleed into the new session.
        let _ = reset_buffer;
        if let Err(err) = recorder::restart_if_running(&app).await {
            return Err(AppError::Recorder(err));
        }
    }

    // Switching Privacy Blacklist from `pause` -> `mask` or clearing the list immediately resumes
    // a privacy-paused buffer instead of leaving it stuck until the next watcher cycle.
    let switched_to_mask = new_privacy_mode == Some(settings::PrivacyBlacklistMode::Mask);
    if switched_to_mask || new_privacy_blacklist_empty {
        let st = app.state::<AppState>();
        let rec = app.state::<recorder::RecorderManager>();
        if st.is_privacy_buffer_paused() {
            st.set_privacy_mask_badge(false, None);
            if !rec.is_manual_recording() && !rec.is_running() && !rec.is_user_paused() {
                let _ = recorder::start_recording(&app).await;
            }
        }
    }

    crate::input_overlay::sync_from_settings(&app);

    let snapshot = app.state::<AppState>().snapshot(&app)?;
    let _ = app.emit(APP_STATE_CHANGED_EVENT, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn list_monitors() -> Result<Vec<MonitorInfo>, AppError> {
    tokio::task::spawn_blocking(monitor::list_monitors)
        .await
        .map_err(|err| AppError::Recorder(err.to_string()))
}

#[tauri::command]
pub async fn list_mic_devices() -> Result<Vec<audio::AudioDeviceInfo>, AppError> {
    tokio::task::spawn_blocking(audio::list_mic_devices)
        .await
        .map_err(|err| AppError::Recorder(err.to_string()))
}

#[tauri::command]
pub async fn list_audio_apps(
    app: AppHandle,
) -> Result<Vec<crate::per_app_audio::AppAudioSessionInfo>, AppError> {
    let rules = app.state::<AppState>().current_settings().per_app_audio_rules;
    tokio::task::spawn_blocking(move || crate::per_app_audio::list_audio_apps(&rules))
        .await
        .map_err(|err| AppError::Recorder(err.to_string()))
}

#[tauri::command]
pub fn start_mic_level_monitor(app: AppHandle, device_id: Option<String>) -> Result<(), AppError> {
    let resolved = device_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    app.state::<audio::MicLevelMonitor>()
        .start(app.clone(), resolved)
        .map_err(AppError::Recorder)
}

#[tauri::command]
pub fn stop_mic_level_monitor(app: AppHandle) {
    if let Some(monitor) = app.try_state::<audio::MicLevelMonitor>() {
        monitor.stop();
    }
}

#[tauri::command]
pub async fn reprobe_encoders(app: AppHandle) -> Result<AppSnapshot, AppError> {
    let state = app.state::<AppState>();
    let ffmpeg_status = tokio::task::spawn_blocking(ffmpeg::verify_ffmpeg)
        .await
        .map_err(|err| AppError::Recorder(err.to_string()))?;
    state.set_ffmpeg_status(ffmpeg_status.clone());

    let report = match ffmpeg_status.binary_path() {
        Some(path) => tokio::task::spawn_blocking(move || encoder::detect_best_encoder(&path))
            .await
            .map_err(|err| AppError::Recorder(err.to_string()))?,
        None => EncoderReport::unavailable("FFmpeg sidecar not found.".to_string()),
    };
    state.set_encoder_report(report);

    let audio_avail = tokio::task::spawn_blocking(audio::probe_audio_devices)
        .await
        .unwrap_or_default();
    state.set_audio_availability(audio_avail);

    let snapshot = state.snapshot(&app)?;
    let _ = app.emit(APP_STATE_CHANGED_EVENT, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn save_clip_now(app: AppHandle) -> Result<ClipSavePayload, AppError> {
    clipper::save_instant_clip(&app)
        .await
        .map_err(AppError::Clip)
}

#[tauri::command]
pub async fn take_screenshot_now(app: AppHandle) -> Result<ClipSavePayload, AppError> {
    screenshot::capture_screenshot(&app)
        .await
        .map_err(AppError::Clip)
}

#[tauri::command]
pub async fn list_clips(app: AppHandle) -> Result<Vec<ClipItem>, AppError> {
    let state = app.state::<AppState>();
    let ffmpeg_path = state.ffmpeg_binary_path();
    let clips_dir = PathBuf::from(state.current_settings().clips_dir);
    settings::grant_clips_dir_asset_scope(&app, &clips_dir);

    let items = tokio::task::spawn_blocking(move || {
        library::list_clips(ffmpeg_path.as_deref(), &clips_dir)
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?;

    Ok(items)
}

#[tauri::command]
pub async fn delete_clip(app: AppHandle, path: String) -> Result<(), AppError> {
    let clips_dir = PathBuf::from(app.state::<AppState>().current_settings().clips_dir);
    let target = PathBuf::from(path);
    let id = library::media_item_id(&clips_dir, &target);
    tokio::task::spawn_blocking(move || library::delete_clip(&clips_dir, &target))
        .await
        .map_err(|err| AppError::Clip(err.to_string()))?
        .map_err(AppError::Clip)?;

    app.state::<LibraryMetaManager>().remove_ids(&[id]);
    let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
    let _ = app.emit(CLIPS_CHANGED_EVENT, ());
    Ok(())
}

#[tauri::command]
pub fn get_library_meta(
    meta: State<'_, LibraryMetaManager>,
) -> HashMap<String, MediaMetaEntry> {
    meta.snapshot()
}

#[tauri::command]
pub fn list_albums(meta: State<'_, LibraryMetaManager>) -> Vec<Album> {
    meta.albums_snapshot()
}

#[tauri::command]
pub fn create_album(
    app: AppHandle,
    meta: State<'_, LibraryMetaManager>,
    name: String,
    color: Option<String>,
) -> Result<Vec<Album>, AppError> {
    let next = meta
        .create_album(&name, color.as_deref())
        .map_err(AppError::Clip)?;
    let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
    Ok(next)
}

#[tauri::command]
pub fn rename_album(
    app: AppHandle,
    meta: State<'_, LibraryMetaManager>,
    id: String,
    name: String,
) -> Result<Vec<Album>, AppError> {
    let next = meta.rename_album(&id, &name).map_err(AppError::Clip)?;
    let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
    Ok(next)
}

#[tauri::command]
pub fn delete_album(
    app: AppHandle,
    meta: State<'_, LibraryMetaManager>,
    id: String,
) -> Result<Vec<Album>, AppError> {
    let next = meta.delete_album(&id).map_err(AppError::Clip)?;
    let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
    Ok(next)
}

#[tauri::command]
pub fn set_media_albums(
    app: AppHandle,
    meta: State<'_, LibraryMetaManager>,
    id: String,
    album_ids: Vec<String>,
) -> Result<HashMap<String, MediaMetaEntry>, AppError> {
    let next = meta
        .set_media_albums(&id, album_ids)
        .map_err(AppError::Clip)?;
    let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
    Ok(next)
}

#[tauri::command]
pub fn bulk_add_to_album(
    app: AppHandle,
    meta: State<'_, LibraryMetaManager>,
    ids: Vec<String>,
    album_id: String,
) -> Result<HashMap<String, MediaMetaEntry>, AppError> {
    let next = meta
        .bulk_add_to_album(&ids, &album_id)
        .map_err(AppError::Clip)?;
    let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
    Ok(next)
}

#[tauri::command]
pub fn bulk_remove_from_album(
    app: AppHandle,
    meta: State<'_, LibraryMetaManager>,
    ids: Vec<String>,
    album_id: String,
) -> Result<HashMap<String, MediaMetaEntry>, AppError> {
    let next = meta
        .bulk_remove_from_album(&ids, &album_id)
        .map_err(AppError::Clip)?;
    let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
    Ok(next)
}

#[tauri::command]
pub fn set_media_favorite(
    app: AppHandle,
    meta: State<'_, LibraryMetaManager>,
    id: String,
    favorite: bool,
) -> Result<HashMap<String, MediaMetaEntry>, AppError> {
    let next = meta.set_favorite(&id, favorite).map_err(AppError::Clip)?;
    let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
    if favorite {
        backup::maybe_auto_backup_on_favorites(&app, vec![id]);
    }
    Ok(next)
}

#[tauri::command]
pub fn set_media_tags(
    app: AppHandle,
    meta: State<'_, LibraryMetaManager>,
    id: String,
    tags: Vec<String>,
) -> Result<HashMap<String, MediaMetaEntry>, AppError> {
    let next = meta.set_tags(&id, tags).map_err(AppError::Clip)?;
    let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
    Ok(next)
}

#[tauri::command]
pub fn bulk_update_library_meta(
    app: AppHandle,
    meta: State<'_, LibraryMetaManager>,
    ids: Vec<String>,
    favorite: Option<bool>,
    add_tag: Option<String>,
) -> Result<HashMap<String, MediaMetaEntry>, AppError> {
    let fav_ids = if favorite == Some(true) {
        Some(ids.clone())
    } else {
        None
    };
    let next = meta
        .bulk_update(&ids, favorite, add_tag.as_deref())
        .map_err(AppError::Clip)?;
    let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
    if let Some(list) = fav_ids {
        backup::maybe_auto_backup_on_favorites(&app, list);
    }
    Ok(next)
}

#[tauri::command]
pub async fn bulk_delete_clips(app: AppHandle, paths: Vec<String>) -> Result<usize, AppError> {
    let clips_dir = PathBuf::from(app.state::<AppState>().current_settings().clips_dir);
    let removed_ids = tokio::task::spawn_blocking(move || {
        let mut ids = Vec::new();
        for p in paths {
            let target = PathBuf::from(p);
            let id = library::media_item_id(&clips_dir, &target);
            if library::delete_clip(&clips_dir, &target).is_ok() {
                ids.push(id);
            }
        }
        ids
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?;

    let count = removed_ids.len();
    if !removed_ids.is_empty() {
        app.state::<LibraryMetaManager>().remove_ids(&removed_ids);
        let _ = app.emit(LIBRARY_META_CHANGED_EVENT, ());
        let _ = app.emit(CLIPS_CHANGED_EVENT, ());
    }
    Ok(count)
}

#[tauri::command]
pub fn reveal_clip_in_folder(app: AppHandle, path: String) -> Result<(), AppError> {
    let clips_dir = PathBuf::from(app.state::<AppState>().current_settings().clips_dir);
    let canonical =
        library::ensure_path_within_dir(&clips_dir, &PathBuf::from(path)).map_err(AppError::Clip)?;
    library::reveal_in_explorer(&canonical).map_err(AppError::Clip)
}

#[tauri::command]
pub async fn copy_media_file_to_clipboard(app: AppHandle, path: String) -> Result<(), AppError> {
    let clips_dir = PathBuf::from(app.state::<AppState>().current_settings().clips_dir);
    let target = PathBuf::from(path);
    tokio::task::spawn_blocking(move || clipboard::copy_media_file_to_clipboard(&clips_dir, &target))
        .await
        .map_err(|err| AppError::Clip(err.to_string()))?
        .map_err(AppError::Clip)
}

#[tauri::command]
pub async fn copy_image_to_clipboard(app: AppHandle, path: String) -> Result<(), AppError> {
    let clips_dir = PathBuf::from(app.state::<AppState>().current_settings().clips_dir);
    let canonical =
        library::ensure_path_within_dir(&clips_dir, &PathBuf::from(path)).map_err(AppError::Clip)?;
    tokio::task::spawn_blocking(move || screenshot::copy_png_file_to_clipboard(&canonical))
        .await
        .map_err(|err| AppError::Clip(err.to_string()))?
        .map_err(AppError::Clip)
}

#[tauri::command]
pub async fn crop_screenshot(
    app: AppHandle,
    source_path: String,
    crop_region: CropRegion,
    overwrite: bool,
) -> Result<ClipItem, AppError> {
    let root_dir = PathBuf::from(app.state::<AppState>().current_settings().clips_dir);
    let source = PathBuf::from(source_path);
    let cropped = tokio::task::spawn_blocking(move || {
        screenshot::crop_screenshot_file(&root_dir, &source, crop_region, overwrite)
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?
    .map_err(AppError::Clip)?;

    let _ = app.emit(CLIPS_CHANGED_EVENT, ());
    Ok(cropped)
}

#[tauri::command]
pub async fn copy_cropped_screenshot_to_clipboard(
    app: AppHandle,
    source_path: String,
    crop_region: CropRegion,
) -> Result<(), AppError> {
    let root_dir = PathBuf::from(app.state::<AppState>().current_settings().clips_dir);
    let source = PathBuf::from(source_path);
    tokio::task::spawn_blocking(move || {
        screenshot::copy_cropped_png_to_clipboard(&root_dir, &source, crop_region)
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?
    .map_err(AppError::Clip)
}

#[tauri::command]
pub fn open_clips_folder(app: AppHandle, subfolder: Option<String>) -> Result<(), AppError> {
    let root_dir = PathBuf::from(app.state::<AppState>().current_settings().clips_dir);
    let target = match subfolder.as_deref() {
        Some(library::CLIPS_SUBDIR) => library::clips_subdir(&root_dir),
        Some(library::SCREENSHOTS_SUBDIR) => library::screenshots_subdir(&root_dir),
        Some(library::RECORDINGS_SUBDIR) => library::recordings_subdir(&root_dir),
        Some(library::GIFS_SUBDIR) => library::gifs_subdir(&root_dir),
        Some(library::EXPORTS_SUBDIR) => library::exports_subdir(&root_dir),
        None | Some("") => root_dir,
        Some(_) => return Err(AppError::Clip("Invalid subfolder.".to_string())),
    };
    std::fs::create_dir_all(&target)
        .map_err(|err| AppError::Clip(format!("Failed to create folder: {err}")))?;
    library::reveal_in_explorer(&target).map_err(AppError::Clip)
}

#[tauri::command]
pub fn open_logs_folder(app: AppHandle) -> Result<(), AppError> {
    let dir = crate::logger::log_dir(&app);
    std::fs::create_dir_all(&dir)
        .map_err(|err| AppError::Clip(format!("Failed to create logs folder: {err}")))?;
    library::reveal_in_explorer(&dir).map_err(AppError::Clip)
}

#[tauri::command]
pub async fn pick_clips_directory(app: AppHandle) -> Result<Option<String>, AppError> {
    let settings = app.state::<AppState>().current_settings();
    let current = PathBuf::from(settings.clips_dir);
    let title = crate::i18n::strings(&settings.language).pick_clips_folder_title;
    let app_for_dialog = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        let mut builder = app_for_dialog.dialog().file().set_title(title);
        if current.is_dir() {
            builder = builder.set_directory(current);
        }
        builder.blocking_pick_folder()
    })
    .await
    .map_err(|err| AppError::Settings(err.to_string()))?;

    Ok(picked.map(|folder| folder.to_string()))
}

#[tauri::command]
pub async fn prepare_mic_effect_preview(
    app: AppHandle,
    source_path: String,
    effect: crate::clipper::MicEffect,
) -> Result<String, AppError> {
    let state = app.state::<AppState>();
    let ffmpeg_path = state
        .ffmpeg_binary_path()
        .ok_or_else(|| AppError::Clip("Bundled FFmpeg sidecar not found.".to_string()))?;
    let clips_dir = PathBuf::from(state.current_settings().clips_dir);
    let source = PathBuf::from(source_path);
    let out = tokio::task::spawn_blocking(move || {
        library::ensure_mic_effect_preview(&ffmpeg_path, &clips_dir, &source, effect)
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?
    .map_err(AppError::Clip)?;
    Ok(out.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn get_editor_timeline_assets(
    app: AppHandle,
    source_path: String,
) -> Result<EditorTimelineAssets, AppError> {
    let state = app.state::<AppState>();
    let ffmpeg_path = state
        .ffmpeg_binary_path()
        .ok_or_else(|| AppError::Clip("Bundled FFmpeg sidecar not found.".to_string()))?;
    let clips_dir = PathBuf::from(state.current_settings().clips_dir);
    let source = PathBuf::from(source_path);

    tokio::task::spawn_blocking(move || {
        library::get_or_build_editor_timeline_assets(&ffmpeg_path, &clips_dir, &source)
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?
    .map_err(AppError::Clip)
}

#[tauri::command]
pub async fn save_video_frame_png(
    app: AppHandle,
    source_path: String,
    time_secs: f64,
) -> Result<ClipSavePayload, AppError> {
    let started = std::time::Instant::now();
    let state = app.state::<AppState>();
    let ffmpeg_path = state
        .ffmpeg_binary_path()
        .ok_or_else(|| AppError::Clip("Bundled FFmpeg sidecar not found.".to_string()))?;
    let clips_dir = PathBuf::from(state.current_settings().clips_dir);
    let source = PathBuf::from(source_path);

    let item = tokio::task::spawn_blocking(move || {
        library::save_video_frame_png(&ffmpeg_path, &clips_dir, &source, time_secs)
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?
    .map_err(AppError::Clip)?;

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let payload = clipper::build_clip_saved_payload(item, 0, elapsed_ms, 0);
    let _ = app.emit(CLIP_SAVED_EVENT, &payload);
    Ok(payload)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn trim_clip(
    app: AppHandle,
    source_path: String,
    start_secs: f64,
    end_secs: f64,
    overwrite: bool,
    trim_mode: Option<TrimMode>,
    segments: Option<Vec<TimeRange>>,
    mute_audio: Option<bool>,
    crop_region: Option<CropRegion>,
    audio_mix: Option<AudioMixOptions>,
    export_speed: Option<f64>,
    target_size_mb: Option<f64>,
    downscale_720p_30fps: Option<bool>,
) -> Result<ClipItem, AppError> {
    let state = app.state::<AppState>();
    let ffmpeg_path = state
        .ffmpeg_binary_path()
        .ok_or_else(|| AppError::Clip("Bundled FFmpeg sidecar not found.".to_string()))?;
    let settings = state.current_settings();
    let clips_dir = PathBuf::from(settings.clips_dir);
    let encoder_kind = state
        .capture_launch_params()
        .map(|(_, kind, _)| kind)
        .unwrap_or(EncoderKind::Libx264);
    let mode = trim_mode.unwrap_or_default();
    let muted = mute_audio.unwrap_or(false);
    let source = PathBuf::from(source_path);

    let trimmed = tokio::task::spawn_blocking(move || {
        library::trim_clip_with_mode(
            &ffmpeg_path,
            &clips_dir,
            &source,
            start_secs,
            end_secs,
            overwrite,
            mode,
            encoder_kind,
            settings.fps,
            settings.quality_profile,
            segments,
            muted,
            crop_region,
            audio_mix,
            export_speed.unwrap_or(1.0),
            target_size_mb,
            downscale_720p_30fps.unwrap_or(false),
        )
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?
    .map_err(AppError::Clip)?;

    let _ = app.emit(CLIPS_CHANGED_EVENT, ());
    Ok(trimmed)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_gif(
    app: AppHandle,
    source_path: String,
    start_secs: f64,
    end_secs: f64,
    segments: Option<Vec<TimeRange>>,
    crop_region: Option<CropRegion>,
    export_speed: Option<f64>,
    width_px: u32,
    fps: u32,
) -> Result<GifExportResult, AppError> {
    let state = app.state::<AppState>();
    let ffmpeg_path = state
        .ffmpeg_binary_path()
        .ok_or_else(|| AppError::Clip("Bundled FFmpeg sidecar not found.".to_string()))?;
    let clips_dir = PathBuf::from(state.current_settings().clips_dir);
    let source = PathBuf::from(source_path);

    let result = tokio::task::spawn_blocking(move || {
        library::export_gif(
            &ffmpeg_path,
            &clips_dir,
            &source,
            start_secs,
            end_secs,
            segments,
            crop_region,
            export_speed.unwrap_or(1.0),
            width_px,
            fps,
        )
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?
    .map_err(AppError::Clip)?;

    // Notify gallery immediately so Screenshots -> GIFs count and grid refresh without restart.
    let _ = app.emit(CLIPS_CHANGED_EVENT, ());
    backup::maybe_auto_backup_on_save(&app, Path::new(&result.path), library::MediaKind::Gif);
    Ok(result)
}

#[tauri::command]
pub async fn pick_sound_file(app: AppHandle) -> Result<Option<String>, AppError> {
    let lang = app.state::<AppState>().current_settings().language;
    let s = crate::i18n::strings(&lang);
    let app_for_dialog = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        app_for_dialog
            .dialog()
            .file()
            .set_title(s.pick_sound_title)
            .add_filter(s.wav_filter_label, &["wav"])
            .blocking_pick_file()
    })
    .await
    .map_err(|err| AppError::Settings(err.to_string()))?;

    Ok(picked.map(|file| file.to_string()))
}

#[tauri::command]
pub fn preview_sound(
    app: AppHandle,
    volume_pct: Option<u32>,
    custom_path: Option<String>,
) -> Result<(), AppError> {
    let settings = app.state::<AppState>().current_settings();
    let vol = volume_pct.unwrap_or(settings.sound_volume_pct);
    let path = custom_path.unwrap_or(settings.custom_sound_path);
    sound::play_clip_sound(vol, &path).map_err(AppError::Settings)
}

#[tauri::command]
pub async fn pick_overlay_image(
    app: AppHandle,
    title: Option<String>,
) -> Result<Option<String>, AppError> {
    let dialog_title = title.unwrap_or_else(|| "Choose Notification Image".to_string());
    let app_for_dialog = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        app_for_dialog
            .dialog()
            .file()
            .set_title(&dialog_title)
            .add_filter("Image Files", &["png", "jpg", "jpeg", "webp", "bmp"])
            .blocking_pick_file()
    })
    .await
    .map_err(|err| AppError::Settings(err.to_string()))?;

    let Some(file) = picked else {
        return Ok(None);
    };

    let source_path = PathBuf::from(file.to_string());
    let icons_dir = settings::overlay_icons_dir(&app);
    let ffmpeg_path = app.state::<AppState>().ffmpeg_binary_path();
    let icons_dir_clone = icons_dir.clone();

    let saved = tokio::task::spawn_blocking(move || {
        overlay::import_overlay_image_to_png(ffmpeg_path.as_deref(), &source_path, &icons_dir_clone)
    })
    .await
    .map_err(|err| AppError::Settings(err.to_string()))?
    .map_err(AppError::Settings)?;

    settings::grant_overlay_icons_asset_scope(&app, &icons_dir);
    Ok(Some(saved.to_string_lossy().into_owned()))
}

#[tauri::command]
pub fn preview_overlay(
    app: AppHandle,
    scale_pct: Option<u32>,
    custom_image_path: Option<String>,
) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let settings = state.current_settings();
    let img_path = custom_image_path.unwrap_or(settings.overlay_custom_image_path);
    if !img_path.trim().is_empty() {
        overlay::validate_overlay_image_path(&img_path, &["png"]).map_err(AppError::Settings)?;
    }
    let s = crate::i18n::strings(&settings.language);
    let subtitle = format!("{} s · {}", settings.clip_duration_secs, s.preview_label);
    overlay::show_overlay_badge(
        state.active_output_idx(),
        settings.overlay_corner,
        scale_pct.unwrap_or(settings.overlay_scale_pct),
        img_path,
        s.clip_saved_title.to_string(),
        subtitle,
    );
    Ok(())
}

#[tauri::command]
pub fn suspend_hotkey(app: AppHandle) {
    hotkey::suspend_hotkey(&app);
}

#[tauri::command]
pub fn resume_hotkey(app: AppHandle) -> Result<(), AppError> {
    hotkey::resume_hotkey(&app).map_err(AppError::Hotkey)
}

#[tauri::command]
pub fn hide_to_tray(app: AppHandle) -> Result<(), AppError> {
    window::hide_main_window(&app);
    Ok(())
}

#[tauri::command]
pub async fn pick_blacklist_exe(
    app: AppHandle,
    title: Option<String>,
) -> Result<Option<String>, AppError> {
    let dialog_title = title.unwrap_or_else(|| "Select Executable".to_string());
    let app_for_dialog = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        app_for_dialog
            .dialog()
            .file()
            .set_title(&dialog_title)
            .add_filter("Programs", &["exe"])
            .blocking_pick_file()
    })
    .await
    .map_err(|err| AppError::Settings(err.to_string()))?;

    let Some(file) = picked else {
        return Ok(None);
    };
    let path = PathBuf::from(file.to_string());
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_string());
    Ok(name)
}

#[tauri::command]
pub async fn list_running_apps() -> Result<Vec<String>, AppError> {
    tokio::task::spawn_blocking(enumerate_running_app_exes)
        .await
        .map_err(|err| AppError::Settings(err.to_string()))
}

#[cfg(target_os = "windows")]
fn enumerate_running_app_exes() -> Vec<String> {
    use std::collections::BTreeSet;
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetWindowTextLengthW, GetWindowThreadProcessId,
        IsWindowVisible,
    };

    fn exe_name_for_pid(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        }
        .is_ok();
        let _ = unsafe { CloseHandle(handle) };
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        PathBuf::from(full)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
    }

    fn is_excluded_shell_app(lower: &str) -> bool {
        !lower.ends_with(".exe")
            || matches!(
                lower,
                "clipper.exe"
                    | "explorer.exe"
                    | "applicationframehost.exe"
                    | "textinputhost.exe"
                    | "systemsettings.exe"
                    | "searchhost.exe"
                    | "shellexperiencehost.exe"
            )
    }

    struct UwpChildCtx {
        host_pid: u32,
        resolved: Option<String>,
    }

    unsafe extern "system" fn enum_uwp_child(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut UwpChildCtx);
        let mut child_pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut child_pid));
        if child_pid != 0 && child_pid != ctx.host_pid {
            if let Some(name) = exe_name_for_pid(child_pid) {
                let lower = name.to_ascii_lowercase();
                if !is_excluded_shell_app(&lower) {
                    ctx.resolved = Some(name);
                    return BOOL(0);
                }
            }
        }
        BOOL(1)
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !IsWindowVisible(hwnd).as_bool() || GetWindowTextLengthW(hwnd) <= 0 {
            return BOOL(1);
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Some(mut name) = exe_name_for_pid(pid) else {
            return BOOL(1);
        };
        let mut lower = name.to_ascii_lowercase();
        if lower == "applicationframehost.exe" {
            let mut ctx = UwpChildCtx {
                host_pid: pid,
                resolved: None,
            };
            let _ = EnumChildWindows(Some(hwnd), Some(enum_uwp_child), LPARAM((&mut ctx as *mut _) as isize));
            let Some(child_name) = ctx.resolved else {
                return BOOL(1);
            };
            lower = child_name.to_ascii_lowercase();
            name = child_name;
        }
        if !is_excluded_shell_app(&lower) {
            let set = &mut *(lparam.0 as *mut BTreeSet<(String, String)>);
            set.insert((lower, name));
        }
        BOOL(1)
    }

    let mut found: BTreeSet<(String, String)> = BTreeSet::new();
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM((&mut found as *mut _) as isize));
    }
    let mut seen_lower = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (lower, display) in found {
        if seen_lower.insert(lower) {
            out.push(display);
        }
    }
    out
}

#[cfg(not(target_os = "windows"))]
fn enumerate_running_app_exes() -> Vec<String> {
    Vec::new()
}

#[tauri::command]
pub async fn detect_cloud_folders() -> Result<Vec<DetectedCloudFolder>, AppError> {
    tokio::task::spawn_blocking(backup::detect_cloud_folders)
        .await
        .map_err(|err| AppError::Settings(err.to_string()))
}

#[tauri::command]
pub async fn pick_backup_directory(app: AppHandle) -> Result<Option<String>, AppError> {
    let settings = app.state::<AppState>().current_settings();
    let current = PathBuf::from(&settings.cloud_backup.target_dir);
    let app_for_dialog = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        let mut builder = app_for_dialog
            .dialog()
            .file()
            .set_title("Select Backup Folder");
        if current.is_dir() {
            builder = builder.set_directory(current);
        }
        builder.blocking_pick_folder()
    })
    .await
    .map_err(|err| AppError::Settings(err.to_string()))?;

    Ok(picked.map(|folder| folder.to_string()))
}

#[tauri::command]
pub fn open_backup_directory(app: AppHandle) -> Result<(), AppError> {
    let settings = app.state::<AppState>().current_settings();
    let clips_dir = PathBuf::from(&settings.clips_dir);
    let target = backup::validate_backup_target_dir(&clips_dir, &settings.cloud_backup.target_dir)
        .map_err(AppError::Settings)?;
    std::fs::create_dir_all(&target)
        .map_err(|err| AppError::Settings(format!("Failed to open backup folder: {err}")))?;
    library::reveal_in_explorer(&target).map_err(AppError::Settings)
}

#[tauri::command]
pub fn get_backup_status(backup_mgr: State<'_, BackupManager>) -> Option<BackupSyncReport> {
    backup_mgr.last_report()
}

#[tauri::command]
pub async fn sync_backup_now(app: AppHandle) -> Result<BackupSyncReport, AppError> {
    let settings = app.state::<AppState>().current_settings();
    let clips_dir = PathBuf::from(&settings.clips_dir);
    let cfg = settings.cloud_backup;
    let favorites = app.state::<LibraryMetaManager>().favorite_ids();
    let report = tokio::task::spawn_blocking(move || {
        backup::sync_backup_now(&clips_dir, &cfg, &favorites)
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?
    .map_err(AppError::Clip)?;

    app.state::<BackupManager>().set_last_report(report.clone());
    let _ = app.emit(backup::BACKUP_STATUS_EVENT, &report);
    Ok(report)
}

#[tauri::command]
pub async fn backup_media_files(
    app: AppHandle,
    paths: Vec<String>,
) -> Result<BackupSyncReport, AppError> {
    let settings = app.state::<AppState>().current_settings();
    let clips_dir = PathBuf::from(&settings.clips_dir);
    let cfg = settings.cloud_backup;
    let path_bufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let report = tokio::task::spawn_blocking(move || {
        backup::backup_selected_files(&clips_dir, &cfg, &path_bufs)
    })
    .await
    .map_err(|err| AppError::Clip(err.to_string()))?
    .map_err(AppError::Clip)?;

    app.state::<BackupManager>().set_last_report(report.clone());
    let _ = app.emit(backup::BACKUP_STATUS_EVENT, &report);
    Ok(report)
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<crate::updates::UpdateCheckResult, AppError> {
    let current_version = app.package_info().version.to_string();
    tokio::task::spawn_blocking(move || crate::updates::check_for_updates(&current_version))
        .await
        .map_err(|err| AppError::Settings(err.to_string()))?
        .map_err(AppError::Settings)
}

#[tauri::command]
pub fn open_release_url(url: String) -> Result<(), AppError> {
    crate::updates::open_release_url(&url).map_err(AppError::Settings)
}

#[tauri::command]
pub fn quit_app(app: AppHandle, state: State<'_, AppState>) -> Result<(), AppError> {
    window::request_quit(&app, &state);
    Ok(())
}
