use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::ffmpeg::configure_background_command;
use crate::settings::{QualityProfile, VideoCodec};

const PROBE_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncoderKind {
    Nvenc,
    Amf,
    Qsv,
    Libx264,
}

impl EncoderKind {
    pub const PRIORITY_ORDER: [Self; 4] = [Self::Nvenc, Self::Amf, Self::Qsv, Self::Libx264];

    pub fn ffmpeg_name(self) -> &'static str {
        match self {
            Self::Nvenc => "h264_nvenc",
            Self::Amf => "h264_amf",
            Self::Qsv => "h264_qsv",
            Self::Libx264 => "libx264",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Nvenc => "NVIDIA NVENC (H.264)",
            Self::Amf => "AMD AMF (H.264)",
            Self::Qsv => "Intel Quick Sync (H.264)",
            Self::Libx264 => "CPU libx264 (Ultrafast)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Nvenc => "NVENC",
            Self::Amf => "AMF",
            Self::Qsv => "QSV",
            Self::Libx264 => "x264 CPU",
        }
    }

    pub fn vendor_label(self) -> &'static str {
        match self {
            Self::Nvenc => "NVIDIA GPU",
            Self::Amf => "AMD GPU",
            Self::Qsv => "Intel GPU",
            Self::Libx264 => "CPU (Fallback)",
        }
    }

    pub fn is_hardware(self) -> bool {
        !matches!(self, Self::Libx264)
    }

    pub fn probe_pix_fmt(self) -> &'static str {
        match self {
            Self::Libx264 => "yuv420p",
            _ => "nv12",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderProbeResult {
    pub kind: EncoderKind,
    pub ffmpeg_name: String,
    pub display_name: String,
    pub short_label: String,
    pub vendor_label: String,
    pub is_hardware: bool,
    pub available: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EncoderDetectionState {
    Detecting,
    Ready,
    Unavailable,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecSupportInfo {
    pub codec: VideoCodec,
    pub label: String,
    pub available: bool,
    pub ffmpeg_encoder: Option<String>,
    pub native_mft_available: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderReport {
    pub state: EncoderDetectionState,
    pub active: Option<EncoderProbeResult>,
    pub probes: Vec<EncoderProbeResult>,
    pub codecs: Vec<CodecSupportInfo>,
}

impl Default for EncoderReport {
    fn default() -> Self {
        Self {
            state: EncoderDetectionState::Detecting,
            active: None,
            probes: Vec::new(),
            codecs: Vec::new(),
        }
    }
}

impl EncoderReport {
    pub fn unavailable(reason: String) -> Self {
        Self {
            state: EncoderDetectionState::Unavailable,
            active: None,
            probes: vec![EncoderProbeResult {
                kind: EncoderKind::Libx264,
                ffmpeg_name: EncoderKind::Libx264.ffmpeg_name().to_string(),
                display_name: EncoderKind::Libx264.display_name().to_string(),
                short_label: EncoderKind::Libx264.short_label().to_string(),
                vendor_label: EncoderKind::Libx264.vendor_label().to_string(),
                is_hardware: false,
                available: false,
                error: Some(reason),
            }],
            codecs: Vec::new(),
        }
    }

    pub fn active_kind(&self) -> Option<EncoderKind> {
        self.active.as_ref().map(|entry| entry.kind)
    }
}

fn build_probe_result(kind: EncoderKind, available: bool, error: Option<String>) -> EncoderProbeResult {
    EncoderProbeResult {
        kind,
        ffmpeg_name: kind.ffmpeg_name().to_string(),
        display_name: kind.display_name().to_string(),
        short_label: kind.short_label().to_string(),
        vendor_label: kind.vendor_label().to_string(),
        is_hardware: kind.is_hardware(),
        available,
        error,
    }
}

const MAX_PROBE_STDERR_BYTES: usize = 64 * 1024;

fn run_ffmpeg_encoder_probe(ffmpeg_path: &Path, encoder_name: &str, pix_fmt: &str) -> Result<(), String> {
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=256x256:r=30:d=0.1",
        "-frames:v",
        "1",
        "-c:v",
        encoder_name,
    ]);

    if encoder_name == "libx264" {
        cmd.args(["-preset", "ultrafast"]);
    }

    cmd.args(["-pix_fmt", pix_fmt, "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return Err(err.to_string()),
    };

    // Drain stderr concurrently (bounded to 64 KiB) so FFmpeg never blocks on a full pipe.
    let stderr_pipe = child.stderr.take();
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe {
            let _ = pipe.take(MAX_PROBE_STDERR_BYTES as u64).read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(Some(status)),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Ok(None);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(err.to_string());
            }
        }
    };

    let stderr_buf = stderr_thread.join().unwrap_or_default();

    let exit_status = match status {
        Ok(Some(st)) => st,
        Ok(None) => return Err("Timed out (6 s).".to_string()),
        Err(err) => return Err(err),
    };

    if exit_status.success() {
        Ok(())
    } else {
        Err(summarize_probe_error(&stderr_buf, exit_status.code()))
    }
}

fn run_single_probe(ffmpeg_path: &Path, kind: EncoderKind) -> EncoderProbeResult {
    match run_ffmpeg_encoder_probe(ffmpeg_path, kind.ffmpeg_name(), kind.probe_pix_fmt()) {
        Ok(()) => build_probe_result(kind, true, None),
        Err(err) => build_probe_result(kind, false, Some(err)),
    }
}

fn summarize_probe_error(stderr: &str, code: Option<i32>) -> String {
    let first_meaningful = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty());

    match first_meaningful {
        Some(line) if line.chars().count() > 140 => {
            let truncated: String = line.chars().take(140).collect();
            format!("{truncated}…")
        }
        Some(line) => line.to_string(),
        None => format!(
            "Unsupported (exit code: {})",
            code.map(|c| c.to_string()).unwrap_or_else(|| "unknown".to_string())
        ),
    }
}

