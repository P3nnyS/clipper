mod audio;
mod backup;
mod clipboard;
mod clipper;
mod commands;
mod encoder;
mod error;
mod ffmpeg;
mod hotkey;
mod i18n;
mod input_overlay;
mod library;
mod library_meta;
mod logger;
mod monitor;
mod native_capture;
mod overlay;
mod per_app_audio;
mod power;
mod privacy_mask;
mod recorder;
mod screenshot;
mod settings;
mod sound;
mod state;
mod tray;
mod updates;
mod window;

use std::path::PathBuf;

use tauri::{Emitter, Listener, Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_global_shortcut::ShortcutState;

use encoder::EncoderReport;
use hotkey::HotkeyManager;
use recorder::RecorderManager;
use state::{AppState, APP_STATE_CHANGED_EVENT, WINDOW_HIDDEN_TO_TRAY_EVENT};

fn bootstrap_capture_engine(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();

        let audio_avail = tokio::task::spawn_blocking(audio::probe_audio_devices)
            .await
            .unwrap_or_default();
        state.set_audio_availability(audio_avail);

        let ffmpeg_path = state.ffmpeg_binary_path();
        let report = match ffmpeg_path {
            Some(path) => tokio::task::spawn_blocking(move || encoder::detect_best_encoder(&path))
                .await
                .unwrap_or_else(|err| EncoderReport::unavailable(err.to_string())),
            None => EncoderReport::unavailable("FFmpeg sidecar not found.".to_string()),
        };

        let can_record = report.active.is_some();
        if let Some(ref enc) = report.active {
            logger::info(&format!(
                "Encoder detected: {} ({}, hw={})",
                enc.display_name, enc.ffmpeg_name, enc.is_hardware
            ));
        } else {
            logger::error("No usable H.264 encoder detected during bootstrap.");
        }
        state.set_encoder_report(report);

        if let Ok(snapshot) = state.snapshot(&app) {
            let _ = app.emit(APP_STATE_CHANGED_EVENT, snapshot);
        }

        if can_record && !state.is_quitting() {
            let _ = recorder::start_recording(&app).await;
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            window::show_main_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        let action = hotkey::resolve_action(app, shortcut);
                        let handle = app.clone();
                        match action {
                            Some(hotkey::HotkeyAction::CaptureClip) => {
                                tauri::async_runtime::spawn(async move {
                                    let _ = clipper::save_instant_clip(&handle).await;
                                });
                            }
                            Some(hotkey::HotkeyAction::CaptureScreenshot) => {
                                tauri::async_runtime::spawn(async move {
                                    let _ = screenshot::capture_screenshot(&handle).await;
                                });
                            }
                            Some(hotkey::HotkeyAction::ToggleManualRecord) => {
                                tauri::async_runtime::spawn(async move {
                                    let is_manual =
                                        handle.state::<RecorderManager>().is_manual_recording();
                                    if is_manual {
                                        let _ = recorder::stop_manual_recording(&handle).await;
                                    } else {
                                        let _ = recorder::start_manual_recording(&handle).await;
                                    }
                                });
                            }
                            Some(hotkey::HotkeyAction::AddBookmark) => {
                                let _ = recorder::add_manual_bookmark(&handle);
                            }
                            None => {}
                        }
                    }
                })
                .build(),
        )
        .manage(HotkeyManager::default())
        .setup(|app| {
            logger::init(app.handle());
            let settings_file = settings::settings_file_path(app.handle());
            let fallback_clips = settings::default_clips_dir(app.handle());
            let initial_settings = settings::load_settings(&settings_file, &fallback_clips);

            // Persist defaults immediately if settings.json does not exist yet.
            if !settings_file.exists() {
                let _ = settings::save_settings(&settings_file, &initial_settings);
            }

            let clips_dir = PathBuf::from(&initial_settings.clips_dir);
            let _ = library::ensure_media_subdirs(&clips_dir);
            settings::grant_clips_dir_asset_scope(app.handle(), &clips_dir);
            let overlay_icons = settings::overlay_icons_dir(app.handle());
            let _ = std::fs::create_dir_all(&overlay_icons);
            settings::grant_overlay_icons_asset_scope(app.handle(), &overlay_icons);

            // Reconcile OS autostart registry entry with persisted settings.json.
            if initial_settings.autostart_enabled {
                let _ = app.autolaunch().enable();
            } else if app.autolaunch().is_enabled().unwrap_or(false) {
                let _ = app.autolaunch().disable();
            }

            let initial_hotkey = initial_settings.hotkey.clone();
            let initial_screenshot_hotkey = initial_settings.screenshot_hotkey.clone();
            let initial_manual_hotkey = initial_settings.manual_record_hotkey.clone();
            let initial_bookmark_hotkey = initial_settings.bookmark_hotkey.clone();
            let initial_per_app_rules = initial_settings.per_app_audio_rules.clone();
            let initial_per_app_auto = initial_settings.per_app_auto_include_new_apps;
            let app_state = AppState::initialize(settings_file, initial_settings);
            app.manage(app_state);

            let meta_file = library_meta::library_meta_file_path(app.handle());
            app.manage(library_meta::LibraryMetaManager::load(meta_file));

            let buffer_dir = recorder::resolve_temp_buffer_dir(app.handle());
            let rec_mgr = RecorderManager::new(buffer_dir);
            rec_mgr
                .per_app_audio_state()
                .update(initial_per_app_rules, initial_per_app_auto);
            app.manage(rec_mgr);
            app.manage(audio::MicLevelMonitor::new());
            app.manage(input_overlay::InputOverlayManager::default());
            app.manage(backup::BackupManager::default());

            // Auto-backup newly finalized clips (F9), manual recordings (F7), and screenshots (F10)
            // when `cloudBackup.mode === "all_new"`, without modifying the capture engine modules.
            for evt_name in [clipper::CLIP_SAVED_EVENT, clipper::CLIP_READY_EVENT] {
                let app_for_evt = app.handle().clone();
                app.listen(evt_name, move |event| {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(event.payload()) {
                        let clip = &val["clip"];
                        let is_processing =
                            clip["isProcessing"].as_bool().unwrap_or(false);
                        if !is_processing {
                            if let Some(path_str) = clip["path"].as_str() {
                                let kind = match clip["mediaKind"].as_str() {
                                    Some("recording") => library::MediaKind::Recording,
                                    Some("screenshot") => library::MediaKind::Screenshot,
                                    Some("gif") => library::MediaKind::Gif,
                                    _ => library::MediaKind::Video,
                                };
                                backup::maybe_auto_backup_on_save(
                                    &app_for_evt,
                                    std::path::Path::new(path_str),
                                    kind,
                                );
                            }
                        }
                    }
                });
            }

            tray::setup_tray(app.handle())?;

            let registered = hotkey::apply_hotkey(app.handle(), &initial_hotkey).is_ok();
            app.state::<AppState>().set_hotkey_registered(registered);
            let shot_registered =
                hotkey::apply_screenshot_hotkey(app.handle(), &initial_screenshot_hotkey).is_ok();
            app.state::<AppState>().set_screenshot_hotkey_registered(shot_registered);
            let manual_registered =
                hotkey::apply_manual_record_hotkey(app.handle(), &initial_manual_hotkey)
                    .unwrap_or(false);
            app.state::<AppState>().set_manual_record_hotkey_registered(manual_registered);
            let bm_registered =
                hotkey::apply_bookmark_hotkey(app.handle(), &initial_bookmark_hotkey)
                    .unwrap_or(false);
            app.state::<AppState>().set_bookmark_hotkey_registered(bm_registered);

            // Start silently in the system tray (WebView2 suspended + Efficiency Mode) when launched via autostart.
            let launched_minimized = std::env::args().any(|arg| arg == "--minimized");
            if launched_minimized {
                power::enter_tray_efficiency_mode(app.handle());
            } else {
                window::show_main_window(app.handle());
            }

            monitor::spawn_monitor_watcher(app.handle().clone());
            recorder::spawn_privacy_watcher(app.handle().clone());
            input_overlay::sync_from_settings(app.handle());
            bootstrap_capture_engine(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                if !state.is_quitting() && state.should_minimize_to_tray() {
                    api.prevent_close();
                    if let Some(monitor) = window.app_handle().try_state::<audio::MicLevelMonitor>() {
                        monitor.stop();
                    }
                    let _ = window.hide();
                    power::enter_tray_efficiency_mode(window.app_handle());
                    let _ = window.emit(WINDOW_HIDDEN_TO_TRAY_EVENT, ());
                } else {
                    state.mark_quitting();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_app_snapshot,
            commands::set_recording_status,
            commands::toggle_recording_status,
            commands::toggle_manual_recording,
            commands::add_manual_bookmark,
            commands::update_settings,
            commands::list_monitors,
            commands::list_mic_devices,
            commands::list_audio_apps,
            commands::start_mic_level_monitor,
            commands::stop_mic_level_monitor,
            commands::reprobe_encoders,
            commands::save_clip_now,
            commands::take_screenshot_now,
            commands::list_clips,
            commands::delete_clip,
            commands::get_library_meta,
            commands::list_albums,
            commands::create_album,
            commands::rename_album,
            commands::delete_album,
            commands::set_media_albums,
            commands::bulk_add_to_album,
            commands::bulk_remove_from_album,
            commands::set_media_favorite,
            commands::set_media_tags,
            commands::bulk_update_library_meta,
            commands::bulk_delete_clips,
            commands::reveal_clip_in_folder,
            commands::copy_media_file_to_clipboard,
            commands::copy_image_to_clipboard,
            commands::crop_screenshot,
            commands::copy_cropped_screenshot_to_clipboard,
            commands::open_clips_folder,
            commands::open_logs_folder,
            commands::pick_clips_directory,
            commands::detect_cloud_folders,
            commands::pick_backup_directory,
            commands::open_backup_directory,
            commands::get_backup_status,
            commands::sync_backup_now,
            commands::backup_media_files,
            commands::pick_sound_file,
            commands::pick_overlay_image,
            commands::pick_blacklist_exe,
            commands::list_running_apps,
            commands::preview_sound,
            commands::preview_overlay,
            commands::get_editor_timeline_assets,
            commands::prepare_mic_effect_preview,
            commands::save_video_frame_png,
            commands::trim_clip,
            commands::export_gif,
            commands::suspend_hotkey,
            commands::resume_hotkey,
            commands::hide_to_tray,
            commands::check_for_updates,
            commands::open_release_url,
            commands::quit_app,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Clipper Tauri application");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(input_ov) = app_handle.try_state::<input_overlay::InputOverlayManager>() {
                input_ov.shutdown();
            }
            if let Some(monitor) = app_handle.try_state::<audio::MicLevelMonitor>() {
                monitor.stop();
            }
            hotkey::unregister_all(app_handle);
            if let Some(recorder) = app_handle.try_state::<RecorderManager>() {
                recorder.shutdown_blocking(true);
            }
        }
    });
}
