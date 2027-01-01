use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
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
const AUDIO_NORMALIZE_FILTER: &str =
    "aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo";

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct SegmentStreamInfo {
    dims: Option<(u32, u32)>,
    has_audio: bool,
    audio_track_count: u32,
    audio_track_valid: [bool; 3],
    audio_stream_indices: [Option<usize>; 3],
    duration_secs: f64,
}

impl SegmentStreamInfo {
    fn group_key(self) -> (Option<(u32, u32)>, u32) {
        (self.dims, self.audio_track_count)
    }

    #[cfg(test)]
    pub(crate) fn duration_secs(self) -> f64 {
        self.duration_secs
    }
}

/// Validates that an FFmpeg `Stream #... Audio: ...` probe line specifies both
/// a non-zero sample rate (`Hz`) and a real non-zero channel count / layout.
pub fn parse_audio_stream_valid(stream_line: &str) -> bool {
    if !stream_line.contains("Audio:") {
        return false;
    }
    let lower = stream_line.to_ascii_lowercase();
    if lower.contains("0 channels") || lower.contains("unspecified") || lower.contains("none") {
        return false;
    }
    let has_hz = lower
        .split(',')
        .map(str::trim)
        .any(|part| {
            part.strip_suffix("hz")
                .map(str::trim)
                .and_then(|n| n.parse::<u32>().ok())
                .is_some_and(|hz| hz > 0)
        });
    if !has_hz {
        return false;
    }
    lower.split(',').map(str::trim).any(|part| {
        if matches!(
            part,
            "mono" | "stereo" | "quad" | "hexagonal" | "octagonal" | "downmix"
        ) || part.contains('.') && part.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            return true;
        }
        part.strip_suffix("channels")
            .or_else(|| part.strip_suffix("channel"))
            .map(str::trim)
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|ch| ch > 0)
    })
}

fn parse_stream_index(stream_line: &str) -> Option<usize> {
    let rest = stream_line.strip_prefix("Stream #")?;
    let col = rest.split_once(':')?.1;
    let digits: String = col.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<usize>().ok()
}

/// Parses FFmpeg errors like `[graph_0_in_0:3 @ 0x...] Neither number of channels nor channel layout specified`
/// into `(input_index, stream_index)`.
fn parse_graph_audio_layout_error(stderr: &str) -> Vec<(usize, usize)> {
    let mut hits = Vec::new();
    for line in stderr.lines() {
        if !line.contains("Neither number of channels nor channel layout specified") {
            continue;
        }
        if let Some(rest) = line.split("graph_0_in_").nth(1) {
            if let Some((in_str, rem)) = rest.split_once(':') {
                let st_str: String = rem.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let (Ok(in_idx), Ok(st_idx)) = (in_str.parse::<usize>(), st_str.parse::<usize>())
                {
                    hits.push((in_idx, st_idx));
                }
            }
        }
    }
    hits
}

/// Optional per-export audio adjustments (multi-track System/Mic gains, fades, normalize).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MicEffect {
    #[default]
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "headset_2009")]
    Headset2009,
    #[serde(rename = "dogshit_mic")]
    DogshitMic,
}