/// Probes NVIDIA NVENC, AMD AMF, Intel QSV, and libx264 in priority order via real 1-frame encodes,
/// plus optional hardware HEVC / AV1 codec availability.
pub fn detect_best_encoder(ffmpeg_path: &Path) -> EncoderReport {
    let mut probes = Vec::with_capacity(EncoderKind::PRIORITY_ORDER.len());
    for kind in EncoderKind::PRIORITY_ORDER {
        probes.push(run_single_probe(ffmpeg_path, kind));
    }
    let mut report = select_best_from_probes(probes);
    report.codecs = probe_available_codecs(ffmpeg_path, report.active.as_ref());
    report
}

pub fn hevc_encoder_name_for(kind: EncoderKind) -> Option<&'static str> {
    match kind {
        EncoderKind::Nvenc => Some("hevc_nvenc"),
        EncoderKind::Amf => Some("hevc_amf"),
        EncoderKind::Qsv => Some("hevc_qsv"),
        EncoderKind::Libx264 => None,
    }
}

pub fn probe_available_codecs(
    ffmpeg_path: &Path,
    active_h264: Option<&EncoderProbeResult>,
) -> Vec<CodecSupportInfo> {
    let h264_info = CodecSupportInfo {
        codec: VideoCodec::H264,
        label: "H.264".to_string(),
        available: active_h264.is_some(),
        ffmpeg_encoder: active_h264.map(|p| p.ffmpeg_name.clone()),
        native_mft_available: crate::native_capture::has_hardware_mft_encoder(VideoCodec::H264),
        reason: active_h264.is_none().then(|| "No H.264 encoder available.".to_string()),
    };

    let hevc_mft = crate::native_capture::has_hardware_mft_encoder(VideoCodec::Hevc);
    let mut hevc_ffmpeg = None;
    for name in ["hevc_nvenc", "hevc_amf", "hevc_qsv"] {
        if run_ffmpeg_encoder_probe(ffmpeg_path, name, "nv12").is_ok() {
            hevc_ffmpeg = Some(name.to_string());
            break;
        }
    }
    let hevc_avail = hevc_mft || hevc_ffmpeg.is_some();
    let hevc_info = CodecSupportInfo {
        codec: VideoCodec::Hevc,
        label: "HEVC (H.265)".to_string(),
        available: hevc_avail,
        ffmpeg_encoder: hevc_ffmpeg,
        native_mft_available: hevc_mft,
        reason: (!hevc_avail).then(|| "No hardware HEVC encoder detected.".to_string()),
    };

    let av1_mft = crate::native_capture::has_hardware_mft_encoder(VideoCodec::Av1);
    let mut av1_ffmpeg = None;
    for name in ["av1_nvenc", "av1_amf", "av1_qsv"] {
        if run_ffmpeg_encoder_probe(ffmpeg_path, name, "nv12").is_ok() {
            av1_ffmpeg = Some(name.to_string());
            break;
        }
    }
    // FFmpeg's MPEG-TS ring buffer muxes AV1 as an unreadable private data stream (`ts -> mp4`
    // fails with zero video streams). Expose hardware status honestly while keeping AV1 disabled
    // until a fragmented-MP4/CMAF ring buffer is added.
    let av1_reason = if av1_mft || av1_ffmpeg.is_some() {
        "Hardware AV1 detected, but MPEG-TS ring buffer cannot remux AV1 to MP4 yet. Use H.264 or HEVC."
    } else {
        "No hardware AV1 encoder detected."
    };
    let av1_info = CodecSupportInfo {
        codec: VideoCodec::Av1,
        label: "AV1".to_string(),
        available: false,
        ffmpeg_encoder: av1_ffmpeg,
        native_mft_available: av1_mft,
        reason: Some(av1_reason.to_string()),
    };

    vec![h264_info, hevc_info, av1_info]
}

