use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::ffmpeg::configure_background_command;
use crate::library::{self, ClipItem, CLIPS_CHANGED_EVENT};
use crate::overlay;
use crate::recorder::{self, RecorderManager};
use crate::settings::SEGMENT_DURATION_SECS;
use crate::sound;
use crate::state::AppState;

pub const CLIP_SAVED_EVENT: &str = "clip-saved";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipSavePayload {
    pub clip: ClipItem,
    pub segments_used: usize,
    pub elapsed_ms: u64,
    pub pruned_count: usize,
}

/// Returns the completed `.ts` segments ready to be concatenated, strictly skipping
/// the active (currently written) final segment when FFmpeg is running.
pub fn select_completed_segments(
    mut segments: Vec<(PathBuf, u64)>,
    skip_active_last: bool,
    max_completed: usize,
) -> Vec<PathBuf> {
    if skip_active_last && !segments.is_empty() {
        segments.pop();
    }

    let completed: Vec<PathBuf> = segments
        .into_iter()
        .filter(|(_, size)| *size > 0)
        .map(|(path, _)| path)
        .collect();

    if max_completed == 0 || completed.len() <= max_completed {
        completed
    } else {
        completed[completed.len() - max_completed..].to_vec()
    }
}

/// Escapes file paths for FFmpeg's `concat` demuxer list file.
pub fn build_concat_list_content(segments: &[PathBuf]) -> String {
    let mut out = String::new();
    for path in segments {
        let normalized = path.to_string_lossy().replace('\\', "/");
        let escaped = normalized.replace('\'', "'\\''");
        out.push_str("file '");
        out.push_str(&escaped);
        out.push_str("'\n");
    }
    out
}

/// Cleans an executable stem or app label into a filesystem-safe clip filename prefix.
pub fn sanitize_app_prefix(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("explorer")
        || trimmed.eq_ignore_ascii_case("ShellExperienceHost")
        || trimmed.eq_ignore_ascii_case("SearchHost")
        || trimmed.eq_ignore_ascii_case("StartMenuExperienceHost")
    {
        return "Desktop".to_string();
    }

    let mut out = String::with_capacity(trimmed.len().min(32));
    let mut last_was_sep = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_was_sep = false;
        } else if (ch == '-' || ch == '_' || ch == ' ') && !out.is_empty() && !last_was_sep {
            out.push(if ch == ' ' { '_' } else { ch });
            last_was_sep = true;
        }
        if out.len() >= 32 {
            break;
        }
    }

    let cleaned = out.trim_matches(|c| c == '_' || c == '-');
    if cleaned.is_empty() {
        "Desktop".to_string()
    } else {
        cleaned.to_string()
    }
}

#[cfg(windows)]
fn foreground_app_prefix() -> String {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
    };

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return "Desktop".to_string();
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
                return "Desktop".to_string();
            }
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return "Desktop".to_string();
        }

        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return "Desktop".to_string();
        };

        let mut path_buf = vec![0u16; 512];
        let mut path_len = path_buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(path_buf.as_mut_ptr()),
            &mut path_len,
        )
        .is_ok();
        let _ = CloseHandle(handle);

        if !ok || path_len == 0 {
            return "Desktop".to_string();
        }

        let full_path = OsString::from_wide(&path_buf[..path_len as usize])
            .to_string_lossy()
            .into_owned();
        let stem = Path::new(&full_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Desktop");
        sanitize_app_prefix(stem)
    }
}

#[cfg(not(windows))]
fn foreground_app_prefix() -> String {
    "Desktop".to_string()
}

#[cfg(windows)]
fn local_timestamp_stamp() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let st = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

#[cfg(not(windows))]
fn local_timestamp_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

pub fn generate_unique_clip_path(clips_dir: &Path, app_prefix: &str) -> PathBuf {
    let prefix = sanitize_app_prefix(app_prefix);
    let stamp = local_timestamp_stamp();
    let base = clips_dir.join(format!("{prefix}_{stamp}.mp4"));
    if !base.exists() {
        return base;
    }
    for idx in 2..=999 {
        let candidate = clips_dir.join(format!("{prefix}_{stamp}_{idx}.mp4"));
        if !candidate.exists() {
            return candidate;
        }
    }
    clips_dir.join(format!("{prefix}_{stamp}_extra.mp4"))
}

