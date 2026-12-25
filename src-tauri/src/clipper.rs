use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::encoder::EncoderKind;
use crate::ffmpeg::configure_background_command;
use crate::library::{self, ClipItem, CLIPS_CHANGED_EVENT};
use crate::overlay;
use crate::recorder::{self, RecorderManager};
use crate::settings::{QualityProfile, SEGMENT_DURATION_SECS};
use crate::sound;
use crate::state::AppState;

const PROBE_BATCH_SIZE: usize = 25;
const SELECTION_EXTRA_MARGIN_SECS: f64 = 1.0;
const TAIL_TRIM_TOLERANCE_SECS: f64 = 0.35;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct SegmentStreamInfo {
    dims: Option<(u32, u32)>,
    has_audio: bool,
    duration_secs: f64,
}

impl SegmentStreamInfo {
    fn group_key(self) -> (Option<(u32, u32)>, bool) {
        (self.dims, self.has_audio)
    }
}

pub const CLIP_SAVED_EVENT: &str = "clip-saved";
pub const CLIP_READY_EVENT: &str = "clip-ready";
pub const CLIP_FAILED_EVENT: &str = "clip-failed";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipFailedPayload {
    pub id: String,
    pub error: String,
}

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
pub(crate) fn foreground_app_prefix() -> String {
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
pub(crate) fn foreground_app_prefix() -> String {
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

pub fn generate_unique_media_path(clips_dir: &Path, app_prefix: &str, ext: &str) -> PathBuf {
    let prefix = sanitize_app_prefix(app_prefix);
    let stamp = local_timestamp_stamp();
    let base = clips_dir.join(format!("{prefix}_{stamp}.{ext}"));
    if !base.exists() {
        return base;
    }
    for idx in 2..=999 {
        let candidate = clips_dir.join(format!("{prefix}_{stamp}_{idx}.{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    clips_dir.join(format!("{prefix}_{stamp}_extra.{ext}"))
}

pub fn generate_unique_clip_path(clips_dir: &Path, app_prefix: &str) -> PathBuf {
    generate_unique_media_path(clips_dir, app_prefix, "mp4")
}

pub fn build_clip_saved_payload(
    clip: ClipItem,
    segments_used: usize,
    elapsed_ms: u64,
    pruned_count: usize,
) -> ClipSavePayload {
    ClipSavePayload {
        clip,
        segments_used,
        elapsed_ms,
        pruned_count,
    }
}

/// Parses a batched `ffmpeg -hide_banner -i s0.ts -i s1.ts ...` stderr dump into per-input
/// `(width, height)` and audio-presence entries.
fn parse_batch_input_streams(stderr: &str, count: usize) -> Vec<SegmentStreamInfo> {
    let mut infos = vec![SegmentStreamInfo::default(); count];
    let mut current_idx: Option<usize> = None;

    for line in stderr.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("Input #") {
            let idx = rest
                .split(',')
                .next()
                .and_then(|num| num.trim().parse::<usize>().ok());
            current_idx = idx.filter(|&i| i < count);
            continue;
        }
        let Some(idx) = current_idx else {
            continue;
        };
        if let Some(dur) = library::parse_duration_secs(trimmed) {
            infos[idx].duration_secs = dur;
        }
        if trimmed.starts_with("Stream #") {
            if trimmed.contains("Video:") && infos[idx].dims.is_none() {
                let (w, h, _) = library::parse_video_stream_info(trimmed);
                if let (Some(width), Some(height)) = (w, h) {
                    infos[idx].dims = Some((width, height));
                }
            } else if trimmed.contains("Audio:") {
                infos[idx].has_audio = true;
            }
        }
    }

    infos
}

fn probe_segments_info(ffmpeg_path: &Path, segments: &[PathBuf]) -> Vec<SegmentStreamInfo> {
    let mut results = Vec::with_capacity(segments.len());

    for chunk in segments.chunks(PROBE_BATCH_SIZE) {
        let mut cmd = Command::new(ffmpeg_path);
        cmd.arg("-hide_banner");
        for seg in chunk {
            cmd.arg("-i").arg(seg);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        configure_background_command(&mut cmd);

        match cmd.output() {
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                results.extend(parse_batch_input_streams(&stderr, chunk.len()));
            }
            Err(_) => {
                results.resize(results.len() + chunk.len(), SegmentStreamInfo::default());
            }
        }
    }

    results
}

/// Returns `None` when all known segments share the same resolution (safe for `-c copy`).
/// When 2+ distinct resolutions exist, returns the newest (last) segment's resolution rounded
/// to even H.264-compatible dimensions.
pub fn detect_target_resolution(dims: &[Option<(u32, u32)>]) -> Option<(u32, u32)> {
    let mut first: Option<(u32, u32)> = None;
    let mut last: Option<(u32, u32)> = None;
    let mut has_mismatch = false;

    for dim in dims.iter().copied().flatten() {
        match first {
            None => first = Some(dim),
            Some(prev) if prev != dim => has_mismatch = true,
            Some(_) => {}
        }
        last = Some(dim);
    }

    if !has_mismatch {
        return None;
    }

    let (w, h) = last?;
    Some(((w & !1).max(2), (h & !1).max(2)))
}

/// Selects segment indices walking newest-to-oldest until accumulated real duration
/// reaches `>= target_duration_secs + 1.0` (or all completed segments if shorter),
/// then returns the indices in chronological order.
pub fn select_segments_for_target_duration(
    durations: &[f64],
    target_duration_secs: f64,
) -> Vec<usize> {
    let required = target_duration_secs.max(0.0) + SELECTION_EXTRA_MARGIN_SECS;
    let mut accumulated = 0.0f64;
    let mut picked_rev = Vec::new();

    for (idx, &dur) in durations.iter().enumerate().rev() {
        let effective = if dur.is_finite() && dur > 0.0 {
            dur
        } else {
            SEGMENT_DURATION_SECS as f64
        };
        picked_rev.push(idx);
        accumulated += effective;
        if accumulated >= required {
            break;
        }
    }

    picked_rev.reverse();
    picked_rev
}

/// Returns `Some((start_secs, end_secs))` to discard excess leading footage when
/// the merged clip exceeds `target_duration_secs` by more than `0.35s`.
pub fn compute_tail_trim_window(
    total_duration_secs: f64,
    target_duration_secs: f64,
) -> Option<(f64, f64)> {
    if !total_duration_secs.is_finite()
        || !target_duration_secs.is_finite()
        || target_duration_secs <= 0.0
    {
        return None;
    }
    if total_duration_secs > target_duration_secs + TAIL_TRIM_TOLERANCE_SECS {
        Some(((total_duration_secs - target_duration_secs).max(0.0), total_duration_secs))
    } else {
        None
    }
}

fn group_contiguous_resolution_runs(
    segments: &[PathBuf],
    infos: &[SegmentStreamInfo],
) -> Vec<(bool, Vec<PathBuf>)> {
    let mut runs: Vec<(SegmentStreamInfo, Vec<PathBuf>)> = Vec::new();
    for (seg, info) in segments.iter().zip(infos.iter()) {
        if let Some((last_info, list)) = runs.last_mut() {
            if last_info.group_key() == info.group_key() {
                list.push(seg.clone());
                continue;
            }
        }
        runs.push((*info, vec![seg.clone()]));
    }
    runs.into_iter()
        .map(|(info, list)| (info.has_audio, list))
        .collect()
}

fn build_scale_pad_filter(
    target_w: u32,
    target_h: u32,
    encoder_kind: EncoderKind,
    fps: u32,
) -> String {
    let pix_fmt = if matches!(encoder_kind, EncoderKind::Libx264) {
        "yuv420p"
    } else {
        "nv12"
    };
    format!(
        "scale={target_w}:{target_h}:force_original_aspect_ratio=decrease,pad={target_w}:{target_h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},format={pix_fmt}"
    )
}

#[allow(clippy::too_many_arguments)]
fn normalize_run_to_ts(
    ffmpeg_path: &Path,
    run_idx: usize,
    run_segments: &[PathBuf],
    run_has_audio: bool,
    any_audio: bool,
    target_w: u32,
    target_h: u32,
    encoder_kind: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    temp_dir: &Path,
    output_ts: &Path,
) -> Result<(), String> {
    let list_path = temp_dir.join(format!("norm_run_{run_idx}.txt"));
    std::fs::write(&list_path, build_concat_list_content(run_segments))
        .map_err(|err| format!("Geçici segment listesi yazılamadı: {err}"))?;

    let vf = build_scale_pad_filter(target_w, target_h, encoder_kind, fps);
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
    .arg(&list_path);

    if any_audio && !run_has_audio {
        cmd.args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"]);
    }

    cmd.args(["-vf", &vf, "-fps_mode", "cfr"]);
    if any_audio {
        cmd.args(["-map", "0:v:0"]);
        if run_has_audio {
            cmd.args(["-map", "0:a:0"]);
        } else {
            cmd.args(["-map", "1:a:0", "-shortest"]);
        }
    } else {
        cmd.args(["-map", "0:v:0"]);
    }

    cmd.args(crate::encoder::build_encoder_args(
        encoder_kind,
        fps,
        SEGMENT_DURATION_SECS,
        profile,
        Some((target_w, target_h)),
    ));

    if any_audio {
        cmd.args([
            "-c:a",
            "aac",
            "-b:a",
            profile.audio_bitrate(),
            "-ar",
            "48000",
            "-ac",
            "2",
        ]);
    } else {
        cmd.arg("-an");
    }

    cmd.args(["-f", "mpegts"])
        .arg(output_ts)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let output = cmd.output();
    let _ = std::fs::remove_file(&list_path);

    let output = output.map_err(|err| format!("FFmpeg ölçekleme başlatılamadı: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("FFmpeg ölçekleme hatası: {}", output.status)
        } else {
            format!("FFmpeg ölçekleme hatası: {detail}")
        });
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_mixed_resolution_concat_ffmpeg(
    ffmpeg_path: &Path,
    segments: &[PathBuf],
    infos: &[SegmentStreamInfo],
    target_w: u32,
    target_h: u32,
    preferred_encoder: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    temp_dir: &Path,
    final_output: &Path,
) -> Result<(), String> {
    let any_audio = infos.iter().any(|info| info.has_audio);
    let runs = group_contiguous_resolution_runs(segments, infos);
    let mut attempts = vec![preferred_encoder];
    if preferred_encoder != EncoderKind::Libx264 {
        attempts.push(EncoderKind::Libx264);
    }

    let mut normalized_paths = Vec::with_capacity(runs.len());
    let mut last_err = String::new();

    for enc in attempts {
        for old in normalized_paths.drain(..) {
            let _ = std::fs::remove_file(old);
        }

        let mut failed = false;
        for (run_idx, (run_has_audio, run_segments)) in runs.iter().enumerate() {
            let out_ts = temp_dir.join(format!("norm_{run_idx:04}.ts"));
            if let Err(err) = normalize_run_to_ts(
                ffmpeg_path,
                run_idx,
                run_segments,
                *run_has_audio,
                any_audio,
                target_w,
                target_h,
                enc,
                fps.clamp(15, 60),
                profile,
                temp_dir,
                &out_ts,
            ) {
                last_err = err;
                failed = true;
                break;
            }
            normalized_paths.push(out_ts);
        }

        if !failed {
            return run_concat_ffmpeg(ffmpeg_path, &normalized_paths, temp_dir, final_output);
        }
    }

    Err(last_err)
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

#[allow(clippy::too_many_arguments)]
fn trim_mp4_to_exact_tail(
    ffmpeg_path: &Path,
    source_mp4: &Path,
    final_output: &Path,
    start_secs: f64,
    end_secs: f64,
    target_resolution: Option<(u32, u32)>,
    preferred_encoder: EncoderKind,
    fps: u32,
    profile: QualityProfile,
) -> Result<(), String> {
    let duration_secs = (end_secs - start_secs).max(0.2);
    let start_str = format!("{start_secs:.3}");
    let dur_str = format!("{duration_secs:.3}");
    let part_output = final_output.with_extension("trim.part.mp4");
    let has_audio = probe_segments_info(ffmpeg_path, &[source_mp4.to_path_buf()])
        .first()
        .is_some_and(|i| i.has_audio);

    let mut attempts = vec![preferred_encoder];
    if preferred_encoder != EncoderKind::Libx264 {
        attempts.push(EncoderKind::Libx264);
    }

    let mut last_err = String::new();
    for enc in attempts {
        let _ = std::fs::remove_file(&part_output);
        let pix_fmt = if matches!(enc, EncoderKind::Libx264) {
            "yuv420p"
        } else {
            "nv12"
        };
        let mut cmd = Command::new(ffmpeg_path);
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-ss",
            &start_str,
            "-i",
        ])
        .arg(source_mp4)
        .args(["-t", &dur_str, "-map", "0:v:0"]);
        if has_audio {
            cmd.args(["-map", "0:a:0"]);
        }
        cmd.args(["-vf", &format!("format={pix_fmt}"), "-fps_mode", "cfr"]);
        cmd.args(crate::encoder::build_encoder_args(
            enc,
            fps.clamp(15, 60),
            SEGMENT_DURATION_SECS,
            profile,
            target_resolution,
        ));
        if has_audio {
            cmd.args([
                "-c:a",
                "aac",
                "-b:a",
                profile.audio_bitrate(),
                "-ar",
                "48000",
                "-ac",
                "2",
            ]);
        } else {
            cmd.arg("-an");
        }
        cmd.args(["-movflags", "+faststart"])
            .arg(&part_output)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        configure_background_command(&mut cmd);

        match cmd.output() {
            Ok(output) if output.status.success() => {
                std::fs::rename(&part_output, final_output).map_err(|err| {
                    let _ = std::fs::remove_file(&part_output);
                    format!("Kırpılmış klip taşınamadı: {err}")
                })?;
                return Ok(());
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let detail = stderr.trim();
                last_err = if detail.is_empty() {
                    format!("FFmpeg süre kırpma hatası: {}", output.status)
                } else {
                    format!("FFmpeg süre kırpma hatası: {detail}")
                };
            }
            Err(err) => {
                last_err = format!("FFmpeg süre kırpma başlatılamadı: {err}");
            }
        }
    }

    let _ = std::fs::remove_file(&part_output);
    Err(last_err)
}

/// Immediately freezes all completed ring-buffer segments via NTFS hardlinks, fires sound +
/// capture-excluded Win32 corner badge, emits an `isProcessing: true` placeholder card via
/// `clip-saved` in milliseconds, then performs duration-exact concat + tail trim + async thumbnail.
pub async fn save_instant_clip(app: &AppHandle) -> Result<ClipSavePayload, String> {
    let state = app.state::<AppState>();
    if state
        .is_saving_clip
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Şu anda başka bir klip kaydediliyor, lütfen kısa süre bekleyin.".to_string());
    }

    let clear_saving_flag = |handle: &AppHandle| {
        if let Some(st) = handle.try_state::<AppState>() {
            st.is_saving_clip.store(false, Ordering::SeqCst);
        }
    };

    let Some(ffmpeg_path) = state.ffmpeg_binary_path() else {
        clear_saving_flag(app);
        return Err("Gömülü FFmpeg sidecar bulunamadı.".to_string());
    };
    let active_encoder = state
        .capture_launch_params()
        .map(|(_, kind, _)| kind)
        .unwrap_or(EncoderKind::Libx264);
    let settings = state.current_settings();
    let fps = settings.fps;
    let target_duration_secs = settings.clip_duration_secs as f64;
    let quality_profile = settings.quality_profile;
    let clips_dir = PathBuf::from(&settings.clips_dir);
    let buffer_dir = app.state::<RecorderManager>().temp_buffer_dir().to_path_buf();
    let is_recording = app.state::<RecorderManager>().is_running();
    let active_output_idx = state.active_output_idx();
    let max_storage_gb = settings.max_storage_gb;
    let started = std::time::Instant::now();
    let app_prefix = foreground_app_prefix();

    // Step 1: Synchronously freeze ALL completed segments (0 = no fixed count truncation)
    // so duration-based selection inspects the full safety-margined buffer safely.
    let raw_segments = recorder::list_segments_sorted(&buffer_dir);
    let selected = select_completed_segments(raw_segments, is_recording, 0);
    if selected.is_empty() {
        clear_saving_flag(app);
        return Err(
            "Henüz tamamlanmış kayıt segmenti yok. Birkaç saniye bekleyip tekrar deneyin."
                .to_string(),
        );
    }
    let (snap_dir, frozen_segments) = match freeze_segment_snapshot(&selected, &buffer_dir) {
        Ok(pair) => pair,
        Err(err) => {
            clear_saving_flag(app);
            return Err(err);
        }
    };

    // Reserve unique output filename immediately so placeholder card and final card share the exact ID.
    if let Err(err) = std::fs::create_dir_all(&clips_dir) {
        let _ = std::fs::remove_dir_all(&snap_dir);
        clear_saving_flag(app);
        return Err(format!("Klip klasörü oluşturulamadı: {err}"));
    }
    let output_path = generate_unique_clip_path(&clips_dir, &app_prefix);
    let file_name = output_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Clip.mp4")
        .to_string();
    let now_unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let placeholder_item = ClipItem {
        id: file_name.clone(),
        file_name: file_name.clone(),
        path: output_path.to_string_lossy().into_owned(),
        media_kind: library::MediaKind::Video,
        thumbnail_path: None,
        size_bytes: 0,
        duration_secs: target_duration_secs,
        width: None,
        height: None,
        fps: Some(fps as f32),
        created_at_unix_secs: now_unix_secs,
        is_processing: true,
    };
    let snapshot_ms = started.elapsed().as_millis() as u64;
    let placeholder_payload = build_clip_saved_payload(placeholder_item, 0, snapshot_ms, 0);

    // Step 2: Fire sound, capture-excluded Win32 overlay, and `clip-saved` placeholder card immediately!
    if settings.sound_enabled {
        sound::play_clip_saved_chime(settings.sound_volume_pct, &settings.custom_sound_path);
    }
    if settings.overlay_enabled {
        let subtitle = format!("{} sn · {app_prefix}", settings.clip_duration_secs);
        overlay::show_clip_saved_overlay(active_output_idx, settings.overlay_corner, subtitle);
    }
    let _ = app.emit(CLIP_SAVED_EVENT, &placeholder_payload);

    // Step 3: Perform duration-exact selection, concat, optional tail trim, and thumbnail asynchronously.
    let app_bg = app.clone();
    let placeholder_id = file_name;
    tauri::async_runtime::spawn(async move {
        let ffmpeg_for_concat = ffmpeg_path.clone();
        let clips_dir_for_concat = clips_dir.clone();
        let output_for_concat = output_path.clone();

        let result = tokio::task::spawn_blocking(move || -> Result<(ClipItem, usize, usize), String> {
            let merged_tmp = output_for_concat.with_extension("merged.part.mp4");
            let work = (|| -> Result<(ClipItem, usize, usize), String> {
                let all_infos = probe_segments_info(&ffmpeg_for_concat, &frozen_segments);
                let durations: Vec<f64> = all_infos.iter().map(|i| i.duration_secs).collect();
                let picked_indices =
                    select_segments_for_target_duration(&durations, target_duration_secs);

                let picked_segments: Vec<PathBuf> = picked_indices
                    .iter()
                    .map(|&idx| frozen_segments[idx].clone())
                    .collect();
                let picked_infos: Vec<SegmentStreamInfo> =
                    picked_indices.iter().map(|&idx| all_infos[idx]).collect();
                let segs_used = picked_segments.len();

                let dims: Vec<Option<(u32, u32)>> = picked_infos.iter().map(|i| i.dims).collect();
                let mixed_target = detect_target_resolution(&dims);
                if let Some((target_w, target_h)) = mixed_target {
                    run_mixed_resolution_concat_ffmpeg(
                        &ffmpeg_for_concat,
                        &picked_segments,
                        &picked_infos,
                        target_w,
                        target_h,
                        active_encoder,
                        fps,
                        quality_profile,
                        &snap_dir,
                        &merged_tmp,
                    )?;
                } else {
                    run_concat_ffmpeg(&ffmpeg_for_concat, &picked_segments, &snap_dir, &merged_tmp)?;
                }

                // Exact tail trim: if > clipDurationSecs + 0.35s, keep only [total - target, total].
                let total_duration = library::probe_duration_secs(&ffmpeg_for_concat, &merged_tmp);
                if let Some((start_secs, end_secs)) =
                    compute_tail_trim_window(total_duration, target_duration_secs)
                {
                    let trim_res = mixed_target
                        .or_else(|| picked_infos.last().and_then(|i| i.dims));
                    trim_mp4_to_exact_tail(
                        &ffmpeg_for_concat,
                        &merged_tmp,
                        &output_for_concat,
                        start_secs,
                        end_secs,
                        trim_res,
                        active_encoder,
                        fps,
                        quality_profile,
                    )?;
                    let _ = std::fs::remove_file(&merged_tmp);
                } else {
                    std::fs::rename(&merged_tmp, &output_for_concat).map_err(|err| {
                        format!("Klip dosyası son konuma taşınamadı: {err}")
                    })?;
                }

                let item = library::build_clip_item_fast(
                    &ffmpeg_for_concat,
                    &clips_dir_for_concat,
                    &output_for_concat,
                )?;
                let pruned = library::enforce_storage_limit(
                    &clips_dir_for_concat,
                    max_storage_gb,
                    Some(&output_for_concat),
                );
                Ok((item, segs_used, pruned))
            })();
            let _ = std::fs::remove_file(&merged_tmp);
            let _ = std::fs::remove_dir_all(&snap_dir);
            work
        })
        .await;

        if let Some(st) = app_bg.try_state::<AppState>() {
            st.is_saving_clip.store(false, Ordering::SeqCst);
        }

        match result {
            Ok(Ok((clip_item, segs_used, pruned_count))) => {
                let elapsed_ms = started.elapsed().as_millis() as u64;
                let ready_payload =
                    build_clip_saved_payload(clip_item.clone(), segs_used, elapsed_ms, pruned_count);
                let _ = app_bg.emit(CLIP_READY_EVENT, &ready_payload);
                if pruned_count > 0 {
                    let _ = app_bg.emit(CLIPS_CHANGED_EVENT, ());
                }

                let body = format!(
                    "{} ({:.0} sn) kaydedildi.",
                    clip_item.file_name,
                    clip_item.duration_secs.round()
                );
                let _ = app_bg
                    .notification()
                    .builder()
                    .title("Clipper — Klip Kaydedildi")
                    .body(body)
                    .show();

                let thumb_id = clip_item.id.clone();
                let thumb_clip_path = clip_item.path.clone();
                let thumb_duration = clip_item.duration_secs;
                let maybe_thumb = tokio::task::spawn_blocking(move || {
                    library::ensure_thumbnail(
                        &ffmpeg_path,
                        &clips_dir,
                        &output_path,
                        thumb_duration,
                        true,
                    )
                })
                .await
                .ok()
                .flatten();

                if let Some(thumb_path) = maybe_thumb {
                    let _ = app_bg.emit(
                        library::CLIP_THUMBNAIL_READY_EVENT,
                        library::ClipThumbnailReadyPayload {
                            id: thumb_id,
                            path: thumb_clip_path,
                            thumbnail_path: thumb_path.to_string_lossy().into_owned(),
                        },
                    );
                }
            }
            Ok(Err(err)) => {
                let _ = app_bg.emit(
                    CLIP_FAILED_EVENT,
                    ClipFailedPayload {
                        id: placeholder_id,
                        error: err,
                    },
                );
            }
            Err(join_err) => {
                let _ = app_bg.emit(
                    CLIP_FAILED_EVENT,
                    ClipFailedPayload {
                        id: placeholder_id,
                        error: format!("Klip kayıt görevi hatası: {join_err}"),
                    },
                );
            }
        }
    });

    Ok(placeholder_payload)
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

    #[test]
    fn detects_mixed_resolutions_and_picks_newest_segment_target() {
        assert_eq!(detect_target_resolution(&[]), None);
        assert_eq!(
            detect_target_resolution(&[Some((1920, 1080)), Some((1920, 1080))]),
            None
        );
        assert_eq!(
            detect_target_resolution(&[Some((2560, 1440)), None, Some((2560, 1440))]),
            None
        );
        assert_eq!(
            detect_target_resolution(&[
                Some((2560, 1440)),
                Some((2560, 1440)),
                Some((1920, 1080)),
            ]),
            Some((1920, 1080))
        );
        assert_eq!(
            detect_target_resolution(&[Some((1920, 1080)), Some((2559, 1439))]),
            Some((2558, 1438))
        );
    }

    #[test]
    fn parses_batch_input_streams_and_groups_contiguous_runs() {
        let sample = concat!(
            "Input #0, mpegts, from 'seg_000000.ts':\n",
            "  Stream #0:0[0x100]: Video: h264 (High), yuv420p, 2560x1440, 60 fps\n",
            "  Stream #0:1[0x101]: Audio: aac, 48000 Hz, stereo\n",
            "Input #1, mpegts, from 'seg_000001.ts':\n",
            "  Stream #1:0[0x100]: Video: h264 (High), yuv420p, 2560x1440, 60 fps\n",
            "  Stream #1:1[0x101]: Audio: aac, 48000 Hz, stereo\n",
            "Input #2, mpegts, from 'seg_000002.ts':\n",
            "  Stream #2:0[0x100]: Video: h264 (High), yuv420p, 1920x1080, 60 fps\n",
        );
        let parsed = parse_batch_input_streams(sample, 3);
        assert_eq!(parsed[0].dims, Some((2560, 1440)));
        assert!(parsed[0].has_audio);
        assert_eq!(parsed[1].dims, Some((2560, 1440)));
        assert!(parsed[1].has_audio);
        assert_eq!(parsed[2].dims, Some((1920, 1080)));
        assert!(!parsed[2].has_audio);

        let segs = vec![
            PathBuf::from("a.ts"),
            PathBuf::from("b.ts"),
            PathBuf::from("c.ts"),
        ];
        let runs = group_contiguous_resolution_runs(&segs, &parsed);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].1.len(), 2);
        assert!(runs[0].0);
        assert_eq!(runs[1].1.len(), 1);
        assert!(!runs[1].0);

        let vf = build_scale_pad_filter(1920, 1080, EncoderKind::Nvenc, 60);
        assert!(vf.contains("scale=1920:1080:force_original_aspect_ratio=decrease,pad=1920:1080:(ow-iw)/2:(oh-ih)/2,setsar=1"));
        assert!(vf.contains("format=nv12"));
    }

    #[test]
    fn merges_mixed_resolution_ts_segments_smoothly_with_target_resolution() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_mixed_res_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let ffmpeg_path = crate::ffmpeg::verify_ffmpeg()
            .binary_path()
            .expect("sidecar FFmpeg required");

        // Segment 0: 640x360, Segment 1: 320x240 (4:3, newest -> target 320x240 with pad)
        let specs = [("seg_000000.ts", "640x360", "crimson"), ("seg_000001.ts", "320x240", "teal")];
        let mut segs = Vec::new();
        for (name, size, color) in specs {
            let seg = dir.join(name);
            let status = Command::new(&ffmpeg_path)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("color=c={color}:s={size}:r=30:d=1"),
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
            segs.push(seg);
        }

        let infos = probe_segments_info(&ffmpeg_path, &segs);
        assert_eq!(infos[0].dims, Some((640, 360)));
        assert_eq!(infos[1].dims, Some((320, 240)));
        assert!(infos[0].has_audio && infos[1].has_audio);

        let dims: Vec<Option<(u32, u32)>> = infos.iter().map(|i| i.dims).collect();
        let target = detect_target_resolution(&dims).expect("should detect mismatch");
        assert_eq!(target, (320, 240));

        let encoder_kind = crate::encoder::detect_best_encoder(&ffmpeg_path)
            .active_kind()
            .unwrap_or(EncoderKind::Libx264);

        let out_mp4 = dir.join("Mixed_Clip.mp4");
        run_mixed_resolution_concat_ffmpeg(
            &ffmpeg_path,
            &segs,
            &infos,
            target.0,
            target.1,
            encoder_kind,
            30,
            QualityProfile::High,
            &dir,
            &out_mp4,
        )
        .unwrap();

        let item = library::build_clip_item(&ffmpeg_path, &dir, &out_mp4, false).unwrap();
        assert_eq!(item.width, Some(320));
        assert_eq!(item.height, Some(240));
        assert!(item.duration_secs >= 1.7 && item.duration_secs <= 2.4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_instant_clip_saved_payload_before_thumbnail_completes() {
        let item = ClipItem {
            id: "Desktop_2026-12-25_23-10-00.mp4".to_string(),
            file_name: "Desktop_2026-12-25_23-10-00.mp4".to_string(),
            path: "C:\\Clips\\Desktop_2026-12-25_23-10-00.mp4".to_string(),
            media_kind: library::MediaKind::Video,
            thumbnail_path: None,
            size_bytes: 1_234_567,
            duration_secs: 30.0,
            width: Some(2560),
            height: Some(1440),
            fps: Some(60.0),
            created_at_unix_secs: 1_766_690_000,
            is_processing: true,
        };
        let payload = build_clip_saved_payload(item, 30, 84, 0);
        assert_eq!(payload.clip.media_kind, library::MediaKind::Video);
        assert!(payload.clip.is_processing);
        assert!(payload.clip.thumbnail_path.is_none());
        assert_eq!(payload.segments_used, 30);
        assert_eq!(payload.elapsed_ms, 84);
        assert_eq!(payload.pruned_count, 0);

        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["clip"]["mediaKind"], "video");
        assert_eq!(json["clip"]["isProcessing"], true);
        assert!(json["clip"]["thumbnailPath"].is_null());
        assert_eq!(json["elapsedMs"], 84);

        // Ready transition clears isProcessing on the exact same ID.
        let mut ready_item = payload.clip.clone();
        ready_item.is_processing = false;
        ready_item.size_bytes = 2_400_000;
        let ready = build_clip_saved_payload(ready_item, 31, 412, 0);
        assert_eq!(ready.clip.id, payload.clip.id);
        assert!(!ready.clip.is_processing);
    }

    #[test]
    fn selects_newest_to_oldest_segments_covering_target_duration_and_computes_tail_trim() {
        // 36 segments of 1.0s each; target = 30.0 -> needs >= 31.0s -> picks last 31 in chronological order.
        let durs_36 = vec![1.0; 36];
        let picked = select_segments_for_target_duration(&durs_36, 30.0);
        assert_eq!(picked.len(), 31);
        assert_eq!(picked.first(), Some(&5));
        assert_eq!(picked.last(), Some(&35));

        // Shorter buffer takes all completed segments.
        let durs_short = vec![0.95; 10];
        let picked_short = select_segments_for_target_duration(&durs_short, 30.0);
        assert_eq!(picked_short, (0..10).collect::<Vec<_>>());

        // Variable segment lengths (e.g. 0.8s + 1.4s): accumulates real durations from newest.
        let var_durs = vec![2.0, 2.0, 0.8, 1.4, 1.1];
        let picked_var = select_segments_for_target_duration(&var_durs, 3.0);
        // From newest: 1.1 + 1.4 + 0.8 = 3.3 (< 4.0) + 2.0 = 5.3 (>= 4.0) -> indices [1, 2, 3, 4]
        assert_eq!(picked_var, vec![1, 2, 3, 4]);

        // Tail trim window only triggers when excess > 0.35s.
        assert_eq!(compute_tail_trim_window(30.30, 30.0), None);
        let win = compute_tail_trim_window(31.80, 30.0).expect("should trim excess head");
        assert!((win.0 - 1.80).abs() < 1e-6);
        assert!((win.1 - 31.80).abs() < 1e-6);
    }

    #[test]
    fn trims_merged_mp4_to_exact_tail_window_using_sidecar_ffmpeg() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_tail_trim_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let ffmpeg_path = crate::ffmpeg::verify_ffmpeg()
            .binary_path()
            .expect("sidecar FFmpeg required");

        let src = dir.join("merged.mp4");
        let dst = dir.join("exact.mp4");
        let status = Command::new(&ffmpeg_path)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=purple:s=320x180:r=30:d=4.5",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo",
                "-t",
                "4.5",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&src)
            .status()
            .unwrap();
        assert!(status.success());

        let (start, end) = compute_tail_trim_window(4.5, 3.0).unwrap();
        let enc = crate::encoder::detect_best_encoder(&ffmpeg_path)
            .active_kind()
            .unwrap_or(EncoderKind::Libx264);
        trim_mp4_to_exact_tail(
            &ffmpeg_path,
            &src,
            &dst,
            start,
            end,
            Some((320, 180)),
            enc,
            30,
            QualityProfile::High,
        )
        .unwrap();

        let trimmed_dur = library::probe_duration_secs(&ffmpeg_path, &dst);
        assert!(
            (trimmed_dur - 3.0).abs() < 0.25,
            "expected ~3.0s, got {trimmed_dur}s"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