pub fn select_best_from_probes(probes: Vec<EncoderProbeResult>) -> EncoderReport {
    let active = EncoderKind::PRIORITY_ORDER
        .iter()
        .find_map(|priority| probes.iter().find(|p| p.kind == *priority && p.available))
        .cloned();

    let state = if active.is_some() {
        EncoderDetectionState::Ready
    } else {
        EncoderDetectionState::Unavailable
    };

    EncoderReport {
        state,
        active,
        probes,
        codecs: Vec::new(),
    }
}

const REF_WIDTH: u64 = 2560;
const REF_HEIGHT: u64 = 1440;
const MIN_BITRATE_SCALE: f64 = 0.45;
const MAX_BITRATE_SCALE: f64 = 2.25;

/// Computes the pixel-area scaling factor relative to 2560×1440, clamped to `[0.45, 2.25]`.
pub fn resolution_bitrate_scale(resolution: Option<(u32, u32)>) -> f64 {
    let Some((width, height)) = resolution else {
        return 1.0;
    };
    if width == 0 || height == 0 {
        return 1.0;
    }
    let pixels = (width as f64) * (height as f64);
    let ref_pixels = (REF_WIDTH * REF_HEIGHT) as f64;
    (pixels / ref_pixels).clamp(MIN_BITRATE_SCALE, MAX_BITRATE_SCALE)
}

/// Scales a reference 2560×1440 bitrate (in kbps) by `scale` and rounds to the nearest 100 kbps.
pub fn scale_bitrate_kbps(base_kbps: u32, scale: f64) -> u32 {
    let scaled = (base_kbps as f64) * scale;
    let rounded = ((scaled / 100.0).round() * 100.0) as u32;
    rounded.max(100)
}

fn format_scaled_bitrate(base_kbps: u32, scale: f64) -> String {
    format!("{}k", scale_bitrate_kbps(base_kbps, scale))
}

/// Computes FPS-proportional bitrate cap scaling (`30 -> 0.60`, `60 -> 1.00`, `90 -> 1.25`, `120 -> 1.45`)
/// so static/low-FPS captures stay compact and `30 < 60 < 90 < 120` scaling remains monotonic.
pub fn fps_bitrate_scale(fps: u32) -> f64 {
    if fps <= 30 {
        0.60
    } else if fps <= 60 {
        1.00
    } else if fps <= 90 {
        1.25
    } else {
        1.45
    }
}