fn run_concat_ffmpeg(
    ffmpeg_path: &Path,
    segments: &[PathBuf],
    temp_dir: &Path,
    final_output: &Path,
) -> Result<(), String> {
    let list_path = temp_dir.join(format!("concat_{}.txt", std::process::id()));
    let list_content = build_concat_list_content(segments);
    std::fs::write(&list_path, list_content)
        .map_err(|err| format!("Concat listesi yazılamadı: {err}"))?;

    let part_output = final_output.with_extension("part.mp4");
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
    ])
    .arg(&list_path)
    .args(["-c", "copy", "-movflags", "+faststart"])
    .arg(&part_output)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let output = cmd.output();
    let _ = std::fs::remove_file(&list_path);

    let output = output.map_err(|err| {
        let _ = std::fs::remove_file(&part_output);
        format!("FFmpeg birleştirme çalıştırılamadı: {err}")
    })?;

    if !output.status.success() {
        let _ = std::fs::remove_file(&part_output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("FFmpeg birleştirme hatası: {}", output.status)
        } else {
            format!("FFmpeg birleştirme hatası: {detail}")
        });
    }

    std::fs::rename(&part_output, final_output).map_err(|err| {
        let _ = std::fs::remove_file(&part_output);
        format!("Klip dosyası son konuma taşınamadı: {err}")
    })?;

    Ok(())
}

/// Freezes completed ring-buffer segments via instant NTFS hardlinks (with copy fallback)
/// so the background pruner can never delete a segment while FFmpeg concats it.
fn freeze_segment_snapshot(
    selected: &[PathBuf],
    buffer_dir: &Path,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let snap_dir = buffer_dir.join(format!(".snap_{nonce}"));
    std::fs::create_dir_all(&snap_dir)
        .map_err(|err| format!("Anlık görüntü klasörü oluşturulamadı: {err}"))?;

    let mut frozen = Vec::with_capacity(selected.len());
    for (idx, src) in selected.iter().enumerate() {
        let dest = snap_dir.join(format!("seg_{idx:06}.ts"));
        let linked = std::fs::hard_link(src, &dest);
        if linked.is_err() {
            if let Err(err) = std::fs::copy(src, &dest) {
                let _ = std::fs::remove_dir_all(&snap_dir);
                return Err(format!("Segment dondurulamadı: {err}"));
            }
        }
        frozen.push(dest);
    }

    Ok((snap_dir, frozen))
}

