use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::ffmpeg::configure_background_command;
use crate::settings::QualityProfile;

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
            Self::Libx264 => "İşlemci (Yedek)",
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
pub struct EncoderReport {
    pub state: EncoderDetectionState,
    pub active: Option<EncoderProbeResult>,
    pub probes: Vec<EncoderProbeResult>,
}

impl Default for EncoderReport {
    fn default() -> Self {
        Self {
            state: EncoderDetectionState::Detecting,
            active: None,
            probes: Vec::new(),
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

fn run_single_probe(ffmpeg_path: &Path, kind: EncoderKind) -> EncoderProbeResult {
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
        kind.ffmpeg_name(),
    ]);

    if matches!(kind, EncoderKind::Libx264) {
        cmd.args(["-preset", "ultrafast"]);
    }

    cmd.args(["-pix_fmt", kind.probe_pix_fmt(), "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return build_probe_result(kind, false, Some(err.to_string())),
    };

    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                let _ = child.kill();
                return build_probe_result(kind, false, Some(err.to_string()));
            }
        }
    };

    let Some(exit_status) = status else {
        return build_probe_result(kind, false, Some("Süre aşımı (6 sn).".to_string()));
    };

    if exit_status.success() {
        return build_probe_result(kind, true, None);
    }

    let mut stderr_buf = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut stderr_buf);
    }
    let summary = summarize_probe_error(&stderr_buf, exit_status.code());
    build_probe_result(kind, false, Some(summary))
}

fn summarize_probe_error(stderr: &str, code: Option<i32>) -> String {
    let first_meaningful = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty());

    match first_meaningful {
        Some(line) if line.len() > 140 => format!("{}…", &line[..140]),
        Some(line) => line.to_string(),
        None => format!(
            "Desteklenmiyor (çıkış kodu: {})",
            code.map(|c| c.to_string()).unwrap_or_else(|| "bilinmiyor".to_string())
        ),
    }
}

/// Probes NVIDIA NVENC, AMD AMF, Intel QSV, and libx264 in priority order via real 1-frame encodes.
pub fn detect_best_encoder(ffmpeg_path: &Path) -> EncoderReport {
    let mut probes = Vec::with_capacity(EncoderKind::PRIORITY_ORDER.len());
    for kind in EncoderKind::PRIORITY_ORDER {
        probes.push(run_single_probe(ffmpeg_path, kind));
    }
    select_best_from_probes(probes)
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
    }
}

/// Returns tuned low-latency H.264 encoder arguments aligned to 2-second IDR keyframes
/// for the requested quality profile (`Balanced`, `High`, `Ultra`).
pub fn build_encoder_args(
    kind: EncoderKind,
    fps: u32,
    segment_duration_secs: u32,
    profile: QualityProfile,
) -> Vec<String> {
    let gop = (fps.max(1) * segment_duration_secs.max(1)).to_string();
    let mut args = vec!["-c:v".to_string(), kind.ffmpeg_name().to_string()];

    match kind {
        EncoderKind::Nvenc => {
            let (preset, cq, bitrate, maxrate, bufsize) = match profile {
                QualityProfile::Balanced => ("p4", "24", "10M", "16M", "24M"),
                QualityProfile::High => ("p4", "20", "18M", "28M", "40M"),
                QualityProfile::Ultra => ("p5", "17", "30M", "45M", "64M"),
            };
            args.extend(
                [
                    "-preset",
                    preset,
                    "-tune",
                    "ll",
                    "-rc",
                    "vbr",
                    "-cq",
                    cq,
                    "-b:v",
                    bitrate,
                    "-maxrate",
                    maxrate,
                    "-bufsize",
                    bufsize,
                    "-spatial-aq",
                    "1",
                    "-g",
                    &gop,
                    "-keyint_min",
                    &gop,
                    "-no-scenecut",
                    "1",
                    "-bf",
                    "0",
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
        EncoderKind::Amf => {
            let (quality, qvbr, bitrate, maxrate, bufsize) = match profile {
                QualityProfile::Balanced => ("speed", "24", "10M", "16M", "24M"),
                QualityProfile::High => ("balanced", "20", "18M", "28M", "40M"),
                QualityProfile::Ultra => ("quality", "17", "30M", "45M", "64M"),
            };
            args.extend(
                [
                    "-usage",
                    "ultralowlatency",
                    "-quality",
                    quality,
                    "-rc",
                    "vbr_peak",
                    "-qvbr_quality_level",
                    qvbr,
                    "-b:v",
                    bitrate,
                    "-maxrate",
                    maxrate,
                    "-bufsize",
                    bufsize,
                    "-g",
                    &gop,
                    "-keyint_min",
                    &gop,
                    "-bf",
                    "0",
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
        EncoderKind::Qsv => {
            let (preset, global_q, bitrate, maxrate, bufsize) = match profile {
                QualityProfile::Balanced => ("veryfast", "24", "10M", "16M", "24M"),
                QualityProfile::High => ("faster", "20", "18M", "28M", "40M"),
                QualityProfile::Ultra => ("fast", "17", "30M", "45M", "64M"),
            };
            args.extend(
                [
                    "-preset",
                    preset,
                    "-global_quality",
                    global_q,
                    "-b:v",
                    bitrate,
                    "-maxrate",
                    maxrate,
                    "-bufsize",
                    bufsize,
                    "-g",
                    &gop,
                    "-keyint_min",
                    &gop,
                    "-bf",
                    "0",
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
        EncoderKind::Libx264 => {
            let (preset, crf, maxrate, bufsize) = match profile {
                QualityProfile::Balanced => ("ultrafast", "24", "12M", "18M"),
                QualityProfile::High => ("superfast", "20", "22M", "32M"),
                QualityProfile::Ultra => ("veryfast", "17", "35M", "50M"),
            };
            args.extend(
                [
                    "-preset",
                    preset,
                    "-tune",
                    "zerolatency",
                    "-crf",
                    crf,
                    "-maxrate",
                    maxrate,
                    "-bufsize",
                    bufsize,
                    "-pix_fmt",
                    "yuv420p",
                    "-g",
                    &gop,
                    "-keyint_min",
                    &gop,
                    "-sc_threshold",
                    "0",
                    "-bf",
                    "0",
                ]
                .into_iter()
                .map(str::to_string),
            );
        }
    }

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
    fn detects_real_encoder_using_sidecar_ffmpeg() {
        let status = verify_ffmpeg();
        let path = status.binary_path().expect("sidecar FFmpeg must be present");
        let report = detect_best_encoder(&path);
        assert_eq!(report.state, EncoderDetectionState::Ready);
        assert!(report.active.is_some());
        assert_eq!(report.probes.len(), 4);
    }
}