/// Builds low-latency encoder args for the requested `VideoCodec` (`H.264` or `HEVC` on HW).
/// Falls back cleanly to `build_encoder_args` (`H.264`) for `libx264` or `AV1`.
pub fn build_encoder_args_for_codec(
    kind: EncoderKind,
    codec: VideoCodec,
    fps: u32,
    segment_duration_secs: u32,
    profile: QualityProfile,
    resolution: Option<(u32, u32)>,
) -> Vec<String> {
    if codec == VideoCodec::Hevc {
        if let Some(hevc_name) = hevc_encoder_name_for(kind) {
            let mut args = build_encoder_args(kind, fps, segment_duration_secs, profile, resolution);
            if args.len() >= 2 && args[0] == "-c:v" {
                args[1] = hevc_name.to_string();
            }
            // Replace H.264-specific profile/level with HEVC Main.
            let mut cleaned = Vec::with_capacity(args.len());
            let mut i = 0;
            while i < args.len() {
                if matches!(args[i].as_str(), "-profile:v" | "-level:v") {
                    i += 2;
                    continue;
                }
                cleaned.push(args[i].clone());
                i += 1;
            }
            cleaned.extend(["-profile:v".to_string(), "main".to_string()]);
            return cleaned;
        }
    }
    build_encoder_args(kind, fps, segment_duration_secs, profile, resolution)
}