pub fn mic_effect_filter_chain(effect: MicEffect) -> Option<&'static str> {
    match effect {
        MicEffect::Off => None,
        MicEffect::Headset2009 => Some(
            "aresample=11025,aresample=48000,highpass=f=300,lowpass=f=3200,acompressor=threshold=-24dB:ratio=6:makeup=6dB,alimiter=limit=0.90:level=disabled",
        ),
        MicEffect::DogshitMic => Some(
            "aresample=8000,aresample=48000,highpass=f=380,lowpass=f=2600,acrusher=bits=5:mode=log:aa=0,volume=14dB,alimiter=limit=0.86:level=disabled",
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AudioMixOptions {
    pub system_volume_pct: u32,
    pub mic_volume_pct: u32,
    pub mute_system: bool,
    pub mute_mic: bool,
    pub volume_pct: u32,
    pub fade_in_secs: f64,
    pub fade_out_secs: f64,
    pub normalize_audio: bool,
    pub mic_effect: MicEffect,
}

impl Default for AudioMixOptions {
    fn default() -> Self {
        Self {
            system_volume_pct: 100,
            mic_volume_pct: 100,
            mute_system: false,
            mute_mic: false,
            volume_pct: 100,
            fade_in_secs: 0.0,
            fade_out_secs: 0.0,
            normalize_audio: false,
            mic_effect: MicEffect::Off,
        }
    }
}

pub fn has_custom_audio_mix(opts: AudioMixOptions, is_multi_track: bool) -> bool {
    let fade_in = opts.fade_in_secs.is_finite() && opts.fade_in_secs > 0.01;
    let fade_out = opts.fade_out_secs.is_finite() && opts.fade_out_secs > 0.01;
    if fade_in || fade_out || opts.normalize_audio || opts.mic_effect != MicEffect::Off {
        return true;
    }
    if is_multi_track {
        opts.system_volume_pct != 100
            || opts.mic_volume_pct != 100
            || opts.mute_system
            || opts.mute_mic
    } else {
        opts.volume_pct != 100
    }
}

pub fn is_audio_effectively_muted(
    mute_audio: bool,
    audio_mix: Option<AudioMixOptions>,
    is_multi_track: bool,
) -> bool {
    if mute_audio {
        return true;
    }
    let Some(opts) = audio_mix else {
        return false;
    };
    if is_multi_track {
        (opts.mute_system || opts.system_volume_pct == 0)
            && (opts.mute_mic || opts.mic_volume_pct == 0)
    } else {
        opts.volume_pct == 0
    }
}

/// Builds an FFmpeg audio `filter_complex` snippet producing `[out_label]`, combining
/// multi-track System (`sys_in`) + Mic (`mic_in`) via `amix=inputs=2:normalize=0:duration=first`
/// or scaling single-track (`single_in`), followed by optional `afade`, `dynaudnorm`, and `alimiter`.
pub fn build_export_audio_filter_chain(
    opts: AudioMixOptions,
    is_multi_track: bool,
    sys_in: &str,
    mic_in: &str,
    single_in: &str,
    out_dur_secs: f64,
    out_label: &str,
) -> Option<String> {
    let safe_dur = if out_dur_secs.is_finite() {
        out_dur_secs.max(0.1)
    } else {
        0.1
    };
    let fade_in = if opts.fade_in_secs.is_finite() {
        opts.fade_in_secs.clamp(0.0, (safe_dur - 0.05).max(0.0))
    } else {
        0.0
    };
    let fade_out = if opts.fade_out_secs.is_finite() {
        opts.fade_out_secs.clamp(0.0, (safe_dur - 0.05).max(0.0))
    } else {
        0.0
    };

    let mut post_filters: Vec<String> = Vec::new();
    let mut needs_limiter = opts.normalize_audio;

    if fade_in > 0.01 {
        post_filters.push(format!("afade=t=in:st=0:d={fade_in:.2}"));
    }
    if fade_out > 0.01 {
        let st_out = (safe_dur - fade_out).max(0.0);
        post_filters.push(format!("afade=t=out:st={st_out:.2}:d={fade_out:.2}"));
    }
    if opts.normalize_audio {
        post_filters.push("dynaudnorm=f=150:g=15:p=0.90".to_string());
    }

    if is_multi_track {
        let sys_pct = opts.system_volume_pct.min(200);
        let mic_pct = opts.mic_volume_pct.min(200);
        let sys_on = !opts.mute_system && sys_pct > 0;
        let mic_on = !opts.mute_mic && mic_pct > 0;
        if !sys_on && !mic_on {
            return None;
        }
        if (sys_on && sys_pct > 100) || (mic_on && mic_pct > 100) {
            needs_limiter = true;
        }
        if needs_limiter {
            post_filters.push("alimiter=limit=0.95".to_string());
        }
        let post = if post_filters.is_empty() {
            String::new()
        } else {
            format!(",{}", post_filters.join(","))
        };

        if sys_on && mic_on {
            let mut chains = Vec::with_capacity(3);
            let sys_src = if sys_pct == 100 {
                format!("[{sys_in}]")
            } else {
                let g = sys_pct as f64 / 100.0;
                chains.push(format!("[{sys_in}]volume={g:.2}[as_g]"));
                "[as_g]".to_string()
            };
            let mut mic_parts: Vec<String> = Vec::new();
            if let Some(fx) = mic_effect_filter_chain(opts.mic_effect) {
                mic_parts.push(fx.to_string());
            }
            if mic_pct != 100 {
                mic_parts.push(format!("volume={:.2}", mic_pct as f64 / 100.0));
            }
            let mic_src = if mic_parts.is_empty() {
                format!("[{mic_in}]")
            } else {
                chains.push(format!("[{mic_in}]{}[am_g]", mic_parts.join(",")));
                "[am_g]".to_string()
            };
            chains.push(format!(
                "{sys_src}{mic_src}amix=inputs=2:duration=first:dropout_transition=0:normalize=0{post}[{out_label}]"
            ));
            Some(chains.join(";"))
        } else {
            let (label, pct) = if sys_on {
                (sys_in, sys_pct)
            } else {
                (mic_in, mic_pct)
            };
            let mut filters = Vec::new();
            if !sys_on && mic_on {
                if let Some(fx) = mic_effect_filter_chain(opts.mic_effect) {
                    filters.push(fx.to_string());
                }
            }
            if pct != 100 {
                filters.push(format!("volume={:.2}", pct as f64 / 100.0));
            }
            filters.extend(post_filters);
            if filters.is_empty() {
                filters.push("anull".to_string());
            }
            Some(format!("[{label}]{}[{out_label}]", filters.join(",")))
        }
    } else {
        let pct = opts.volume_pct.min(200);
        if pct == 0 {
            return None;
        }
        if pct > 100 {
            needs_limiter = true;
        }
        let mut filters = Vec::new();
        if let Some(fx) = mic_effect_filter_chain(opts.mic_effect) {
            filters.push(fx.to_string());
        }
        if pct != 100 {
            filters.push(format!("volume={:.2}", pct as f64 / 100.0));
        }
        filters.extend(post_filters);
        if needs_limiter {
            filters.push("alimiter=limit=0.95".to_string());
        }
        if filters.is_empty() {
            return None;
        }
        Some(format!("[{single_in}]{}[{out_label}]", filters.join(",")))
    }
}

pub fn append_multitrack_titles(args: &mut Vec<String>, audio_track_count: u32) {
    if audio_track_count >= 3 {
        args.extend(
            [
                "-metadata:s:a:0",
                "title=Mix",
                "-metadata:s:a:1",
                "title=System",
                "-metadata:s:a:2",
                "title=Microphone",
            ]
            .into_iter()
            .map(str::to_string),
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetBitratePlan {
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub low_bitrate_warning: bool,
}

/// Computes target video/audio bitrates (kbps) using a 0.91 safety margin so MP4 exports
/// stay comfortably below `target_mb` (e.g. Discord 10/25/50 MB limits).
pub fn calculate_target_video_bitrate_kbps(
    target_mb: f64,
    out_duration_secs: f64,
    include_audio: bool,
) -> Result<TargetBitratePlan, String> {
    if !target_mb.is_finite() || target_mb < 0.5 || target_mb > 2048.0 {
        return Err("Target file size must be between 0.5 MB and 2048 MB.".to_string());
    }
    if !out_duration_secs.is_finite() || out_duration_secs <= 0.1 {
        return Err("Output duration is too short for target size calculation.".to_string());
    }

    let safe_total_kbps =
        (target_mb * 1024.0 * 1024.0 * 8.0 / 1000.0) / out_duration_secs * 0.91;
    let audio_kbps = if !include_audio {
        0
    } else if safe_total_kbps < 1000.0 {
        64
    } else if safe_total_kbps < 1800.0 {
        96
    } else {
        128
    };
    let video_kbps = (safe_total_kbps - audio_kbps as f64).floor().max(120.0) as u32;
    let low_bitrate_warning = video_kbps < 900;

    Ok(TargetBitratePlan {
        video_kbps,
        audio_kbps,
        low_bitrate_warning,
    })
}

pub fn sanitize_export_speed(speed: f64) -> f64 {
    if !speed.is_finite() || speed <= 0.0 {
        return 1.0;
    }
    speed.clamp(0.25, 4.0)
}

pub fn is_custom_export_speed(speed: f64) -> bool {
    let s = sanitize_export_speed(speed);
    (s - 1.0).abs() > 0.01
}

/// Builds a pitch-preserving FFmpeg `atempo` filter chain for any playback speed factor.
pub fn build_atempo_chain(speed: f64) -> Option<String> {
    if !is_custom_export_speed(speed) {
        return None;
    }
    let mut remaining = sanitize_export_speed(speed);
    let mut factors = Vec::new();
    while remaining > 2.0 + 1e-6 {
        factors.push(2.0);
        remaining /= 2.0;
    }
    while remaining < 0.5 - 1e-6 {
        factors.push(0.5);
        remaining /= 0.5;
    }
    factors.push(remaining);
    Some(
        factors
            .into_iter()
            .map(|f| format!("atempo={f:.4}"))
            .collect::<Vec<_>>()
            .join(","),
    )
}

/// Builds capped-bitrate H.264 encoder arguments for `Target Size` exports.
pub fn build_target_size_encoder_args(
    encoder_kind: EncoderKind,
    fps: u32,
    video_kbps: u32,
) -> Vec<String> {
    let safe_fps = fps.max(1);
    let gop = safe_fps;
    let v_str = format!("{video_kbps}k");
    let buf_str = format!("{}k", video_kbps.saturating_mul(2).max(300));
    let mut args: Vec<String> = match encoder_kind {
        EncoderKind::Nvenc => vec![
            "-c:v", "h264_nvenc", "-preset", "p4", "-rc", "vbr", "-b:v", &v_str, "-maxrate",
            &v_str, "-bufsize", &buf_str, "-g",
        ]
        .into_iter()
        .map(str::to_string)
        .collect(),
        EncoderKind::Amf => vec![
            "-c:v", "h264_amf", "-rc", "vbr_peak", "-b:v", &v_str, "-maxrate", &v_str,
            "-bufsize", &buf_str, "-g",
        ]
        .into_iter()
        .map(str::to_string)
        .collect(),
        EncoderKind::Qsv => vec![
            "-c:v", "h264_qsv", "-b:v", &v_str, "-maxrate", &v_str, "-bufsize", &buf_str, "-g",
        ]
        .into_iter()
        .map(str::to_string)
        .collect(),
        EncoderKind::Libx264 => vec![
            "-c:v", "libx264", "-preset", "medium", "-b:v", &v_str, "-maxrate", &v_str,
            "-bufsize", &buf_str, "-pix_fmt", "yuv420p", "-g",
        ]
        .into_iter()
        .map(str::to_string)
        .collect(),
    };
    args.push(gop.to_string());
    args.extend(
        ["-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"]
            .into_iter()
            .map(str::to_string),
    );
    args
}

/// Builds FFmpeg CLI arguments for a two-stage `palettegen` + `paletteuse` short GIF export,
/// honoring trim range, optional multi-segment cut-outs, crop/spotlight, and export speed.
#[allow(clippy::too_many_arguments)]
pub fn build_gif_export_ffmpeg_args(
    source_path: &Path,
    output_path: &Path,
    start_secs: f64,
    end_secs: f64,
    segments: Option<&[TimeRange]>,
    resolution: Option<(u32, u32)>,
    crop_region: Option<CropRegion>,
    speed: f64,
    width_px: u32,
    fps: u32,
) -> Result<Vec<String>, String> {
    let safe_width = width_px.clamp(240, 1280) & !1;
    let safe_fps = fps.clamp(5, 30);
    let safe_speed = sanitize_export_speed(speed);
    let custom_speed = is_custom_export_speed(safe_speed);

    let validate_range = |s: f64, e: f64, label: &str| -> Result<(), String> {
        if !s.is_finite() || !e.is_finite() || s < 0.0 || e < 0.0 || e <= s {
            return Err(format!("Invalid {label} range ({s}..{e})."));
        }
        Ok(())
    };
    if let Some(segs) = segments {
        for seg in segs {
            validate_range(seg.start_secs, seg.end_secs, "GIF segment")?;
        }
    } else {
        validate_range(start_secs, end_secs, "GIF")?;
    }

    let (eff_start, eff_end) = if let Some([single]) = segments {
        (single.start_secs, single.end_secs)
    } else {
        (start_secs, end_secs)
    };

    let mut filter_parts = Vec::new();
    let mut current_v = if let Some(segs) = segments.filter(|s| s.len() > 1) {
        let mut concat_in = String::new();
        for (i, seg) in segs.iter().enumerate() {
            filter_parts.push(format!(
                "[0:v]trim=start={:.3}:end={:.3},setpts=PTS-STARTPTS[gv{i}]",
                seg.start_secs, seg.end_secs
            ));
            concat_in.push_str(&format!("[gv{i}]"));
        }
        filter_parts.push(format!("{concat_in}concat=n={}:v=1:a=0[graw]", segs.len()));
        "graw"
    } else {
        "0:v"
    };

    if let Some(region) = crop_region {
        let Some((sw, sh)) = resolution else {
            return Err("Cannot apply crop/spotlight without known source video resolution.".to_string());
        };
        let mapped = if matches!(region.scope, CropScope::SelectedRange) {
            if let (Some(rs), Some(re)) = (region.range_start_secs, region.range_end_secs) {
                let kept: Vec<TimeRange> = match segments {
                    Some(list) if !list.is_empty() => list.to_vec(),
                    _ => vec![TimeRange {
                        start_secs: eff_start,
                        end_secs: eff_end,
                    }],
                };
                Some(map_source_range_to_output_timeline(&kept, rs, re))
            } else {
                None
            }
        } else {
            None
        };
        let chain = build_crop_filter_chain_with_ranges(
            current_v,
            "gcrop",
            region,
            sw,
            sh,
            mapped.as_deref(),
        )?;
        filter_parts.push(chain);
        current_v = "gcrop";
    }

    let mut post_v = Vec::new();
    if custom_speed {
        post_v.push(format!("setpts=PTS/{safe_speed:.4}"));
    }
    post_v.push(format!("fps={safe_fps}"));
    post_v.push(format!("scale={safe_width}:-1:flags=lanczos"));
    filter_parts.push(format!(
        "[{current_v}]{},split[gs0][gs1];[gs0]palettegen=stats_mode=diff[gp];[gs1][gp]paletteuse=dither=bayer:bayer_scale=5[gout]",
        post_v.join(",")
    ));

    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
        "-i".to_string(),
        source_path.to_string_lossy().into_owned(),
    ];

    if segments.map_or(true, |s| s.len() <= 1) {
        let clip_len = (eff_end - eff_start).max(0.2);
        args.extend([
            "-ss".to_string(),
            format!("{eff_start:.3}"),
            "-t".to_string(),
            format!("{clip_len:.3}"),
        ]);
    }

    args.extend([
        "-filter_complex".to_string(),
        filter_parts.join(";"),
        "-map".to_string(),
        "[gout]".to_string(),
        "-loop".to_string(),
        "0".to_string(),
        output_path.to_string_lossy().into_owned(),
    ]);
    Ok(args)
}

pub const CLIP_SAVED_EVENT: &str = "clip-saved";
pub const CLIP_READY_EVENT: &str = "clip-ready";
pub const CLIP_FAILED_EVENT: &str = "clip-failed";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeRange {
    pub start_secs: f64,
    pub end_secs: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrimMode {
    #[default]
    LosslessCopy,
    FrameAccurate,
}

/// Returns ordered encoder attempts for trimming: frame-accurate hardware encodes fall back
/// once to `libx264` if the GPU encoder fails (e.g. concurrent session limit during recording).
pub fn trim_encoder_candidates(mode: TrimMode, preferred: EncoderKind) -> Vec<EncoderKind> {
    match mode {
        TrimMode::LosslessCopy => vec![preferred],
        TrimMode::FrameAccurate if preferred.is_hardware() => vec![preferred, EncoderKind::Libx264],
        TrimMode::FrameAccurate => vec![EncoderKind::Libx264],
    }
}

/// Returns ordered hardware decode attempts for offline `Frame-Accurate` exports,
/// always falling back cleanly to CPU decode (`None`) if hardware decode fails.
pub fn hwaccel_decode_candidates(encoder: EncoderKind) -> Vec<Option<&'static str>> {
    match encoder {
        EncoderKind::Nvenc => vec![Some("cuda"), None],
        EncoderKind::Amf => vec![Some("d3d11va"), None],
        EncoderKind::Qsv => vec![Some("qsv"), None],
        EncoderKind::Libx264 => vec![None],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CropEffect {
    #[default]
    Crop,
    Spotlight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpotlightStrength {
    Soft,
    #[default]
    Balanced,
    Strong,
}

impl SpotlightStrength {
    /// Returns `(blur_px_1080p, brightness, saturation, downscale_div)` matching
    /// frontend `src/lib/spotlight.ts` (`SPOTLIGHT_PRESETS`).
    pub fn params(self) -> (f64, f64, f64, u32) {
        match self {
            // Soft uses 1/4 downscale to avoid blockiness on mild blur; Balanced/Strong use 1/8.
            Self::Soft => (5.0, 0.86, 0.88, 4),
            Self::Balanced => (9.0, 0.72, 0.72, 8),
            Self::Strong => (15.0, 0.56, 0.55, 8),
        }
    }
}

/// Computes `(blur_w, blur_h, gblur_sigma)` scaled for both source resolution and downscale factor
/// so output matches CSS `backdrop-filter: blur(blurPx * (renderH / 1080))` consistently.
pub fn compute_spotlight_blur(strength: SpotlightStrength, src_w: u32, src_h: u32) -> (u32, u32, f64) {
    let (blur_px, _, _, div) = strength.params();
    let bw = ((src_w / div) & !1).max(16);
    let bh = ((src_h / div) & !1).max(16);
    let sigma = ((blur_px * (src_h as f64 / 1080.0)) / div as f64).max(0.5);
    (bw, bh, sigma)
}

/// Builds a TV-range BT.709 multiplicative `lutyuv` filter matching CSS `brightness()` and
/// `saturate()` without crushing dark scenes to pure black.
pub fn build_spotlight_lutyuv_filter(brightness: f64, saturation: f64) -> String {
    format!(
        "lutyuv=y='clip(16+(val-16)*{brightness:.2},16,235)':u='clip(128+(val-128)*{saturation:.2},16,240)':v='clip(128+(val-128)*{saturation:.2},16,240)'"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CropScope {
    #[default]
    WholeClip,
    SelectedRange,
}

/// Normalized (`0.0..=1.0`) crop/focus region mapped against the actual rendered video frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CropRegion {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub effect: CropEffect,
    #[serde(default)]
    pub strength: SpotlightStrength,
    #[serde(default)]
    pub scope: CropScope,
    #[serde(default)]
    pub range_start_secs: Option<f64>,
    #[serde(default)]
    pub range_end_secs: Option<f64>,
}

impl Default for CropRegion {
    fn default() -> Self {
        Self {
            x: 0.15,
            y: 0.15,
            width: 0.7,
            height: 0.7,
            effect: CropEffect::Crop,
            strength: SpotlightStrength::Balanced,
            scope: CropScope::WholeClip,
            range_start_secs: None,
            range_end_secs: None,
        }
    }
}

/// Maps a requested source-timeline range `[req_start, req_end]` onto the post-concat output
/// timeline defined by `kept_segments` (accounting for trimmed head and middle `Cut Out` holes).
pub fn map_source_range_to_output_timeline(
    kept_segments: &[TimeRange],
    req_start: f64,
    req_end: f64,
) -> Vec<TimeRange> {
    if !req_start.is_finite() || !req_end.is_finite() || req_end <= req_start {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cursor = 0.0f64;

    for seg in kept_segments {
        let seg_len = (seg.end_secs - seg.start_secs).max(0.0);
        let os = req_start.max(seg.start_secs);
        let oe = req_end.min(seg.end_secs);
        if oe - os >= 0.02 {
            let mapped_start = cursor + (os - seg.start_secs);
            let mapped_end = cursor + (oe - seg.start_secs);
            if let Some(last) = out.last_mut() {
                let last_ref: &mut TimeRange = last;
                if (last_ref.end_secs - mapped_start).abs() < 0.02 {
                    last_ref.end_secs = mapped_end;
                    cursor += seg_len;
                    continue;
                }
            }
            out.push(TimeRange {
                start_secs: mapped_start,
                end_secs: mapped_end,
            });
        }
        cursor += seg_len;
    }

    out
}

fn format_enable_between_expr(ranges: &[TimeRange]) -> String {
    ranges
        .iter()
        .map(|r| format!("between(t,{:.3},{:.3})", r.start_secs, r.end_secs))
        .collect::<Vec<_>>()
        .join("+")
}

/// Resolves normalized `0..1` coordinates against `(src_w, src_h)` into even pixel integers
/// `(x, y, w, h)` compatible with H.264 `yuv420p`/`nv12`, enforcing minimum `16×16`.
pub fn resolve_even_crop_pixels(
    region: CropRegion,
    src_w: u32,
    src_h: u32,
) -> Result<(u32, u32, u32, u32), String> {
    if !region.x.is_finite()
        || !region.y.is_finite()
        || !region.width.is_finite()
        || !region.height.is_finite()
    {
        return Err("Invalid crop coordinates.".to_string());
    }
    let max_w = src_w & !1;
    let max_h = src_h & !1;
    if max_w < 16 || max_h < 16 {
        return Err("Source video is too small to crop (min 16×16).".to_string());
    }

    let nx = region.x.clamp(0.0, 1.0);
    let ny = region.y.clamp(0.0, 1.0);
    let nw = region.width.clamp(0.0, 1.0 - nx);
    let nh = region.height.clamp(0.0, 1.0 - ny);

    let mut x = ((nx * max_w as f64).round() as u32) & !1;
    let mut y = ((ny * max_h as f64).round() as u32) & !1;
    let mut w = ((nw * max_w as f64).round() as u32) & !1;
    let mut h = ((nh * max_h as f64).round() as u32) & !1;

    if x >= max_w {
        x = max_w - 16;
    }
    if y >= max_h {
        y = max_h - 16;
    }
    w = w.min(max_w - x) & !1;
    h = h.min(max_h - y) & !1;

    if w < 16 || h < 16 {
        return Err("Crop selection is too small (minimum 16×16 pixels).".to_string());
    }
    Ok((x, y, w, h))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterAccel {
    Cpu,
    /// Zero-copy VRAM 4-strip hybrid CUDA pipeline for NVIDIA `h264_nvenc` (`Whole Clip` Spotlight).
    CudaHybrid4Strip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotlightStrip {
    pub full: (u32, u32, u32, u32),
    pub tiny: (u32, u32, u32, u32),
}

/// Computes the 4 non-overlapping full-res strips `(fx, fy, fw, fh)` and matching even
/// tiny-frame crop rectangles `(tx, ty, tw, th)` surrounding `focus`.
pub fn compute_spotlight_4strips(
    focus: (u32, u32, u32, u32),
    src: (u32, u32),
    tiny: (u32, u32),
) -> Vec<SpotlightStrip> {
    let (x, y, w, h) = focus;
    let (src_w, src_h) = src;
    let (bw, bh) = tiny;
    let raw_strips = [
        // Top (full width)
        (0u32, 0u32, src_w, y),
        // Bottom (full width)
        (0, y.saturating_add(h), src_w, src_h.saturating_sub(y.saturating_add(h))),
        // Left (focus height only — zero overlap with top/bottom)
        (0, y, x, h),
        // Right (focus height only — zero overlap with top/bottom)
        (x.saturating_add(w), y, src_w.saturating_sub(x.saturating_add(w)), h),
    ];

    let mut out = Vec::with_capacity(4);
    for (fx, fy, fw, fh) in raw_strips {
        if fw < 2 || fh < 2 {
            continue;
        }
        let mut tx = (((fx as f64 / src_w as f64) * bw as f64).floor() as u32) & !1;
        let mut ty = (((fy as f64 / src_h as f64) * bh as f64).floor() as u32) & !1;
        if tx > bw.saturating_sub(2) {
            tx = bw.saturating_sub(2) & !1;
        }
        if ty > bh.saturating_sub(2) {
            ty = bh.saturating_sub(2) & !1;
        }
        let raw_tr = (((fx + fw) as f64 / src_w as f64) * bw as f64).ceil() as u32;
        let raw_tb = (((fy + fh) as f64 / src_h as f64) * bh as f64).ceil() as u32;
        let tr = raw_tr.min(bw).max(tx + 2);
        let tb = raw_tb.min(bh).max(ty + 2);
        let tw = (tr - tx).max(2).min(bw - tx) & !1;
        let th = (tb - ty).max(2).min(bh - ty) & !1;
        if tw >= 2 && th >= 2 {
            out.push(SpotlightStrip {
                full: (fx, fy, fw, fh),
                tiny: (tx, ty, tw, th),
            });
        }
    }
    out
}

/// Returns `true` when both dimensions are exact multiples of 16 (no NVDEC coded-height padding,
/// e.g. 720p, 1440p, 4K) so `-hwaccel_output_format cuda` chains multiple `overlay_cuda` stages cleanly.
/// Non-16-aligned frames (like 1080p → coded 1088) use `hwupload_cuda` to create an exact `hw_frames_ctx`.
pub fn supports_direct_cuda_overlay(src_w: u32, src_h: u32) -> bool {
    src_w % 16 == 0 && src_h % 16 == 0
}

/// Builds the zero-copy CUDA 4-strip hybrid Spotlight graph: keeps `[base]` in VRAM, downloads
/// only the tiny 1/8 (or 1/4 for Soft) frame for `gblur` + `lutyuv`, then uploads and upscales
/// only the 4 non-overlapping outer strips back onto VRAM via `overlay_cuda`.
pub fn build_cuda_4strip_spotlight_chain(
    input_label: &str,
    output_label: &str,
    region: CropRegion,
    src_w: u32,
    src_h: u32,
) -> Result<String, String> {
    let (x, y, w, h) = resolve_even_crop_pixels(region, src_w, src_h)?;
    let (bw, bh, sigma) = compute_spotlight_blur(region.strength, src_w, src_h);
    let (_, brightness, saturation, _) = region.strength.params();
    let lutyuv = build_spotlight_lutyuv_filter(brightness, saturation);
    let strips = compute_spotlight_4strips((x, y, w, h), (src_w, src_h), (bw, bh));
    if strips.is_empty() {
        return Ok(format!("[{input_label}]null[{output_label}]"));
    }

    let n = strips.len();
    let split_labels: Vec<String> = (0..n).map(|i| format!("[cs{i}]")).collect();
    let base_split = if supports_direct_cuda_overlay(src_w, src_h) {
        format!("[{input_label}]split=2[base0][sm0]")
    } else {
        // Avoid FFmpeg 9.1 overlay_cuda coded_height mismatch on non-16-aligned frames (e.g. 1080p/1088).
        format!("[{input_label}]hwupload_cuda,split=2[base0][sm0]")
    };
    let mut parts = vec![
        base_split,
        format!(
            "[sm0]scale_cuda={bw}:{bh}:interp_algo=bilinear:format=nv12,hwdownload,format=nv12,gblur=sigma={sigma:.2},{lutyuv},format=nv12,split={n}{}",
            split_labels.join("")
        ),
    ];

    for (i, strip) in strips.iter().enumerate() {
        let (_, _, fw, fh) = strip.full;
        let (tx, ty, tw, th) = strip.tiny;
        parts.push(format!(
            "[cs{i}]crop={tw}:{th}:{tx}:{ty},hwupload_cuda,scale_cuda={fw}:{fh}:interp_algo=bilinear:format=nv12[st{i}]"
        ));
    }

    let mut prev = "base0".to_string();
    for (i, strip) in strips.iter().enumerate() {
        let (fx, fy, _, _) = strip.full;
        let next = if i + 1 == n {
            output_label.to_string()
        } else {
            format!("co{i}")
        };
        parts.push(format!(
            "[{prev}][st{i}]overlay_cuda=x={fx}:y={fy}:eval=init[{next}]"
        ));
        prev = next;
    }

    Ok(parts.join(";"))
}

/// Builds a fast CPU Spotlight chain that trims and blurs ONLY the selected `[s..e]` interval
/// and concats it back with untouched raw head/tail slices (5.5× less CPU on 3s/30s clips!).
pub fn build_sliced_spotlight_chain(
    input_label: &str,
    output_label: &str,
    region: CropRegion,
    src_size: (u32, u32),
    clip_len: f64,
    range: (f64, f64),
) -> Result<String, String> {
    let (src_w, src_h) = src_size;
    let (range_start, range_end) = range;
    let (x, y, w, h) = resolve_even_crop_pixels(region, src_w, src_h)?;
    let (bw, bh, sigma) = compute_spotlight_blur(region.strength, src_w, src_h);
    let (_, brightness, saturation, _) = region.strength.params();
    let lutyuv = build_spotlight_lutyuv_filter(brightness, saturation);
    let rs = range_start.clamp(0.0, clip_len);
    let re = range_end.clamp(rs, clip_len);

    let has_head = rs >= 0.05;
    let has_tail = clip_len - re >= 0.05;
    let slice_count = 1 + usize::from(has_head) + usize::from(has_tail);
    let mut split_outs = String::new();
    for i in 0..slice_count {
        split_outs.push_str(&format!("[sl{i}]"));
    }

    let mut chains = vec![format!("[{input_label}]split={slice_count}{split_outs}")];
    let mut concat_ins = String::new();
    let mut slot = 0usize;

    if has_head {
        chains.push(format!("[sl{slot}]trim=0:{rs:.3},setpts=PTS-STARTPTS[sp_head]"));
        concat_ins.push_str("[sp_head]");
        slot += 1;
    }

    let mid_len = re - rs;
    let mid_in = format!("sl{slot}");
    if mid_len >= 0.50 {
        let fade_out_st = (mid_len - 0.20).max(0.05);
        chains.push(format!(
            "[{mid_in}]trim={rs:.3}:{re:.3},setpts=PTS-STARTPTS,split=3[mraw][mbg][mfg];\
             [mbg]scale={bw}:{bh}:flags=bilinear,gblur=sigma={sigma:.2},{lutyuv},scale={src_w}:{src_h}:flags=bilinear[mdim];\
             [mfg]crop={w}:{h}:{x}:{y}[mhi];\
             [mdim][mhi]overlay={x}:{y}:eval=init,format=yuva420p,fade=t=in:st=0:d=0.20:alpha=1,fade=t=out:st={fade_out_st:.3}:d=0.20:alpha=1[mfx];\
             [mraw][mfx]overlay=0:0:eval=init,format=yuv420p[sp_mid]"
        ));
    } else {
        chains.push(format!(
            "[{mid_in}]trim={rs:.3}:{re:.3},setpts=PTS-STARTPTS,split=2[mbg][mfg];\
             [mbg]scale={bw}:{bh}:flags=bilinear,gblur=sigma={sigma:.2},{lutyuv},scale={src_w}:{src_h}:flags=bilinear[mdim];\
             [mfg]crop={w}:{h}:{x}:{y}[mhi];\
             [mdim][mhi]overlay={x}:{y}:eval=init,format=yuv420p[sp_mid]"
        ));
    }
    concat_ins.push_str("[sp_mid]");
    slot += 1;

    if has_tail {
        chains.push(format!(
            "[sl{slot}]trim={re:.3}:{clip_len:.3},setpts=PTS-STARTPTS[sp_tail]"
        ));
        concat_ins.push_str("[sp_tail]");
    }

    chains.push(format!(
        "{concat_ins}concat=n={slice_count}:v=1:a=0,setsar=1[{output_label}]"
    ));
    Ok(chains.join(";"))
}

/// Builds a `filter_complex` chain applying hard `Crop`, `Focus Zoom` (`Crop` + `SelectedRange`),
/// or fast downscale-`gblur` `Spotlight` (with optional `SelectedRange` smooth fade + `enable`).
/// `output_ranges` contains the post-concat output timeline intervals when `scope == SelectedRange`.
pub fn build_crop_filter_chain_with_ranges(
    input_label: &str,
    output_label: &str,
    region: CropRegion,
    src_w: u32,
    src_h: u32,
    output_ranges: Option<&[TimeRange]>,
) -> Result<String, String> {
    let (x, y, w, h) = resolve_even_crop_pixels(region, src_w, src_h)?;
    let scoped_ranges = match (region.scope, output_ranges) {
        (CropScope::SelectedRange, Some(list)) if !list.is_empty() => Some(list),
        _ => None,
    };

    Ok(match region.effect {
        CropEffect::Crop => {
            if let Some(ranges) = scoped_ranges {
                // Focus Zoom: keep original frame resolution and zoom only during selected ranges.
                let enable = format_enable_between_expr(ranges);
                format!(
                    "[{input_label}]split=2[fz_base][fz_src];\
                     [fz_src]crop={w}:{h}:{x}:{y},scale={src_w}:{src_h}:force_original_aspect_ratio=decrease:flags=bilinear,pad={src_w}:{src_h}:(ow-iw)/2:(oh-ih)/2:color=#0a0c10[fz_zoom];\
                     [fz_base][fz_zoom]overlay=0:0:enable='{enable}',setsar=1[{output_label}]"
                )
            } else {
                format!("[{input_label}]crop={w}:{h}:{x}:{y},setsar=1[{output_label}]")
            }
        }
        CropEffect::Spotlight => {
            // Downscale -> Gaussian blur -> multiplicative lutyuv -> upscale.
            // Keeps Whole Clip pure yuv420p + `eval=init` (zero fade/yuva420p overhead).
            let (bw, bh, sigma) = compute_spotlight_blur(region.strength, src_w, src_h);
            let (_, brightness, saturation, _) = region.strength.params();
            let lutyuv = build_spotlight_lutyuv_filter(brightness, saturation);

            if let Some(ranges) = scoped_ranges {
                let enable = format_enable_between_expr(ranges);
                let fade_chain = if ranges.len() == 1
                    && (ranges[0].end_secs - ranges[0].start_secs) >= 0.5
                {
                    let st_in = ranges[0].start_secs;
                    let st_out = (ranges[0].end_secs - 0.20).max(st_in + 0.05);
                    format!(
                        "[sp_full]format=yuva420p,fade=t=in:st={st_in:.3}:d=0.20:alpha=1,fade=t=out:st={st_out:.3}:d=0.20:alpha=1[sp_fx];\
                         [sp_raw][sp_fx]overlay=0:0:enable='{enable}',setsar=1[{output_label}]"
                    )
                } else {
                    format!(
                        "[sp_raw][sp_full]overlay=0:0:enable='{enable}',setsar=1[{output_label}]"
                    )
                };
                format!(
                    "[{input_label}]split=3[sp_raw][sp_bg][sp_fg];\
                     [sp_bg]scale={bw}:{bh}:flags=bilinear,gblur=sigma={sigma:.2},{lutyuv},scale={src_w}:{src_h}:flags=bilinear[sp_dim];\
                     [sp_fg]crop={w}:{h}:{x}:{y}[sp_hi];\
                     [sp_dim][sp_hi]overlay={x}:{y}:eval=init[sp_full];\
                     {fade_chain}"
                )
            } else {
                format!(
                    "[{input_label}]split=2[sp_bg][sp_fg];\
                     [sp_bg]scale={bw}:{bh}:flags=bilinear,gblur=sigma={sigma:.2},{lutyuv},scale={src_w}:{src_h}:flags=bilinear[sp_dim];\
                     [sp_fg]crop={w}:{h}:{x}:{y},format=yuv420p[sp_hi];\
                     [sp_dim][sp_hi]overlay={x}:{y}:eval=init,setsar=1[{output_label}]"
                )
            }
        }
    })
}

#[cfg(test)]
pub fn build_crop_filter_chain(
    input_label: &str,
    output_label: &str,
    region: CropRegion,
    src_w: u32,
    src_h: u32,
) -> Result<String, String> {
    build_crop_filter_chain_with_ranges(input_label, output_label, region, src_w, src_h, None)
}

/// Builds FFmpeg CLI arguments for either fast lossless (`-c copy`) or frame-accurate
/// re-encoded trimming (active GPU encoder with `libx264` fallback), optional `-an`,
/// optional `CropRegion` (`Crop`, `Focus Zoom`, or `Spotlight`), and optional zero-copy CUDA 4-strip.
#[allow(clippy::too_many_arguments)]
pub fn build_trim_ffmpeg_args_full(
    source_path: &Path,
    output_path: &Path,
    start_secs: f64,
    end_secs: f64,
    mode: TrimMode,
    mute_audio: bool,
    encoder_kind: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    resolution: Option<(u32, u32)>,
    crop_region: Option<CropRegion>,
    hwaccel: Option<&str>,
    filter_accel: FilterAccel,
    audio_track_count: u32,
    audio_mix: Option<AudioMixOptions>,
    export_speed: f64,
    target_size_mb: Option<f64>,
    downscale_720p_30fps: bool,
) -> Result<Vec<String>, String> {
    let safe_speed = sanitize_export_speed(export_speed);
    let custom_speed = is_custom_export_speed(safe_speed);
    let is_multi_track = audio_track_count >= 3;
    let has_audio = audio_track_count > 0;
    let effective_mute = is_audio_effectively_muted(mute_audio, audio_mix, is_multi_track) || !has_audio;
    let use_custom_audio = !effective_mute
        && (custom_speed || audio_mix.is_some_and(|opts| has_custom_audio_mix(opts, is_multi_track)));
    let start_str = format!("{start_secs:.3}");
    let end_str = format!("{end_secs:.3}");
    let clip_len = (end_secs - start_secs).max(0.2);
    let out_clip_len = (clip_len / safe_speed).max(0.1);
    let duration_str = format!("{clip_len:.3}");
    let use_target_size = target_size_mb.is_some();
    let effective_mode = if crop_region.is_some()
        || use_custom_audio
        || custom_speed
        || use_target_size
        || downscale_720p_30fps
    {
        TrimMode::FrameAccurate
    } else {
        mode
    };
    let effective_fps = if downscale_720p_30fps { 30 } else { fps.max(1) };
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
    ];

    match effective_mode {
        TrimMode::LosslessCopy => {
            args.extend(["-ss", &start_str, "-to", &end_str, "-i"].into_iter().map(str::to_string));
            args.push(source_path.to_string_lossy().into_owned());
            if effective_mute {
                args.extend(["-map", "0:v:0", "-c:v", "copy", "-an"].into_iter().map(str::to_string));
            } else {
                args.extend(
                    ["-map", "0:v:0", "-map", "0:a?", "-c", "copy"]
                        .into_iter()
                        .map(str::to_string),
                );
                append_multitrack_titles(&mut args, audio_track_count);
            }
            args.extend(
                ["-avoid_negative_ts", "make_zero", "-movflags", "+faststart"]
                    .into_iter()
                    .map(str::to_string),
            );
        }
        TrimMode::FrameAccurate => {
            let allow_cuda_4strip = !custom_speed && !downscale_720p_30fps;
            let use_cuda_4strip = allow_cuda_4strip
                && matches!(filter_accel, FilterAccel::CudaHybrid4Strip)
                && matches!(encoder_kind, EncoderKind::Nvenc)
                && crop_region.is_some_and(|r| {
                    matches!(r.effect, CropEffect::Spotlight)
                        && matches!(r.scope, CropScope::WholeClip)
                });
            let direct_cuda_output = use_cuda_4strip
                && resolution.is_some_and(|(sw, sh)| supports_direct_cuda_overlay(sw, sh));
            if direct_cuda_output {
                args.extend(
                    ["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"]
                        .into_iter()
                        .map(str::to_string),
                );
            } else if use_cuda_4strip {
                args.extend(["-hwaccel", "cuda"].into_iter().map(str::to_string));
            } else if let Some(hw) = hwaccel {
                args.push("-hwaccel".to_string());
                args.push(hw.to_string());
            }
            // Place `-ss` and `-t` after `-i` for exact millisecond frame-accurate seeking.
            args.push("-i".to_string());
            args.push(source_path.to_string_lossy().into_owned());
            args.extend(["-ss", &start_str, "-t", &duration_str].into_iter().map(str::to_string));

            let mut filter_parts: Vec<String> = Vec::new();
            let mut mapped_video = "0:v:0";
            let mut v_label = "0:v";
            if let Some(region) = crop_region {
                let Some((sw, sh)) = resolution else {
                    return Err("Cannot apply crop/spotlight without known source video resolution.".to_string());
                };
                let chain = if use_cuda_4strip {
                    build_cuda_4strip_spotlight_chain("0:v", "vout_c", region, sw, sh)?
                } else if matches!(region.effect, CropEffect::Spotlight)
                    && matches!(region.scope, CropScope::SelectedRange)
                {
                    if let (Some(rs), Some(re)) = (region.range_start_secs, region.range_end_secs) {
                        let single = [TimeRange {
                            start_secs,
                            end_secs,
                        }];
                        let mapped = map_source_range_to_output_timeline(&single, rs, re);
                        if mapped.len() == 1
                            && (mapped[0].end_secs - mapped[0].start_secs) < clip_len * 0.75
                        {
                            build_sliced_spotlight_chain(
                                "0:v",
                                "vout_c",
                                region,
                                (sw, sh),
                                clip_len,
                                (mapped[0].start_secs, mapped[0].end_secs),
                            )?
                        } else {
                            build_crop_filter_chain_with_ranges(
                                "0:v",
                                "vout_c",
                                region,
                                sw,
                                sh,
                                Some(&mapped),
                            )?
                        }
                    } else {
                        build_crop_filter_chain_with_ranges("0:v", "vout_c", region, sw, sh, None)?
                    }
                } else {
                    let mapped = if matches!(region.scope, CropScope::SelectedRange) {
                        if let (Some(rs), Some(re)) =
                            (region.range_start_secs, region.range_end_secs)
                        {
                            let single = [TimeRange {
                                start_secs,
                                end_secs,
                            }];
                            Some(map_source_range_to_output_timeline(&single, rs, re))
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    build_crop_filter_chain_with_ranges(
                        "0:v",
                        "vout_c",
                        region,
                        sw,
                        sh,
                        mapped.as_deref(),
                    )?
                };

                filter_parts.push(chain);
                v_label = "vout_c";
                mapped_video = "[vout_c]";
            }

            if custom_speed || downscale_720p_30fps {
                let mut post_v = Vec::new();
                if custom_speed {
                    post_v.push(format!("setpts=PTS/{safe_speed:.4}"));
                }
                if downscale_720p_30fps {
                    post_v.push("scale='min(1280,iw)':-2:flags=bilinear".to_string());
                    post_v.push("fps=30".to_string());
                }
                filter_parts.push(format!("[{v_label}]{}[vout]", post_v.join(",")));
                mapped_video = "[vout]";
            } else if v_label == "vout_c" {
                // Keep canonical `[vout]` output label when no post video filters apply.
                if let Some(last) = filter_parts.last_mut() {
                    if last.ends_with("[vout_c]") {
                        last.truncate(last.len() - "[vout_c]".len());
                        last.push_str("[vout]");
                    }
                }
                mapped_video = "[vout]";
            }

            let mut custom_audio_chain = if use_custom_audio {
                let opts = audio_mix.unwrap_or_default();
                if custom_speed {
                    let scaled_opts = AudioMixOptions {
                        fade_in_secs: opts.fade_in_secs * safe_speed,
                        fade_out_secs: opts.fade_out_secs * safe_speed,
                        ..opts
                    };
                    let base_mix = build_export_audio_filter_chain(
                        scaled_opts,
                        is_multi_track,
                        "0:a:1",
                        "0:a:2",
                        "0:a:0",
                        clip_len,
                        "a_pre_spd",
                    );
                    let atempo = build_atempo_chain(safe_speed);
                    match (base_mix, atempo) {
                        (Some(mix_c), Some(at)) => Some(format!("{mix_c};[a_pre_spd]{at}[aout]")),
                        (None, Some(at)) => Some(format!("[0:a:0]{at}[aout]")),
                        (Some(mix_c), None) => Some(mix_c.replace("[a_pre_spd]", "[aout]")),
                        (None, None) => None,
                    }
                } else {
                    build_export_audio_filter_chain(
                        opts,
                        is_multi_track,
                        "0:a:1",
                        "0:a:2",
                        "0:a:0",
                        clip_len,
                        "aout",
                    )
                }
            } else {
                None
            };
            if custom_audio_chain.is_none() && custom_speed && !effective_mute {
                if let Some(at) = build_atempo_chain(safe_speed) {
                    custom_audio_chain = Some(format!("[0:a:0]{at}[aout]"));
                }
            }
            if let Some(ref achain) = custom_audio_chain {
                filter_parts.push(achain.clone());
            }

            if !filter_parts.is_empty() {
                args.push("-filter_complex".to_string());
                args.push(filter_parts.join(";"));
                args.extend(["-map", mapped_video].into_iter().map(str::to_string));
                if custom_audio_chain.is_some() {
                    args.extend(["-map", "[aout]"].into_iter().map(str::to_string));
                } else if !effective_mute {
                    args.extend(["-map", "0:a?"].into_iter().map(str::to_string));
                }
            } else {
                args.extend(["-map", "0:v:0"].into_iter().map(str::to_string));
                if !effective_mute {
                    args.extend(["-map", "0:a?"].into_iter().map(str::to_string));
                }
            }

            let target_plan = match target_size_mb {
                Some(mb) => Some(calculate_target_video_bitrate_kbps(
                    mb,
                    out_clip_len,
                    !effective_mute,
                )?),
                None => None,
            };
            if let Some(plan) = target_plan {
                args.extend(build_target_size_encoder_args(
                    encoder_kind,
                    effective_fps,
                    plan.video_kbps,
                ));
            } else {
                args.extend(crate::encoder::build_export_encoder_args(
                    encoder_kind,
                    effective_fps,
                    profile,
                    resolution,
                ));
            }
            if encoder_kind.is_hardware() && !use_cuda_4strip {
                args.push("-pix_fmt".to_string());
                args.push("nv12".to_string());
            }
            if effective_mute {
                args.push("-an".to_string());
            } else {
                let a_bitrate = target_plan
                    .map(|p| format!("{}k", p.audio_kbps))
                    .unwrap_or_else(|| profile.audio_bitrate().to_string());
                args.extend(
                    ["-c:a", "aac", "-b:a", &a_bitrate, "-ar", "48000", "-ac", "2"]
                        .into_iter()
                        .map(str::to_string),
                );
                if custom_audio_chain.is_none() {
                    append_multitrack_titles(&mut args, audio_track_count);
                }
            }
            args.extend(["-movflags", "+faststart"].into_iter().map(str::to_string));
        }
    }

    args.push(output_path.to_string_lossy().into_owned());
    Ok(args)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn build_trim_ffmpeg_args_with_accel(
    source_path: &Path,
    output_path: &Path,
    start_secs: f64,
    end_secs: f64,
    mode: TrimMode,
    mute_audio: bool,
    encoder_kind: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    resolution: Option<(u32, u32)>,
    crop_region: Option<CropRegion>,
    hwaccel: Option<&str>,
    filter_accel: FilterAccel,
) -> Vec<String> {
    build_trim_ffmpeg_args_full(
        source_path,
        output_path,
        start_secs,
        end_secs,
        mode,
        mute_audio,
        encoder_kind,
        fps,
        profile,
        resolution,
        crop_region,
        hwaccel,
        filter_accel,
        1,
        None,
        1.0,
        None,
        false,
    )
    .expect("valid trim ffmpeg args")
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn build_trim_ffmpeg_args_with_hwaccel(
    source_path: &Path,
    output_path: &Path,
    start_secs: f64,
    end_secs: f64,
    mode: TrimMode,
    mute_audio: bool,
    encoder_kind: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    resolution: Option<(u32, u32)>,
    crop_region: Option<CropRegion>,
    hwaccel: Option<&str>,
) -> Vec<String> {
    build_trim_ffmpeg_args_with_accel(
        source_path,
        output_path,
        start_secs,
        end_secs,
        mode,
        mute_audio,
        encoder_kind,
        fps,
        profile,
        resolution,
        crop_region,
        hwaccel,
        FilterAccel::Cpu,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn build_trim_ffmpeg_args(
    source_path: &Path,
    output_path: &Path,
    start_secs: f64,
    end_secs: f64,
    mode: TrimMode,
    mute_audio: bool,
    encoder_kind: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    resolution: Option<(u32, u32)>,
    crop_region: Option<CropRegion>,
) -> Vec<String> {
    build_trim_ffmpeg_args_with_hwaccel(
        source_path,
        output_path,
        start_secs,
        end_secs,
        mode,
        mute_audio,
        encoder_kind,
        fps,
        profile,
        resolution,
        crop_region,
        None,
    )
}

/// Builds a single-pass `filter_complex` (`trim` / optional `atrim` + `concat` + optional crop/spotlight)
/// command to stitch multiple non-contiguous kept segments with exact A/V sync.
#[allow(clippy::too_many_arguments)]
pub fn build_multi_segment_trim_ffmpeg_args_full(
    source_path: &Path,
    output_path: &Path,
    segments: &[TimeRange],
    has_audio: bool,
    mute_audio: bool,
    encoder_kind: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    resolution: Option<(u32, u32)>,
    crop_region: Option<CropRegion>,
    hwaccel: Option<&str>,
    audio_track_count: u32,
    audio_mix: Option<AudioMixOptions>,
    export_speed: f64,
    target_size_mb: Option<f64>,
    downscale_720p_30fps: bool,
) -> Result<Vec<String>, String> {
    let safe_speed = sanitize_export_speed(export_speed);
    let custom_speed = is_custom_export_speed(safe_speed);
    let is_multi_track = has_audio && audio_track_count >= 3;
    let include_audio =
        has_audio && !is_audio_effectively_muted(mute_audio, audio_mix, is_multi_track);
    let use_custom_audio = include_audio
        && (custom_speed
            || audio_mix.is_some_and(|opts| has_custom_audio_mix(opts, is_multi_track)));
    let raw_out_dur: f64 = segments
        .iter()
        .map(|s| (s.end_secs - s.start_secs).max(0.0))
        .sum();
    let total_out_dur = (raw_out_dur / safe_speed).max(0.1);
    let effective_fps = if downscale_720p_30fps { 30 } else { fps.max(1) };

    let crop_chain = match crop_region {
        Some(region) => {
            let Some((sw, sh)) = resolution else {
                return Err("Cannot apply crop/spotlight without known source video resolution.".to_string());
            };
            let mapped = if matches!(region.scope, CropScope::SelectedRange) {
                if let (Some(rs), Some(re)) = (region.range_start_secs, region.range_end_secs) {
                    Some(map_source_range_to_output_timeline(segments, rs, re))
                } else {
                    None
                }
            } else {
                None
            };
            Some(build_crop_filter_chain_with_ranges(
                "vraw",
                "v_post_in",
                region,
                sw,
                sh,
                mapped.as_deref(),
            )?)
        }
        None => None,
    };
    let has_post_v = custom_speed || downscale_720p_30fps;
    let concat_v_label = if crop_chain.is_some() {
        "vraw"
    } else if has_post_v {
        "v_post_in"
    } else {
        "vout"
    };

    let mut chains = Vec::with_capacity(segments.len() * 3 + 6);
    let mut concat_inputs = String::new();
    let mut sys_concat_inputs = String::new();
    let mut mic_concat_inputs = String::new();

    for (idx, seg) in segments.iter().enumerate() {
        chains.push(format!(
            "[0:v]trim=start={:.3}:end={:.3},setpts=PTS-STARTPTS[v{idx}]",
            seg.start_secs, seg.end_secs
        ));
        concat_inputs.push_str(&format!("[v{idx}]"));
        if include_audio {
            if use_custom_audio && is_multi_track {
                chains.push(format!(
                    "[0:a:1]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS[as{idx}]",
                    seg.start_secs, seg.end_secs
                ));
                chains.push(format!(
                    "[0:a:2]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS[am{idx}]",
                    seg.start_secs, seg.end_secs
                ));
                sys_concat_inputs.push_str(&format!("[as{idx}]"));
                mic_concat_inputs.push_str(&format!("[am{idx}]"));
            } else {
                chains.push(format!(
                    "[0:a]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS[a{idx}]",
                    seg.start_secs, seg.end_secs
                ));
                concat_inputs.push_str(&format!("[a{idx}]"));
            }
        }
    }

    if include_audio && use_custom_audio && is_multi_track {
        chains.push(format!(
            "{concat_inputs}concat=n={}:v=1:a=0[{concat_v_label}]",
            segments.len()
        ));
        chains.push(format!(
            "{sys_concat_inputs}concat=n={}:v=0:a=1[asys_cat]",
            segments.len()
        ));
        chains.push(format!(
            "{mic_concat_inputs}concat=n={}:v=0:a=1[amic_cat]",
            segments.len()
        ));
        let mix_label = if custom_speed { "a_pre_spd" } else { "aout" };
        let opts = audio_mix.unwrap_or_default();
        let scaled_opts = if custom_speed {
            AudioMixOptions {
                fade_in_secs: opts.fade_in_secs * safe_speed,
                fade_out_secs: opts.fade_out_secs * safe_speed,
                ..opts
            }
        } else {
            opts
        };
        if let Some(mix_chain) = build_export_audio_filter_chain(
            scaled_opts,
            true,
            "asys_cat",
            "amic_cat",
            "asys_cat",
            raw_out_dur,
            mix_label,
        ) {
            chains.push(mix_chain);
            if custom_speed {
                if let Some(at) = build_atempo_chain(safe_speed) {
                    chains.push(format!("[a_pre_spd]{at}[aout]"));
                }
            }
        }
    } else if include_audio {
        let a_label = if use_custom_audio { "araw" } else { "aout" };
        chains.push(format!(
            "{concat_inputs}concat=n={}:v=1:a=1[{concat_v_label}][{a_label}]",
            segments.len()
        ));
        if use_custom_audio {
            let opts = audio_mix.unwrap_or_default();
            let scaled_opts = if custom_speed {
                AudioMixOptions {
                    fade_in_secs: opts.fade_in_secs * safe_speed,
                    fade_out_secs: opts.fade_out_secs * safe_speed,
                    ..opts
                }
            } else {
                opts
            };
            let post_mix = build_export_audio_filter_chain(
                scaled_opts,
                false,
                "araw",
                "araw",
                "araw",
                raw_out_dur,
                if custom_speed { "a_pre_spd" } else { "aout" },
            );
            if let Some(mix_chain) = post_mix {
                chains.push(mix_chain);
                if custom_speed {
                    if let Some(at) = build_atempo_chain(safe_speed) {
                        chains.push(format!("[a_pre_spd]{at}[aout]"));
                    }
                }
            } else if custom_speed {
                if let Some(at) = build_atempo_chain(safe_speed) {
                    chains.push(format!("[araw]{at}[aout]"));
                }
            }
        }
    } else {
        chains.push(format!(
            "{concat_inputs}concat=n={}:v=1:a=0[{concat_v_label}]",
            segments.len()
        ));
    }

    if let Some(mut chain) = crop_chain {
        if !has_post_v && chain.ends_with("[v_post_in]") {
            chain.truncate(chain.len() - "[v_post_in]".len());
            chain.push_str("[vout]");
        }
        chains.push(chain);
    }

    if has_post_v {
        let mut post_v = Vec::new();
        if custom_speed {
            post_v.push(format!("setpts=PTS/{safe_speed:.4}"));
        }
        if downscale_720p_30fps {
            post_v.push("scale='min(1280,iw)':-2:flags=bilinear".to_string());
            post_v.push("fps=30".to_string());
        }
        chains.push(format!("[v_post_in]{}[vout]", post_v.join(",")));
    }

    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
    ];
    if let Some(hw) = hwaccel {
        args.push("-hwaccel".to_string());
        args.push(hw.to_string());
    }
    args.extend([
        "-i".to_string(),
        source_path.to_string_lossy().into_owned(),
        "-filter_complex".to_string(),
        chains.join(";"),
        "-map".to_string(),
        "[vout]".to_string(),
    ]);

    if include_audio {
        args.extend(["-map", "[aout]"].into_iter().map(str::to_string));
    }

    let target_plan = match target_size_mb {
        Some(mb) => Some(calculate_target_video_bitrate_kbps(
            mb,
            total_out_dur,
            include_audio,
        )?),
        None => None,
    };
    if let Some(plan) = target_plan {
        args.extend(build_target_size_encoder_args(
            encoder_kind,
            effective_fps,
            plan.video_kbps,
        ));
    } else {
        args.extend(crate::encoder::build_export_encoder_args(
            encoder_kind,
            effective_fps,
            profile,
            resolution,
        ));
    }
    if encoder_kind.is_hardware() {
        args.push("-pix_fmt".to_string());
        args.push("nv12".to_string());
    }
    if include_audio {
        let a_bitrate = target_plan
            .map(|p| format!("{}k", p.audio_kbps))
            .unwrap_or_else(|| profile.audio_bitrate().to_string());
        args.extend(
            ["-c:a", "aac", "-b:a", &a_bitrate, "-ar", "48000", "-ac", "2"]
                .into_iter()
                .map(str::to_string),
        );
    } else {
        args.push("-an".to_string());
    }

    args.extend(["-movflags", "+faststart"].into_iter().map(str::to_string));
    args.push(output_path.to_string_lossy().into_owned());
    Ok(args)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn build_multi_segment_trim_ffmpeg_args_with_hwaccel(
    source_path: &Path,
    output_path: &Path,
    segments: &[TimeRange],
    has_audio: bool,
    mute_audio: bool,
    encoder_kind: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    resolution: Option<(u32, u32)>,
    crop_region: Option<CropRegion>,
    hwaccel: Option<&str>,
) -> Vec<String> {
    build_multi_segment_trim_ffmpeg_args_full(
        source_path,
        output_path,
        segments,
        has_audio,
        mute_audio,
        encoder_kind,
        fps,
        profile,
        resolution,
        crop_region,
        hwaccel,
        u32::from(has_audio),
        None,
        1.0,
        None,
        false,
    )
    .expect("valid multi-segment ffmpeg args")
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn build_multi_segment_trim_ffmpeg_args(
    source_path: &Path,
    output_path: &Path,
    segments: &[TimeRange],
    has_audio: bool,
    mute_audio: bool,
    encoder_kind: EncoderKind,
    fps: u32,
    profile: QualityProfile,
    resolution: Option<(u32, u32)>,
    crop_region: Option<CropRegion>,
) -> Vec<String> {
    build_multi_segment_trim_ffmpeg_args_with_hwaccel(
        source_path,
        output_path,
        segments,
        has_audio,
        mute_audio,
        encoder_kind,
        fps,
        profile,
        resolution,
        crop_region,
        None,
    )
}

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
                let track_slot = infos[idx].audio_track_count as usize;
                let valid = parse_audio_stream_valid(trimmed);
                if track_slot < 3 {
                    infos[idx].audio_track_valid[track_slot] = valid;
                    infos[idx].audio_stream_indices[track_slot] = parse_stream_index(trimmed);
                }
                infos[idx].has_audio = infos[idx].has_audio || valid;
                infos[idx].audio_track_count = infos[idx].audio_track_count.saturating_add(1);
            }
        }
    }

    infos
}

fn probe_segments_info(ffmpeg_path: &Path, segments: &[PathBuf]) -> Vec<SegmentStreamInfo> {
    let mut results = Vec::with_capacity(segments.len());

    for chunk in segments.chunks(PROBE_BATCH_SIZE) {
        let mut cmd = Command::new(ffmpeg_path);
        cmd.args(["-hide_banner", "-analyzeduration", "5000000", "-probesize", "10000000"]);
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

/// Walks completed segments strictly by descending numeric `seg_XXXXXX.ts` index
/// (newest / hotkey moment first), accumulating real segment durations until reaching
/// `target_duration_secs` (picking the closest boundary), then returns indices in ascending
/// chronological order (`t - clipDurationSecs -> t`).
pub fn select_segments_for_target_duration(
    segments: &[PathBuf],
    durations: &[f64],
    target_duration_secs: f64,
) -> Vec<usize> {
    if segments.is_empty() || durations.is_empty() {
        return Vec::new();
    }
    let target = target_duration_secs.max(0.0);
    let mut order: Vec<usize> = (0..segments.len().min(durations.len())).collect();
    order.sort_by(|&a, &b| {
        match (
            recorder::parse_segment_index(&segments[a]),
            recorder::parse_segment_index(&segments[b]),
        ) {
            (Some(ia), Some(ib)) => ia.cmp(&ib),
            _ => segments[a].file_name().cmp(&segments[b].file_name()),
        }
    });

    let mut accumulated = 0.0f64;
    let mut picked_rev = Vec::new();

    for &idx in order.iter().rev() {
        let raw_dur = durations[idx];
        let effective = if raw_dur.is_finite() && raw_dur > 0.0 {
            raw_dur
        } else {
            SEGMENT_DURATION_SECS as f64
        };

        if !picked_rev.is_empty() && accumulated + effective > target {
            let diff_without = (target - accumulated).abs();
            let diff_with = (accumulated + effective - target).abs();
            if diff_without < diff_with {
                break;
            }
            picked_rev.push(idx);
            break;
        }

        picked_rev.push(idx);
        accumulated += effective;
        if accumulated >= target {
            break;
        }
    }

    picked_rev.reverse();
    picked_rev
}

fn group_contiguous_resolution_runs(
    segments: &[PathBuf],
    infos: &[SegmentStreamInfo],
) -> Vec<(SegmentStreamInfo, f64, Vec<PathBuf>)> {
    let mut runs: Vec<(SegmentStreamInfo, f64, Vec<PathBuf>)> = Vec::new();
    for (seg, info) in segments.iter().zip(infos.iter()) {
        let seg_dur = if info.duration_secs.is_finite() && info.duration_secs > 0.0 {
            info.duration_secs
        } else {
            SEGMENT_DURATION_SECS as f64
        };
        if let Some((last_info, total_dur, list)) = runs.last_mut() {
            if last_info.group_key() == info.group_key() {
                *total_dur += seg_dur;
                list.push(seg.clone());
                continue;
            }
        }
        runs.push((*info, seg_dur, vec![seg.clone()]));
    }
    runs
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

fn probe_single_run_info(
    ffmpeg_path: &Path,
    is_list: bool,
    path: &Path,
    fallback: SegmentStreamInfo,
    fallback_dur: f64,
) -> SegmentStreamInfo {
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-analyzeduration",
        "5000000",
        "-probesize",
        "10000000",
    ]);
    if is_list {
        cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(path);
    } else {
        cmd.args(["-f", "mpegts", "-i"]).arg(path);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    match cmd.output() {
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let mut info = parse_batch_input_streams(&stderr, 1)
                .into_iter()
                .next()
                .unwrap_or(fallback);
            if info.duration_secs <= 0.0 || !info.duration_secs.is_finite() {
                info.duration_secs = fallback_dur;
            }
            info
        }
        Err(_) => {
            let mut info = fallback;
            if info.duration_secs <= 0.0 || !info.duration_secs.is_finite() {
                info.duration_secs = fallback_dur;
            }
            info
        }
    }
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
    let eff_fps = fps.clamp(15, 120);
    let raw_runs = group_contiguous_resolution_runs(segments, infos);
    if raw_runs.is_empty() {
        return Err("No valid segments available for mixed-resolution concat.".to_string());
    }

    // Merge each contiguous run byte-level first (preserving continuous PTS/CC with zero audio jumps)
    // so FFmpeg receives at most one clean input per resolution change, then re-probe every run
    // with extended analyzeduration/probesize to verify video + real per-track audio layouts.
    let mut temp_files: Vec<PathBuf> = Vec::with_capacity(raw_runs.len());
    let mut prepared: Vec<(bool, PathBuf, SegmentStreamInfo, f64)> =
        Vec::with_capacity(raw_runs.len());
    for (run_idx, (group_info, est_dur, run_segments)) in raw_runs.iter().enumerate() {
        let (is_list, input_path) = if run_segments.len() == 1 {
            (false, run_segments[0].clone())
        } else if are_mpegts_segments_continuous(run_segments) {
            let run_ts = temp_dir.join(format!("run_{run_idx:04}.ts"));
            concat_mpegts_to_temp_file(run_segments, &run_ts)?;
            temp_files.push(run_ts.clone());
            (false, run_ts)
        } else {
            let list_txt = temp_dir.join(format!("run_{run_idx:04}.txt"));
            std::fs::write(&list_txt, build_concat_list_content(run_segments))
                .map_err(|err| format!("Failed to write temporary run list: {err}"))?;
            temp_files.push(list_txt.clone());
            (true, list_txt)
        };

        let probed = probe_single_run_info(ffmpeg_path, is_list, &input_path, *group_info, *est_dur);
        let run_dur = if probed.duration_secs.is_finite() && probed.duration_secs > 0.0 {
            probed.duration_secs
        } else {
            *est_dur
        };
        if probed.dims.is_none() || run_dur < 0.15 {
            crate::logger::warn(&format!(
                "Skipping invalid/short mixed-res run #{run_idx} (dims={:?}, dur={run_dur:.3}s)",
                probed.dims
            ));
            continue;
        }
        prepared.push((is_list, input_path, probed, run_dur));
    }

    if prepared.is_empty() {
        for tmp in temp_files {
            let _ = std::fs::remove_file(tmp);
        }
        return Err("No valid video runs remained for mixed-resolution concat.".to_string());
    }

    let any_audio = prepared
        .iter()
        .any(|(_, _, info, _)| info.audio_track_valid.iter().any(|&v| v));
    let out_tracks = if any_audio
        && prepared
            .iter()
            .any(|(_, _, info, _)| info.audio_track_count >= 3 && info.audio_track_valid.iter().any(|&v| v))
    {
        3u32
    } else if any_audio {
        1u32
    } else {
        0u32
    };

    let mut attempts = vec![preferred_encoder];
    if preferred_encoder != EncoderKind::Libx264 {
        attempts.push(EncoderKind::Libx264);
    }

    let part_output = final_output.with_extension("part.mp4");
    let mut last_err = String::new();
    let run_count = prepared.len();

    for enc in attempts {
        let scale_pad_vf = build_scale_pad_filter(target_w, target_h, enc, eff_fps);

        // Allow up to 3 self-healing retries per encoder if FFmpeg reports a 0-channel audio pin
        // inside a short run after probing.
        for _repair_pass in 0..4 {
            let _ = std::fs::remove_file(&part_output);

            let mut cmd = Command::new(ffmpeg_path);
            cmd.args(["-hide_banner", "-loglevel", "error", "-y"]);
            for (is_list, path, _, _) in &prepared {
                cmd.args([
                    "-analyzeduration",
                    "5000000",
                    "-probesize",
                    "10000000",
                ]);
                if *is_list {
                    cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(path);
                } else {
                    cmd.args(["-f", "mpegts", "-i"]).arg(path);
                }
            }

            let mut chains: Vec<String> = Vec::with_capacity(run_count * 4 + 2);
            let mut concat_ins = String::new();
            for (i, (_, _, info, run_dur)) in prepared.iter().enumerate() {
                let safe_dur = run_dur.max(0.15);
                chains.push(format!(
                    "[{i}:v:0]{scale_pad_vf},setpts=PTS-STARTPTS,tpad=stop_mode=clone:stop_duration=1,trim=0:{safe_dur:.3}[rv{i}]"
                ));
                concat_ins.push_str(&format!("[rv{i}]"));

                let fade_d = 0.012_f64.min(safe_dur * 0.25);
                let mut seam_fades = String::new();
                if i > 0 {
                    seam_fades.push_str(&format!(",afade=t=in:st=0:d={fade_d:.3}"));
                }
                if i + 1 < run_count {
                    let fade_out_st = (safe_dur - fade_d).max(0.0);
                    seam_fades.push_str(&format!(",afade=t=out:st={fade_out_st:.3}:d={fade_d:.3}"));
                }

                for (t, &track_valid) in info
                    .audio_track_valid
                    .iter()
                    .enumerate()
                    .take(out_tracks as usize)
                {
                    if track_valid {
                        chains.push(format!(
                            "[{i}:a:{t}]{AUDIO_NORMALIZE_FILTER},aresample=async=1:first_pts=0,asetpts=PTS-STARTPTS,apad,atrim=0:{safe_dur:.3},asetpts=PTS-STARTPTS{seam_fades}[ra{i}_{t}]"
                        ));
                    } else {
                        chains.push(format!(
                            "anullsrc=r=48000:cl=stereo,atrim=0:{safe_dur:.3},asetpts=PTS-STARTPTS[ra{i}_{t}]"
                        ));
                    }
                    concat_ins.push_str(&format!("[ra{i}_{t}]"));
                }
            }

            let mut concat_outs = String::from("[vout]");
            for t in 0..out_tracks {
                concat_outs.push_str(&format!("[aout{t}]"));
            }
            chains.push(format!(
                "{concat_ins}concat=n={run_count}:v=1:a={out_tracks}{concat_outs}"
            ));

            cmd.args(["-filter_complex", &chains.join(";")])
                .args(["-map", "[vout]"]);
            for t in 0..out_tracks {
                cmd.args(["-map", &format!("[aout{t}]")]);
            }

            cmd.args(crate::encoder::build_export_encoder_args(
                enc,
                eff_fps,
                profile,
                Some((target_w, target_h)),
            ));

            if out_tracks > 0 {
                cmd.args([
                    "-c:a",
                    "aac",
                    "-b:a",
                    profile.audio_bitrate(),
                    "-ac",
                    "2",
                    "-ar",
                    "48000",
                ]);
                let mut meta_args = Vec::new();
                append_multitrack_titles(&mut meta_args, out_tracks);
                cmd.args(&meta_args);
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
                    for tmp in temp_files {
                        let _ = std::fs::remove_file(tmp);
                    }
                    std::fs::rename(&part_output, final_output).map_err(|err| {
                        let _ = std::fs::remove_file(&part_output);
                        format!("Failed to move mixed-resolution clip: {err}")
                    })?;
                    return Ok(());
                }
                Ok(output) => {
                    let _ = std::fs::remove_file(&part_output);
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let bad_pins = parse_graph_audio_layout_error(&stderr);
                    let mut patched_any = false;
                    for (in_idx, st_idx) in bad_pins {
                        if let Some((_, _, ref mut info, _)) = prepared.get_mut(in_idx) {
                            let matched_slot = info
                                .audio_stream_indices
                                .iter()
                                .position(|&s| s == Some(st_idx))
                                .or_else(|| {
                                    let guess = st_idx.saturating_sub(1);
                                    (guess < 3).then_some(guess)
                                });
                            if let Some(slot) = matched_slot {
                                if info.audio_track_valid[slot] {
                                    info.audio_track_valid[slot] = false;
                                    patched_any = true;
                                    crate::logger::warn(&format!(
                                        "Synthesizing stereo silence for run #{in_idx} track a:{slot} (stream #{st_idx}) after missing channel layout."
                                    ));
                                }
                            }
                        }
                    }
                    let detail = stderr.trim();
                    last_err = if detail.is_empty() {
                        format!("FFmpeg mixed-resolution concat error: {}", output.status)
                    } else {
                        format!("FFmpeg mixed-resolution concat error: {detail}")
                    };
                    if patched_any {
                        continue;
                    }
                    break;
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&part_output);
                    last_err = format!("Failed to launch FFmpeg mixed-resolution concat: {err}");
                    break;
                }
            }
        }
    }

    for tmp in temp_files {
        let _ = std::fs::remove_file(tmp);
    }
    Err(last_err)
}

#[cfg(test)]
pub(crate) fn probe_segments_info_for_test(
    ffmpeg_path: &Path,
    segments: &[PathBuf],
) -> Vec<SegmentStreamInfo> {
    probe_segments_info(ffmpeg_path, segments)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_mixed_res_for_test(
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
    run_mixed_resolution_concat_ffmpeg(
        ffmpeg_path,
        segments,
        infos,
        target_w,
        target_h,
        preferred_encoder,
        fps,
        profile,
        temp_dir,
        final_output,
    )
}

pub(crate) fn read_first_mpegts_pts_90k(path: &Path) -> Option<u64> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 64 * 1024];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);

    let mut offset = 0usize;
    while offset + 188 <= buf.len() {
        if buf[offset] != 0x47 {
            offset += 1;
            continue;
        }
        let pkt = &buf[offset..offset + 188];
        let pusi = (pkt[1] & 0x40) != 0;
        if pusi {
            let afc = (pkt[3] >> 4) & 0x03;
            let payload_start = match afc {
                1 => 4usize,
                3 => 5usize.saturating_add(pkt[4] as usize),
                _ => {
                    offset += 188;
                    continue;
                }
            };
            if payload_start + 14 <= 188
                && pkt[payload_start] == 0x00
                && pkt[payload_start + 1] == 0x00
                && pkt[payload_start + 2] == 0x01
                && (pkt[payload_start + 7] & 0x80) != 0
            {
                let p = &pkt[payload_start + 9..payload_start + 14];
                let pts = (((p[0] >> 1) & 0x07) as u64) << 30
                    | (p[1] as u64) << 22
                    | (((p[2] >> 1) & 0x7F) as u64) << 15
                    | (p[3] as u64) << 7
                    | ((p[4] >> 1) & 0x7F) as u64;
                return Some(pts);
            }
        }
        offset += 188;
    }
    None
}

pub(crate) fn are_mpegts_segments_continuous(segments: &[PathBuf]) -> bool {
    if segments.len() < 2 {
        return false;
    }
    const PTS_MASK: u64 = (1u64 << 33) - 1;
    const MAX_GAP_90K: u64 = 5 * 90_000;

    let mut prev_pts: Option<u64> = None;
    for seg in segments {
        let is_ts = seg
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ts"));
        if !is_ts {
            return false;
        }
        let Some(curr_pts) = read_first_mpegts_pts_90k(seg) else {
            return false;
        };
        if let Some(prev) = prev_pts {
            let delta = (curr_pts.wrapping_add(1u64 << 33).wrapping_sub(prev)) & PTS_MASK;
            if delta == 0 || delta > MAX_GAP_90K {
                return false;
            }
        }
        prev_pts = Some(curr_pts);
    }
    true
}

pub(crate) fn concat_mpegts_to_temp_file(segments: &[PathBuf], dst: &Path) -> Result<(), String> {
    use std::io::{BufWriter, Read, Write};
    const TS_PKT_SIZE: usize = 188;
    const CHUNK_BYTES: usize = TS_PKT_SIZE * 1024;

    let out_file = std::fs::File::create(dst)
        .map_err(|err| format!("Failed to create temporary TS stream: {err}"))?;
    let mut writer = BufWriter::with_capacity(256 * 1024, out_file);
    let mut buf = vec![0u8; CHUNK_BYTES];
    let mut cc_table = [u8::MAX; 8192];

    for (seg_idx, seg) in segments.iter().enumerate() {
        let mut src = std::fs::File::open(seg)
            .map_err(|err| format!("Failed to read segment {}: {err}", seg.display()))?;
        let mut filled = 0usize;
        loop {
            let n = src
                .read(&mut buf[filled..])
                .map_err(|err| format!("Failed to read segment {}: {err}", seg.display()))?;
            if n == 0 {
                if filled > 0 {
                    writer
                        .write_all(&buf[..filled])
                        .map_err(|err| format!("Failed to write trailing TS bytes: {err}"))?;
                }
                break;
            }
            filled += n;
            let aligned = (filled / TS_PKT_SIZE) * TS_PKT_SIZE;
            for pkt in buf[..aligned].chunks_exact_mut(TS_PKT_SIZE) {
                if pkt[0] != 0x47 {
                    continue;
                }
                let ts_pid = (((pkt[1] & 0x1F) as usize) << 8) | (pkt[2] as usize);
                if ts_pid != 0x1FFF {
                    let has_payload = (pkt[3] & 0x10) != 0;
                    let next_cc = if cc_table[ts_pid] == u8::MAX {
                        0
                    } else if has_payload {
                        (cc_table[ts_pid] + 1) & 0x0F
                    } else {
                        cc_table[ts_pid]
                    };
                    cc_table[ts_pid] = next_cc;
                    pkt[3] = (pkt[3] & 0xF0) | next_cc;
                    if seg_idx > 0 && (pkt[3] & 0x20) != 0 && pkt[4] >= 1 {
                        pkt[5] &= !0x80;
                    }
                }
            }
            if aligned > 0 {
                writer
                    .write_all(&buf[..aligned])
                    .map_err(|err| format!("Failed to append segment {}: {err}", seg.display()))?;
            }
            let rem = filled - aligned;
            if rem > 0 {
                buf.copy_within(aligned..filled, 0);
            }
            filled = rem;
        }
    }
    writer
        .flush()
        .map_err(|err| format!("Failed to flush temporary TS stream: {err}"))?;
    Ok(())
}

fn run_concat_ffmpeg(
    ffmpeg_path: &Path,
    segments: &[PathBuf],
    temp_dir: &Path,
    final_output: &Path,
    audio_track_count: u32,
) -> Result<(), String> {
    let part_output = final_output.with_extension("part.mp4");
    let pid = std::process::id();
    let stream_ts_path = temp_dir.join(format!("stream_{pid}.ts"));
    let list_path = temp_dir.join(format!("concat_{pid}.txt"));

    let use_continuous_ts = if are_mpegts_segments_continuous(segments) {
        concat_mpegts_to_temp_file(segments, &stream_ts_path).is_ok()
    } else {
        false
    };

    let mut cmd = Command::new(ffmpeg_path);
    if use_continuous_ts {
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-analyzeduration",
            "5000000",
            "-probesize",
            "10000000",
            "-f",
            "mpegts",
            "-i",
        ])
        .arg(&stream_ts_path);
    } else {
        let list_content = build_concat_list_content(segments);
        std::fs::write(&list_path, list_content)
            .map_err(|err| format!("Failed to write concat list: {err}"))?;
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-analyzeduration",
            "5000000",
            "-probesize",
            "10000000",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
        ])
        .arg(&list_path);
    }

    cmd.args([
        "-map",
        "0:v:0",
        "-map",
        "0:a?",
        "-c",
        "copy",
        "-fflags",
        "+genpts",
        "-avoid_negative_ts",
        "make_zero",
        "-movflags",
        "+faststart",
    ]);
    let mut meta_args = Vec::new();
    append_multitrack_titles(&mut meta_args, audio_track_count);
    cmd.args(&meta_args)
    .arg(&part_output)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let output = cmd.output();
    if use_continuous_ts {
        let _ = std::fs::remove_file(&stream_ts_path);
    } else {
        let _ = std::fs::remove_file(&list_path);
    }

    let output = output.map_err(|err| {
        let _ = std::fs::remove_file(&part_output);
        format!("Failed to run FFmpeg concat: {err}")
    })?;

    if !output.status.success() {
        let _ = std::fs::remove_file(&part_output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("FFmpeg concat error: {}", output.status)
        } else {
            format!("FFmpeg concat error: {detail}")
        });
    }

    std::fs::rename(&part_output, final_output).map_err(|err| {
        let _ = std::fs::remove_file(&part_output);
        format!("Failed to move clip to final location: {err}")
    })?;

    Ok(())
}

/// Returns `true` when the first 1 KiB of a segment contains an MPEG-TS sync byte (`0x47`).
fn has_mpegts_sync_byte(path: &Path) -> bool {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 1024];
    let n = file.take(buf.len() as u64).read(&mut buf).unwrap_or(0);
    buf[..n].contains(&0x47)
}

/// Scans the elementary H.264 video stream inside an MPEG-TS segment (up to 512 KiB)
/// and returns `true` when an IDR slice (`nal_unit_type == 5`) appears before any non-IDR
/// P/B slice (`nal_unit_type == 1`), guaranteeing clean random-access decoding.
pub fn segment_starts_with_h264_idr(path: &Path) -> bool {
    use std::io::Read;
    const TS_PKT_SIZE: usize = 188;
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut raw = Vec::new();
    let _ = file.take(512 * 1024).read_to_end(&mut raw);
    let mut video_pid: Option<u16> = None;
    let mut es = Vec::with_capacity(64 * 1024);

    let mut off = 0usize;
    while off + TS_PKT_SIZE <= raw.len() {
        if raw[off] != 0x47 {
            off += 1;
            continue;
        }
        let pkt = &raw[off..off + TS_PKT_SIZE];
        off += TS_PKT_SIZE;
        let pid = (((pkt[1] & 0x1F) as u16) << 8) | (pkt[2] as u16);
        let pusi = (pkt[1] & 0x40) != 0;
        let afc = (pkt[3] >> 4) & 0x03;
        let payload_start = match afc {
            1 => 4usize,
            3 => 5usize.saturating_add(pkt[4] as usize),
            _ => continue,
        };
        if payload_start >= TS_PKT_SIZE {
            continue;
        }
        let payload = &pkt[payload_start..];
        if pusi && payload.len() >= 9 && payload[0] == 0x00 && payload[1] == 0x00 && payload[2] == 0x01 {
            let stream_id = payload[3];
            if (0xE0..=0xEF).contains(&stream_id) {
                if video_pid.is_none() {
                    video_pid = Some(pid);
                }
                if video_pid == Some(pid) {
                    let pes_hdr_len = 9usize.saturating_add(payload[8] as usize);
                    if pes_hdr_len < payload.len() {
                        es.extend_from_slice(&payload[pes_hdr_len..]);
                    }
                }
            }
        } else if video_pid == Some(pid) {
            es.extend_from_slice(payload);
        }
        if es.len() >= 128 * 1024 {
            break;
        }
    }

    let mut i = 0usize;
    while i + 4 < es.len() {
        let sc = if es[i] == 0 && es[i + 1] == 0 && es[i + 2] == 1 {
            3
        } else if i + 5 < es.len() && es[i] == 0 && es[i + 1] == 0 && es[i + 2] == 0 && es[i + 3] == 1 {
            4
        } else {
            i += 1;
            continue;
        };
        let nal = es[i + sc] & 0x1F;
        if nal == 5 {
            return true;
        }
        if nal == 1 {
            return false;
        }
        i += sc + 1;
    }
    false
}

/// Drops leading `.ts` segments that start on a non-IDR frame (if at least one IDR-starting
/// segment follows) so saved clips always begin with a clean `key_frame=1`.
fn drop_leading_non_idr_segments(segments: &mut Vec<PathBuf>, infos: &mut Vec<SegmentStreamInfo>) {
    if segments.len() <= 1 {
        return;
    }
    let first_idr_idx = segments.iter().position(|p| {
        let is_ts = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ts"));
        !is_ts || segment_starts_with_h264_idr(p)
    });
    if let Some(idx) = first_idr_idx {
        if idx > 0 {
            crate::logger::warn(&format!(
                "Skipped {idx} leading non-IDR segment(s) before clip concat."
            ));
            segments.drain(0..idx);
            infos.drain(0..idx);
        }
    }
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
        .map_err(|err| format!("Failed to create snapshot directory: {err}"))?;

    let mut frozen = Vec::with_capacity(selected.len());
    for (idx, src) in selected.iter().enumerate() {
        // Preserve original `seg_XXXXXX.ts` filenames so numeric index ordering stays exact.
        let dest = match src.file_name() {
            Some(name) => snap_dir.join(name),
            None => snap_dir.join(format!("seg_{idx:06}.ts")),
        };
        let linked = std::fs::hard_link(src, &dest);
        if linked.is_err() {
            if let Err(err) = std::fs::copy(src, &dest) {
                let _ = std::fs::remove_dir_all(&snap_dir);
                return Err(format!("Failed to freeze segment: {err}"));
            }
        }
        frozen.push(dest);
    }

    Ok((snap_dir, frozen))
}

/// Immediately freezes all completed ring-buffer segments via NTFS hardlinks, fires sound +
/// capture-excluded Win32 corner badge, emits an `isProcessing: true` placeholder card via
/// `clip-saved` in milliseconds, then performs numeric duration-exact lossless concat (or
/// mixed-res GPU normalize) and async thumbnail generation.
pub fn should_allow_instant_clip_trigger_ex(
    is_running: bool,
    is_manual_recording: bool,
    paused_tail_saved: bool,
) -> bool {
    if is_manual_recording {
        return false;
    }
    is_running || !paused_tail_saved
}

#[cfg(test)]
pub fn should_allow_instant_clip_trigger(is_running: bool, paused_tail_saved: bool) -> bool {
    should_allow_instant_clip_trigger_ex(is_running, false, paused_tail_saved)
}

pub async fn save_instant_clip(app: &AppHandle) -> Result<ClipSavePayload, String> {
    let state = app.state::<AppState>();
    if state
        .is_saving_clip
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Another clip is currently saving, please wait a moment.".to_string());
    }

    let clear_saving_flag = |handle: &AppHandle| {
        if let Some(st) = handle.try_state::<AppState>() {
            st.is_saving_clip.store(false, Ordering::SeqCst);
        }
    };

    // Isolate F9 completely while a manual recording is active so it never grabs op_lock,
    // reads stale paused ring-buffer segments, or spawns concurrent FFmpeg work.
    let recorder_state = app.state::<RecorderManager>();
    if recorder_state.is_manual_recording() {
        clear_saving_flag(app);
        let notice = recorder::build_recorder_notice(
            "manual_recording_active",
            "Manual recording active",
            "Stop manual recording before saving instant clips.",
        );
        let _ = app.emit(recorder::RECORDER_NOTICE_EVENT, notice);
        return Err("Instant clip is unavailable while manual recording is active.".to_string());
    }

    let Some(ffmpeg_path) = state.ffmpeg_binary_path() else {
        clear_saving_flag(app);
        return Err("Bundled FFmpeg sidecar not found.".to_string());
    };
    let active_encoder = state
        .capture_launch_params()
        .map(|(_, kind, _)| kind)
        .unwrap_or(EncoderKind::Libx264);
    let settings = state.current_settings();
    let active_fps = state.active_capture_fps();
    let fps = if active_fps > 0 {
        active_fps
    } else {
        crate::settings::sanitize_fps(settings.fps)
    };
    let target_duration_secs = settings.clip_duration_secs as f64;
    let quality_profile = settings.quality_profile;
    let clips_dir = PathBuf::from(&settings.clips_dir);
    let buffer_dir = app.state::<RecorderManager>().temp_buffer_dir().to_path_buf();
    let active_output_idx = state.active_output_idx();
    let max_storage_gb = settings.max_storage_gb;
    let include_screenshots = settings.storage_limit_include_screenshots;
    let started = std::time::Instant::now();
    let app_prefix = tokio::task::spawn_blocking(foreground_app_prefix)
        .await
        .unwrap_or_else(|_| "Desktop".to_string());

    // Step 0: Guard against repeatedly saving the same frozen buffer while Paused.
    // Allows 1 rescue clip from a paused buffer, then warns clearly on subsequent F9 presses.
    let was_running_at_trigger = recorder_state.is_running();
    if !should_allow_instant_clip_trigger_ex(
        was_running_at_trigger,
        recorder_state.is_manual_recording(),
        recorder_state.is_paused_tail_saved(),
    ) {
        clear_saving_flag(app);
        let notice = recorder::build_recorder_notice(
            "buffer_paused",
            "Buffer is paused",
            "Resume recording to save new clips.",
        );
        let _ = app.emit(recorder::RECORDER_NOTICE_EVENT, notice);
        return Err("Buffer is paused — resume recording to save new clips.".to_string());
    }

    // Post-trigger force-IDR flush so the active segment right up to `F9` closes onto
    // disk (bounded to 1400 ms, polling every 40 ms without holding op_lock or blocking async workers).
    let flush_started = std::time::Instant::now();
    if was_running_at_trigger {
        let buf_init = buffer_dir.clone();
        let initial_last_idx = tokio::task::spawn_blocking(move || {
            recorder::list_segments_sorted(&buf_init)
                .last()
                .and_then(|(p, _)| recorder::parse_segment_index(p))
        })
        .await
        .ok()
        .flatten();
        app.state::<RecorderManager>().request_force_idr();

        let flush_deadline = flush_started + std::time::Duration::from_millis(1400);
        let mut next_retry_at = flush_started + std::time::Duration::from_millis(380);
        let mut retries_left = 2u8;
        while std::time::Instant::now() < flush_deadline {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            let now = std::time::Instant::now();
            if retries_left > 0 && now >= next_retry_at {
                app.state::<RecorderManager>().request_force_idr();
                retries_left -= 1;
                next_retry_at = now + std::time::Duration::from_millis(380);
            }
            let buf_poll = buffer_dir.clone();
            let advanced = tokio::task::spawn_blocking(move || {
                let cur = recorder::list_segments_sorted(&buf_poll);
                match initial_last_idx {
                    Some(init_idx) => {
                        let newest_idx =
                            cur.last().and_then(|(p, _)| recorder::parse_segment_index(p));
                        let init_nonempty = cur
                            .iter()
                            .find(|(p, _)| recorder::parse_segment_index(p) == Some(init_idx))
                            .is_some_and(|(_, sz)| *sz > 0);
                        newest_idx.is_some_and(|n| n > init_idx) && init_nonempty
                    }
                    None => cur.len() >= 2 && cur[0].1 > 0,
                }
            })
            .await
            .unwrap_or(false);
            if advanced {
                break;
            }
        }
    }
    let flush_ms = flush_started.elapsed().as_millis();

    // Step 1: Under RecorderManager's op_lock, freeze ALL completed valid MPEG-TS segments
    // inside `spawn_blocking` so async workers never block on disk/hardlink I/O.
    let (snap_dir, frozen_segments, snapshot_guard, output_path) = {
        let recorder = app.state::<RecorderManager>();
        let op_guard = recorder.lock_op().await;
        let is_recording = recorder.is_running();
        let buf_snap = buffer_dir.clone();
        let clips_root_for_path = clips_dir.clone();
        let prefix_for_path = app_prefix.clone();
        let guard = recorder.acquire_snapshot_guard();

        let snap_res = tokio::task::spawn_blocking(move || -> Result<(PathBuf, Vec<PathBuf>, PathBuf), String> {
            let raw_segments = recorder::list_segments_sorted(&buf_snap);
            let selected: Vec<PathBuf> = select_completed_segments(raw_segments, is_recording, 0)
                .into_iter()
                .filter(|p| {
                    std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
                        && has_mpegts_sync_byte(p)
                })
                .collect();
            crate::logger::info(&format!(
                "Instant clip snapshot: flush_ms={flush_ms} completed_candidates={}",
                selected.len()
            ));
            if selected.is_empty() {
                return Err(
                    "No completed recording segments yet. Wait a few seconds and try again."
                        .to_string(),
                );
            }
            let (dir, frozen) = freeze_segment_snapshot(&selected, &buf_snap)?;
            let clips_target_dir = library::clips_subdir(&clips_root_for_path);
            if let Err(err) = std::fs::create_dir_all(&clips_target_dir) {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("Failed to create clips folder: {err}"));
            }
            let out_path = generate_unique_clip_path(&clips_target_dir, &prefix_for_path);
            Ok((dir, frozen, out_path))
        })
        .await
        .map_err(|err| format!("Snapshot task failed: {err}"));

        let (dir, frozen, out_path) = match snap_res {
            Ok(Ok(triple)) => triple,
            Ok(Err(err)) => {
                drop(guard);
                drop(op_guard);
                clear_saving_flag(app);
                return Err(err);
            }
            Err(err) => {
                drop(guard);
                drop(op_guard);
                clear_saving_flag(app);
                return Err(err);
            }
        };
        if !is_recording {
            recorder.set_paused_tail_saved(true);
        }
        drop(op_guard);
        (dir, frozen, guard, out_path)
    };

    let file_name = output_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Clip.mp4")
        .to_string();
    let item_id = library::media_item_id(&clips_dir, &output_path);
    let now_unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let placeholder_item = ClipItem {
        id: item_id.clone(),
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
        let subtitle = format!("{} s · {app_prefix}", settings.clip_duration_secs);
        let title = crate::i18n::strings(&settings.language).clip_saved_title;
        overlay::show_overlay_badge(
            active_output_idx,
            settings.overlay_corner,
            settings.overlay_scale_pct,
            settings.overlay_custom_image_path.clone(),
            title.to_string(),
            subtitle,
        );
    }
    let _ = app.emit(CLIP_SAVED_EVENT, &placeholder_payload);

    // Step 3: Perform fast numeric duration-exact selection, lossless concat (or GPU mixed-res normalize),
    // and async thumbnail generation without slow full-clip tail re-encoding.
    let app_bg = app.clone();
    let placeholder_id = item_id;
    tauri::async_runtime::spawn(async move {
        let ffmpeg_for_concat = ffmpeg_path.clone();
        let clips_dir_for_concat = clips_dir.clone();
        let output_for_concat = output_path.clone();

        let favorite_ids = app_bg
            .try_state::<crate::library_meta::LibraryMetaManager>()
            .map(|m| m.favorite_ids());
        let result = tokio::task::spawn_blocking(move || -> Result<(ClipItem, usize, Vec<String>), String> {
            let work = (|| -> Result<(ClipItem, usize, Vec<String>), String> {
                let all_infos = probe_segments_info(&ffmpeg_for_concat, &frozen_segments);
                // Filter out corrupt, 0-byte, or video-less segments automatically.
                let mut valid_segments = Vec::with_capacity(frozen_segments.len());
                let mut valid_infos = Vec::with_capacity(all_infos.len());
                for (seg, info) in frozen_segments.into_iter().zip(all_infos) {
                    let non_empty = std::fs::metadata(&seg).map(|m| m.len() > 0).unwrap_or(false);
                    if non_empty && info.dims.is_some() {
                        valid_segments.push(seg);
                        valid_infos.push(info);
                    }
                }
                if valid_segments.is_empty() {
                    return Err("No valid video segments found (corrupted or empty buffer).".to_string());
                }

                let durations: Vec<f64> = valid_infos.iter().map(|i| i.duration_secs).collect();
                let picked_indices = select_segments_for_target_duration(
                    &valid_segments,
                    &durations,
                    target_duration_secs,
                );

                let mut picked_segments: Vec<PathBuf> = picked_indices
                    .iter()
                    .map(|&idx| valid_segments[idx].clone())
                    .collect();
                let mut picked_infos: Vec<SegmentStreamInfo> =
                    picked_indices.iter().map(|&idx| valid_infos[idx]).collect();
                drop_leading_non_idr_segments(&mut picked_segments, &mut picked_infos);
                let segs_used = picked_segments.len();

                let dims: Vec<Option<(u32, u32)>> = picked_infos.iter().map(|i| i.dims).collect();
                if let Some((target_w, target_h)) = detect_target_resolution(&dims) {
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
                        &output_for_concat,
                    )?;
                } else {
                    let min_tracks = picked_infos
                        .iter()
                        .map(|i| i.audio_track_count)
                        .min()
                        .unwrap_or(0);
                    run_concat_ffmpeg(
                        &ffmpeg_for_concat,
                        &picked_segments,
                        &snap_dir,
                        &output_for_concat,
                        min_tracks,
                    )?;
                }

                let item = library::build_clip_item_fast(
                    &ffmpeg_for_concat,
                    &clips_dir_for_concat,
                    &output_for_concat,
                )?;
                let pruned_ids = library::enforce_storage_limit_with_favorites(
                    &clips_dir_for_concat,
                    max_storage_gb,
                    include_screenshots,
                    Some(&output_for_concat),
                    favorite_ids.as_ref(),
                );
                Ok((item, segs_used, pruned_ids))
            })();
            let _ = std::fs::remove_dir_all(&snap_dir);
            drop(snapshot_guard);
            work
        })
        .await;

        if let Some(st) = app_bg.try_state::<AppState>() {
            st.is_saving_clip.store(false, Ordering::SeqCst);
        }

        match result {
            Ok(Ok((clip_item, segs_used, pruned_ids))) => {
                let pruned_count = pruned_ids.len();
                if !pruned_ids.is_empty() {
                    if let Some(meta) = app_bg.try_state::<crate::library_meta::LibraryMetaManager>() {
                        meta.remove_ids(&pruned_ids);
                    }
                    let _ = app_bg.emit(crate::library_meta::LIBRARY_META_CHANGED_EVENT, ());
                }
                let elapsed_ms = started.elapsed().as_millis() as u64;
                let ready_payload =
                    build_clip_saved_payload(clip_item.clone(), segs_used, elapsed_ms, pruned_count);
                let _ = app_bg.emit(CLIP_READY_EVENT, &ready_payload);
                if pruned_count > 0 {
                    let _ = app_bg.emit(CLIPS_CHANGED_EVENT, ());
                }

                let toast_title = app_bg
                    .try_state::<AppState>()
                    .map(|st| crate::i18n::strings(&st.current_settings().language).toast_clip_title)
                    .unwrap_or("Clipper — Clip Saved");
                let body = format!(
                    "{} ({:.0} s)",
                    clip_item.file_name,
                    clip_item.duration_secs.round()
                );
                let _ = app_bg
                    .notification()
                    .builder()
                    .title(toast_title)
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
                crate::logger::error(&format!("Instant clip save failed: {err}"));
                let _ = app_bg.emit(
                    CLIP_FAILED_EVENT,
                    ClipFailedPayload {
                        id: placeholder_id,
                        error: err.clone(),
                    },
                );
                let fail_title = app_bg
                    .try_state::<AppState>()
                    .map(|st| crate::i18n::strings(&st.current_settings().language).clip_failed_title)
                    .unwrap_or("Failed to save clip");
                let _ = app_bg.emit(
                    crate::recorder::RECORDER_NOTICE_EVENT,
                    crate::recorder::build_recorder_notice("clip_failed", fail_title, &err),
                );
                let _ = app_bg
                    .notification()
                    .builder()
                    .title(fail_title)
                    .body(err)
                    .show();
            }
            Err(join_err) => {
                let err = format!("Clip save task failed: {join_err}");
                crate::logger::error(&format!("Instant clip save task failed: {err}"));
                let _ = app_bg.emit(
                    CLIP_FAILED_EVENT,
                    ClipFailedPayload {
                        id: placeholder_id,
                        error: err.clone(),
                    },
                );
                let fail_title = app_bg
                    .try_state::<AppState>()
                    .map(|st| crate::i18n::strings(&st.current_settings().language).clip_failed_title)
                    .unwrap_or("Failed to save clip");
                let _ = app_bg.emit(
                    crate::recorder::RECORDER_NOTICE_EVENT,
                    crate::recorder::build_recorder_notice("clip_failed", fail_title, &err),
                );
                let _ = app_bg
                    .notification()
                    .builder()
                    .title(fail_title)
                    .body(err)
                    .show();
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
        run_concat_ffmpeg(&ffmpeg_path, &segs, &dir, &out_mp4, 1).unwrap();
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
        assert_eq!(runs[0].2.len(), 2);
        assert!(runs[0].0.has_audio);
        assert_eq!(runs[1].2.len(), 1);
        assert!(!runs[1].0.has_audio);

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
    fn selects_exact_last_30_numeric_segments_chronologically_from_buffer() {
        // seg_000010 .. seg_000050 (41 segments of 1.0s each) -> MUST pick seg_000021 .. seg_000050!
        let mut segs: Vec<PathBuf> = (10u64..=50)
            .map(|i| PathBuf::from(format!("seg_{i:06}.ts")))
            .collect();
        let durs_41 = vec![1.0; segs.len()];
        let picked = select_segments_for_target_duration(&segs, &durs_41, 30.0);
        let picked_names: Vec<String> = picked
            .iter()
            .map(|&i| segs[i].file_name().unwrap().to_str().unwrap().to_string())
            .collect();
        assert_eq!(picked_names.len(), 30);
        assert_eq!(picked_names.first().map(String::as_str), Some("seg_000021.ts"));
        assert_eq!(picked_names.last().map(String::as_str), Some("seg_000050.ts"));

        // Even if input slice order is reversed/unsorted, numeric sorting still returns ascending seg_000021..seg_000050.
        segs.reverse();
        let picked_unsorted = select_segments_for_target_duration(&segs, &durs_41, 30.0);
        let unsorted_names: Vec<String> = picked_unsorted
            .iter()
            .map(|&i| segs[i].file_name().unwrap().to_str().unwrap().to_string())
            .collect();
        assert_eq!(unsorted_names, picked_names);

        // Closest-boundary rounding check: 29.9s vs 30.9s stops at 29.9s.
        let close_segs: Vec<PathBuf> = (0..32)
            .map(|i| PathBuf::from(format!("seg_{i:06}.ts")))
            .collect();
        let mut close_durs = vec![1.0; 32];
        close_durs[2] = 0.9; // newest 30 total 29.9s, adding index 1 gives 30.9s
        let picked_close = select_segments_for_target_duration(&close_segs, &close_durs, 30.0);
        assert_eq!(picked_close.len(), 30);
    }

    #[test]
    fn merges_mixed_resolution_ts_with_missing_audio_layout_without_crashing() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_audio_layout_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let ffmpeg_path = crate::ffmpeg::verify_ffmpeg()
            .binary_path()
            .expect("sidecar FFmpeg required");

        // Segment 0: 640x360 WITH stereo AAC audio
        let seg0 = dir.join("seg_000000.ts");
        let s0 = Command::new(&ffmpeg_path)
            .args([
                "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "color=c=navy:s=640x360:r=30:d=1",
                "-f", "lavfi", "-i", "anullsrc=channel_layout=stereo:sample_rate=48000",
                "-t", "1", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
                "-c:a", "aac", "-ac", "2", "-ar", "48000", "-f", "mpegts",
            ])
            .arg(&seg0)
            .status()
            .unwrap();
        assert!(s0.success());

        // Segment 1: 320x240 VIDEO-ONLY (simulates missing/empty audio stream across monitor switch)
        let seg1 = dir.join("seg_000001.ts");
        let s1 = Command::new(&ffmpeg_path)
            .args([
                "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "color=c=teal:s=320x240:r=30:d=1",
                "-t", "1", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
                "-an", "-f", "mpegts",
            ])
            .arg(&seg1)
            .status()
            .unwrap();
        assert!(s1.success());

        let segs = vec![seg0, seg1];
        let infos = probe_segments_info(&ffmpeg_path, &segs);
        assert!(infos[0].has_audio);
        assert!(!infos[1].has_audio);

        let encoder_kind = crate::encoder::detect_best_encoder(&ffmpeg_path)
            .active_kind()
            .unwrap_or(EncoderKind::Libx264);

        let out_mp4 = dir.join("Mixed_Audio_Fallback.mp4");
        run_mixed_resolution_concat_ffmpeg(
            &ffmpeg_path,
            &segs,
            &infos,
            320,
            240,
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
    fn builds_lossless_and_frame_accurate_trim_ffmpeg_args() {
        let src = Path::new("C:/Clips/Game.mp4");
        let dst = Path::new("C:/Clips/Game_trim.mp4");

        let copy_args = build_trim_ffmpeg_args(
            src,
            dst,
            2.25,
            10.75,
            TrimMode::LosslessCopy,
            false,
            EncoderKind::Nvenc,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            None,
        );
        let ss_pos = copy_args.iter().position(|a| a == "-ss").unwrap();
        let i_pos = copy_args.iter().position(|a| a == "-i").unwrap();
        assert!(ss_pos < i_pos);
        assert!(copy_args.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(!copy_args.iter().any(|a| a == "-an"));

        let muted_copy_args = build_trim_ffmpeg_args(
            src,
            dst,
            2.25,
            10.75,
            TrimMode::LosslessCopy,
            true,
            EncoderKind::Nvenc,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            None,
        );
        assert!(muted_copy_args.windows(2).any(|w| w == ["-c:v", "copy"]));
        assert!(muted_copy_args.iter().any(|a| a == "-an"));

        let acc_nvenc = build_trim_ffmpeg_args(
            src,
            dst,
            2.25,
            10.75,
            TrimMode::FrameAccurate,
            false,
            EncoderKind::Nvenc,
            60,
            QualityProfile::Ultra,
            Some((1920, 1080)),
            None,
        );
        let acc_ss_pos = acc_nvenc.iter().position(|a| a == "-ss").unwrap();
        let acc_i_pos = acc_nvenc.iter().position(|a| a == "-i").unwrap();
        assert!(acc_ss_pos > acc_i_pos);
        assert!(acc_nvenc.windows(2).any(|w| w == ["-c:v", "h264_nvenc"]));
        assert!(acc_nvenc.windows(2).any(|w| w == ["-c:a", "aac"]));
        assert!(acc_nvenc.windows(2).any(|w| w == ["-b:a", "256k"]));
        assert!(acc_nvenc.windows(2).any(|w| w == ["-t", "8.500"]));

        let acc_cpu = build_trim_ffmpeg_args(
            src,
            dst,
            1.0,
            4.5,
            TrimMode::FrameAccurate,
            true,
            EncoderKind::Libx264,
            30,
            QualityProfile::Balanced,
            Some((1280, 720)),
            None,
        );
        assert!(acc_cpu.windows(2).any(|w| w == ["-c:v", "libx264"]));
        assert!(acc_cpu.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
        assert!(acc_cpu.iter().any(|a| a == "-an"));
        assert!(!acc_cpu.iter().any(|a| a == "-c:a"));
    }

    #[test]
    fn builds_multi_segment_filter_complex_with_and_without_audio() {
        let src = Path::new("C:/Clips/Game.mp4");
        let dst = Path::new("C:/Clips/Game_cut.mp4");
        let segs = vec![
            TimeRange { start_secs: 0.0, end_secs: 3.0 },
            TimeRange { start_secs: 6.5, end_secs: 10.0 },
        ];

        let with_audio = build_multi_segment_trim_ffmpeg_args(
            src,
            dst,
            &segs,
            true,
            false,
            EncoderKind::Libx264,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            None,
        );
        let fc_idx = with_audio.iter().position(|a| a == "-filter_complex").unwrap();
        let fc = &with_audio[fc_idx + 1];
        assert!(fc.contains("trim=start=0.000:end=3.000"));
        assert!(fc.contains("atrim=start=0.000:end=3.000"));
        assert!(fc.contains("concat=n=2:v=1:a=1[vout][aout]"));
        assert!(with_audio.windows(2).any(|w| w == ["-map", "[aout]"]));
        assert!(with_audio.windows(2).any(|w| w == ["-c:a", "aac"]));
        assert!(with_audio.windows(2).any(|w| w == ["-movflags", "+faststart"]));

        let silent = build_multi_segment_trim_ffmpeg_args(
            src,
            dst,
            &segs,
            false,
            false,
            EncoderKind::Libx264,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            None,
        );
        let sfc_idx = silent.iter().position(|a| a == "-filter_complex").unwrap();
        let sfc = &silent[sfc_idx + 1];
        assert!(!sfc.contains("atrim"));
        assert!(sfc.contains("concat=n=2:v=1:a=0[vout]"));
        assert!(!silent.iter().any(|a| a == "[aout]"));
        assert!(silent.iter().any(|a| a == "-an"));

        let muted = build_multi_segment_trim_ffmpeg_args(
            src,
            dst,
            &segs,
            true,
            true,
            EncoderKind::Nvenc,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            None,
        );
        let mfc_idx = muted.iter().position(|a| a == "-filter_complex").unwrap();
        assert!(!muted[mfc_idx + 1].contains("atrim"));
        assert!(muted.iter().any(|a| a == "-an"));
        assert!(muted.windows(2).any(|w| w == ["-c:v", "h264_nvenc"]));
    }

    #[test]
    fn rounds_even_crop_pixels_and_builds_crop_and_spotlight_graphs() {
        let crop = CropRegion {
            x: 0.253,
            y: 0.111,
            width: 0.501,
            height: 0.505,
            effect: CropEffect::Crop,
            ..Default::default()
        };
        let (x, y, w, h) = resolve_even_crop_pixels(crop, 1920, 1080).unwrap();
        assert_eq!((x % 2, y % 2, w % 2, h % 2), (0, 0, 0, 0));
        assert!(x + w <= 1920 && y + h <= 1080);
        assert!(w >= 16 && h >= 16);

        // Rejects too-small crops.
        assert!(resolve_even_crop_pixels(
            CropRegion { x: 0.1, y: 0.1, width: 0.002, height: 0.002, ..Default::default() },
            1920,
            1080
        )
        .is_err());

        // Clamps overflow coordinates cleanly.
        let (cx, cy, cw, ch) = resolve_even_crop_pixels(
            CropRegion { x: 0.8, y: 0.8, width: 0.9, height: 0.9, ..Default::default() },
            1920,
            1080,
        )
        .unwrap();
        assert_eq!(cx + cw, 1920);
        assert_eq!(cy + ch, 1080);

        let src = Path::new("C:/Clips/Game.mp4");
        let dst = Path::new("C:/Clips/Game_crop.mp4");
        let single_crop = build_trim_ffmpeg_args(
            src,
            dst,
            1.0,
            5.0,
            TrimMode::LosslessCopy, // must auto-escalate to FrameAccurate when crop is set
            false,
            EncoderKind::Nvenc,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            Some(crop),
        );
        let fc_idx = single_crop.iter().position(|a| a == "-filter_complex").unwrap();
        assert!(single_crop[fc_idx + 1].contains(&format!("[0:v]crop={w}:{h}:{x}:{y},setsar=1[vout]")));
        assert!(single_crop.windows(2).any(|w| w == ["-c:v", "h264_nvenc"]));
        assert!(single_crop.windows(2).any(|w| w == ["-b:v", "0"]));

        // Verify downscale gblur + multiplicative lutyuv presets: Soft (1/4), Balanced (1/8), Strong (1/8).
        for (strength, expected_scale, expected_sigma, expected_lut) in [
            (SpotlightStrength::Soft, "scale=480:270:flags=bilinear", "sigma=1.25", "clip(16+(val-16)*0.86,16,235)"),
            (SpotlightStrength::Balanced, "scale=240:134:flags=bilinear", "sigma=1.12", "clip(16+(val-16)*0.72,16,235)"),
            (SpotlightStrength::Strong, "scale=240:134:flags=bilinear", "sigma=1.88", "clip(16+(val-16)*0.56,16,235)"),
        ] {
            let spot = CropRegion { effect: CropEffect::Spotlight, strength, ..crop };
            let chain = build_crop_filter_chain("vraw", "vout", spot, 1920, 1080).unwrap();
            assert!(chain.contains(expected_scale), "missing {expected_scale} in {chain}");
            assert!(chain.contains(expected_sigma), "missing {expected_sigma} in {chain}");
            assert!(chain.contains(expected_lut), "missing {expected_lut} in {chain}");
            assert!(chain.contains(":eval=init,setsar=1[vout]"));
            assert!(!chain.contains("eq="));
            assert!(!chain.contains("boxblur="));
            assert!(!chain.contains("fade="));
            assert!(!chain.contains("yuva420p"));
        }

        // Verify resolution scaling on 1440p (1.333x larger sigma than 1080p).
        let (bw1440, bh1440, sig1440) = compute_spotlight_blur(SpotlightStrength::Balanced, 2560, 1440);
        assert_eq!((bw1440, bh1440), (320, 180));
        assert!((sig1440 - 1.5).abs() < 1e-6);

        let spotlight = CropRegion { effect: CropEffect::Spotlight, ..crop };
        let segs = vec![
            TimeRange { start_secs: 0.0, end_secs: 2.0 },
            TimeRange { start_secs: 4.0, end_secs: 6.0 },
        ];
        let multi_spot = build_multi_segment_trim_ffmpeg_args(
            src,
            dst,
            &segs,
            true,
            true,
            EncoderKind::Libx264,
            30,
            QualityProfile::High,
            Some((1920, 1080)),
            Some(spotlight),
        );
        let mfc_idx = multi_spot.iter().position(|a| a == "-filter_complex").unwrap();
        let mfc = &multi_spot[mfc_idx + 1];
        assert!(mfc.contains("concat=n=2:v=1:a=0[vraw]"));
        assert!(mfc.contains("[vraw]split=2[sp_bg][sp_fg]"));
        assert!(mfc.contains("gblur=sigma=1.12"));
        assert!(mfc.contains("lutyuv="));
        assert!(mfc.contains(":eval=init,setsar=1[vout]"));
        assert!(multi_spot.iter().any(|a| a == "-an"));
    }

    #[test]
    fn maps_selected_range_across_cutout_segments_for_spotlight_and_focus_zoom() {
        // Kept: [1.0..4.0] (out 0.0..3.0), cut out [4.0..7.0], kept: [7.0..12.0] (out 3.0..8.0)
        let kept = vec![
            TimeRange { start_secs: 1.0, end_secs: 4.0 },
            TimeRange { start_secs: 7.0, end_secs: 12.0 },
        ];

        // Range fully inside second kept segment shifts cleanly past the 3s hole.
        let second = map_source_range_to_output_timeline(&kept, 8.0, 10.5);
        assert_eq!(second.len(), 1);
        assert!((second[0].start_secs - 4.0).abs() < 1e-6);
        assert!((second[0].end_secs - 6.5).abs() < 1e-6);

        // Range spanning across the cut-out hole becomes ONE contiguous output range [2.0..5.0].
        let spanning = map_source_range_to_output_timeline(&kept, 3.0, 9.0);
        assert_eq!(spanning.len(), 1);
        assert!((spanning[0].start_secs - 2.0).abs() < 1e-6);
        assert!((spanning[0].end_secs - 5.0).abs() < 1e-6);

        // Spotlight Selected Range includes enable='between(t,...)' and smooth alpha fade.
        let spot_range = CropRegion {
            x: 0.25,
            y: 0.25,
            width: 0.5,
            height: 0.5,
            effect: CropEffect::Spotlight,
            strength: SpotlightStrength::Soft,
            scope: CropScope::SelectedRange,
            range_start_secs: Some(8.0),
            range_end_secs: Some(10.5),
        };
        let src = Path::new("C:/Clips/Game.mp4");
        let dst = Path::new("C:/Clips/Game_spot.mp4");
        let args_spot = build_multi_segment_trim_ffmpeg_args(
            src,
            dst,
            &kept,
            true,
            false,
            EncoderKind::Nvenc,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            Some(spot_range),
        );
        let sfc_idx = args_spot.iter().position(|a| a == "-filter_complex").unwrap();
        let sfc = &args_spot[sfc_idx + 1];
        assert!(sfc.contains("overlay=0:0:enable='between(t,4.000,6.500)'"));
        assert!(sfc.contains("fade=t=in:st=4.000:d=0.20:alpha=1"));
        assert!(sfc.contains("fade=t=out:st=6.300:d=0.20:alpha=1"));

        // Focus Zoom (Crop + SelectedRange) keeps original resolution with zoom overlay enable.
        let zoom_range = CropRegion {
            effect: CropEffect::Crop,
            scope: CropScope::SelectedRange,
            range_start_secs: Some(8.0),
            range_end_secs: Some(10.5),
            ..spot_range
        };
        let zchain = build_crop_filter_chain_with_ranges(
            "vraw",
            "vout",
            zoom_range,
            1920,
            1080,
            Some(&second),
        )
        .unwrap();
        assert!(zchain.contains("scale=1920:1080:force_original_aspect_ratio=decrease:flags=bilinear"));
        assert!(zchain.contains("pad=1920:1080:(ow-iw)/2:(oh-ih)/2"));
        assert!(zchain.contains("overlay=0:0:enable='between(t,4.000,6.500)'"));
    }

    #[test]
    fn returns_libx264_fallback_candidate_for_hardware_frame_accurate_trim() {
        assert_eq!(
            trim_encoder_candidates(TrimMode::LosslessCopy, EncoderKind::Nvenc),
            vec![EncoderKind::Nvenc]
        );
        assert_eq!(
            trim_encoder_candidates(TrimMode::FrameAccurate, EncoderKind::Nvenc),
            vec![EncoderKind::Nvenc, EncoderKind::Libx264]
        );
        assert_eq!(
            trim_encoder_candidates(TrimMode::FrameAccurate, EncoderKind::Amf),
            vec![EncoderKind::Amf, EncoderKind::Libx264]
        );
        assert_eq!(
            trim_encoder_candidates(TrimMode::FrameAccurate, EncoderKind::Qsv),
            vec![EncoderKind::Qsv, EncoderKind::Libx264]
        );
        assert_eq!(
            trim_encoder_candidates(TrimMode::FrameAccurate, EncoderKind::Libx264),
            vec![EncoderKind::Libx264]
        );
        assert_eq!(hwaccel_decode_candidates(EncoderKind::Nvenc), vec![Some("cuda"), None]);
        assert_eq!(hwaccel_decode_candidates(EncoderKind::Amf), vec![Some("d3d11va"), None]);
        assert_eq!(hwaccel_decode_candidates(EncoderKind::Qsv), vec![Some("qsv"), None]);
        assert_eq!(hwaccel_decode_candidates(EncoderKind::Libx264), vec![None]);

        // Verify zero-copy CUDA 4-strip Spotlight strips have zero overlap & cover full frame.
        let strips = compute_spotlight_4strips((640, 360, 1280, 720), (2560, 1440), (320, 180));
        assert_eq!(strips.len(), 4);
        assert_eq!(strips[0].full, (0, 0, 2560, 360)); // top
        assert_eq!(strips[1].full, (0, 1080, 2560, 360)); // bottom
        assert_eq!(strips[2].full, (0, 360, 640, 720)); // left
        assert_eq!(strips[3].full, (1920, 360, 640, 720)); // right
        let total_outer_area: u64 = strips
            .iter()
            .map(|s| u64::from(s.full.2) * u64::from(s.full.3))
            .sum();
        assert_eq!(total_outer_area + 1280 * 720, 2560 * 1440);

        let cuda_args = build_trim_ffmpeg_args_with_accel(
            Path::new("C:/Clips/Game.mp4"),
            Path::new("C:/Clips/Game_spot.mp4"),
            0.0,
            30.0,
            TrimMode::FrameAccurate,
            false,
            EncoderKind::Nvenc,
            60,
            QualityProfile::High,
            Some((2560, 1440)),
            Some(CropRegion {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
                effect: CropEffect::Spotlight,
                strength: SpotlightStrength::Balanced,
                scope: CropScope::WholeClip,
                ..Default::default()
            }),
            Some("cuda"),
            FilterAccel::CudaHybrid4Strip,
        );
        assert!(cuda_args.windows(2).any(|w| w == ["-hwaccel_output_format", "cuda"]));
        let cfc = &cuda_args[cuda_args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(cfc.contains("scale_cuda=320:180:interp_algo=bilinear:format=nv12"));
        assert!(cfc.contains("overlay_cuda="));
        assert!(cfc.contains("lutyuv="));
        assert!(!cuda_args.windows(2).any(|w| w == ["-pix_fmt", "nv12"]));

        // 1080p (coded 1088) must use `hwupload_cuda,split=2` instead of `-hwaccel_output_format cuda`.
        let cuda_1080 = build_trim_ffmpeg_args_with_accel(
            Path::new("C:/Clips/Game.mp4"),
            Path::new("C:/Clips/Game_1080.mp4"),
            0.0,
            10.0,
            TrimMode::FrameAccurate,
            false,
            EncoderKind::Nvenc,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            Some(CropRegion {
                x: 0.2,
                y: 0.2,
                width: 0.5,
                height: 0.5,
                effect: CropEffect::Spotlight,
                strength: SpotlightStrength::Balanced,
                scope: CropScope::WholeClip,
                ..Default::default()
            }),
            Some("cuda"),
            FilterAccel::CudaHybrid4Strip,
        );
        assert!(!cuda_1080.windows(2).any(|w| w == ["-hwaccel_output_format", "cuda"]));
        let cfc1080 = &cuda_1080[cuda_1080.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(cfc1080.contains("[0:v]hwupload_cuda,split=2[base0][sm0]"));

        // Verify sliced Selected Range Spotlight graph blurs only the selected slice.
        let slice_args = build_trim_ffmpeg_args_with_accel(
            Path::new("C:/Clips/Game.mp4"),
            Path::new("C:/Clips/Game_sel.mp4"),
            0.0,
            30.0,
            TrimMode::FrameAccurate,
            false,
            EncoderKind::Nvenc,
            60,
            QualityProfile::High,
            Some((2560, 1440)),
            Some(CropRegion {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
                effect: CropEffect::Spotlight,
                strength: SpotlightStrength::Balanced,
                scope: CropScope::SelectedRange,
                range_start_secs: Some(10.0),
                range_end_secs: Some(13.0),
            }),
            Some("cuda"),
            FilterAccel::Cpu,
        );
        let sfc = &slice_args[slice_args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(sfc.contains("trim=0:10.000"));
        assert!(sfc.contains("trim=10.000:13.000"));
        assert!(sfc.contains("trim=13.000:30.000"));
        assert!(sfc.contains("concat=n=3:v=1:a=0,setsar=1[vout]"));
    }

    #[test]
    fn builds_multitrack_export_and_lossless_preserve_args() {
        let src = Path::new("C:/Clips/Game3Track.mp4");
        let dst = Path::new("C:/Clips/Game3Track_out.mp4");

        // Lossless copy preserves all 3 audio tracks via -map 0:v:0 -map 0:a? + titles.
        let copy_args = build_trim_ffmpeg_args_full(
            src,
            dst,
            0.0,
            10.0,
            TrimMode::LosslessCopy,
            false,
            EncoderKind::Nvenc,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            None,
            None,
            FilterAccel::Cpu,
            3,
            None,
            1.0,
            None,
            false,
        )
        .unwrap();
        assert!(copy_args.windows(2).any(|w| w == ["-map", "0:v:0"]));
        assert!(copy_args.windows(2).any(|w| w == ["-map", "0:a?"]));
        assert!(copy_args.iter().any(|a| a == "title=Mix"));
        assert!(copy_args.iter().any(|a| a == "title=System"));
        assert!(copy_args.iter().any(|a| a == "title=Microphone"));

        // Custom multi-track mix combines Track 2 + Track 3 via amix=inputs=2:normalize=0 + afade + dynaudnorm + alimiter.
        let mix = AudioMixOptions {
            system_volume_pct: 80,
            mic_volume_pct: 150,
            mute_system: false,
            mute_mic: false,
            volume_pct: 100,
            fade_in_secs: 0.5,
            fade_out_secs: 1.0,
            normalize_audio: true,
            mic_effect: MicEffect::Off,
        };
        assert!(has_custom_audio_mix(mix, true));
        let mix_args = build_trim_ffmpeg_args_full(
            src,
            dst,
            0.0,
            10.0,
            TrimMode::LosslessCopy, // must auto-escalate to FrameAccurate
            false,
            EncoderKind::Libx264,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            None,
            None,
            FilterAccel::Cpu,
            3,
            Some(mix),
            1.0,
            None,
            false,
        )
        .unwrap();
        let fc = &mix_args[mix_args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(fc.contains("[0:a:1]volume=0.80[as_g]"));
        assert!(fc.contains("[0:a:2]volume=1.50[am_g]"));
        assert!(fc.contains("amix=inputs=2:duration=first:dropout_transition=0:normalize=0"));
        assert!(fc.contains("afade=t=in:st=0:d=0.50"));
        assert!(fc.contains("afade=t=out:st=9.00:d=1.00"));
        assert!(fc.contains("dynaudnorm="));
        assert!(fc.contains("alimiter=limit=0.95[aout]"));
        assert!(mix_args.windows(2).any(|w| w == ["-map", "[aout]"]));
        assert!(mix_args.windows(2).any(|w| w == ["-c:v", "libx264"]));

        // Single-track backward compat: ignores Track 2/3 and applies volume + fade cleanly.
        let single_mix = AudioMixOptions {
            volume_pct: 120,
            fade_in_secs: 0.5,
            ..Default::default()
        };
        let single_chain =
            build_export_audio_filter_chain(single_mix, false, "0:a:1", "0:a:2", "0:a:0", 8.0, "aout")
                .unwrap();
        assert!(single_chain.contains("[0:a:0]volume=1.20,afade=t=in:st=0:d=0.50,alimiter=limit=0.95[aout]"));
        assert!(!single_chain.contains("amix"));

        // 2009 Headset & Dogshit Mic apply ONLY to Track 3 (0:a:2) on multi-track clips.
        let hs_mix = AudioMixOptions {
            mic_effect: MicEffect::Headset2009,
            ..Default::default()
        };
        assert!(has_custom_audio_mix(hs_mix, true));
        let hs_chain =
            build_export_audio_filter_chain(hs_mix, true, "0:a:1", "0:a:2", "0:a:0", 8.0, "aout")
                .unwrap();
        assert!(hs_chain.contains("[0:a:1][am_g]amix"));
        assert!(hs_chain.contains("[0:a:2]aresample=11025,aresample=48000,highpass=f=300,lowpass=f=3200"));
        assert!(hs_chain.contains("alimiter=limit=0.90:level=disabled[am_g]"));

        let ds_mix = AudioMixOptions {
            mic_effect: MicEffect::DogshitMic,
            ..Default::default()
        };
        let ds_chain =
            build_export_audio_filter_chain(ds_mix, true, "0:a:1", "0:a:2", "0:a:0", 8.0, "aout")
                .unwrap();
        assert!(ds_chain.contains("[0:a:2]aresample=8000,aresample=48000,highpass=f=380,lowpass=f=2600,acrusher=bits=5:mode=log:aa=0,volume=14dB,alimiter=limit=0.86:level=disabled[am_g]"));

        // Single-track legacy applies mic effect to main audio track (0:a:0).
        let ds_single =
            build_export_audio_filter_chain(ds_mix, false, "0:a:1", "0:a:2", "0:a:0", 8.0, "aout")
                .unwrap();
        assert!(ds_single.contains("[0:a:0]aresample=8000,aresample=48000"));
        assert!(ds_single.contains("acrusher=bits=5:mode=log:aa=0"));

        // Execute real FFmpeg render verification on synthetic audio for both presets.
        if let Some(ffmpeg) = crate::ffmpeg::resolve_sidecar_path() {
            for (fx, name, limit_lin) in [
                (MicEffect::Headset2009, "hs2009", 0.905f64),
                (MicEffect::DogshitMic, "dogshit", 0.865f64),
            ] {
                let chain = mic_effect_filter_chain(fx).unwrap();
                let out = std::process::Command::new(&ffmpeg)
                    .args([
                        "-hide_banner",
                        "-nostats",
                        "-f",
                        "lavfi",
                        "-i",
                        "sine=frequency=440:sample_rate=48000:duration=1",
                        "-af",
                        &format!("{chain},astats=metadata=1:reset=0"),
                        "-f",
                        "null",
                        "-",
                    ])
                    .output()
                    .expect("run ffmpeg mic effect check");
                let stderr = String::from_utf8_lossy(&out.stderr);
                assert!(out.status.success(), "{name} ffmpeg failed: {stderr}");
                let peak_db = stderr
                    .lines()
                    .find(|l| l.contains("Peak level dB:"))
                    .and_then(|l| l.split(':').nth(1))
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .expect("parse peak dB");
                let rms_db = stderr
                    .lines()
                    .find(|l| l.contains("RMS level dB:"))
                    .and_then(|l| l.split(':').nth(1))
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .expect("parse rms dB");
                let max_db = 20.0 * limit_lin.log10();
                println!("MIC_EFFECT_MEASURED preset={name} rms={rms_db:.2}dBFS peak={peak_db:.2}dBFS cap={max_db:.2}dBFS");
                assert!(peak_db <= max_db + 0.15, "{name} exceeded limiter cap: {peak_db} > {max_db}");
            }
        }
    }

    #[test]
    fn computes_target_size_bitrate_and_gif_and_speed_args() {
        let p10 = calculate_target_video_bitrate_kbps(10.0, 30.0, true).unwrap();
        assert!(!p10.low_bitrate_warning);
        assert!(p10.video_kbps > 2000 && p10.video_kbps < 2600);
        assert_eq!(p10.audio_kbps, 128);

        // Long 120s clip at 10 MB drops below 900 kbps -> triggers low-bitrate warning!
        let p_low = calculate_target_video_bitrate_kbps(10.0, 120.0, true).unwrap();
        assert!(p_low.low_bitrate_warning);
        assert!(p_low.video_kbps < 900);

        let p25 = calculate_target_video_bitrate_kbps(25.0, 30.0, false).unwrap();
        assert_eq!(p25.audio_kbps, 0);
        assert!(p25.video_kbps > 5500);

        assert_eq!(build_atempo_chain(1.0), None);
        assert_eq!(build_atempo_chain(0.5).as_deref(), Some("atempo=0.5000"));
        assert_eq!(build_atempo_chain(2.0).as_deref(), Some("atempo=2.0000"));
        assert_eq!(
            build_atempo_chain(4.0).as_deref(),
            Some("atempo=2.0000,atempo=2.0000")
        );

        let src = Path::new("C:/Clips/Game.mp4");
        let dst = Path::new("C:/Clips/Game_10mb.mp4");
        let target_args = build_trim_ffmpeg_args_full(
            src,
            dst,
            0.0,
            20.0,
            TrimMode::LosslessCopy,
            false,
            EncoderKind::Libx264,
            60,
            QualityProfile::High,
            Some((1920, 1080)),
            None,
            None,
            FilterAccel::Cpu,
            1,
            None,
            1.5,
            Some(10.0),
            true,
        )
        .unwrap();
        let tfc = &target_args[target_args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(tfc.contains("setpts=PTS/1.5000"));
        assert!(tfc.contains("scale='min(1280,iw)':-2"));
        assert!(tfc.contains("fps=30"));
        assert!(tfc.contains("atempo=1.5000"));
        assert!(target_args.iter().any(|a| a == "-b:v"));
        assert!(target_args.iter().any(|a| a == "-maxrate"));

        let gif_out = Path::new("C:/Exports/Game.gif");
        let gif_args = build_gif_export_ffmpeg_args(
            src,
            gif_out,
            1.0,
            6.0,
            None,
            Some((1920, 1080)),
            None,
            1.25,
            640,
            20,
        )
        .unwrap();
        let gfc = &gif_args[gif_args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(gfc.contains("setpts=PTS/1.2500"));
        assert!(gfc.contains("fps=20"));
        assert!(gfc.contains("scale=640:-1:flags=lanczos"));
        assert!(gfc.contains("palettegen=stats_mode=diff"));
        assert!(gfc.contains("paletteuse=dither=bayer:bayer_scale=5"));
    }

    #[test]
    fn detects_continuous_vs_reset_mpegts_segments() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_ts_cont_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();

        let make_ts_pkt = |pts_90k: u64| -> Vec<u8> {
            let mut pkt = vec![0xFFu8; 188];
            pkt[0] = 0x47;
            pkt[1] = 0x41; // PUSI=1, PID=0x0100
            pkt[2] = 0x00;
            pkt[3] = 0x10; // payload only
            let p = pts_90k & ((1u64 << 33) - 1);
            let pts_bytes = [
                0x21 | (((p >> 30) & 0x07) << 1) as u8,
                ((p >> 22) & 0xFF) as u8,
                0x01 | (((p >> 15) & 0x7F) << 1) as u8,
                ((p >> 7) & 0xFF) as u8,
                0x01 | ((p & 0x7F) << 1) as u8,
            ];
            let pes = [
                0x00, 0x00, 0x01, 0xE0, 0x00, 0x00, 0x80, 0x80, 0x05, pts_bytes[0], pts_bytes[1],
                pts_bytes[2], pts_bytes[3], pts_bytes[4],
            ];
            pkt[4..4 + pes.len()].copy_from_slice(&pes);
            pkt
        };

        let s0 = dir.join("seg_000000.ts");
        let s1 = dir.join("seg_000001.ts");
        let s2 = dir.join("seg_000002.ts");
        let s_reset = dir.join("seg_000003.ts");
        std::fs::write(&s0, make_ts_pkt(126_000)).unwrap();
        std::fs::write(&s1, make_ts_pkt(216_000)).unwrap();
        std::fs::write(&s2, make_ts_pkt(306_000)).unwrap();
        std::fs::write(&s_reset, make_ts_pkt(126_000)).unwrap();

        assert_eq!(read_first_mpegts_pts_90k(&s0), Some(126_000));
        assert_eq!(read_first_mpegts_pts_90k(&s1), Some(216_000));
        assert!(are_mpegts_segments_continuous(&[s0.clone(), s1.clone(), s2.clone()]));
        assert!(!are_mpegts_segments_continuous(std::slice::from_ref(&s0)));
        assert!(!are_mpegts_segments_continuous(&[s0.clone(), s1.clone(), s_reset]));

        let merged = dir.join("merged.ts");
        concat_mpegts_to_temp_file(&[s0, s1, s2], &merged).unwrap();
        let merged_bytes = std::fs::read(&merged).unwrap();
        assert_eq!(merged_bytes.len(), 188 * 3);
        assert_eq!(merged_bytes[3] & 0x0F, 0);
        assert_eq!(merged_bytes[191] & 0x0F, 1);
        assert_eq!(merged_bytes[379] & 0x0F, 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_crop_without_resolution_or_with_invalid_bounds() {
        let src = Path::new("C:/Clips/Game.mp4");
        let dst = Path::new("C:/Clips/Game_out.mp4");
        let valid_crop = CropRegion {
            x: 0.1,
            y: 0.1,
            width: 0.5,
            height: 0.5,
            effect: CropEffect::Crop,
            strength: SpotlightStrength::Balanced,
            scope: CropScope::WholeClip,
            range_start_secs: None,
            range_end_secs: None,
        };
        let tiny_crop = CropRegion {
            x: 0.5,
            y: 0.5,
            width: 0.001,
            height: 0.001,
            effect: CropEffect::Crop,
            strength: SpotlightStrength::Balanced,
            scope: CropScope::WholeClip,
            range_start_secs: None,
            range_end_secs: None,
        };
        let segs = [
            TimeRange { start_secs: 0.0, end_secs: 2.0 },
            TimeRange { start_secs: 4.0, end_secs: 6.0 },
        ];

        assert!(build_trim_ffmpeg_args_full(
            src, dst, 0.0, 5.0, TrimMode::FrameAccurate, false, EncoderKind::Libx264, 60,
            QualityProfile::High, None, Some(valid_crop), None, FilterAccel::Cpu, 1, None, 1.0,
            None, false
        ).is_err());
        assert!(build_trim_ffmpeg_args_full(
            src, dst, 0.0, 5.0, TrimMode::FrameAccurate, false, EncoderKind::Libx264, 60,
            QualityProfile::High, Some((1920, 1080)), Some(tiny_crop), None, FilterAccel::Cpu, 1,
            None, 1.0, None, false
        ).is_err());
        assert!(build_multi_segment_trim_ffmpeg_args_full(
            src, dst, &segs, true, false, EncoderKind::Libx264, 60, QualityProfile::High, None,
            Some(valid_crop), None, 1, None, 1.0, None, false
        ).is_err());
        assert!(build_multi_segment_trim_ffmpeg_args_full(
            src, dst, &segs, true, false, EncoderKind::Libx264, 60, QualityProfile::High,
            Some((1920, 1080)), Some(tiny_crop), None, 1, None, 1.0, None, false
        ).is_err());
        assert!(build_gif_export_ffmpeg_args(
            src, dst, 0.0, 5.0, None, None, Some(valid_crop), 1.0, 640, 15
        ).is_err());
        assert!(build_gif_export_ffmpeg_args(
            src, dst, 0.0, 5.0, None, Some((1920, 1080)), Some(tiny_crop), 1.0, 640, 15
        ).is_err());
    }

    #[test]
    fn validates_audio_stream_layouts_and_handles_missing_3rd_track_in_mixed_res_concat() {
        assert!(parse_audio_stream_valid(
            "Stream #0:1[0x101]: Audio: aac (LC), 48000 Hz, stereo, fltp, 192 kb/s"
        ));
        assert!(parse_audio_stream_valid(
            "Stream #0:1: Audio: aac, 44100 Hz, mono, fltp"
        ));
        assert!(!parse_audio_stream_valid(
            "Stream #0:3[0x103]: Audio: aac (LC), 0 channels"
        ));
        assert!(!parse_audio_stream_valid(
            "Stream #0:3[0x103]: Audio: aac (LC), 48000 Hz, unspecified"
        ));
        assert!(!parse_audio_stream_valid(
            "Stream #0:3[0x103]: Audio: aac (LC), stereo"
        ));
        let parsed_err = parse_graph_audio_layout_error(
            "[graph_0_in_0:3 @ 0000023d] Neither number of channels nor channel layout specified",
        );
        assert_eq!(parsed_err, vec![(0, 3)]);

        let ffmpeg = crate::ffmpeg::verify_ffmpeg()
            .binary_path()
            .expect("bundled FFmpeg sidecar");
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_mixed_missing_a3_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();

        // Segment 0: 1280x720 with 3 valid stereo audio tracks.
        let seg0 = dir.join("seg_000000.ts");
        let ok0 = Command::new(&ffmpeg)
            .args([
                "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30:duration=1",
                "-f", "lavfi", "-i", "sine=f=440:r=48000:d=1",
                "-f", "lavfi", "-i", "sine=f=554:r=48000:d=1",
                "-f", "lavfi", "-i", "sine=f=659:r=48000:d=1",
                "-map", "0:v:0", "-map", "1:a:0", "-map", "2:a:0", "-map", "3:a:0",
                "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
                "-c:a", "aac", "-ac", "2", "-ar", "48000",
                "-f", "mpegts",
            ])
            .arg(&seg0)
            .status()
            .unwrap();
        assert!(ok0.success());

        // Segment 1: 640x360 with ONLY 2 audio tracks (simulating missing/0-ch 0:3 on short monitor switch).
        let seg1 = dir.join("seg_000001.ts");
        let ok1 = Command::new(&ffmpeg)
            .args([
                "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=1",
                "-f", "lavfi", "-i", "sine=f=440:r=48000:d=1",
                "-f", "lavfi", "-i", "sine=f=554:r=48000:d=1",
                "-map", "0:v:0", "-map", "1:a:0", "-map", "2:a:0",
                "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
                "-c:a", "aac", "-ac", "2", "-ar", "48000",
                "-f", "mpegts",
            ])
            .arg(&seg1)
            .status()
            .unwrap();
        assert!(ok1.success());

        let segs = vec![seg0, seg1];
        let mut infos = probe_segments_info(&ffmpeg, &segs);
        // Also simulate a bogus header advertising 3 tracks where track 2 is invalid (0 channels).
        infos[1].audio_track_count = 3;
        infos[1].audio_track_valid[2] = false;

        let out_mp4 = dir.join("mixed_3track_ok.mp4");
        run_mixed_resolution_concat_ffmpeg(
            &ffmpeg,
            &segs,
            &infos,
            1280,
            720,
            EncoderKind::Libx264,
            30,
            QualityProfile::Balanced,
            &dir,
            &out_mp4,
        )
        .expect("mixed-res concat with missing 3rd track must succeed via anullsrc");

        let check = Command::new(&ffmpeg)
            .args(["-hide_banner", "-v", "error", "-i"])
            .arg(&out_mp4)
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert!(
            check.status.success() && check.stderr.is_empty(),
            "unexpected decode errors: {}",
            String::from_utf8_lossy(&check.stderr)
        );
        let probe = Command::new(&ffmpeg)
            .args(["-hide_banner", "-i"])
            .arg(&out_mp4)
            .output()
            .unwrap();
        let probe_err = String::from_utf8_lossy(&probe.stderr);
        let audio_lines = probe_err.lines().filter(|l| l.contains("Audio:")).count();
        assert_eq!(audio_lines, 3, "expected 3 stereo AAC tracks in output: {probe_err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_h264_idr_vs_non_idr_leading_ts_segments() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_idr_detect_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();

        let make_ts_with_nal = |path: &Path, nal_byte: u8| {
            let mut pkt = [0xFFu8; 188];
            pkt[0] = 0x47;
            pkt[1] = 0x41; // PUSI + PID 0x0100
            pkt[2] = 0x00;
            pkt[3] = 0x10;
            let pes: &[u8] = &[
                0x00, 0x00, 0x01, 0xE0, 0x00, 0x00, 0x80, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x01, nal_byte, 0x88,
            ];
            pkt[4..4 + pes.len()].copy_from_slice(pes);
            std::fs::write(path, pkt).unwrap();
        };

        let idr_ts = dir.join("idr.ts");
        let p_ts = dir.join("pframe.ts");
        make_ts_with_nal(&idr_ts, 0x65); // NAL type 5 (IDR)
        make_ts_with_nal(&p_ts, 0x41); // NAL type 1 (non-IDR P-slice)
        assert!(segment_starts_with_h264_idr(&idr_ts));
        assert!(!segment_starts_with_h264_idr(&p_ts));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn guards_against_repeated_stale_clips_when_buffer_is_paused() {
        assert!(should_allow_instant_clip_trigger(true, false));
        assert!(should_allow_instant_clip_trigger(true, true));
        assert!(should_allow_instant_clip_trigger(false, false)); // 1st rescue clip allowed
        assert!(!should_allow_instant_clip_trigger(false, true)); // 2nd+ blocked with notice

        // F9 must NEVER trigger while a manual recording is active (even if buffer is paused).
        assert!(!should_allow_instant_clip_trigger_ex(false, true, false));
        assert!(!should_allow_instant_clip_trigger_ex(false, true, true));
        assert!(!should_allow_instant_clip_trigger_ex(true, true, false));
        assert!(should_allow_instant_clip_trigger_ex(true, false, false));
    }

    #[test]
    fn rejects_invalid_target_size_mb_explicitly() {
        let src = Path::new("C:\\clips\\in.mp4");
        let dst = Path::new("C:\\clips\\out.mp4");
        let err_low = build_trim_ffmpeg_args_full(
            src,
            dst,
            0.0,
            10.0,
            TrimMode::FrameAccurate,
            false,
            EncoderKind::Libx264,
            60,
            crate::settings::QualityProfile::High,
            Some((1920, 1080)),
            None,
            None,
            FilterAccel::Cpu,
            1,
            None,
            1.0,
            Some(0.1),
            false,
        )
        .unwrap_err();
        assert!(err_low.contains("0.5 MB"), "unexpected error: {err_low}");

        let err_nan = build_trim_ffmpeg_args_full(
            src,
            dst,
            0.0,
            10.0,
            TrimMode::FrameAccurate,
            false,
            EncoderKind::Libx264,
            60,
            crate::settings::QualityProfile::High,
            Some((1920, 1080)),
            None,
            None,
            FilterAccel::Cpu,
            1,
            None,
            1.0,
            Some(f64::NAN),
            false,
        )
        .unwrap_err();
        assert!(err_nan.contains("0.5 MB"), "unexpected error: {err_nan}");

        let segs = [TimeRange {
            start_secs: 1.0,
            end_secs: 5.0,
        }];
        let err_segs = build_multi_segment_trim_ffmpeg_args_full(
            src,
            dst,
            &segs,
            true,
            false,
            EncoderKind::Libx264,
            60,
            crate::settings::QualityProfile::High,
            Some((1920, 1080)),
            None,
            None,
            1,
            None,
            1.0,
            Some(9999.0),
            false,
        )
        .unwrap_err();
        assert!(err_segs.contains("2048 MB"), "unexpected error: {err_segs}");
    }

    #[test]
    fn gif_export_handles_single_segment_and_rejects_nan_or_negative() {
        let src = Path::new("C:\\clips\\in.mp4");
        let dst = Path::new("C:\\clips\\out.gif");

        let single = [TimeRange {
            start_secs: 4.5,
            end_secs: 8.0,
        }];
        let args = build_gif_export_ffmpeg_args(
            src,
            dst,
            0.0,
            30.0,
            Some(&single),
            Some((1920, 1080)),
            None,
            1.0,
            480,
            15,
        )
        .unwrap();
        let ss_pos = args.iter().position(|a| a == "-ss").unwrap();
        let t_pos = args.iter().position(|a| a == "-t").unwrap();
        assert_eq!(args[ss_pos + 1], "4.500");
        assert_eq!(args[t_pos + 1], "3.500");

        assert!(build_gif_export_ffmpeg_args(
            src,
            dst,
            f64::NAN,
            5.0,
            None,
            None,
            None,
            1.0,
            480,
            15
        )
        .is_err());
        assert!(build_gif_export_ffmpeg_args(
            src,
            dst,
            -1.0,
            5.0,
            None,
            None,
            None,
            1.0,
            480,
            15
        )
        .is_err());
        assert!(build_gif_export_ffmpeg_args(
            src,
            dst,
            0.0,
            10.0,
            Some(&[TimeRange {
                start_secs: 5.0,
                end_secs: 5.0
            }]),
            None,
            None,
            1.0,
            480,
            15
        )
        .is_err());
    }
}