/// Immediately freezes the completed ring-buffer snapshot, fires sound + capture-excluded
/// Win32 corner overlay at the instant of hotkey press, and concatenates in the background.
pub async fn save_instant_clip(app: &AppHandle) -> Result<ClipSavePayload, String> {
    let state = app.state::<AppState>();
    if state
        .is_saving_clip
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Şu anda başka bir klip kaydediliyor, lütfen kısa süre bekleyin.".to_string());
    }

    struct SavingGuard<'a>(&'a AppState);
    impl Drop for SavingGuard<'_> {
        fn drop(&mut self) {
            self.0.is_saving_clip.store(false, Ordering::SeqCst);
        }
    }
    let _guard = SavingGuard(&state);

    let ffmpeg_path = state
        .ffmpeg_binary_path()
        .ok_or_else(|| "Gömülü FFmpeg sidecar bulunamadı.".to_string())?;
    let settings = state.current_settings();
    let clips_dir = PathBuf::from(&settings.clips_dir);
    let buffer_dir = app.state::<RecorderManager>().temp_buffer_dir().to_path_buf();
    let is_recording = app.state::<RecorderManager>().is_running();
    let active_output_idx = state.active_output_idx();
    let max_completed = (settings.clip_duration_secs / SEGMENT_DURATION_SECS).max(1) as usize;
    let max_storage_gb = settings.max_storage_gb;
    let started = std::time::Instant::now();
    let app_prefix = foreground_app_prefix();

    // Step 1: Synchronously freeze completed segments (zero waiting for FFmpeg concat).
    let raw_segments = recorder::list_segments_sorted(&buffer_dir);
    let selected = select_completed_segments(raw_segments, is_recording, max_completed);
    if selected.is_empty() {
        return Err(
            "Henüz tamamlanmış kayıt segmenti yok. Birkaç saniye bekleyip tekrar deneyin."
                .to_string(),
        );
    }
    let (snap_dir, frozen_segments) = freeze_segment_snapshot(&selected, &buffer_dir)?;
    let segments_used = frozen_segments.len();

    // Step 2: Trigger instant user feedback right after snapshot lock (before concat runs).
    if settings.sound_enabled {
        sound::play_clip_saved_chime(settings.sound_volume_pct, &settings.custom_sound_path);
    }
    if settings.overlay_enabled {
        let subtitle = format!("{} sn · {app_prefix}", segments_used * SEGMENT_DURATION_SECS as usize);
        overlay::show_clip_saved_overlay(active_output_idx, settings.overlay_corner, subtitle);
    }

    // Step 3: Run lossless concat, thumbnail, and storage cap enforcement on a background thread.
    let (clip_item, pruned_count) = tokio::task::spawn_blocking(move || {
        let res = (|| -> Result<(ClipItem, usize), String> {
            std::fs::create_dir_all(&clips_dir)
                .map_err(|err| format!("Klip klasörü oluşturulamadı: {err}"))?;

            let output_path = generate_unique_clip_path(&clips_dir, &app_prefix);
            run_concat_ffmpeg(&ffmpeg_path, &frozen_segments, &snap_dir, &output_path)?;

            let item = library::build_clip_item(&ffmpeg_path, &clips_dir, &output_path, true)?;
            let pruned =
                library::enforce_storage_limit(&clips_dir, max_storage_gb, Some(&output_path));
            Ok((item, pruned))
        })();
        let _ = std::fs::remove_dir_all(&snap_dir);
        res
    })
    .await
    .map_err(|err| format!("Klip kayıt görevi hatası: {err}"))??;

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let payload = ClipSavePayload {
        clip: clip_item.clone(),
        segments_used,
        elapsed_ms,
        pruned_count,
    };

    let body = format!(
        "{} ({:.0} sn) kaydedildi.",
        clip_item.file_name,
        clip_item.duration_secs.round()
    );
    let _ = app
        .notification()
        .builder()
        .title("Clipper — Klip Kaydedildi")
        .body(body)
        .show();

    let _ = app.emit(CLIP_SAVED_EVENT, &payload);
    let _ = app.emit(CLIPS_CHANGED_EVENT, ());

    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn skips_active_trailing_segment_and_zero_byte_files() {
        let segs = vec![
            (PathBuf::from("seg_000000.ts"), 1024),
            (PathBuf::from("seg_000001.ts"), 2048),
            (PathBuf::from("seg_000002.ts"), 3072),
            (PathBuf::from("seg_000003.ts"), 0),
            (PathBuf::from("seg_000004.ts"), 512), // active incomplete
        ];
        let picked = select_completed_segments(segs.clone(), true, 2);
        assert_eq!(
            picked,
            vec![PathBuf::from("seg_000001.ts"), PathBuf::from("seg_000002.ts")]
        );

        let paused_picked = select_completed_segments(segs, false, 15);
        assert_eq!(paused_picked.len(), 4);
        assert_eq!(paused_picked.last().unwrap(), &PathBuf::from("seg_000004.ts"));
    }

    #[test]
    fn sanitizes_foreground_app_prefixes_safely() {
        assert_eq!(sanitize_app_prefix("Valorant"), "Valorant");
        assert_eq!(sanitize_app_prefix("VALORANT-Win64-Shipping"), "VALORANT-Win64-Shipping");
        assert_eq!(sanitize_app_prefix("explorer"), "Desktop");
        assert_eq!(sanitize_app_prefix("ShellExperienceHost"), "Desktop");
        assert_eq!(sanitize_app_prefix("My:Game*?<> / 2!"), "MyGame_2");
        assert_eq!(sanitize_app_prefix("   "), "Desktop");
    }

    #[test]
    fn formats_concat_list_with_escaped_apostrophes() {
        let list = build_concat_list_content(&[
            PathBuf::from("C:\\Users\\O'Brien\\seg_000001.ts"),
        ]);
        assert_eq!(list, "file 'C:/Users/O'\\''Brien/seg_000001.ts'\n");
    }

    #[test]
    fn concats_real_ts_segments_losslessly_into_faststart_mp4() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_concat_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let ffmpeg_path = crate::ffmpeg::verify_ffmpeg()
            .binary_path()
            .expect("sidecar FFmpeg required");

        // Create two tiny valid 1s MPEG-TS segments via lavfi
        for idx in 0..2 {
            let seg = dir.join(format!("seg_{idx:06}.ts"));
            let status = Command::new(&ffmpeg_path)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=navy:s=320x180:r=30:d=1",
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=r=48000:cl=stereo",
                    "-t",
                    "1",
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-pix_fmt",
                    "yuv420p",
                    "-c:a",
                    "aac",
                    "-f",
                    "mpegts",
                ])
                .arg(&seg)
                .status()
                .unwrap();
            assert!(status.success());
        }

        let out_mp4 = dir.join("Clip_Test.mp4");
        let segs = vec![dir.join("seg_000000.ts"), dir.join("seg_000001.ts")];
        run_concat_ffmpeg(&ffmpeg_path, &segs, &dir, &out_mp4).unwrap();
        assert!(out_mp4.is_file());

        let item = library::build_clip_item(&ffmpeg_path, &dir, &out_mp4, true).unwrap();
        assert!(item.duration_secs >= 1.8 && item.duration_secs <= 2.3);
        assert_eq!(item.width, Some(320));
        assert_eq!(item.height, Some(180));
        assert!(item.thumbnail_path.is_some());

        let thumb = PathBuf::from(item.thumbnail_path.unwrap());
        assert!(thumb.is_file());

        // Test lossless trim (-c copy)
        let trimmed = library::trim_clip(&ffmpeg_path, &dir, &out_mp4, 0.0, 1.0, false).unwrap();
        assert!(PathBuf::from(&trimmed.path).is_file());
        assert!(trimmed.duration_secs >= 0.7 && trimmed.duration_secs <= 1.6);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