/// Returns tuned low-latency H.264 encoder arguments aligned to `segment_duration_secs`
/// IDR keyframes for the requested quality profile (`Balanced`, `High`, `Ultra`), using
/// pure CQ (`-b:v 0`) with resolution+FPS-scaled `-maxrate`/`-bufsize` caps so static menus
/// never bloat while gameplay keeps full visual clarity at 30/60/120 FPS.
pub fn build_encoder_args(
    kind: EncoderKind,
    fps: u32,
    segment_duration_secs: u32,
    profile: QualityProfile,
    resolution: Option<(u32, u32)>,
) -> Vec<String> {
    let seg_secs = segment_duration_secs.max(1);
    let gop = (fps.max(1) * seg_secs).to_string();
    let force_kf = format!("expr:gte(t,n_forced*{seg_secs})");
    let scale = resolution_bitrate_scale(resolution) * fps_bitrate_scale(fps);
    let mut args = vec!["-c:v".to_string(), kind.ffmpeg_name().to_string()];

    match kind {
        EncoderKind::Nvenc => {
            let (preset, cq, base_maxrate, base_bufsize) = match profile {
                QualityProfile::Balanced => ("p4", "26", 9_000, 18_000),
                QualityProfile::High => ("p4", "23", 15_000, 30_000),
                QualityProfile::Ultra => ("p4", "19", 24_000, 48_000),
            };
            let maxrate = format_scaled_bitrate(base_maxrate, scale);
            let bufsize = format_scaled_bitrate(base_bufsize, scale);
            args.extend(
                [
                    "-profile:v",
                    "high",
                    "-level:v",
                    "5.2",
                    "-preset",
                    preset,
                    "-tune",
                    "ll",
                    "-rc",
                    "vbr",
                    "-cq",
                    cq,
                    "-b:v",
                    "0",
                    "-maxrate",
                    &maxrate,
                    "-bufsize",
                    &bufsize,
                    "-spatial-aq",
                    "1",
                    "-g",
                    &gop,
                    "-keyint_min",
                    &gop,
                    "-no-scenecut",
                    "1",
                    "-forced-idr",
                    "1",
                    "-force_key_frames",
                    &force_kf,
                    "-bf",
                    "0",
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
        EncoderKind::Amf => {
            let (quality, qvbr, base_maxrate, base_bufsize) = match profile {
                QualityProfile::Balanced => ("speed", "26", 9_000, 18_000),
                QualityProfile::High => ("balanced", "23", 15_000, 30_000),
                QualityProfile::Ultra => ("quality", "19", 24_000, 48_000),
            };
            let maxrate = format_scaled_bitrate(base_maxrate, scale);
            let bufsize = format_scaled_bitrate(base_bufsize, scale);
            args.extend(
                [
                    "-profile:v",
                    "high",
                    "-level:v",
                    "5.2",
                    "-usage",
                    "ultralowlatency",
                    "-quality",
                    quality,
                    "-rc",
                    "vbr_peak",
                    "-qvbr_quality_level",
                    qvbr,
                    "-b:v",
                    "0",
                    "-maxrate",
                    &maxrate,
                    "-bufsize",
                    &bufsize,
                    "-g",
                    &gop,
                    "-keyint_min",
                    &gop,
                    "-force_key_frames",
                    &force_kf,
                    "-bf",
                    "0",
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
        EncoderKind::Qsv => {
            let (preset, global_q, base_maxrate, base_bufsize) = match profile {
                QualityProfile::Balanced => ("veryfast", "26", 9_000, 18_000),
                QualityProfile::High => ("faster", "23", 15_000, 30_000),
                QualityProfile::Ultra => ("fast", "19", 24_000, 48_000),
            };
            let maxrate = format_scaled_bitrate(base_maxrate, scale);
            let bufsize = format_scaled_bitrate(base_bufsize, scale);
            args.extend(
                [
                    "-profile:v",
                    "high",
                    "-preset",
                    preset,
                    "-global_quality",
                    global_q,
                    "-maxrate",
                    &maxrate,
                    "-bufsize",
                    &bufsize,
                    "-g",
                    &gop,
                    "-keyint_min",
                    &gop,
                    "-force_key_frames",
                    &force_kf,
                    "-bf",
                    "0",
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
        EncoderKind::Libx264 => {
            let (preset, crf, base_maxrate, base_bufsize) = match profile {
                QualityProfile::Balanced => ("ultrafast", "26", 9_000, 18_000),
                QualityProfile::High => ("superfast", "23", 15_000, 30_000),
                QualityProfile::Ultra => ("veryfast", "19", 24_000, 48_000),
            };
            let maxrate = format_scaled_bitrate(base_maxrate, scale);
            let bufsize = format_scaled_bitrate(base_bufsize, scale);
            args.extend(
                [
                    "-profile:v",
                    "high",
                    "-level:v",
                    "5.2",
                    "-preset",
                    preset,
                    "-tune",
                    "zerolatency",
                    "-crf",
                    crf,
                    "-maxrate",
                    &maxrate,
                    "-bufsize",
                    &bufsize,
                    "-pix_fmt",
                    "yuv420p",
                    "-g",
                    &gop,
                    "-keyint_min",
                    &gop,
                    "-sc_threshold",
                    "0",
                    "-force_key_frames",
                    &force_kf,
                    "-bf",
                    "0",
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
    }

    // Signal standard BT.709 TV-range metadata for consistent playback colors without breaking
    // zero-copy D3D11 NVENC or hardware NV12 surfaces.
    args.extend(
        [
            "-color_range",
            "tv",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
        ]
        .into_iter()
        .map(str::to_string),
    );

    args
}

/// Returns file-size-efficient H.264 encoder arguments tuned for offline editor exports
/// (`Frame-Accurate` trim, multi-segment cuts, Crop, Spotlight). Drops live low-latency
/// constraints (`-tune ll`, `-bf 0`, 1s forced IDR) and uses `-b:v 0` VBR CQ / CRF so 30s
/// 1080p/1440p exports avoid bloated 120+ MB outputs while preserving clean visual quality.
pub fn build_export_encoder_args(
    kind: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    resolution: Option<(u32, u32)>,
) -> Vec<String> {
    let gop = (fps.max(1) * 2).to_string();
    let scale = resolution_bitrate_scale(resolution);
    let mut args = vec!["-c:v".to_string(), kind.ffmpeg_name().to_string()];

    match kind {
        EncoderKind::Nvenc => {
            let (preset, cq, base_maxrate, base_bufsize) = match profile {
                QualityProfile::Balanced => ("p4", "25", 8_000, 16_000),
                QualityProfile::High => ("p4", "22", 14_000, 28_000),
                QualityProfile::Ultra => ("p5", "19", 24_000, 48_000),
            };
            let maxrate = format_scaled_bitrate(base_maxrate, scale);
            let bufsize = format_scaled_bitrate(base_bufsize, scale);
            args.extend(
                [
                    "-preset",
                    preset,
                    "-rc",
                    "vbr",
                    "-cq",
                    cq,
                    "-b:v",
                    "0",
                    "-maxrate",
                    &maxrate,
                    "-bufsize",
                    &bufsize,
                    "-spatial-aq",
                    "1",
                    "-temporal-aq",
                    "1",
                    "-g",
                    &gop,
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
        EncoderKind::Amf => {
            let (quality, qvbr, base_maxrate, base_bufsize) = match profile {
                QualityProfile::Balanced => ("balanced", "26", 8_000, 16_000),
                QualityProfile::High => ("balanced", "23", 14_000, 28_000),
                QualityProfile::Ultra => ("quality", "19", 24_000, 48_000),
            };
            let maxrate = format_scaled_bitrate(base_maxrate, scale);
            let bufsize = format_scaled_bitrate(base_bufsize, scale);
            args.extend(
                [
                    "-quality",
                    quality,
                    "-rc",
                    "vbr_peak",
                    "-qvbr_quality_level",
                    qvbr,
                    "-b:v",
                    "0",
                    "-maxrate",
                    &maxrate,
                    "-bufsize",
                    &bufsize,
                    "-g",
                    &gop,
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
        EncoderKind::Qsv => {
            let (preset, global_q, base_maxrate, base_bufsize) = match profile {
                QualityProfile::Balanced => ("faster", "26", 8_000, 16_000),
                QualityProfile::High => ("medium", "23", 14_000, 28_000),
                QualityProfile::Ultra => ("medium", "19", 24_000, 48_000),
            };
            let maxrate = format_scaled_bitrate(base_maxrate, scale);
            let bufsize = format_scaled_bitrate(base_bufsize, scale);
            args.extend(
                [
                    "-profile:v",
                    "high",
                    "-preset",
                    preset,
                    "-global_quality",
                    global_q,
                    "-maxrate",
                    &maxrate,
                    "-bufsize",
                    &bufsize,
                    "-g",
                    &gop,
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
        EncoderKind::Libx264 => {
            let (preset, crf, base_maxrate, base_bufsize) = match profile {
                QualityProfile::Balanced => ("veryfast", "23", 8_000, 16_000),
                QualityProfile::High => ("faster", "20", 14_000, 28_000),
                QualityProfile::Ultra => ("fast", "18", 24_000, 48_000),
            };
            let maxrate = format_scaled_bitrate(base_maxrate, scale);
            let bufsize = format_scaled_bitrate(base_bufsize, scale);
            args.extend(
                [
                    "-preset",
                    preset,
                    "-crf",
                    crf,
                    "-maxrate",
                    &maxrate,
                    "-bufsize",
                    &bufsize,
                    "-pix_fmt",
                    "yuv420p",
                    "-g",
                    &gop,
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
    }

    args.extend(
        [
            "-color_range",
            "tv",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
        ]
        .into_iter()
        .map(str::to_string),
    );

    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::verify_ffmpeg;

    #[test]
    fn prioritizes_hardware_over_software_encoder() {
        let probes = vec![
            build_probe_result(EncoderKind::Nvenc, false, Some("missing".to_string())),
            build_probe_result(EncoderKind::Amf, true, None),
            build_probe_result(EncoderKind::Qsv, false, Some("missing".to_string())),
            build_probe_result(EncoderKind::Libx264, true, None),
        ];
        let report = select_best_from_probes(probes);
        assert_eq!(report.state, EncoderDetectionState::Ready);
        assert_eq!(report.active_kind(), Some(EncoderKind::Amf));
    }

    #[test]
    fn falls_back_to_libx264_when_no_gpu_available() {
        let probes = vec![
            build_probe_result(EncoderKind::Nvenc, false, None),
            build_probe_result(EncoderKind::Amf, false, None),
            build_probe_result(EncoderKind::Qsv, false, None),
            build_probe_result(EncoderKind::Libx264, true, None),
        ];
        let report = select_best_from_probes(probes);
        assert_eq!(report.active_kind(), Some(EncoderKind::Libx264));
    }

    #[test]
    fn scales_bitrates_for_1080p_1440p_4k_and_30_60_120_fps() {
        fn arg_value<'a>(args: &'a [String], flag: &str) -> &'a str {
            let idx = args.iter().position(|a| a == flag).expect("missing flag");
            &args[idx + 1]
        }

        // 1080p @ 60 FPS High: scale = 0.5625 * 1.0 = 0.5625, pure CQ (-b:v 0)
        let args_1080 = build_encoder_args(
            EncoderKind::Nvenc,
            60,
            1,
            QualityProfile::High,
            Some((1920, 1080)),
        );
        assert_eq!(arg_value(&args_1080, "-b:v"), "0");
        assert_eq!(arg_value(&args_1080, "-cq"), "23");
        assert_eq!(arg_value(&args_1080, "-maxrate"), "8400k");
        assert_eq!(arg_value(&args_1080, "-bufsize"), "16900k");

        // 1440p @ 30 / 60 / 120 FPS High: monotonic cap scaling
        let args_1440_30 = build_encoder_args(
            EncoderKind::Nvenc,
            30,
            1,
            QualityProfile::High,
            Some((2560, 1440)),
        );
        let args_1440_60 = build_encoder_args(
            EncoderKind::Nvenc,
            60,
            1,
            QualityProfile::High,
            Some((2560, 1440)),
        );
        let args_1440_90 = build_encoder_args(
            EncoderKind::Nvenc,
            90,
            1,
            QualityProfile::High,
            Some((2560, 1440)),
        );
        let args_1440_120 = build_encoder_args(
            EncoderKind::Nvenc,
            120,
            1,
            QualityProfile::High,
            Some((2560, 1440)),
        );
        assert_eq!(arg_value(&args_1440_30, "-maxrate"), "9000k");
        assert_eq!(arg_value(&args_1440_60, "-maxrate"), "15000k");
        assert_eq!(arg_value(&args_1440_90, "-maxrate"), "18800k");
        assert_eq!(arg_value(&args_1440_90, "-g"), "90");
        assert_eq!(arg_value(&args_1440_120, "-maxrate"), "21800k");
        assert_eq!(arg_value(&args_1440_120, "-level:v"), "5.2");
        assert_eq!(arg_value(&args_1440_120, "-g"), "120");
        assert_eq!(arg_value(&args_1440_120, "-keyint_min"), "120");

        // 4K @ 60 FPS Ultra: scale = 2.25 * 1.0 = 2.25
        let args_4k = build_encoder_args(
            EncoderKind::Nvenc,
            60,
            1,
            QualityProfile::Ultra,
            Some((3840, 2160)),
        );
        assert_eq!(arg_value(&args_4k, "-b:v"), "0");
        assert_eq!(arg_value(&args_4k, "-preset"), "p4");
        assert_eq!(arg_value(&args_4k, "-maxrate"), "54000k");
        assert_eq!(arg_value(&args_4k, "-bufsize"), "108000k");

        // Clamping extremes: tiny -> 0.45, 8K -> 2.25
        assert!((resolution_bitrate_scale(Some((640, 360))) - 0.45).abs() < 1e-9);
        assert!((resolution_bitrate_scale(Some((7680, 4320))) - 2.25).abs() < 1e-9);
        assert!((resolution_bitrate_scale(None) - 1.0).abs() < 1e-9);

        // Software fallback scales maxrate/bufsize by both resolution and FPS
        let x264_1080_30 = build_encoder_args(
            EncoderKind::Libx264,
            30,
            1,
            QualityProfile::Balanced,
            Some((1920, 1080)),
        );
        assert_eq!(arg_value(&x264_1080_30, "-maxrate"), "3000k");
        assert_eq!(arg_value(&x264_1080_30, "-bufsize"), "6100k");
    }

    #[test]
    fn includes_short_gop_and_bt709_color_tags_for_all_encoders() {
        for kind in EncoderKind::PRIORITY_ORDER {
            let args = build_encoder_args(kind, 60, 1, QualityProfile::High, Some((1920, 1080)));
            assert!(
                args.windows(2).any(|w| w == ["-g", "60"]),
                "expected 1s GOP (-g 60) for {kind:?}"
            );
            assert!(args.windows(2).any(|w| w == ["-color_range", "tv"]));
            assert!(args.windows(2).any(|w| w == ["-colorspace", "bt709"]));
            assert!(args.windows(2).any(|w| w == ["-color_primaries", "bt709"]));
            assert!(args.windows(2).any(|w| w == ["-color_trc", "bt709"]));
            if matches!(kind, EncoderKind::Libx264) {
                assert!(args.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
            } else {
                // Zero-copy D3D11 NVENC / hardware encoders must not force yuv420p in recorder args.
                assert!(!args.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
            }
        }
    }

    #[test]
    fn offline_export_encoder_uses_b_v_zero_and_skips_low_latency_flags() {
        let nvenc = build_export_encoder_args(
            EncoderKind::Nvenc,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
        );
        assert!(nvenc.windows(2).any(|w| w == ["-b:v", "0"]));
        assert!(nvenc.windows(2).any(|w| w == ["-cq", "22"]));
        assert!(nvenc.windows(2).any(|w| w == ["-g", "120"]));
        assert!(!nvenc.windows(2).any(|w| w == ["-tune", "ll"]));
        assert!(!nvenc.windows(2).any(|w| w == ["-bf", "0"]));

        let x264 = build_export_encoder_args(
            EncoderKind::Libx264,
            30,
            QualityProfile::High,
            Some((1920, 1080)),
        );
        assert!(x264.windows(2).any(|w| w == ["-crf", "20"]));
        assert!(x264.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
        assert!(!x264.windows(2).any(|w| w == ["-tune", "zerolatency"]));
    }

    #[test]
    fn truncates_non_ascii_probe_stderr_on_char_boundaries() {
        let msg = "ğüşiöçĞÜŞİÖÇ ".repeat(20);
        assert!(msg.len() > 200);
        let summary = summarize_probe_error(&msg, Some(1));
        assert!(summary.ends_with('…'));
        assert_eq!(summary.chars().count(), 141);
    }

    #[test]
    fn detects_real_encoder_using_sidecar_ffmpeg() {
        let status = verify_ffmpeg();
        let path = status.binary_path().expect("sidecar FFmpeg must be present");
        let report = detect_best_encoder(&path);
        assert_eq!(report.state, EncoderDetectionState::Ready);
        assert!(report.active.is_some());
        assert_eq!(report.probes.len(), 4);
        assert_eq!(report.codecs.len(), 3);
        let h264 = report.codecs.iter().find(|c| c.codec == VideoCodec::H264).unwrap();
        assert!(h264.available);
        let hevc = report.codecs.iter().find(|c| c.codec == VideoCodec::Hevc).unwrap();
        let av1 = report.codecs.iter().find(|c| c.codec == VideoCodec::Av1).unwrap();
        assert!(!av1.available);
        println!(
            "CODEC_PROBE | h264={} (mft={}) | hevc={} (ff={:?}, mft={}) | av1_hw=(ff={:?}, mft={}, enabled={})",
            h264.available, h264.native_mft_available, hevc.available, hevc.ffmpeg_encoder, hevc.native_mft_available, av1.ffmpeg_encoder, av1.native_mft_available, av1.available
        );
    }

    #[test]
    fn builds_hevc_args_with_main_profile_and_bt709_fallback_safe() {
        let hevc = build_encoder_args_for_codec(
            EncoderKind::Nvenc,
            VideoCodec::Hevc,
            60,
            1,
            QualityProfile::High,
            Some((2560, 1440)),
        );
        assert!(hevc.windows(2).any(|w| w == ["-c:v", "hevc_nvenc"]));
        assert!(hevc.windows(2).any(|w| w == ["-profile:v", "main"]));
        assert!(!hevc.windows(2).any(|w| w == ["-profile:v", "high"]));
        assert!(hevc.windows(2).any(|w| w == ["-colorspace", "bt709"]));

        // Software fallback ignores HEVC and stays H.264 libx264.
        let sw = build_encoder_args_for_codec(
            EncoderKind::Libx264,
            VideoCodec::Hevc,
            60,
            1,
            QualityProfile::High,
            Some((1920, 1080)),
        );
        assert!(sw.windows(2).any(|w| w == ["-c:v", "libx264"]));

        // AV1 falls back cleanly to H.264.
        let av1 = build_encoder_args_for_codec(
            EncoderKind::Nvenc,
            VideoCodec::Av1,
            60,
            1,
            QualityProfile::High,
            Some((1920, 1080)),
        );
        assert!(av1.windows(2).any(|w| w == ["-c:v", "h264_nvenc"]));
    }
}
