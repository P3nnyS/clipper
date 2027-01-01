use std::collections::VecDeque;
use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::encoder;
use crate::power::{anchor_session_t0, boost_realtime_capture_thread, qpc_now_100ns, HighResTimerGuard};
use crate::settings::{QualityProfile, VideoCodec};

const IDLE_HEARTBEAT_100NS: i64 = 2_500_000; // 250 ms
const PCR_INTERVAL_90K: u64 = 3_600; // 40 ms @ 90 kHz
const MIN_PTS_STEP_90K: u64 = 90; // 1 ms @ 90 kHz
const MIN_SUBMIT_STEP_100NS: i64 = 10_000; // 1 ms @ 100 ns
const NV12_MAILBOX_SLOTS: usize = 8;
const IN_FLIGHT_PREV_CAP: usize = 4; // + 1 last_submitted = 5 in-flight MFT slots max

#[derive(Debug, Clone)]
pub struct NativeCaptureConfig {
    pub output_idx: u32,
    pub canvas_override: Option<(u32, u32)>,
    pub fps: u32,
    pub segment_duration_secs: u32,
    pub quality_profile: QualityProfile,
    pub codec: VideoCodec,
    pub draw_mouse: bool,
    pub overlay_source: Option<Arc<crate::input_overlay::InputOverlayFrameSource>>,
    pub privacy_masked: Option<Arc<AtomicBool>>,
    pub privacy_mask_state: Option<Arc<crate::privacy_mask::PrivacyMaskState>>,
}

/// Computes an aspect-preserving `(left, top, right, bottom)` destination rectangle inside
/// `(dst_w, dst_h)` so hot-swapping between differently sized monitors never stretches video.
pub fn compute_aspect_fit_rect(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> (i32, i32, i32, i32) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return (0, 0, dst_w as i32, dst_h as i32);
    }
    if src_w == dst_w && src_h == dst_h {
        return (0, 0, dst_w as i32, dst_h as i32);
    }
    let scale = (dst_w as f64 / src_w as f64).min(dst_h as f64 / src_h as f64);
    let fit_w = ((src_w as f64 * scale).round() as i32).clamp(2, dst_w as i32) & !1;
    let fit_h = ((src_h as f64 * scale).round() as i32).clamp(2, dst_h as i32) & !1;
    let left = ((dst_w as i32 - fit_w) / 2).max(0);
    let top = ((dst_h as i32 - fit_h) / 2).max(0);
    (left, top, left + fit_w, top + fit_h)
}

/// Computes `(source_rect, dest_rect)` as `(left, top, right, bottom)` for D3D11
/// `VideoProcessorBlt` using the monitor's registry native resolution (`ENUM_REGISTRY_SETTINGS`).
///
/// - When `(active_w, active_h) != (monitor_native_w, monitor_native_h)` (non-native Exclusive
///   Fullscreen such as `1280×1024` CS2 on a `2560×1440` or `1920×1080` monitor, including after
///   a `Display 2 -> Display 1` hot-swap), crops `source_rect` to `(0, 0, active_w, active_h)`
///   and stretches `dest_rect` to the monitor's native aspect ratio inside `(canvas_w, canvas_h)`
///   (full `(0, 0, canvas_w, canvas_h)` when aspects match, zero black pillarbox bars).
/// - When the monitor is at its native resolution (e.g. vertical `1080×1920` or ultrawide
///   `3440×1440`), preserves aspect ratio via `compute_aspect_fit_rect`.
pub type RectI32 = (i32, i32, i32, i32);

#[allow(clippy::too_many_arguments)]
pub fn compute_video_processor_rects(
    tex_w: u32,
    tex_h: u32,
    content_w: u32,
    content_h: u32,
    monitor_native_w: u32,
    monitor_native_h: u32,
    canvas_w: u32,
    canvas_h: u32,
) -> (RectI32, RectI32) {
    let aw = content_w.clamp(2, tex_w.max(2)) & !1;
    let ah = content_h.clamp(2, tex_h.max(2)) & !1;
    let nw = if monitor_native_w >= 64 {
        monitor_native_w & !1
    } else {
        aw
    };
    let nh = if monitor_native_h >= 64 {
        monitor_native_h & !1
    } else {
        ah
    };
    let src_rect = (0, 0, aw as i32, ah as i32);
    let dst_rect = if aw != nw || ah != nh {
        compute_aspect_fit_rect(nw, nh, canvas_w, canvas_h)
    } else {
        compute_aspect_fit_rect(aw, ah, canvas_w, canvas_h)
    };
    (src_rect, dst_rect)
}

pub struct NativeVideoBridge {
    url: String,
    width: u32,
    height: u32,
    fps: u32,
    encoder_name: String,
    handle: Option<JoinHandle<()>>,
    stop_flag: Arc<AtomicBool>,
    force_idr_flag: Arc<AtomicBool>,
    pending_switch: Arc<Mutex<Option<u32>>>,
    active_output_idx: Arc<std::sync::atomic::AtomicU32>,
    #[allow(dead_code)]
    monitor_switches: Arc<std::sync::atomic::AtomicU32>,
    wake_signal: Arc<(Mutex<()>, Condvar)>,
    error_slot: Arc<Mutex<Option<String>>>,
}

impl NativeVideoBridge {
    pub fn request_force_idr(&self) {
        self.force_idr_flag.store(true, Ordering::SeqCst);
        self.wake_signal.1.notify_all();
    }

    /// Requests an in-session zero-drop WGC monitor hot-swap without restarting FFmpeg,
    /// WASAPI audio bridges, MFT encoder, or the shared QPC clock.
    pub fn switch_monitor(&self, new_output_idx: u32) -> Result<(), String> {
        if !self.is_alive() {
            return Err("Native capture thread is not running.".to_string());
        }
        if let Ok(mut slot) = self.pending_switch.lock() {
            *slot = Some(new_output_idx);
        } else {
            return Err("Failed to lock monitor switch slot.".to_string());
        }
        self.wake_signal.1.notify_all();
        Ok(())
    }

    #[allow(dead_code)]
    pub fn active_output_idx(&self) -> u32 {
        self.active_output_idx.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub fn monitor_switches(&self) -> u32 {
        self.monitor_switches.load(Ordering::SeqCst)
    }
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn encoder_name(&self) -> &str {
        &self.encoder_name
    }

    pub fn take_error(&self) -> Option<String> {
        self.error_slot.lock().ok().and_then(|mut g| g.take())
    }

    pub fn is_alive(&self) -> bool {
        self.handle.as_ref().is_some_and(|h| !h.is_finished())
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.wake_signal.1.notify_all();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for NativeVideoBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Converts a normalized 100 ns QPC/WGC timestamp to 90 kHz MPEG-TS PTS ticks.
pub fn rel_100ns_to_pts_90k(rel_100ns: i64) -> u64 {
    ((rel_100ns.max(0) as u128) * 9 / 1_000) as u64
}

/// Normalizes a WGC `SystemRelativeTime` into session-relative `100 ns` QPC time.
/// If a frame's timestamp drifts by more than `120 ms` from the live QPC clock
/// (e.g. stale buffered frames across Alt-Tab / Exclusive Fullscreen transitions or
/// long-running clock skew), clamps cleanly to `now_rel_100ns`.
pub fn normalize_frame_rel_100ns(
    raw_ts_100ns: i64,
    wgc_clock_offset_100ns: i64,
    t0_100ns: i64,
    now_rel_100ns: i64,
) -> i64 {
    let rel = (raw_ts_100ns.saturating_add(wgc_clock_offset_100ns).saturating_sub(t0_100ns)).max(0);
    let live = now_rel_100ns.max(0);
    if (live - rel).abs() > 1_200_000 {
        live
    } else {
        rel
    }
}

/// Computes MPEG-2 CRC32 (polynomial `0x04C11DB7`) for PAT/PMT PSI tables.
fn mpeg2_crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            if (crc & 0x8000_0000) != 0 {
                crc = (crc << 1) ^ 0x04C1_1DB7;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Real-clock deadline pacer tuned for `180 Hz -> 30 / 60 / 90 / 120 FPS` with half-period
/// tolerance capped at `3.0 ms`, non-burst stall recovery (preserving 24/30 FPS movie cadence),
/// and idle desktop heartbeat (`>= 250 ms`) with exact `1.0 s` IDR boundaries.
#[derive(Debug, Clone)]
pub struct FramePacer {
    fps: u32,
    period_100ns: i64,
    tol_100ns: i64,
    seg_dur_100ns: i64,
    idle_heartbeat_100ns: i64,
    origin_100ns: Option<i64>,
    step_count: u64,
    last_sent_100ns: Option<i64>,
    next_idr_100ns: i64,
}

impl FramePacer {
    pub fn new(fps: u32, segment_duration_secs: u32) -> Self {
        let fps = fps.clamp(15, 120);
        let period_100ns = 10_000_000i64 / i64::from(fps);
        let tol_100ns = (period_100ns / 2).min(30_000); // <= 3.0 ms tolerance
        let seg_dur_100ns = i64::from(segment_duration_secs.max(1)) * 10_000_000;
        Self {
            fps,
            period_100ns,
            tol_100ns,
            seg_dur_100ns,
            idle_heartbeat_100ns: IDLE_HEARTBEAT_100NS,
            origin_100ns: None,
            step_count: 0,
            last_sent_100ns: None,
            next_idr_100ns: 0,
        }
    }

    /// Evaluates a newly captured real-clock frame timestamp (`100 ns`).
    /// Returns `Some(force_idr)` when accepted, or `None` when the frame arrived too early.
    pub fn should_accept_frame(&mut self, rel_100ns: i64) -> Option<bool> {
        let ts = rel_100ns.max(0);
        let Some(origin) = self.origin_100ns else {
            self.origin_100ns = Some(ts);
            self.step_count = 1;
            self.last_sent_100ns = Some(ts);
            self.next_idr_100ns = ts.saturating_add(self.seg_dur_100ns);
            return Some(true);
        };

        let deadline =
            origin.saturating_add(((self.step_count as i128) * 10_000_000i128 / i128::from(self.fps)) as i64);

        if ts < deadline.saturating_sub(self.tol_100ns) {
            return None;
        }

        if ts > deadline.saturating_add(self.period_100ns) {
            // Re-anchor cleanly after stalls or lower-FPS sources (e.g. 24/30 FPS video)
            // so we never burst-replay frames or invent artificial 3:2 pulldown.
            self.origin_100ns = Some(ts);
            self.step_count = 1;
        } else {
            self.step_count = self.step_count.saturating_add(1);
        }

        let force_idr = ts >= self.next_idr_100ns;
        if force_idr {
            self.next_idr_100ns = ts.saturating_add(self.seg_dur_100ns);
        }
        self.last_sent_100ns = Some(ts);
        Some(force_idr)
    }

    /// Polls whether a static desktop heartbeat frame (`>= 250 ms`) or `1.0 s` IDR is due.
    pub fn poll_idle_heartbeat(&mut self, now_rel_100ns: i64) -> Option<bool> {
        let last = self.last_sent_100ns?;
        let now = now_rel_100ns.max(last);
        let idr_due = now >= self.next_idr_100ns;
        let hb_due = now.saturating_sub(last) >= self.idle_heartbeat_100ns;
        if !idr_due && !hb_due {
            return None;
        }
        self.origin_100ns = Some(now);
        self.step_count = 1;
        self.last_sent_100ns = Some(now);
        if idr_due {
            self.next_idr_100ns = now.saturating_add(self.seg_dur_100ns);
        }
        Some(idr_due)
    }

    /// Anchors pacing after an out-of-band `F9` force-IDR flush so regular IDRs stay `seg_dur` apart.
    pub fn mark_forced_idr(&mut self, ts_100ns: i64) {
        let ts = ts_100ns.max(0);
        self.origin_100ns = Some(ts);
        self.step_count = 1;
        self.last_sent_100ns = Some(ts);
        self.next_idr_100ns = ts.saturating_add(self.seg_dur_100ns);
    }
}

/// Minimal single-video-stream MPEG-TS muxer emitting real-clock 90 kHz PTS/PCR timestamps
/// (`DTS = PTS`, `B = 0`), strict monotonicity (`>= 1 ms`), and PCR every `<= 40 ms` or keyframe.
struct MpegTsVideoMuxer {
    codec: VideoCodec,
    pat_cc: u8,
    pmt_cc: u8,
    vid_cc: u8,
    last_pts_90k: Option<u64>,
    last_pcr_90k: Option<u64>,
    cached_vps: Option<Vec<u8>>,
    cached_sps: Option<Vec<u8>>,
    cached_pps: Option<Vec<u8>>,
    buf: Vec<u8>,
    pending_offset: usize,
}

impl MpegTsVideoMuxer {
    #[cfg_attr(not(test), allow(dead_code))]
    fn new() -> Self {
        Self::new_for_codec(VideoCodec::H264)
    }

    fn new_for_codec(codec: VideoCodec) -> Self {
        Self {
            codec,
            pat_cc: 0,
            pmt_cc: 0,
            vid_cc: 0,
            last_pts_90k: None,
            last_pcr_90k: None,
            cached_vps: None,
            cached_sps: None,
            cached_pps: None,
            buf: Vec::with_capacity(64 * 1024),
            pending_offset: 0,
        }
    }

    fn write_psi(&mut self, pid: u16, cc: &mut u8, section: &[u8]) {
        let mut pkt = [0xFFu8; 188];
        pkt[0] = 0x47;
        pkt[1] = 0x40 | ((pid >> 8) as u8 & 0x1F);
        pkt[2] = (pid & 0xFF) as u8;
        pkt[3] = 0x10 | (*cc & 0x0F);
        *cc = (*cc + 1) & 0x0F;
        pkt[4] = 0x00; // pointer_field
        let end = 5 + section.len();
        pkt[5..end].copy_from_slice(section);
        let crc = mpeg2_crc32(section);
        pkt[end..end + 4].copy_from_slice(&crc.to_be_bytes());
        self.buf.extend_from_slice(&pkt);
    }

    fn write_pat_pmt(&mut self) {
        const PAT: [u8; 12] = [
            0x00, 0xB0, 0x0D, 0x00, 0x01, 0xC1, 0x00, 0x00, 0x00, 0x01, 0xF0, 0x00,
        ];
        let stream_type: u8 = match self.codec {
            VideoCodec::Hevc => 0x24,
            VideoCodec::H264 | VideoCodec::Av1 => 0x1B,
        };
        let pmt: [u8; 17] = [
            0x02, 0xB0, 0x12, 0x00, 0x01, 0xC1, 0x00, 0x00, 0xE1, 0x00, 0xF0, 0x00, stream_type,
            0xE1, 0x00, 0xF0, 0x00,
        ];
        let mut pat_cc = self.pat_cc;
        self.write_psi(0x0000, &mut pat_cc, &PAT);
        self.pat_cc = pat_cc;
        let mut pmt_cc = self.pmt_cc;
        self.write_psi(0x1000, &mut pmt_cc, &pmt);
        self.pmt_cc = pmt_cc;
    }

    fn is_annex_b_idr_for_codec(codec: VideoCodec, data: &[u8]) -> bool {
        let n = data.len();
        let mut i = 0usize;
        while i + 4 < n {
            let start_code_len = if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
                3
            } else if i + 5 < n
                && data[i] == 0
                && data[i + 1] == 0
                && data[i + 2] == 0
                && data[i + 3] == 1
            {
                4
            } else {
                i += 1;
                continue;
            };
            let hdr = data[i + start_code_len];
            let is_kf = match codec {
                VideoCodec::Hevc => {
                    let nal_type = (hdr >> 1) & 0x3F;
                    matches!(nal_type, 19..=21) // IDR_W_RADL, IDR_N_LP, CRA_NUT
                }
                VideoCodec::H264 | VideoCodec::Av1 => (hdr & 0x1F) == 5,
            };
            if is_kf {
                return true;
            }
            i += start_code_len + 1;
        }
        false
    }

    /// Ensures every emitted IDR/CRA access unit carries inline parameter sets
    /// (H.264: SPS 7 / PPS 8; HEVC: VPS 32 / SPS 33 / PPS 34) by caching them from
    /// earlier keyframes and prepending when a driver omits them.
    fn ensure_idr_sps_pps(&mut self, annex_b: &[u8]) -> Option<Vec<u8>> {
        let mut nal_ranges: Vec<(usize, usize, u8)> = Vec::new();
        let n = annex_b.len();
        let mut i = 0usize;
        while i + 4 <= n {
            let sc_len = if annex_b[i] == 0 && annex_b[i + 1] == 0 && annex_b[i + 2] == 1 {
                3
            } else if i + 4 <= n
                && annex_b[i] == 0
                && annex_b[i + 1] == 0
                && annex_b[i + 2] == 0
                && annex_b[i + 3] == 1
            {
                4
            } else {
                i += 1;
                continue;
            };
            if i + sc_len >= n {
                break;
            }
            let hdr = annex_b[i + sc_len];
            let nal_type = match self.codec {
                VideoCodec::Hevc => (hdr >> 1) & 0x3F,
                VideoCodec::H264 | VideoCodec::Av1 => hdr & 0x1F,
            };
            if let Some(prev) = nal_ranges.last_mut() {
                prev.1 = i;
            }
            nal_ranges.push((i, n, nal_type));
            i += sc_len + 1;
        }

        if self.codec == VideoCodec::Hevc {
            let mut has_vps = false;
            let mut has_sps = false;
            let mut has_pps = false;
            let mut has_idr = false;
            for &(start, end, nt) in &nal_ranges {
                match nt {
                    32 => {
                        has_vps = true;
                        self.cached_vps = Some(annex_b[start..end].to_vec());
                    }
                    33 => {
                        has_sps = true;
                        self.cached_sps = Some(annex_b[start..end].to_vec());
                    }
                    34 => {
                        has_pps = true;
                        self.cached_pps = Some(annex_b[start..end].to_vec());
                    }
                    19..=21 => has_idr = true,
                    _ => {}
                }
            }
            if has_idr && (!has_vps || !has_sps || !has_pps) {
                if let (Some(ref vps), Some(ref sps), Some(ref pps)) =
                    (&self.cached_vps, &self.cached_sps, &self.cached_pps)
                {
                    let insert_at = nal_ranges
                        .first()
                        .filter(|&&(_, _, nt)| nt == 35)
                        .map_or(0, |&(_, end, _)| end);
                    let mut patched =
                        Vec::with_capacity(vps.len() + sps.len() + pps.len() + annex_b.len());
                    patched.extend_from_slice(&annex_b[..insert_at]);
                    if !has_vps {
                        patched.extend_from_slice(vps);
                    }
                    if !has_sps {
                        patched.extend_from_slice(sps);
                    }
                    if !has_pps {
                        patched.extend_from_slice(pps);
                    }
                    patched.extend_from_slice(&annex_b[insert_at..]);
                    return Some(patched);
                }
            }
            return None;
        }

        let mut has_sps = false;
        let mut has_pps = false;
        let mut has_idr = false;
        for &(start, end, nt) in &nal_ranges {
            match nt {
                7 => {
                    has_sps = true;
                    self.cached_sps = Some(annex_b[start..end].to_vec());
                }
                8 => {
                    has_pps = true;
                    self.cached_pps = Some(annex_b[start..end].to_vec());
                }
                5 => has_idr = true,
                _ => {}
            }
        }

        if has_idr && (!has_sps || !has_pps) {
            if let (Some(ref sps), Some(ref pps)) = (&self.cached_sps, &self.cached_pps) {
                let insert_at = nal_ranges
                    .first()
                    .filter(|&&(_, _, nt)| nt == 9)
                    .map_or(0, |&(_, end, _)| end);
                let mut patched = Vec::with_capacity(sps.len() + pps.len() + annex_b.len());
                patched.extend_from_slice(&annex_b[..insert_at]);
                if !has_sps {
                    patched.extend_from_slice(sps);
                }
                if !has_pps {
                    patched.extend_from_slice(pps);
                }
                patched.extend_from_slice(&annex_b[insert_at..]);
                return Some(patched);
            }
        }
        None
    }

    fn encode_pts(pts: u64) -> [u8; 5] {
        let p = pts & ((1u64 << 33) - 1);
        [
            0x21 | (((p >> 30) & 0x07) << 1) as u8,
            ((p >> 22) & 0xFF) as u8,
            0x01 | (((p >> 15) & 0x7F) << 1) as u8,
            ((p >> 7) & 0xFF) as u8,
            0x01 | ((p & 0x7F) << 1) as u8,
        ]
    }

    fn prepare_frame_real_100ns(
        &mut self,
        annex_b: &[u8],
        rel_100ns: i64,
        is_keyframe: bool,
    ) -> u64 {
        self.pending_offset = 0;
        if annex_b.is_empty() {
            self.buf.clear();
            return self.last_pts_90k.unwrap_or(0);
        }

        let patched_idr = self.ensure_idr_sps_pps(annex_b);
        let annex_b = patched_idr.as_deref().unwrap_or(annex_b);

        let raw_pts = rel_100ns_to_pts_90k(rel_100ns);
        let pts_90k = self
            .last_pts_90k
            .map_or(raw_pts, |prev| raw_pts.max(prev.saturating_add(MIN_PTS_STEP_90K)));
        self.last_pts_90k = Some(pts_90k);

        let emit_pcr = is_keyframe
            || self
                .last_pcr_90k
                .map_or(true, |prev_pcr| pts_90k.saturating_sub(prev_pcr) >= PCR_INTERVAL_90K);
        if emit_pcr {
            self.last_pcr_90k = Some(pts_90k);
        }

        self.buf.clear();
        if is_keyframe {
            self.write_pat_pmt();
        }

        let has_aud = match self.codec {
            VideoCodec::Hevc => {
                (annex_b.len() >= 5
                    && annex_b[0] == 0
                    && annex_b[1] == 0
                    && annex_b[2] == 0
                    && annex_b[3] == 1
                    && ((annex_b[4] >> 1) & 0x3F) == 35)
                    || (annex_b.len() >= 4
                        && annex_b[0] == 0
                        && annex_b[1] == 0
                        && annex_b[2] == 1
                        && ((annex_b[3] >> 1) & 0x3F) == 35)
            }
            VideoCodec::H264 | VideoCodec::Av1 => {
                (annex_b.len() >= 5
                    && annex_b[0] == 0
                    && annex_b[1] == 0
                    && annex_b[2] == 0
                    && annex_b[3] == 1
                    && (annex_b[4] & 0x1F) == 9)
                    || (annex_b.len() >= 4
                        && annex_b[0] == 0
                        && annex_b[1] == 0
                        && annex_b[2] == 1
                        && (annex_b[3] & 0x1F) == 9)
            }
        };
        let pts_bytes = Self::encode_pts(pts_90k);
        let pes_hdr: [u8; 14] = [
            0x00, 0x00, 0x01, 0xE0, 0x00, 0x00, 0x80, 0x80, 0x05, pts_bytes[0], pts_bytes[1],
            pts_bytes[2], pts_bytes[3], pts_bytes[4],
        ];
        const H264_AUD: [u8; 6] = [0x00, 0x00, 0x00, 0x01, 0x09, 0xF0];
        const HEVC_AUD: [u8; 7] = [0x00, 0x00, 0x00, 0x01, 0x46, 0x01, 0x50];
        let aud_bytes: &[u8] = if self.codec == VideoCodec::Hevc {
            &HEVC_AUD
        } else {
            &H264_AUD
        };

        let extra_len = pes_hdr.len() + if has_aud { 0 } else { aud_bytes.len() };
        let total_len = extra_len + annex_b.len();
        let mut cursor = 0usize;
        let mut first = true;

        let copy_slice = |dst: &mut [u8], pos: usize, len: usize| {
            let mut written = 0usize;
            while written < len {
                let gpos = pos + written;
                let dst_slice = &mut dst[written..len];
                if gpos < pes_hdr.len() {
                    let take = (pes_hdr.len() - gpos).min(dst_slice.len());
                    dst_slice[..take].copy_from_slice(&pes_hdr[gpos..gpos + take]);
                    written += take;
                } else if !has_aud && gpos < extra_len {
                    let apos = gpos - pes_hdr.len();
                    let take = (aud_bytes.len() - apos).min(dst_slice.len());
                    dst_slice[..take].copy_from_slice(&aud_bytes[apos..apos + take]);
                    written += take;
                } else {
                    let dpos = gpos - extra_len;
                    let take = (annex_b.len() - dpos).min(dst_slice.len());
                    dst_slice[..take].copy_from_slice(&annex_b[dpos..dpos + take]);
                    written += take;
                }
            }
        };

        while cursor < total_len {
            let rem = total_len - cursor;
            let mut pkt = [0xFFu8; 188];
            pkt[0] = 0x47;
            pkt[1] = if first { 0x41 } else { 0x01 };
            pkt[2] = 0x00; // PID 0x0100

            if first && emit_pcr {
                let pcr_base = pts_90k & ((1u64 << 33) - 1);
                let max_payload = 176usize;
                let payload_len = rem.min(max_payload);
                let af_len = 183 - payload_len;
                pkt[3] = 0x30 | (self.vid_cc & 0x0F);
                pkt[4] = af_len as u8;
                pkt[5] = if is_keyframe { 0x50 } else { 0x10 }; // RAI | PCR_flag vs PCR_flag
                pkt[6] = (pcr_base >> 25) as u8;
                pkt[7] = (pcr_base >> 17) as u8;
                pkt[8] = (pcr_base >> 9) as u8;
                pkt[9] = (pcr_base >> 1) as u8;
                pkt[10] = (((pcr_base & 1) << 7) as u8) | 0x7E;
                pkt[11] = 0x00;
                let start = 188 - payload_len;
                copy_slice(&mut pkt[start..188], cursor, payload_len);
                cursor += payload_len;
            } else if rem < 184 {
                let stuff = 184 - rem;
                pkt[3] = 0x30 | (self.vid_cc & 0x0F);
                pkt[4] = (stuff - 1) as u8;
                if stuff >= 2 {
                    pkt[5] = 0x00;
                }
                let start = 188 - rem;
                copy_slice(&mut pkt[start..188], cursor, rem);
                cursor += rem;
            } else {
                pkt[3] = 0x10 | (self.vid_cc & 0x0F);
                copy_slice(&mut pkt[4..188], cursor, 184);
                cursor += 184;
            }

            self.vid_cc = (self.vid_cc + 1) & 0x0F;
            self.buf.extend_from_slice(&pkt);
            first = false;
        }

        pts_90k
    }

    /// Writes remaining bytes in `self.buf[self.pending_offset..]` without resetting to byte 0.
    /// Returns `Ok(true)` once completely flushed, `Ok(false)` on retryable timeout/WouldBlock.
    fn flush_pending(&mut self, writer: &mut impl Write) -> Result<bool, String> {
        while self.pending_offset < self.buf.len() {
            match writer.write(&self.buf[self.pending_offset..]) {
                Ok(0) => return Err("Video TCP connection closed unexpectedly.".to_string()),
                Ok(n) => self.pending_offset += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(false);
                }
                Err(e) if e.raw_os_error() == Some(10060) => return Ok(false),
                Err(e) => return Err(format!("Video TCP write failed: {e}")),
            }
        }
        self.buf.clear();
        self.pending_offset = 0;
        Ok(true)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn write_frame_real_100ns(
        &mut self,
        writer: &mut impl Write,
        annex_b: &[u8],
        rel_100ns: i64,
        is_keyframe: bool,
    ) -> Result<u64, String> {
        let pts = self.prepare_frame_real_100ns(annex_b, rel_100ns, is_keyframe);
        while !self.flush_pending(writer)? {}
        Ok(pts)
    }
}

/// Computes target average and peak bitrates (bps) for the Media Foundation Hardware H.264 MFT,
/// scaled by monitor resolution and FPS with headroom for high-motion FPS games.
pub fn compute_mf_bitrates_bps(
    resolution: (u32, u32),
    fps: u32,
    profile: QualityProfile,
) -> (u32, u32, u32) {
    let (base_max_kbps, avg_ratio): (u32, f64) = match profile {
        QualityProfile::Balanced => (12_000, 0.70),
        QualityProfile::High => (20_000, 0.70),
        QualityProfile::Ultra => (32_000, 0.75),
    };
    let scale = encoder::resolution_bitrate_scale(Some(resolution)) * encoder::fps_bitrate_scale(fps);
    let max_kbps = encoder::scale_bitrate_kbps(base_max_kbps, scale);
    let avg_kbps = encoder::scale_bitrate_kbps(((base_max_kbps as f64) * avg_ratio) as u32, scale);
    let buf_bytes = (max_kbps.saturating_mul(1000) / 8).saturating_mul(2).max(256_000);
    (avg_kbps.saturating_mul(1000), max_kbps.saturating_mul(1000), buf_bytes)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::{Interface, GUID};
    use windows::Foundation::TypedEventHandler;
    use windows::Graphics::Capture::{
        Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
        GraphicsCaptureSession,
    };
    use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
    use windows::Graphics::DirectX::DirectXPixelFormat;
    use windows::Graphics::SizeInt32;
    use windows::Win32::Foundation::{HMODULE, RECT, SIZE};
    use windows::Win32::Graphics::Direct3D::{
        ID3DBlob, D3D_DRIVER_TYPE_UNKNOWN, D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
    };
    use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext,
        ID3D11DeviceContext1, ID3D11Multithread, ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView,
        ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
        ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
        ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
        ID3D11VideoProcessorOutputView, D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET,
        D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_VIDEO_ENCODER, D3D11_BLEND_DESC,
        D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BUFFER_DESC,
        D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_COMPARISON_ALWAYS,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_CULL_NONE,
        D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_RASTERIZER_DESC,
        D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION,
        D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT,
        D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_RGBA,
        D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
        D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_QUALITY, D3D11_VIEWPORT,
        D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
    };
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
        IDXGIResource,
    };
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS, HMONITOR,
    };
    use windows::Win32::Media::MediaFoundation::{
        eAVEncCommonRateControlMode_PeakConstrainedVBR, eAVEncCommonRateControlMode_Quality,
        eAVEncH264VLevel5_2, eAVEncH264VProfile_High, eAVEncH265VLevel5_2,
        eAVEncH265VProfile_Main_420_8, ICodecAPI, IMFActivate,
        IMFDXGIDeviceManager, IMFMediaEventGenerator, IMFMediaType, IMFTransform,
        MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateSample,
        MFMediaType_Video, MFNominalRange_16_235, MFOffset, MFStartup, MFTEnumEx,
        MFVideoArea, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
        MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709,
        MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, CODECAPI_AVEncCommonBufferSize,
        CODECAPI_AVEncCommonLowLatency, CODECAPI_AVEncCommonMaxBitRate,
        CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQuality,
        CODECAPI_AVEncCommonQualityVsSpeed, CODECAPI_AVEncCommonRateControlMode,
        CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
        CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, METransformHaveOutput,
        METransformNeedInput, MFSTARTUP_NOSOCKET, MFT_CATEGORY_VIDEO_ENCODER,
        MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_FRIENDLY_NAME_Attribute,
        MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
        MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
        MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MF_EVENT_FLAG_NO_WAIT,
        MF_E_NOTACCEPTING, MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_NEED_MORE_INPUT,
        MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
        MF_MT_GEOMETRIC_APERTURE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
        MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_MPEG2_LEVEL, MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE,
        MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES,
        MF_MT_YUV_MATRIX, MF_SA_D3D11_AWARE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
        MF_VERSION,
    };
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::System::WinRT::Direct3D11::{
        CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
    };
    use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
    use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

    static MF_INIT: OnceLock<Result<(), String>> = OnceLock::new();

    struct EncodedPacket {
        bytes: Vec<u8>,
        rel_100ns: i64,
        is_keyframe: bool,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum SubmitOutcome {
        Accepted,
        NotAccepting,
    }

    struct MailboxState {
        free_slots: VecDeque<usize>,
        latest: Option<(usize, i64)>,
        wgc_events: u64,
        wgc_dropped_stale: u64,
        mode_changed: bool,
    }

    impl MailboxState {
        #[allow(clippy::too_many_arguments)]
        fn new(slot_count: usize) -> Self {
            Self {
                free_slots: (0..slot_count).collect(),
                latest: None,
                wgc_events: 0,
                wgc_dropped_stale: 0,
                mode_changed: false,
            }
        }
    }

    fn ensure_mf_startup() -> Result<(), String> {
        MF_INIT
            .get_or_init(|| unsafe {
                let _ = RoInitialize(RO_INIT_MULTITHREADED);
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
                    .map_err(|e| format!("MFStartup failed: {e}"))
            })
            .clone()
    }

    struct ComThreadGuard {
        ro_ok: bool,
        co_ok: bool,
    }

    impl ComThreadGuard {
        fn init() -> Self {
            unsafe {
                let ro_ok = RoInitialize(RO_INIT_MULTITHREADED).is_ok();
                let co_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
                Self { ro_ok, co_ok }
            }
        }
    }

    impl Drop for ComThreadGuard {
        fn drop(&mut self) {
            unsafe {
                if self.co_ok {
                    CoUninitialize();
                }
                if self.ro_ok {
                    RoUninitialize();
                }
            }
        }
    }

    fn pack_u32_pair(hi: u32, lo: u32) -> u64 {
        ((hi as u64) << 32) | (lo as u64)
    }

    pub fn physical_monitor_size(output_idx: u32) -> Option<(u32, u32)> {
        find_adapter_and_monitor(output_idx)
            .ok()
            .map(|(_, _, w, h, _, _)| (w, h))
    }

    fn query_display_mode_size(device_name: &[u16; 32]) -> Option<(u32, u32)> {
        unsafe {
            let mut dm = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            if EnumDisplaySettingsW(
                windows::core::PCWSTR(device_name.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut dm,
            )
            .as_bool()
                && dm.dmPelsWidth >= 64
                && dm.dmPelsHeight >= 64
            {
                Some((dm.dmPelsWidth & !1, dm.dmPelsHeight & !1))
            } else {
                None
            }
        }
    }

    fn find_monitor_device_name(output_idx: u32) -> Option<[u16; 32]> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let mut global_idx: u32 = 0;
            let mut adapter_idx: u32 = 0;
            while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                let mut local_idx: u32 = 0;
                while let Ok(output) = adapter.EnumOutputs(local_idx) {
                    if global_idx == output_idx {
                        let desc = output.GetDesc().ok()?;
                        return Some(desc.DeviceName);
                    }
                    global_idx += 1;
                    local_idx += 1;
                }
                adapter_idx += 1;
            }
            None
        }
    }

    fn find_adapter_and_monitor(
        output_idx: u32,
    ) -> Result<(IDXGIAdapter1, HMONITOR, u32, u32, u32, i64), String> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()
                .map_err(|e| format!("CreateDXGIFactory1 failed: {e}"))?;
            let mut global_idx: u32 = 0;
            let mut adapter_idx: u32 = 0;
            while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                let desc1 = adapter.GetDesc1().ok();
                let vendor_id = desc1.as_ref().map(|d| d.VendorId).unwrap_or(0);
                let luid_key = desc1
                    .as_ref()
                    .map(|d| ((d.AdapterLuid.HighPart as i64) << 32) | (d.AdapterLuid.LowPart as i64 & 0xFFFF_FFFF))
                    .unwrap_or(0);
                let mut local_idx: u32 = 0;
                while let Ok(output) = adapter.EnumOutputs(local_idx) {
                    if global_idx == output_idx {
                        let desc = output
                            .GetDesc()
                            .map_err(|e| format!("IDXGIOutput::GetDesc failed: {e}"))?;
                        // Always query physical pixel dimensions via EnumDisplaySettingsW so
                        // DPI scaling (e.g. 125% turning 2560x1440 into 2048x1152) never downscales capture.
                        let mut dm = DEVMODEW {
                            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                            ..Default::default()
                        };
                        let (w, h) = if EnumDisplaySettingsW(
                            windows::core::PCWSTR(desc.DeviceName.as_ptr()),
                            ENUM_CURRENT_SETTINGS,
                            &mut dm,
                        )
                        .as_bool()
                            && dm.dmPelsWidth >= 2
                            && dm.dmPelsHeight >= 2
                        {
                            (dm.dmPelsWidth & !1, dm.dmPelsHeight & !1)
                        } else {
                            let rw = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left)
                                .max(2) as u32
                                & !1;
                            let rh = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top)
                                .max(2) as u32
                                & !1;
                            (rw, rh)
                        };
                        return Ok((adapter, desc.Monitor, w, h, vendor_id, luid_key));
                    }
                    global_idx += 1;
                    local_idx += 1;
                }
                adapter_idx += 1;
            }
            Err(format!("DXGI output_idx={output_idx} not found."))
        }
    }

    fn create_d3d11_device_for_adapter(
        adapter: &IDXGIAdapter1,
    ) -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let adapter_base: IDXGIAdapter = adapter
                .cast()
                .map_err(|e| format!("Cast IDXGIAdapter failed: {e}"))?;
            D3D11CreateDevice(
                &adapter_base,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| format!("D3D11CreateDevice failed: {e}"))?;

            let device =
                device.ok_or_else(|| "D3D11CreateDevice returned null device".to_string())?;
            let context =
                context.ok_or_else(|| "D3D11CreateDevice returned null context".to_string())?;

            if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }
            if let Ok(mt) = context.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }
            if let Ok(mt10) = device.cast::<ID3D10Multithread>() {
                let _ = mt10.SetMultithreadProtected(true);
            }
            Ok((device, context))
        }
    }

    fn create_capture_item_for_monitor(hmon: HMONITOR) -> Result<GraphicsCaptureItem, String> {
        unsafe {
            let interop =
                windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
                    .map_err(|e| format!("IGraphicsCaptureItemInterop unavailable: {e}"))?;
            interop
                .CreateForMonitor::<GraphicsCaptureItem>(hmon)
                .map_err(|e| format!("CreateForMonitor failed: {e}"))
        }
    }

    fn create_bgra_texture(
        device: &ID3D11Device,
        width: u32,
        height: u32,
    ) -> Result<ID3D11Texture2D, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        unsafe {
            let mut tex: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .map_err(|e| format!("CreateTexture2D(BGRA) failed: {e}"))?;
            tex.ok_or_else(|| "CreateTexture2D(BGRA) returned null".to_string())
        }
    }

    fn create_nv12_texture(
        device: &ID3D11Device,
        width: u32,
        height: u32,
    ) -> Result<ID3D11Texture2D, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        unsafe {
            let mut tex: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .map_err(|e| format!("CreateTexture2D(NV12) failed: {e}"))?;
            tex.ok_or_else(|| "CreateTexture2D(NV12) returned null".to_string())
        }
    }

    struct VideoColorConverter {
        video_context: ID3D11VideoContext,
        processor: ID3D11VideoProcessor,
        input_view: ID3D11VideoProcessorInputView,
        output_views: Vec<ID3D11VideoProcessorOutputView>,
        bt709_configured: bool,
    }

    impl VideoColorConverter {
        #[allow(clippy::too_many_arguments)]
        fn new(
            device: &ID3D11Device,
            context: &ID3D11DeviceContext,
            src_w: u32,
            src_h: u32,
            native_w: u32,
            native_h: u32,
            dst_w: u32,
            dst_h: u32,
            fps: u32,
            src_bgra: &ID3D11Texture2D,
            dst_nv12_ring: &[ID3D11Texture2D],
        ) -> Result<Self, String> {
            unsafe {
                let video_device: ID3D11VideoDevice = device
                    .cast()
                    .map_err(|e| format!("ID3D11VideoDevice unavailable: {e}"))?;
                let video_context: ID3D11VideoContext = context
                    .cast()
                    .map_err(|e| format!("ID3D11VideoContext unavailable: {e}"))?;

                let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: DXGI_RATIONAL {
                        Numerator: fps,
                        Denominator: 1,
                    },
                    InputWidth: src_w,
                    InputHeight: src_h,
                    OutputFrameRate: DXGI_RATIONAL {
                        Numerator: fps,
                        Denominator: 1,
                    },
                    OutputWidth: dst_w,
                    OutputHeight: dst_h,
                    Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
                };
                let enumerator: ID3D11VideoProcessorEnumerator = video_device
                    .CreateVideoProcessorEnumerator(&content_desc)
                    .map_err(|e| format!("CreateVideoProcessorEnumerator failed: {e}"))?;
                let processor: ID3D11VideoProcessor = video_device
                    .CreateVideoProcessor(&enumerator, 0)
                    .map_err(|e| format!("CreateVideoProcessor failed: {e}"))?;

                let (src_t, dst_t) = compute_video_processor_rects(
                    src_w,
                    src_h,
                    src_w,
                    src_h,
                    native_w,
                    native_h,
                    dst_w,
                    dst_h,
                );
                let src_rect = RECT {
                    left: src_t.0,
                    top: src_t.1,
                    right: src_t.2,
                    bottom: src_t.3,
                };
                let dst_rect = RECT {
                    left: dst_t.0,
                    top: dst_t.1,
                    right: dst_t.2,
                    bottom: dst_t.3,
                };
                let target_rect = RECT {
                    left: 0,
                    top: 0,
                    right: dst_w as i32,
                    bottom: dst_h as i32,
                };
                video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src_rect));
                video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst_rect));
                video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&target_rect));
                let bg = D3D11_VIDEO_COLOR {
                    Anonymous: D3D11_VIDEO_COLOR_0 {
                        RGBA: D3D11_VIDEO_COLOR_RGBA {
                            R: 0.0,
                            G: 0.0,
                            B: 0.0,
                            A: 1.0,
                        },
                    },
                };
                video_context.VideoProcessorSetOutputBackgroundColor(&processor, false, &bg);

                // Full RGB sRGB/709 -> TV-range BT.709 YCbCr conversion directly on GPU.
                let bt709_configured = if let Ok(vc1) = video_context.cast::<ID3D11VideoContext1>() {
                    vc1.VideoProcessorSetStreamColorSpace1(
                        &processor,
                        0,
                        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                    );
                    vc1.VideoProcessorSetOutputColorSpace1(
                        &processor,
                        DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                    );
                    true
                } else {
                    false
                };

                let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: 0,
                        },
                    },
                };
                let mut input_view: Option<ID3D11VideoProcessorInputView> = None;
                let src_res: ID3D11Texture2D = src_bgra.clone();
                video_device
                    .CreateVideoProcessorInputView(
                        &src_res,
                        &enumerator,
                        &in_desc,
                        Some(&mut input_view),
                    )
                    .map_err(|e| format!("CreateVideoProcessorInputView failed: {e}"))?;
                let input_view =
                    input_view.ok_or_else(|| "VideoProcessorInputView null".to_string())?;

                let mut output_views = Vec::with_capacity(dst_nv12_ring.len());
                for tex in dst_nv12_ring {
                    let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                        Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                            Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPOV {
                                MipSlice: 0,
                            },
                        },
                    };
                    let mut ov: Option<ID3D11VideoProcessorOutputView> = None;
                    video_device
                        .CreateVideoProcessorOutputView(
                            tex,
                            &enumerator,
                            &out_desc,
                            Some(&mut ov),
                        )
                        .map_err(|e| format!("CreateVideoProcessorOutputView failed: {e}"))?;
                    output_views
                        .push(ov.ok_or_else(|| "VideoProcessorOutputView null".to_string())?);
                }

                let conv = Self {
                    video_context,
                    processor,
                    input_view,
                    output_views,
                    bt709_configured,
                };
                // Clear all NV12 ring surfaces to TV-range BT.709 black via a safe Enable=true
                // blit from a temporarily cleared src_bgra (zero Enable=false driver quirks).
                let mut tmp_rtv: Option<ID3D11RenderTargetView> = None;
                let _ = device.CreateRenderTargetView(src_bgra, None, Some(&mut tmp_rtv));
                conv.clear_output_views(
                    context,
                    tmp_rtv.as_ref(),
                    &src_rect,
                    &dst_rect,
                    src_w,
                    src_h,
                    dst_w,
                    dst_h,
                );
                Ok(conv)
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn clear_output_views(
            &self,
            context: &ID3D11DeviceContext,
            src_rtv: Option<&ID3D11RenderTargetView>,
            restore_src_rect: &RECT,
            restore_dst_rect: &RECT,
            tex_w: u32,
            tex_h: u32,
            canvas_w: u32,
            canvas_h: u32,
        ) {
            let Some(rtv) = src_rtv else {
                return;
            };
            let full_src = RECT {
                left: 0,
                top: 0,
                right: tex_w as i32,
                bottom: tex_h as i32,
            };
            let full_dst = RECT {
                left: 0,
                top: 0,
                right: canvas_w as i32,
                bottom: canvas_h as i32,
            };
            unsafe {
                context.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0]);
                self.video_context
                    .VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&full_src));
                self.video_context
                    .VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&full_dst));
                self.video_context
                    .VideoProcessorSetOutputTargetRect(&self.processor, true, Some(&full_dst));
                for slot in 0..self.output_views.len() {
                    let _ = self.convert_to_slot(slot);
                }
                self.video_context.VideoProcessorSetStreamSourceRect(
                    &self.processor,
                    0,
                    true,
                    Some(restore_src_rect),
                );
                self.video_context.VideoProcessorSetStreamDestRect(
                    &self.processor,
                    0,
                    true,
                    Some(restore_dst_rect),
                );
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn update_rects(
            &self,
            context: &ID3D11DeviceContext,
            src_rtv: Option<&ID3D11RenderTargetView>,
            tex_w: u32,
            tex_h: u32,
            content_w: u32,
            content_h: u32,
            native_w: u32,
            native_h: u32,
            canvas_w: u32,
            canvas_h: u32,
        ) {
            let (src_t, dst_t) = compute_video_processor_rects(
                tex_w,
                tex_h,
                content_w,
                content_h,
                native_w,
                native_h,
                canvas_w,
                canvas_h,
            );
            let src_rect = RECT {
                left: src_t.0,
                top: src_t.1,
                right: src_t.2,
                bottom: src_t.3,
            };
            let dst_rect = RECT {
                left: dst_t.0,
                top: dst_t.1,
                right: dst_t.2,
                bottom: dst_t.3,
            };
            let target_rect = RECT {
                left: 0,
                top: 0,
                right: canvas_w as i32,
                bottom: canvas_h as i32,
            };
            unsafe {
                self.video_context
                    .VideoProcessorSetOutputTargetRect(&self.processor, true, Some(&target_rect));
            }
            self.clear_output_views(
                context,
                src_rtv,
                &src_rect,
                &dst_rect,
                tex_w,
                tex_h,
                canvas_w,
                canvas_h,
            );
        }

        fn convert_to_slot(&self, slot: usize) -> Result<(), String> {
            unsafe {
                let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                    Enable: true.into(),
                    pInputSurface: core::mem::ManuallyDrop::new(Some(self.input_view.clone())),
                    ..Default::default()
                };
                let streams = [stream];
                let res = self.video_context.VideoProcessorBlt(
                    &self.processor,
                    &self.output_views[slot],
                    0,
                    &streams,
                );
                let _ = core::mem::ManuallyDrop::into_inner(
                    std::ptr::read(&streams[0].pInputSurface),
                );
                res.map_err(|e| format!("VideoProcessorBlt failed: {e}"))
            }
        }
    }

    const OVERLAY_HLSL: &str = r#"
cbuffer OverlayCB : register(b0) {
    float4 rect_ndc;
    float4 params;
};
struct VSOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};
VSOut vs_main(uint vid : SV_VertexID) {
    VSOut o;
    float2 corner = float2((vid & 1) ? 1.0 : 0.0, (vid & 2) ? 1.0 : 0.0);
    o.pos = float4(
        lerp(rect_ndc.x, rect_ndc.z, corner.x),
        lerp(rect_ndc.y, rect_ndc.w, corner.y),
        0.0,
        1.0
    );
    o.uv = corner;
    return o;
}
Texture2D overlay_tex : register(t0);
SamplerState overlay_samp : register(s0);
float4 ps_main(VSOut i) : SV_Target {
    return overlay_tex.Sample(overlay_samp, i.uv) * params.x;
}
"#;

    #[repr(C)]
    struct OverlayConstants {
        rect_ndc: [f32; 4], // (x0, y_top, x1, y_bottom) in NDC
        params: [f32; 4],   // (opacity, 0, 0, 0)
    }

    fn compile_hlsl(entry: &[u8], target: &[u8]) -> Result<Vec<u8>, String> {
        use std::ffi::c_void;
        type D3DCompileFn = unsafe extern "system" fn(
            *const c_void,
            usize,
            *const u8,
            *const c_void,
            *const c_void,
            *const u8,
            *const u8,
            u32,
            u32,
            *mut *mut c_void,
            *mut *mut c_void,
        ) -> i32;

        static D3D_COMPILE: OnceLock<Option<D3DCompileFn>> = OnceLock::new();
        let compile_fn = D3D_COMPILE
            .get_or_init(|| unsafe {
                let name: Vec<u16> = "d3dcompiler_47.dll\0".encode_utf16().collect();
                let hmod = LoadLibraryExW(
                    windows::core::PCWSTR(name.as_ptr()),
                    None,
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
                .ok()?;
                let proc = GetProcAddress(hmod, windows::core::s!("D3DCompile"))?;
                Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, D3DCompileFn>(proc))
            })
            .ok_or_else(|| "d3dcompiler_47.dll unavailable".to_string())?;

        unsafe {
            let mut blob_ptr: *mut c_void = core::ptr::null_mut();
            let mut err_ptr: *mut c_void = core::ptr::null_mut();
            let hr = compile_fn(
                OVERLAY_HLSL.as_ptr().cast(),
                OVERLAY_HLSL.len(),
                c"clipper_overlay.hlsl".as_ptr().cast(),
                core::ptr::null(),
                core::ptr::null(),
                entry.as_ptr(),
                target.as_ptr(),
                1 << 15, // D3DCOMPILE_OPTIMIZATION_LEVEL3
                0,
                &mut blob_ptr,
                &mut err_ptr,
            );
            if !err_ptr.is_null() {
                let err_blob = ID3DBlob::from_raw(err_ptr);
                if hr < 0 {
                    let msg = std::slice::from_raw_parts(
                        err_blob.GetBufferPointer().cast::<u8>(),
                        err_blob.GetBufferSize(),
                    );
                    return Err(format!("HLSL compile error: {}", String::from_utf8_lossy(msg)));
                }
            }
            if hr < 0 || blob_ptr.is_null() {
                return Err(format!("D3DCompile failed hr=0x{hr:08X}"));
            }
            let blob = ID3DBlob::from_raw(blob_ptr);
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            Ok(bytes.to_vec())
        }
    }

    struct D3D11OverlayCompositor {
        vs: ID3D11VertexShader,
        ps: ID3D11PixelShader,
        blend: ID3D11BlendState,
        sampler: ID3D11SamplerState,
        raster: ID3D11RasterizerState,
        cb: ID3D11Buffer,
        tex: Option<ID3D11Texture2D>,
        srv: Option<ID3D11ShaderResourceView>,
        tex_w: u32,
        tex_h: u32,
        uploaded_version: u64,
    }

    impl D3D11OverlayCompositor {
        #[allow(clippy::too_many_arguments)]
        fn new(device: &ID3D11Device) -> Result<Self, String> {
            unsafe {
                let vs_bc = compile_hlsl(b"vs_main\0", b"vs_5_0\0")?;
                let ps_bc = compile_hlsl(b"ps_main\0", b"ps_5_0\0")?;
                let mut vs: Option<ID3D11VertexShader> = None;
                device
                    .CreateVertexShader(&vs_bc, None, Some(&mut vs))
                    .map_err(|e| format!("CreateVertexShader failed: {e}"))?;
                let mut ps: Option<ID3D11PixelShader> = None;
                device
                    .CreatePixelShader(&ps_bc, None, Some(&mut ps))
                    .map_err(|e| format!("CreatePixelShader failed: {e}"))?;

                let mut blend_desc = D3D11_BLEND_DESC::default();
                blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: true.into(),
                    SrcBlend: D3D11_BLEND_ONE,
                    DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ONE,
                    DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                };
                let mut blend: Option<ID3D11BlendState> = None;
                device
                    .CreateBlendState(&blend_desc, Some(&mut blend))
                    .map_err(|e| format!("CreateBlendState failed: {e}"))?;

                let samp_desc = D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_ALWAYS,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                };
                let mut sampler: Option<ID3D11SamplerState> = None;
                device
                    .CreateSamplerState(&samp_desc, Some(&mut sampler))
                    .map_err(|e| format!("CreateSamplerState failed: {e}"))?;

                let rast_desc = D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                };
                let mut raster: Option<ID3D11RasterizerState> = None;
                device
                    .CreateRasterizerState(&rast_desc, Some(&mut raster))
                    .map_err(|e| format!("CreateRasterizerState failed: {e}"))?;

                let cb_desc = D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<OverlayConstants>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                };
                let mut cb: Option<ID3D11Buffer> = None;
                device
                    .CreateBuffer(&cb_desc, None, Some(&mut cb))
                    .map_err(|e| format!("CreateBuffer(overlay CB) failed: {e}"))?;

                Ok(Self {
                    vs: vs.ok_or_else(|| "Overlay VS null".to_string())?,
                    ps: ps.ok_or_else(|| "Overlay PS null".to_string())?,
                    blend: blend.ok_or_else(|| "Overlay blend null".to_string())?,
                    sampler: sampler.ok_or_else(|| "Overlay sampler null".to_string())?,
                    raster: raster.ok_or_else(|| "Overlay raster null".to_string())?,
                    cb: cb.ok_or_else(|| "Overlay CB null".to_string())?,
                    tex: None,
                    srv: None,
                    tex_w: 0,
                    tex_h: 0,
                    uploaded_version: 0,
                })
            }
        }

        fn composite(
            &mut self,
            device: &ID3D11Device,
            context: &ID3D11DeviceContext,
            src_rtv: &ID3D11RenderTargetView,
            src_w: u32,
            src_h: u32,
            source: &crate::input_overlay::InputOverlayFrameSource,
        ) {
            let ver = source.frame_version();
            if ver == 0 {
                return;
            }
            if ver != self.uploaded_version || self.srv.is_none() {
                if let Some(frame) = source.clone_frame() {
                    if frame.width > 0 && frame.height > 0 && frame.bgra.len() == (frame.width * frame.height * 4) as usize {
                        unsafe {
                            if self.tex_w != frame.width || self.tex_h != frame.height || self.tex.is_none() {
                                let desc = D3D11_TEXTURE2D_DESC {
                                    Width: frame.width,
                                    Height: frame.height,
                                    MipLevels: 1,
                                    ArraySize: 1,
                                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                                    Usage: D3D11_USAGE_DEFAULT,
                                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                                    ..Default::default()
                                };
                                let mut tex: Option<ID3D11Texture2D> = None;
                                if device.CreateTexture2D(&desc, None, Some(&mut tex)).is_ok() {
                                    if let Some(t) = tex {
                                        let mut srv: Option<ID3D11ShaderResourceView> = None;
                                        if device.CreateShaderResourceView(&t, None, Some(&mut srv)).is_ok() {
                                            self.tex = Some(t);
                                            self.srv = srv;
                                            self.tex_w = frame.width;
                                            self.tex_h = frame.height;
                                        }
                                    }
                                }
                            }
                            if let Some(ref tex) = self.tex {
                                context.UpdateSubresource(
                                    tex,
                                    0,
                                    None,
                                    frame.bgra.as_ptr().cast(),
                                    frame.width * 4,
                                    0,
                                );
                                self.uploaded_version = frame.version;
                            }
                        }
                    }
                }
            }

            let Some(ref srv) = self.srv else {
                return;
            };
            let cfg = source.config_snapshot();
            let (x, y, w, h, opacity) = crate::input_overlay::compute_frame_overlay_rect(
                src_w,
                src_h,
                cfg.position,
                cfg.scale_pct,
                cfg.opacity_pct,
            );
            let fw = src_w.max(1) as f32;
            let fh = src_h.max(1) as f32;
            let ndc_x0 = (x as f32 / fw) * 2.0 - 1.0;
            let ndc_x1 = ((x + w) as f32 / fw) * 2.0 - 1.0;
            let ndc_y_top = 1.0 - (y as f32 / fh) * 2.0;
            let ndc_y_bot = 1.0 - ((y + h) as f32 / fh) * 2.0;

            let constants = OverlayConstants {
                rect_ndc: [ndc_x0, ndc_y_top, ndc_x1, ndc_y_bot],
                params: [opacity, 0.0, 0.0, 0.0],
            };

            unsafe {
                context.UpdateSubresource(
                    &self.cb,
                    0,
                    None,
                    (&constants as *const OverlayConstants).cast(),
                    0,
                    0,
                );
                let vp = D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: fw,
                    Height: fh,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                context.RSSetViewports(Some(&[vp]));
                context.RSSetState(&self.raster);
                context.OMSetRenderTargets(Some(&[Some(src_rtv.clone())]), None);
                context.OMSetBlendState(&self.blend, None, 0xFFFF_FFFF);
                context.IASetInputLayout(None);
                context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
                context.VSSetShader(&self.vs, None);
                context.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
                context.PSSetShader(&self.ps, None);
                context.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
                context.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
                context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
                context.Draw(4, 0);
                // Unbind RTV immediately so VideoProcessorBlt never hits an RTV/SRV hazard.
                context.OMSetRenderTargets(None, None);
                context.PSSetShaderResources(0, Some(&[None]));
            }
        }
    }

    fn try_set_codec_u32(codec: &ICodecAPI, guid: &GUID, value: u32) -> bool {
        unsafe {
            let var = VARIANT::from(value);
            codec.SetValue(guid, &var).is_ok()
        }
    }

    fn set_codec_bool(codec: &ICodecAPI, guid: &GUID, value: bool) {
        unsafe {
            let var = VARIANT::from(value);
            let _ = codec.SetValue(guid, &var);
        }
    }

    pub fn has_hardware_mft_encoder(codec: VideoCodec) -> bool {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let should_uninit = crate::audio::should_uninitialize_com(hr.0);
        struct LocalComGuard(bool);
        impl Drop for LocalComGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe { CoUninitialize() };
                }
            }
        }
        let _com = LocalComGuard(should_uninit);
        if ensure_mf_startup().is_err() {
            return false;
        }
        let subtype = match codec {
            VideoCodec::H264 => MFVideoFormat_H264,
            VideoCodec::Hevc => MFVideoFormat_HEVC,
            VideoCodec::Av1 => MFVideoFormat_AV1,
        };
        let out_info = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: subtype,
        };
        unsafe {
            let mut activate_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count: u32 = 0;
            let ok = MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                None,
                Some(&out_info),
                &mut activate_ptr,
                &mut count,
            )
            .is_ok();
            if !activate_ptr.is_null() {
                let slice = std::slice::from_raw_parts_mut(activate_ptr, count as usize);
                for slot in slice.iter_mut() {
                    let _ = slot.take();
                }
                CoTaskMemFree(Some(activate_ptr.cast()));
            }
            ok && count > 0
        }
    }

    struct HardwareH264Encoder {
        codec: VideoCodec,
        mft: IMFTransform,
        event_gen: Option<IMFMediaEventGenerator>,
        codec_api: Option<ICodecAPI>,
        provides_samples: bool,
        _dxgi_manager: IMFDXGIDeviceManager,
        friendly_name: String,
        rate_control_label: String,
    }

    impl HardwareH264Encoder {
        #[allow(clippy::too_many_arguments)]
        fn new(
            d3d_device: &ID3D11Device,
            vendor_id: u32,
            width: u32,
            height: u32,
            fps: u32,
            segment_duration_secs: u32,
            profile: QualityProfile,
            codec: VideoCodec,
        ) -> Result<Self, String> {
            let subtype = match codec {
                VideoCodec::Hevc => MFVideoFormat_HEVC,
                VideoCodec::H264 => MFVideoFormat_H264,
                VideoCodec::Av1 => {
                    return Err("AV1 is not supported in MPEG-TS ring buffer capture.".to_string());
                }
            };
            unsafe {
                let mut reset_token: u32 = 0;
                let mut dxgi_manager: Option<IMFDXGIDeviceManager> = None;
                MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_manager)
                    .map_err(|e| format!("MFCreateDXGIDeviceManager failed: {e}"))?;
                let dxgi_manager =
                    dxgi_manager.ok_or_else(|| "IMFDXGIDeviceManager null".to_string())?;
                dxgi_manager
                    .ResetDevice(d3d_device, reset_token)
                    .map_err(|e| format!("IMFDXGIDeviceManager::ResetDevice failed: {e}"))?;

                let out_info = MFT_REGISTER_TYPE_INFO {
                    guidMajorType: MFMediaType_Video,
                    guidSubtype: subtype,
                };
                let mut activate_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
                let mut count: u32 = 0;
                MFTEnumEx(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                    None,
                    Some(&out_info),
                    &mut activate_ptr,
                    &mut count,
                )
                .map_err(|e| format!("MFTEnumEx failed: {e}"))?;

                if count == 0 || activate_ptr.is_null() {
                    if !activate_ptr.is_null() {
                        CoTaskMemFree(Some(activate_ptr.cast()));
                    }
                    return Err("No hardware H.264 Media Foundation encoder found.".to_string());
                }

                let slice = std::slice::from_raw_parts_mut(activate_ptr, count as usize);
                let preferred_vendor = match vendor_id {
                    0x10DE => Some("nvidia"),
                    0x1002 => Some("amd"),
                    0x8086 => Some("intel"),
                    _ => None,
                };
                let mut candidates: Vec<(IMFActivate, String)> = Vec::new();
                for (i, slot) in slice.iter_mut().enumerate() {
                    let Some(activate) = slot.take() else {
                        continue;
                    };
                    let mut name_buf = [0u16; 128];
                    let mut name_len: u32 = 0;
                    let friendly_name = if activate
                        .GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name_buf, Some(&mut name_len))
                        .is_ok()
                    {
                        String::from_utf16_lossy(&name_buf[..name_len as usize])
                    } else {
                        format!("HW H.264 MFT #{i}")
                    };
                    candidates.push((activate, friendly_name));
                }
                CoTaskMemFree(Some(activate_ptr.cast()));

                // Sort vendor-matching MFTs first (critical on dual-GPU Ryzen iGPU + RTX systems).
                if let Some(tag) = preferred_vendor {
                    candidates.sort_by_key(|(_, name)| !name.to_ascii_lowercase().contains(tag));
                }

                let mut chosen: Option<(IMFTransform, String, bool)> = None;
                let mut last_err = String::from("No D3D11-aware hardware H.264 MFT found.");
                for (activate, friendly_name) in candidates {
                    let mft: IMFTransform = match activate.ActivateObject() {
                        Ok(m) => m,
                        Err(e) => {
                            last_err = format!("{friendly_name}: ActivateObject failed: {e}");
                            continue;
                        }
                    };

                    let mut is_async = false;
                    let mut d3d11_aware = 0u32;
                    if let Ok(attrs) = mft.GetAttributes() {
                        if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                            is_async = true;
                            let _ = attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
                        }
                        d3d11_aware = attrs.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0);
                    }

                    if d3d11_aware == 0 {
                        last_err = format!("{friendly_name}: not D3D11-aware");
                        continue;
                    }

                    match mft.ProcessMessage(
                        MFT_MESSAGE_SET_D3D_MANAGER,
                        dxgi_manager.as_raw() as usize,
                    ) {
                        Ok(()) => {
                            chosen = Some((mft, friendly_name, is_async));
                            break;
                        }
                        Err(e) => {
                            last_err = format!(
                                "{friendly_name} (async={is_async}): SET_D3D_MANAGER failed: {e}"
                            );
                        }
                    }
                }

                let (mft, friendly_name, is_async) = chosen.ok_or(last_err)?;
                let (avg_bps, max_bps, buf_bytes) =
                    compute_mf_bitrates_bps((width, height), fps, profile);
                let quality_val: u32 = match profile {
                    QualityProfile::Balanced => 68,
                    QualityProfile::High => 78,
                    QualityProfile::Ultra => 86,
                };

                let codec_api = mft.cast::<ICodecAPI>().ok();
                let mut rate_control_label = format!(
                    "PeakConstrainedVBR(avg={}k,max={}k)",
                    avg_bps / 1000,
                    max_bps / 1000
                );
                if let Some(ref codec) = codec_api {
                    let q_ok = try_set_codec_u32(
                        codec,
                        &CODECAPI_AVEncCommonRateControlMode,
                        eAVEncCommonRateControlMode_Quality.0 as u32,
                    ) && try_set_codec_u32(codec, &CODECAPI_AVEncCommonQuality, quality_val);
                    if q_ok {
                        let _ = try_set_codec_u32(codec, &CODECAPI_AVEncCommonMaxBitRate, max_bps);
                        let _ = try_set_codec_u32(codec, &CODECAPI_AVEncCommonBufferSize, buf_bytes);
                        rate_control_label =
                            format!("Quality(q={quality_val},cap={}k)", max_bps / 1000);
                    } else {
                        let _ = try_set_codec_u32(
                            codec,
                            &CODECAPI_AVEncCommonRateControlMode,
                            eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32,
                        );
                        let _ = try_set_codec_u32(codec, &CODECAPI_AVEncCommonMeanBitRate, avg_bps);
                        let _ = try_set_codec_u32(codec, &CODECAPI_AVEncCommonMaxBitRate, max_bps);
                        let _ = try_set_codec_u32(codec, &CODECAPI_AVEncCommonBufferSize, buf_bytes);
                    }
                    let _ = try_set_codec_u32(codec, &CODECAPI_AVEncCommonQualityVsSpeed, 50);
                    let _ = try_set_codec_u32(
                        codec,
                        &CODECAPI_AVEncMPVGOPSize,
                        fps.max(1) * segment_duration_secs.max(1),
                    );
                    let _ = try_set_codec_u32(codec, &CODECAPI_AVEncMPVDefaultBPictureCount, 0);
                    set_codec_bool(codec, &CODECAPI_AVLowLatencyMode, true);
                    set_codec_bool(codec, &CODECAPI_AVEncCommonLowLatency, true);
                }

                let out_type: IMFMediaType = MFCreateMediaType()
                    .map_err(|e| format!("MFCreateMediaType(out) failed: {e}"))?;
                out_type
                    .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetGUID(&MF_MT_SUBTYPE, &subtype)
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetUINT32(&MF_MT_AVG_BITRATE, avg_bps)
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1))
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                    .map_err(|e| e.to_string())?;
                if codec == VideoCodec::Hevc {
                    out_type
                        .SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH265VProfile_Main_420_8.0 as u32)
                        .map_err(|e| e.to_string())?;
                    let _ = out_type.SetUINT32(&MF_MT_MPEG2_LEVEL, eAVEncH265VLevel5_2.0 as u32);
                } else {
                    out_type
                        .SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                        .map_err(|e| e.to_string())?;
                    let _ = out_type.SetUINT32(&MF_MT_MPEG2_LEVEL, eAVEncH264VLevel5_2.0 as u32);
                }
                let video_area = MFVideoArea {
                    OffsetX: MFOffset { fract: 0, value: 0 },
                    OffsetY: MFOffset { fract: 0, value: 0 },
                    Area: SIZE {
                        cx: width as i32,
                        cy: height as i32,
                    },
                };
                let area_bytes = std::slice::from_raw_parts(
                    (&video_area as *const MFVideoArea).cast::<u8>(),
                    std::mem::size_of::<MFVideoArea>(),
                );
                let _ = out_type.SetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, area_bytes);
                let _ = out_type.SetBlob(&MF_MT_GEOMETRIC_APERTURE, area_bytes);
                mft.SetOutputType(0, &out_type, 0)
                    .map_err(|e| format!("MFT::SetOutputType failed: {e}"))?;

                let in_type: IMFMediaType = MFCreateMediaType()
                    .map_err(|e| format!("MFCreateMediaType(in) failed: {e}"))?;
                in_type
                    .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                    .map_err(|e| e.to_string())?;
                in_type
                    .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                    .map_err(|e| e.to_string())?;
                in_type
                    .SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))
                    .map_err(|e| e.to_string())?;
                in_type
                    .SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1))
                    .map_err(|e| e.to_string())?;
                in_type
                    .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                    .map_err(|e| e.to_string())?;
                let _ = in_type.SetUINT32(&MF_MT_DEFAULT_STRIDE, width);
                let _ = in_type.SetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, area_bytes);
                let _ = in_type.SetBlob(&MF_MT_GEOMETRIC_APERTURE, area_bytes);
                let _ = in_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
                let _ = in_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
                let _ = in_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
                let _ = in_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
                mft.SetInputType(0, &in_type, 0)
                    .map_err(|e| format!("MFT::SetInputType failed: {e}"))?;

                let out_stream_info = mft
                    .GetOutputStreamInfo(0)
                    .map_err(|e| format!("GetOutputStreamInfo failed: {e}"))?;
                let provides_samples =
                    (out_stream_info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0;

                mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                    .map_err(|e| format!("MFT_MESSAGE_NOTIFY_BEGIN_STREAMING failed: {e}"))?;
                mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                    .map_err(|e| format!("MFT_MESSAGE_NOTIFY_START_OF_STREAM failed: {e}"))?;

                let event_gen = if is_async {
                    mft.cast::<IMFMediaEventGenerator>().ok()
                } else {
                    None
                };

                Ok(Self {
                    codec,
                    mft,
                    event_gen,
                    codec_api,
                    provides_samples,
                    _dxgi_manager: dxgi_manager,
                    friendly_name,
                    rate_control_label,
                })
            }
        }

        fn force_keyframe(&self) {
            if let Some(ref codec) = self.codec_api {
                let _ = try_set_codec_u32(codec, &CODECAPI_AVEncVideoForceKeyFrame, 1);
            }
        }

        fn submit_texture(
            &self,
            tex: &ID3D11Texture2D,
            sample_time_100ns: i64,
            duration_100ns: i64,
        ) -> Result<SubmitOutcome, String> {
            unsafe {
                let dxgi_res: IDXGIResource = tex.cast().map_err(|e| e.to_string())?;
                let buffer =
                    MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &dxgi_res, 0, false)
                        .map_err(|e| format!("MFCreateDXGISurfaceBuffer failed: {e}"))?;
                let sample = MFCreateSample().map_err(|e| format!("MFCreateSample failed: {e}"))?;
                sample.AddBuffer(&buffer).map_err(|e| e.to_string())?;
                sample
                    .SetSampleTime(sample_time_100ns)
                    .map_err(|e| e.to_string())?;
                sample
                    .SetSampleDuration(duration_100ns)
                    .map_err(|e| e.to_string())?;
                match self.mft.ProcessInput(0, &sample, 0) {
                    Ok(()) => Ok(SubmitOutcome::Accepted),
                    Err(e) if e.code() == MF_E_NOTACCEPTING => Ok(SubmitOutcome::NotAccepting),
                    Err(e) => Err(format!("MFT::ProcessInput failed: {e}")),
                }
            }
        }

        fn drain_output_packet(
            &self,
            pts_fifo: &mut VecDeque<i64>,
            last_out_100ns: &mut i64,
        ) -> Result<Option<EncodedPacket>, String> {
            unsafe {
                let mut out_buf = MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: core::mem::ManuallyDrop::new(None),
                    dwStatus: 0,
                    pEvents: core::mem::ManuallyDrop::new(None),
                };
                if !self.provides_samples {
                    let s = MFCreateSample().map_err(|e| e.to_string())?;
                    out_buf.pSample = core::mem::ManuallyDrop::new(Some(s));
                }
                let mut status: u32 = 0;
                let res =
                    self.mft
                        .ProcessOutput(0, std::slice::from_mut(&mut out_buf), &mut status);
                let sample_opt = core::mem::ManuallyDrop::take(&mut out_buf.pSample);
                let _events_opt = core::mem::ManuallyDrop::take(&mut out_buf.pEvents);
                match res {
                    Ok(()) => {
                        let Some(sample) = sample_opt else {
                            return Ok(None);
                        };
                        let sample_ts = sample.GetSampleTime().ok();
                        let fifo_ts = pts_fifo.pop_front();
                        let rel_100ns = match (sample_ts, fifo_ts) {
                            (Some(st), Some(ft)) if (st - ft).abs() <= 5_000_000 => st,
                            (_, Some(ft)) => ft,
                            (Some(st), None) => st,
                            (None, None) => *last_out_100ns,
                        };
                        *last_out_100ns = rel_100ns;

                        let media_buf = sample
                            .ConvertToContiguousBuffer()
                            .map_err(|e| format!("ConvertToContiguousBuffer failed: {e}"))?;
                        let mut ptr_data: *mut u8 = std::ptr::null_mut();
                        let mut cur_len: u32 = 0;
                        media_buf
                            .Lock(&mut ptr_data, None, Some(&mut cur_len))
                            .map_err(|e| format!("MediaBuffer::Lock failed: {e}"))?;
                        let bytes =
                            std::slice::from_raw_parts(ptr_data, cur_len as usize).to_vec();
                        let _ = media_buf.Unlock();
                        if bytes.is_empty() {
                            return Ok(None);
                        }
                        let is_keyframe =
                            MpegTsVideoMuxer::is_annex_b_idr_for_codec(self.codec, &bytes);
                        Ok(Some(EncodedPacket {
                            bytes,
                            rel_100ns,
                            is_keyframe,
                        }))
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
                    Err(e) => Err(format!("MFT::ProcessOutput failed: {e}")),
                }
            }
        }
    }

    pub fn start_native_capture_bridge_impl(
        config: NativeCaptureConfig,
        stop_flag: Arc<AtomicBool>,
        session_t0_100ns: Arc<AtomicI64>,
        test_stall: Option<(u64, u64)>,
    ) -> Result<NativeVideoBridge, String> {
        ensure_mf_startup()?;
        let (_, _, init_src_w, init_src_h, _, _) = find_adapter_and_monitor(config.output_idx)?;
        let init_dev_name_outer = find_monitor_device_name(config.output_idx);
        let (init_native_w, init_native_h) = init_dev_name_outer
            .as_ref()
            .and_then(crate::monitor::query_registry_native_size)
            .unwrap_or((init_src_w, init_src_h));
        let (canvas_w, canvas_h) = match config.canvas_override {
            Some((cw, ch)) if cw >= 2 && ch >= 2 => (cw & !1, ch & !1),
            _ => (init_native_w, init_native_h),
        };
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("Failed to bind native video TCP socket: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed to read video TCP port: {e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("Failed to set video socket nonblocking: {e}"))?;

        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<String, String>>(1);
        let thread_stop = Arc::clone(&stop_flag);
        let force_idr_flag = Arc::new(AtomicBool::new(false));
        let force_idr_for_thread = Arc::clone(&force_idr_flag);
        let pending_switch = Arc::new(Mutex::new(None::<u32>));
        let pending_switch_for_thread = Arc::clone(&pending_switch);
        let active_output_idx = Arc::new(std::sync::atomic::AtomicU32::new(config.output_idx));
        let active_output_for_thread = Arc::clone(&active_output_idx);
        let monitor_switches = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let switches_for_thread = Arc::clone(&monitor_switches);
        let wake_signal = Arc::new((Mutex::new(()), Condvar::new()));
        let wake_for_thread = Arc::clone(&wake_signal);
        let error_slot = Arc::new(Mutex::new(None));
        let err_clone = Arc::clone(&error_slot);
        let fps = config.fps.clamp(15, 120);

        let handle = thread::Builder::new()
            .name("clipper-native-wgc".to_string())
            .spawn(move || {
                let _com = ComThreadGuard::init();
                let _timer = HighResTimerGuard::acquire();
                boost_realtime_capture_thread();

                struct ActiveGpuSource {
                    device: ID3D11Device,
                    context: ID3D11DeviceContext,
                    winrt_device: Option<windows::core::AgileReference<IDirect3DDevice>>,
                    nv12_ring: Vec<ID3D11Texture2D>,
                    canvas_w: u32,
                    canvas_h: u32,
                    fps: u32,
                    src_bgra: ID3D11Texture2D,
                    raw_bgra: Option<ID3D11Texture2D>,
                    src_rtv: Option<ID3D11RenderTargetView>,
                    overlay_comp: Option<D3D11OverlayCompositor>,
                    overlay_init_failed: bool,
                    converter: VideoColorConverter,
                    src_w: u32,
                    src_h: u32,
                    native_w: u32,
                    native_h: u32,
                    content_w: u32,
                    content_h: u32,
                    device_name: Option<[u16; 32]>,
                    last_mode_poll: Instant,
                    cached_mode_dims: Option<(u32, u32)>,
                    output_idx: u32,
                    generation: u64,
                }
                let overlay_source_cfg = config.overlay_source.clone();
                let privacy_masked_cfg = config.privacy_masked.clone();
                let privacy_mask_state_cfg = config.privacy_mask_state.clone();

                let attach_monitor_source = |device: &ID3D11Device,
                                             winrt_device: &IDirect3DDevice,
                                             hmon: HMONITOR,
                                             src_w: u32,
                                             src_h: u32,
                                             mailbox: &Arc<(Mutex<MailboxState>, Condvar)>,
                                             gpu_state: &Arc<Mutex<ActiveGpuSource>>,
                                             gen_atomic: &Arc<std::sync::atomic::AtomicU64>,
                                             new_gen: u64|
                 -> Result<(Direct3D11CaptureFramePool, GraphicsCaptureSession, i64), String> {
                    let item = create_capture_item_for_monitor(hmon)?;
                    let size = SizeInt32 {
                        Width: src_w as i32,
                        Height: src_h as i32,
                    };
                    let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                        winrt_device,
                        DirectXPixelFormat::B8G8R8A8UIntNormalized,
                        3,
                        size,
                    )
                    .map_err(|e| format!("CreateFreeThreaded failed: {e}"))?;

                    let session: GraphicsCaptureSession = frame_pool
                        .CreateCaptureSession(&item)
                        .map_err(|e| format!("CreateCaptureSession failed: {e}"))?;
                    let _ = session.SetIsCursorCaptureEnabled(config.draw_mouse);
                    let _ = session.SetIsBorderRequired(false);

                    let mb_cb = Arc::clone(mailbox);
                    let gpu_cb = Arc::clone(gpu_state);
                    let gen_cb = Arc::clone(gen_atomic);
                    let wake_cb = Arc::clone(&wake_for_thread);
                    let ov_cb = overlay_source_cfg.clone();
                    let pm_cb = privacy_masked_cfg.clone();
                    let pms_cb = privacy_mask_state_cfg.clone();

                    let token = frame_pool
                        .FrameArrived(&TypedEventHandler::<
                            Direct3D11CaptureFramePool,
                            windows::core::IInspectable,
                        >::new(move |pool_opt, _| {
                            if gen_cb.load(Ordering::Acquire) != new_gen {
                                return Ok(());
                            }
                            let Some(pool) = pool_opt.as_ref() else {
                                return Ok(());
                            };

                            // Drain ALL queued frames non-blockingly and keep only the freshest.
                            let mut newest: Option<Direct3D11CaptureFrame> = None;
                            let mut drained_stale: u64 = 0;
                            while let Ok(frame) = pool.TryGetNextFrame() {
                                if let Some(prev) = newest.replace(frame) {
                                    let _ = prev.Close();
                                    drained_stale += 1;
                                }
                            }
                            let Some(frame) = newest else {
                                return Ok(());
                            };

                            let frame_ts_100ns = frame
                                .SystemRelativeTime()
                                .map(|t| t.Duration)
                                .unwrap_or_else(|_| qpc_now_100ns());
                            let frame_content_dims = frame
                                .ContentSize()
                                .ok()
                                .filter(|cs| cs.Width >= 64 && cs.Height >= 64)
                                .map(|cs| ((cs.Width as u32) & !1, (cs.Height as u32) & !1));

                            if let Ok(surface) = frame.Surface() {
                                if let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>() {
                                    if let Ok(tex) =
                                        unsafe { access.GetInterface::<ID3D11Texture2D>() }
                                    {
                                        let mut td = D3D11_TEXTURE2D_DESC::default();
                                        unsafe { tex.GetDesc(&mut td) };

                                        let mut mode_switched = false;
                                        let converted = if let Ok(mut guard) = gpu_cb.lock() {
                                            if guard.generation != new_gen || td.Width < 2 || td.Height < 2 {
                                                None
                                            } else {
                                                // Periodically poll EnumDisplaySettingsW(ENUM_CURRENT_SETTINGS)
                                                // because Exclusive Fullscreen (e.g. CS2 1280x1024 on 1920x1080 / 2560x1440)
                                                // often keeps both WGC texture Desc and ContentSize stuck at desktop size.
                                                if guard.last_mode_poll.elapsed() >= Duration::from_millis(100) {
                                                    guard.last_mode_poll = Instant::now();
                                                    if let Some(ref dev_name) = guard.device_name {
                                                        guard.cached_mode_dims = query_display_mode_size(dev_name);
                                                    }
                                                }

                                                // Mid-session texture pool resolution change: recreate staging textures,
                                                // VideoProcessor, and WGC frame pool cleanly.
                                                let mut size_ok = true;
                                                if td.Width != guard.src_w || td.Height != guard.src_h {
                                                    let new_w = td.Width & !1;
                                                    let new_h = td.Height & !1;
                                                    let rebuilt = create_bgra_texture(&guard.device, new_w, new_h)
                                                        .and_then(|new_bgra| {
                                                            let new_conv = VideoColorConverter::new(
                                                                &guard.device,
                                                                &guard.context,
                                                                new_w,
                                                                new_h,
                                                                guard.native_w,
                                                                guard.native_h,
                                                                guard.canvas_w,
                                                                guard.canvas_h,
                                                                guard.fps,
                                                                &new_bgra,
                                                                &guard.nv12_ring,
                                                            )?;
                                                            let mut new_rtv: Option<ID3D11RenderTargetView> = None;
                                                            let _ = unsafe {
                                                                guard.device.CreateRenderTargetView(
                                                                    &new_bgra,
                                                                    None,
                                                                    Some(&mut new_rtv),
                                                                )
                                                            };
                                                            Ok((new_bgra, new_conv, new_rtv))
                                                        });
                                                    match rebuilt {
                                                        Ok((new_bgra, new_conv, new_rtv)) => {
                                                            guard.src_bgra = new_bgra;
                                                            guard.raw_bgra = None;
                                                            guard.src_rtv = new_rtv;
                                                            guard.converter = new_conv;
                                                            guard.src_w = new_w;
                                                            guard.src_h = new_h;
                                                            guard.content_w = new_w;
                                                            guard.content_h = new_h;
                                                            mode_switched = true;
                                                            if let Some(winrt_dev) = guard
                                                                .winrt_device
                                                                .as_ref()
                                                                .and_then(|r| r.resolve().ok())
                                                            {
                                                                let _ = pool.Recreate(
                                                                    &winrt_dev,
                                                                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                                                                    3,
                                                                    SizeInt32 {
                                                                        Width: td.Width as i32,
                                                                        Height: td.Height as i32,
                                                                    },
                                                                );
                                                            }
                                                            crate::logger::info(&format!(
                                                                "Native WGC recreated frame pool for resolution {new_w}x{new_h}."
                                                            ));
                                                        }
                                                        Err(err) => {
                                                            crate::logger::warn(&format!(
                                                                "Native WGC resolution recreate failed ({}x{}): {err}",
                                                                td.Width, td.Height
                                                            ));
                                                            size_ok = false;
                                                        }
                                                    }
                                                }
                                                if !size_ok {
                                                    None
                                                } else {
                                                    // Resolve active fullscreen region inside the texture pool.
                                                    let mut active_w = guard.src_w;
                                                    let mut active_h = guard.src_h;
                                                    if let Some((cw, ch)) = frame_content_dims {
                                                        active_w = active_w.min(cw);
                                                        active_h = active_h.min(ch);
                                                    }
                                                    if let Some((mw, mh)) = guard.cached_mode_dims {
                                                        if mw <= guard.src_w && mh <= guard.src_h {
                                                            active_w = active_w.min(mw);
                                                            active_h = active_h.min(mh);
                                                        }
                                                    }
                                                    active_w = active_w.max(2) & !1;
                                                    active_h = active_h.max(2) & !1;
                                                    if active_w != guard.content_w || active_h != guard.content_h || mode_switched {
                                                        let stretched =
                                                            active_w != guard.native_w || active_h != guard.native_h;
                                                        guard.converter.update_rects(
                                                            &guard.context,
                                                            guard.src_rtv.as_ref(),
                                                            guard.src_w,
                                                            guard.src_h,
                                                            active_w,
                                                            active_h,
                                                            guard.native_w,
                                                            guard.native_h,
                                                            guard.canvas_w,
                                                            guard.canvas_h,
                                                        );
                                                        crate::logger::info(&format!(
                                                            "Native WGC updated active region {active_w}x{active_h} inside {}x{} (native={}x{}, stretched={stretched} -> canvas={}x{}).",
                                                            guard.src_w, guard.src_h, guard.native_w, guard.native_h, guard.canvas_w, guard.canvas_h
                                                        ));
                                                        guard.content_w = active_w;
                                                        guard.content_h = active_h;
                                                        mode_switched = true;
                                                    }
                                                    if pms_cb.is_some() || pm_cb.is_some() {
                                                        if guard.raw_bgra.is_none() {
                                                            guard.raw_bgra = create_bgra_texture(
                                                                &guard.device,
                                                                guard.src_w,
                                                                guard.src_h,
                                                            )
                                                            .ok();
                                                        }
                                                        if let Some(ref raw_tex) = guard.raw_bgra {
                                                            unsafe {
                                                                guard.context.CopyResource(raw_tex, &tex);
                                                            }
                                                        }
                                                    }
                                                let dst_slot_opt = {
                                                    if let Ok(mut mb) = mb_cb.0.lock() {
                                                        mb.wgc_dropped_stale += drained_stale;
                                                        if let Some(s) = mb.free_slots.pop_front() {
                                                            Some(s)
                                                        } else if let Some((stale_s, _)) =
                                                            mb.latest.take()
                                                        {
                                                            mb.wgc_dropped_stale += 1;
                                                            Some(stale_s)
                                                        } else {
                                                            None
                                                        }
                                                    } else {
                                                        None
                                                    }
                                                };

                                                if let Some(dst_slot) = dst_slot_opt {
                                                    let masked = pm_cb
                                                        .as_ref()
                                                        .is_some_and(|f| f.load(Ordering::Relaxed));
                                                    if masked {
                                                        if let Some(ref rtv) = guard.src_rtv {
                                                            unsafe {
                                                                guard.context.ClearRenderTargetView(
                                                                    rtv,
                                                                    &[0.0, 0.0, 0.0, 1.0],
                                                                );
                                                            }
                                                        }
                                                    } else {
                                                        unsafe {
                                                            guard.context.CopyResource(&guard.src_bgra, &tex);
                                                        }
                                                        if let Some(ref pms) = pms_cb {
                                                            if pms.has_rects() {
                                                                if let Some(ref rtv) = guard.src_rtv {
                                                                    let norm_rects = pms
                                                                        .snapshot_rects_for_monitor(
                                                                            guard.output_idx,
                                                                        );
                                                                    if !norm_rects.is_empty() {
                                                                        let mut d3d_rects: Vec<RECT> =
                                                                            Vec::with_capacity(norm_rects.len());
                                                                        for nr in norm_rects {
                                                                            if let Some((l, t, r, b)) =
                                                                                nr.to_frame_rect(guard.content_w, guard.content_h)
                                                                            {
                                                                                d3d_rects.push(RECT {
                                                                                    left: l,
                                                                                    top: t,
                                                                                    right: r,
                                                                                    bottom: b,
                                                                                });
                                                                            }
                                                                        }
                                                                        if !d3d_rects.is_empty() {
                                                                            if let Ok(ctx1) = guard.context.cast::<ID3D11DeviceContext1>() {
                                                                                unsafe {
                                                                                    ctx1.ClearView(
                                                                                        rtv,
                                                                                        &[0.0, 0.0, 0.0, 1.0],
                                                                                        Some(&d3d_rects),
                                                                                    );
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                        if let Some(ref ov) = ov_cb {
                                                            if ov.is_clip_only_active() {
                                                                if guard.overlay_comp.is_none()
                                                                    && !guard.overlay_init_failed
                                                                {
                                                                    match D3D11OverlayCompositor::new(&guard.device) {
                                                                        Ok(comp) => {
                                                                            guard.overlay_comp = Some(comp);
                                                                        }
                                                                        Err(e) => {
                                                                            guard.overlay_init_failed = true;
                                                                            crate::logger::warn(&format!(
                                                                                "Clip-Only D3D11 Input Overlay init failed: {e}"
                                                                            ));
                                                                        }
                                                                    }
                                                                }
                                                                let (sw, sh) = (guard.content_w, guard.content_h);
                                                                let dev = guard.device.clone();
                                                                let ctx = guard.context.clone();
                                                                let rtv_opt = guard.src_rtv.clone();
                                                                if let (Some(comp), Some(rtv)) =
                                                                    (guard.overlay_comp.as_mut(), rtv_opt.as_ref())
                                                                {
                                                                    comp.composite(&dev, &ctx, rtv, sw, sh, ov);
                                                                }
                                                            }
                                                        }
                                                    }
                                                    let ok = guard.converter.convert_to_slot(dst_slot).is_ok();
                                                    Some((dst_slot, ok))
                                                } else {
                                                    None
                                                }
                                                }
                                            }
                                        } else {
                                            None
                                        };

                                        if let Some((dst_slot, ok)) = converted {
                                            if let Ok(mut mb) = mb_cb.0.lock() {
                                                if ok {
                                                    if mode_switched {
                                                        mb.mode_changed = true;
                                                    }
                                                    if let Some((prev_s, _)) = mb
                                                        .latest
                                                        .replace((dst_slot, frame_ts_100ns))
                                                    {
                                                        mb.free_slots.push_back(prev_s);
                                                        mb.wgc_dropped_stale += 1;
                                                    }
                                                    mb.wgc_events += 1;
                                                } else {
                                                    mb.free_slots.push_back(dst_slot);
                                                }
                                            }
                                            mb_cb.1.notify_one();
                                        }
                                    }
                                }
                            }
                            let _ = frame.Close();
                            wake_cb.1.notify_one();
                            Ok(())
                        }))
                        .map_err(|e| format!("FrameArrived registration failed: {e}"))?;

                    session
                        .StartCapture()
                        .map_err(|e| format!("StartCapture failed: {e}"))?;
                    let _ = device;
                    Ok((frame_pool, session, token))
                };

                let setup = (|| -> Result<_, String> {
                    let (adapter, hmon, src_w, src_h, vendor_id, adapter_luid) =
                        find_adapter_and_monitor(config.output_idx)?;
                    let (device, context) = create_d3d11_device_for_adapter(&adapter)?;
                    let dxgi_device: IDXGIDevice = device.cast().map_err(|e| e.to_string())?;
                    let winrt_insp = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
                        .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice failed: {e}"))?;
                    let winrt_device: IDirect3DDevice =
                        winrt_insp.cast().map_err(|e| e.to_string())?;

                    let shared_bgra = create_bgra_texture(&device, src_w, src_h)?;
                    let mut nv12_ring = Vec::with_capacity(NV12_MAILBOX_SLOTS);
                    for _ in 0..NV12_MAILBOX_SLOTS {
                        nv12_ring.push(create_nv12_texture(&device, canvas_w, canvas_h)?);
                    }
                    let init_dev_name = find_monitor_device_name(config.output_idx);
                    let (native_w, native_h) = init_dev_name
                        .as_ref()
                        .and_then(crate::monitor::query_registry_native_size)
                        .unwrap_or((src_w, src_h));
                    let converter = VideoColorConverter::new(
                        &device,
                        &context,
                        src_w,
                        src_h,
                        native_w,
                        native_h,
                        canvas_w,
                        canvas_h,
                        fps,
                        &shared_bgra,
                        &nv12_ring,
                    )?;
                    let bt709_vp = converter.bt709_configured;
                    let enc = HardwareH264Encoder::new(
                        &device,
                        vendor_id,
                        canvas_w,
                        canvas_h,
                        fps,
                        config.segment_duration_secs,
                        config.quality_profile,
                        config.codec,
                    )?;
                    crate::logger::info(&format!(
                        "Native WGC initialized: enc='{}' src={}x{} native={}x{} canvas={}x{}@{}fps rc={} bt709_vp={}",
                        enc.friendly_name,
                        src_w,
                        src_h,
                        native_w,
                        native_h,
                        canvas_w,
                        canvas_h,
                        fps,
                        enc.rate_control_label,
                        bt709_vp,
                    ));

                    let mailbox = Arc::new((
                        Mutex::new(MailboxState::new(NV12_MAILBOX_SLOTS)),
                        Condvar::new(),
                    ));
                    let mut src_rtv: Option<ID3D11RenderTargetView> = None;
                    let _ = unsafe {
                        device.CreateRenderTargetView(&shared_bgra, None, Some(&mut src_rtv))
                    };
                    let gpu_state = Arc::new(Mutex::new(ActiveGpuSource {
                        device: device.clone(),
                        context: context.clone(),
                        winrt_device: windows::core::AgileReference::new(&winrt_device).ok(),
                        nv12_ring: nv12_ring.clone(),
                        canvas_w,
                        canvas_h,
                        fps,
                        src_bgra: shared_bgra,
                        raw_bgra: None,
                        src_rtv,
                        overlay_comp: None,
                        overlay_init_failed: false,
                        converter,
                        src_w,
                        src_h,
                        native_w,
                        native_h,
                        content_w: src_w,
                        content_h: src_h,
                        device_name: init_dev_name,
                        last_mode_poll: Instant::now(),
                        cached_mode_dims: Some((src_w, src_h)),
                        output_idx: config.output_idx,
                        generation: 1,
                    }));
                    let gen_atomic = Arc::new(std::sync::atomic::AtomicU64::new(1));

                    let (frame_pool, session, token) = attach_monitor_source(
                        &device,
                        &winrt_device,
                        hmon,
                        src_w,
                        src_h,
                        &mailbox,
                        &gpu_state,
                        &gen_atomic,
                        1,
                    )?;

                    Ok((
                        device,
                        winrt_device,
                        adapter_luid,
                        frame_pool,
                        session,
                        token,
                        nv12_ring,
                        enc,
                        mailbox,
                        gpu_state,
                        gen_atomic,
                    ))
                })();

                let (
                    device,
                    winrt_device,
                    adapter_luid,
                    mut frame_pool,
                    mut session,
                    mut token,
                    nv12_ring,
                    enc,
                    mailbox,
                    gpu_state,
                    gen_atomic,
                ) = match setup {
                    Ok(v) => {
                        let _ = ready_tx.send(Ok(v.7.friendly_name.clone()));
                        v
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.clone()));
                        if let Ok(mut slot) = err_clone.lock() {
                            *slot = Some(e);
                        }
                        return;
                    }
                };

                let close_wgc_source =
                    |pool: &Direct3D11CaptureFramePool,
                     sess: &GraphicsCaptureSession,
                     tok: i64| {
                        // Invalidate generation and hold gpu_state lock so any in-flight FrameArrived
                        // callback finishes cleanly before tearing down WinRT objects.
                        gen_atomic.fetch_add(1, Ordering::SeqCst);
                        let _drain_guard = gpu_state.lock().ok();
                        let _ = pool.RemoveFrameArrived(tok);
                        let _ = sess.Close();
                        let _ = pool.Close();
                    };

                // Wait for FFmpeg muxer TCP connection (up to 10s).
                let accept_deadline = Instant::now() + Duration::from_secs(10);
                let mut stream = loop {
                    if thread_stop.load(Ordering::Relaxed) || Instant::now() >= accept_deadline {
                        close_wgc_source(&frame_pool, &session, token);
                        return;
                    }
                    match listener.accept() {
                        Ok((s, _)) => break s,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => {
                            if let Ok(mut slot) = err_clone.lock() {
                                *slot = Some(format!("Video TCP accept failed: {e}"));
                            }
                            close_wgc_source(&frame_pool, &session, token);
                            return;
                        }
                    }
                };
                drop(listener);
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(true);
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

                // Anchor the shared QPC clock with WASAPI audio bridges.
                let t0_100ns = anchor_session_t0(&session_t0_100ns, qpc_now_100ns());

                // Dedicated non-blocking MPEG-TS mux/TCP writer thread.
                let (mux_tx, mux_rx) = mpsc::sync_channel::<EncodedPacket>(64);
                let mux_stop = Arc::clone(&thread_stop);
                let mux_err = Arc::clone(&err_clone);
                let mux_codec = config.codec;
                let mux_handle = thread::Builder::new()
                    .name("clipper-native-mux".to_string())
                    .spawn(move || {
                        boost_realtime_capture_thread();
                        let mut ts_muxer = MpegTsVideoMuxer::new_for_codec(mux_codec);
                        while let Ok(pkt) = mux_rx.recv() {
                            if mux_stop.load(Ordering::Relaxed) {
                                break;
                            }
                            ts_muxer.prepare_frame_real_100ns(
                                &pkt.bytes,
                                pkt.rel_100ns,
                                pkt.is_keyframe,
                            );
                            let mut written_ok = false;
                            for _ in 0..8 {
                                if mux_stop.load(Ordering::Relaxed) {
                                    break;
                                }
                                match ts_muxer.flush_pending(&mut stream) {
                                    Ok(true) => {
                                        written_ok = true;
                                        break;
                                    }
                                    Ok(false) => {
                                        continue;
                                    }
                                    Err(e) => {
                                        if !mux_stop.load(Ordering::Relaxed) {
                                            if let Ok(mut slot) = mux_err.lock() {
                                                *slot = Some(e);
                                            }
                                        }
                                        return;
                                    }
                                }
                            }
                            if !written_ok {
                                break;
                            }
                        }
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        drop(stream);
                    })
                    .ok();

                // Wait briefly (up to 500 ms) for the first WGC frame to compute any clock offset.
                let first_wait_deadline = Instant::now() + Duration::from_millis(500);
                let mut wgc_clock_offset_100ns: i64 = 0;
                let mut offset_initialized = false;
                while !thread_stop.load(Ordering::Relaxed) && Instant::now() < first_wait_deadline {
                    if let Ok(guard) = mailbox.0.lock() {
                        if let Some((_, raw_ts)) = guard.latest {
                            let qpc_now = qpc_now_100ns();
                            wgc_clock_offset_100ns = if (raw_ts - qpc_now).abs() > 5_000_000 {
                                qpc_now - raw_ts
                            } else {
                                0
                            };
                            offset_initialized = true;
                            break;
                        }
                        let _ = mailbox.1.wait_timeout(guard, Duration::from_millis(10));
                    }
                }
                if !offset_initialized {
                    wgc_clock_offset_100ns = 0;
                }

                let dur_100ns = 10_000_000i64 / i64::from(fps);
                let mut pacer = FramePacer::new(fps, config.segment_duration_secs);
                let mut need_input_tokens: u32 = 0;
                let mut pts_fifo: VecDeque<i64> = VecDeque::with_capacity(8);
                let mut in_flight_prev: VecDeque<usize> = VecDeque::with_capacity(IN_FLIGHT_PREV_CAP + 1);
                let mut last_submitted_slot: Option<usize> = None;
                let mut latest_early: Option<(usize, i64)> = None;
                let mut last_submitted_rel_100ns: i64 = -MIN_SUBMIT_STEP_100NS;
                let mut last_out_100ns: i64 = 0;
                let mut submitted_frames: u64 = 0;
                let mut encoded_frames: u64 = 0;
                let mut dropped_not_accepting: u64 = 0;
                let mut idle_heartbeats: u64 = 0;
                let mut pending_force_idr = true;
                let wall_start = Instant::now();
                let is_async = enc.event_gen.is_some();

                let recycle_slot = |slot: usize| {
                    if let Ok(mut mb) = mailbox.0.lock() {
                        mb.free_slots.push_back(slot);
                    }
                };

                while !thread_stop.load(Ordering::Relaxed) {
                    // 0. Perform zero-drop in-session monitor hot-swap if requested.
                    let switch_req = pending_switch_for_thread
                        .lock()
                        .ok()
                        .and_then(|mut s| s.take());
                    if let Some(new_idx) = switch_req {
                        if new_idx != active_output_for_thread.load(Ordering::SeqCst) {
                            match find_adapter_and_monitor(new_idx) {
                                Ok((_, new_hmon, new_w, new_h, _, new_luid))
                                    if new_luid == adapter_luid =>
                                {
                                    // Tear down old WGC pool safely BEFORE rebinding GPU source.
                                    let next_gen = gen_atomic.load(Ordering::SeqCst).wrapping_add(1);
                                    close_wgc_source(&frame_pool, &session, token);
                                    let new_dev_name = find_monitor_device_name(new_idx);
                                    let (new_native_w, new_native_h) = new_dev_name
                                        .as_ref()
                                        .and_then(crate::monitor::query_registry_native_size)
                                        .unwrap_or((new_w, new_h));
                                    let rebind_res = (|| -> Result<_, String> {
                                        let new_bgra = create_bgra_texture(&device, new_w, new_h)?;
                                        let new_conv = {
                                            let ctx = gpu_state
                                                .lock()
                                                .map_err(|_| "gpu_state lock poisoned".to_string())?
                                                .context
                                                .clone();
                                            VideoColorConverter::new(
                                                &device,
                                                &ctx,
                                                new_w,
                                                new_h,
                                                new_native_w,
                                                new_native_h,
                                                canvas_w,
                                                canvas_h,
                                                fps,
                                                &new_bgra,
                                                &nv12_ring,
                                            )?
                                        };
                                        if let Ok(mut gs) = gpu_state.lock() {
                                            let mut new_rtv: Option<ID3D11RenderTargetView> = None;
                                            let _ = unsafe {
                                                device.CreateRenderTargetView(
                                                    &new_bgra,
                                                    None,
                                                    Some(&mut new_rtv),
                                                )
                                            };
                                            gs.src_bgra = new_bgra;
                                            gs.raw_bgra = None;
                                            gs.src_rtv = new_rtv;
                                            gs.converter = new_conv;
                                            gs.src_w = new_w;
                                            gs.src_h = new_h;
                                            gs.native_w = new_native_w;
                                            gs.native_h = new_native_h;
                                            gs.content_w = new_w;
                                            gs.content_h = new_h;
                                            gs.device_name = new_dev_name;
                                            gs.cached_mode_dims = Some((new_w, new_h));
                                            gs.last_mode_poll = Instant::now();
                                            gs.output_idx = new_idx;
                                            gs.generation = next_gen;
                                        }
                                        gen_atomic.store(next_gen, Ordering::Release);
                                        attach_monitor_source(
                                            &device,
                                            &winrt_device,
                                            new_hmon,
                                            new_w,
                                            new_h,
                                            &mailbox,
                                            &gpu_state,
                                            &gen_atomic,
                                            next_gen,
                                        )
                                    })();
                                    match rebind_res {
                                        Ok((np, ns, nt)) => {
                                            frame_pool = np;
                                            session = ns;
                                            token = nt;
                                            active_output_for_thread.store(new_idx, Ordering::SeqCst);
                                            switches_for_thread.fetch_add(1, Ordering::SeqCst);
                                            pending_force_idr = true;
                                            crate::logger::info(&format!(
                                                "Native WGC hot-swapped to Display {} ({new_w}x{new_h}, native={new_native_w}x{new_native_h} -> canvas {canvas_w}x{canvas_h}) with 0 restarts.",
                                                new_idx.saturating_add(1)
                                            ));
                                        }
                                        Err(e) => {
                                            if let Ok(mut slot) = err_clone.lock() {
                                                *slot = Some(format!("Hot-swap to Display {} failed: {e}", new_idx.saturating_add(1)));
                                            }
                                            thread_stop.store(true, Ordering::SeqCst);
                                            break;
                                        }
                                    }
                                }
                                Ok(_) => {
                                    if let Ok(mut slot) = err_clone.lock() {
                                        *slot = Some(format!(
                                            "Hot-swap monitor Display {} resides on a different GPU adapter.",
                                            new_idx.saturating_add(1)
                                        ));
                                    }
                                    thread_stop.store(true, Ordering::SeqCst);
                                    break;
                                }
                                Err(e) => {
                                    crate::logger::warn(&format!(
                                        "Ignoring monitor hot-swap to Display {}: {e}",
                                        new_idx.saturating_add(1)
                                    ));
                                }
                            }
                        }
                    }

                    // 1. Drain ALL pending MFT events non-blockingly so input and output never block each other.
                    if let Some(ref ev_gen) = enc.event_gen {
                        loop {
                            let ev = match unsafe { ev_gen.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                                Ok(ev) => ev,
                                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                                Err(e) => {
                                    if let Ok(mut slot) = err_clone.lock() {
                                        *slot = Some(format!("MFT GetEvent failed: {e}"));
                                    }
                                    thread_stop.store(true, Ordering::SeqCst);
                                    break;
                                }
                            };
                            let ev_type = unsafe { ev.GetType() }.unwrap_or_default();
                            if ev_type == METransformNeedInput.0 as u32 {
                                need_input_tokens = need_input_tokens.saturating_add(1);
                            } else if ev_type == METransformHaveOutput.0 as u32 {
                                match enc.drain_output_packet(&mut pts_fifo, &mut last_out_100ns) {
                                    Ok(Some(pkt)) => {
                                        encoded_frames += 1;
                                        match mux_tx.try_send(pkt) {
                                            Ok(()) => {}
                                            Err(mpsc::TrySendError::Full(_)) => {
                                                pending_force_idr = true;
                                            }
                                            Err(mpsc::TrySendError::Disconnected(_)) => {
                                                if !thread_stop.load(Ordering::Relaxed) {
                                                    if let Ok(mut slot) = err_clone.lock() {
                                                        if slot.is_none() {
                                                            *slot = Some("Video mux channel disconnected.".to_string());
                                                        }
                                                    }
                                                }
                                                thread_stop.store(true, Ordering::SeqCst);
                                                break;
                                            }
                                        }
                                    }
                                    Ok(None) => {}
                                    Err(e) => {
                                        if let Ok(mut slot) = err_clone.lock() {
                                            *slot = Some(e);
                                        }
                                        thread_stop.store(true, Ordering::SeqCst);
                                        break;
                                    }
                                }
                            }
                        }
                    } else {
                        loop {
                            match enc.drain_output_packet(&mut pts_fifo, &mut last_out_100ns) {
                                Ok(Some(pkt)) => {
                                    encoded_frames += 1;
                                    match mux_tx.try_send(pkt) {
                                        Ok(()) => {}
                                        Err(mpsc::TrySendError::Full(_)) => {
                                            pending_force_idr = true;
                                        }
                                        Err(mpsc::TrySendError::Disconnected(_)) => {
                                            if !thread_stop.load(Ordering::Relaxed) {
                                                if let Ok(mut slot) = err_clone.lock() {
                                                    if slot.is_none() {
                                                        *slot = Some("Video mux channel disconnected.".to_string());
                                                    }
                                                }
                                            }
                                            thread_stop.store(true, Ordering::SeqCst);
                                            break;
                                        }
                                    }
                                }
                                Ok(None) => break,
                                Err(e) => {
                                    if let Ok(mut slot) = err_clone.lock() {
                                        *slot = Some(e);
                                    }
                                    thread_stop.store(true, Ordering::SeqCst);
                                    break;
                                }
                            }
                        }
                        need_input_tokens = 1;
                    }

                    if thread_stop.load(Ordering::Relaxed) {
                        break;
                    }

                    // 2. Submit freshest paced frame (or idle desktop heartbeat / 1s IDR) if MFT accepts input.
                    let can_submit = if is_async {
                        need_input_tokens > 0
                    } else {
                        true
                    };

                    if can_submit {
                        let external_idr = force_idr_for_thread.swap(false, Ordering::SeqCst);
                        if external_idr {
                            pending_force_idr = true;
                        }
                        let (maybe_fresh, mode_changed) = mailbox
                            .0
                            .lock()
                            .ok()
                            .map(|mut mb| {
                                let mc = mb.mode_changed;
                                mb.mode_changed = false;
                                (mb.latest.take(), mc)
                            })
                            .unwrap_or((None, false));
                        let now_rel_100ns = (qpc_now_100ns() - t0_100ns).max(0);
                        if mode_changed {
                            if let Some((old_early, _)) = latest_early.take() {
                                recycle_slot(old_early);
                            }
                            pending_force_idr = true;
                            pacer.mark_forced_idr(now_rel_100ns);
                        }

                        let mut to_submit: Option<(usize, i64, bool, bool)> = None; // (slot, rel_ts, force_idr, is_new_slot)

                        if external_idr {
                            if let Some((fresh_slot, raw_ts)) = maybe_fresh {
                                let rel_ts = normalize_frame_rel_100ns(
                                    raw_ts,
                                    wgc_clock_offset_100ns,
                                    t0_100ns,
                                    now_rel_100ns,
                                );
                                if let Some((old_early, _)) = latest_early.take() {
                                    recycle_slot(old_early);
                                }
                                pacer.mark_forced_idr(rel_ts);
                                to_submit = Some((fresh_slot, rel_ts, true, true));
                            } else if let Some((early_slot, _)) = latest_early.take() {
                                pacer.mark_forced_idr(now_rel_100ns);
                                to_submit = Some((early_slot, now_rel_100ns, true, true));
                            } else if let Some(last_slot) = last_submitted_slot {
                                pacer.mark_forced_idr(now_rel_100ns);
                                to_submit = Some((last_slot, now_rel_100ns, true, false));
                            }
                        } else if let Some((fresh_slot, raw_ts)) = maybe_fresh {
                            let rel_ts = normalize_frame_rel_100ns(
                                raw_ts,
                                wgc_clock_offset_100ns,
                                t0_100ns,
                                now_rel_100ns,
                            );
                            if let Some(force_idr) = pacer.should_accept_frame(rel_ts) {
                                if let Some((old_early, _)) = latest_early.take() {
                                    recycle_slot(old_early);
                                }
                                if force_idr {
                                    pending_force_idr = true;
                                }
                                to_submit = Some((fresh_slot, rel_ts, pending_force_idr, true));
                            } else if let Some((old_early, _)) =
                                latest_early.replace((fresh_slot, raw_ts))
                            {
                                recycle_slot(old_early);
                            }
                        } else if let Some(last_slot) = last_submitted_slot {
                            if let Some(force_idr) = pacer.poll_idle_heartbeat(now_rel_100ns) {
                                idle_heartbeats += 1;
                                if force_idr {
                                    pending_force_idr = true;
                                }
                                if let Some((early_slot, _)) = latest_early.take() {
                                    to_submit = Some((early_slot, now_rel_100ns, pending_force_idr, true));
                                } else {
                                    to_submit = Some((last_slot, now_rel_100ns, pending_force_idr, false));
                                }
                            }
                        }

                        if let Some((slot, raw_rel_ts, force_idr, is_new_slot)) = to_submit {
                            // Optional deterministic stall injection used strictly by #[cfg(test)] verification.
                            if let Some((every_n, stall_ms)) = test_stall {
                                if every_n > 0 && submitted_frames > 0 && submitted_frames % every_n == 0 {
                                    thread::sleep(Duration::from_millis(stall_ms));
                                }
                            }

                            let sub_rel_100ns =
                                raw_rel_ts.max(last_submitted_rel_100ns.saturating_add(MIN_SUBMIT_STEP_100NS));
                            // Re-apply active Privacy Mask / blackout onto repeated static desktop frames
                            // so newly opened blacklisted windows never stay exposed during idle heartbeats.
                            if !is_new_slot
                                && (privacy_mask_state_cfg.is_some() || privacy_masked_cfg.is_some())
                            {
                                if let Ok(mut guard) = gpu_state.lock() {
                                    let masked = privacy_masked_cfg
                                        .as_ref()
                                        .is_some_and(|f| f.load(Ordering::Relaxed));
                                    if masked {
                                        if let Some(ref rtv) = guard.src_rtv {
                                            unsafe {
                                                guard.context.ClearRenderTargetView(
                                                    rtv,
                                                    &[0.0, 0.0, 0.0, 1.0],
                                                );
                                            }
                                        }
                                        let _ = guard.converter.convert_to_slot(slot);
                                    } else if let Some(raw_tex) = guard.raw_bgra.clone() {
                                        unsafe {
                                            guard.context.CopyResource(&guard.src_bgra, &raw_tex);
                                        }
                                        if let Some(ref pms) = privacy_mask_state_cfg {
                                            if pms.has_rects() {
                                                if let Some(ref rtv) = guard.src_rtv {
                                                    let norm_rects = pms
                                                        .snapshot_rects_for_monitor(guard.output_idx);
                                                    let mut d3d_rects: Vec<RECT> =
                                                        Vec::with_capacity(norm_rects.len());
                                                    for nr in norm_rects {
                                                        if let Some((l, t, r, b)) =
                                                            nr.to_frame_rect(guard.content_w, guard.content_h)
                                                        {
                                                            d3d_rects.push(RECT {
                                                                left: l,
                                                                top: t,
                                                                right: r,
                                                                bottom: b,
                                                            });
                                                        }
                                                    }
                                                    if !d3d_rects.is_empty() {
                                                        if let Ok(ctx1) = guard.context.cast::<ID3D11DeviceContext1>() {
                                                            unsafe {
                                                                ctx1.ClearView(
                                                                    rtv,
                                                                    &[0.0, 0.0, 0.0, 1.0],
                                                                    Some(&d3d_rects),
                                                                );
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        if let Some(ref ov) = overlay_source_cfg {
                                            if ov.is_clip_only_active() {
                                                let (sw, sh) = (guard.content_w, guard.content_h);
                                                let dev = guard.device.clone();
                                                let ctx = guard.context.clone();
                                                let rtv_opt = guard.src_rtv.clone();
                                                if let (Some(comp), Some(rtv)) =
                                                    (guard.overlay_comp.as_mut(), rtv_opt.as_ref())
                                                {
                                                    comp.composite(&dev, &ctx, rtv, sw, sh, ov);
                                                }
                                            }
                                        }
                                        let _ = guard.converter.convert_to_slot(slot);
                                    }
                                }
                            }
                            if let Ok(guard) = gpu_state.lock() {
                                unsafe {
                                    guard.context.Flush();
                                }
                            }
                            if force_idr {
                                enc.force_keyframe();
                            }
                            match enc.submit_texture(&nv12_ring[slot], sub_rel_100ns, dur_100ns) {
                                Ok(SubmitOutcome::Accepted) => {
                                    if force_idr {
                                        pending_force_idr = false;
                                    }
                                    if is_async {
                                        need_input_tokens = need_input_tokens.saturating_sub(1);
                                    }
                                    pts_fifo.push_back(sub_rel_100ns);
                                    last_submitted_rel_100ns = sub_rel_100ns;
                                    submitted_frames += 1;
                                    if is_new_slot {
                                        if let Some(prev) = last_submitted_slot.replace(slot) {
                                            in_flight_prev.push_back(prev);
                                            let max_keep = IN_FLIGHT_PREV_CAP.max(pts_fifo.len().saturating_add(1));
                                            while in_flight_prev.len() > max_keep {
                                                if let Some(free_s) = in_flight_prev.pop_front() {
                                                    recycle_slot(free_s);
                                                }
                                            }
                                        }
                                    }
                                }
                                Ok(SubmitOutcome::NotAccepting) => {
                                    dropped_not_accepting += 1;
                                    pending_force_idr = true;
                                    if is_async {
                                        need_input_tokens = 0;
                                    }
                                    if is_new_slot {
                                        recycle_slot(slot);
                                    }
                                }
                                Err(e) => {
                                    if is_new_slot {
                                        recycle_slot(slot);
                                    }
                                    if let Ok(mut err_s) = err_clone.lock() {
                                        *err_s = Some(e);
                                    }
                                    thread_stop.store(true, Ordering::SeqCst);
                                    break;
                                }
                            }
                        }
                    }

                    // 3. Brief wait on mailbox condvar so callbacks wake us immediately without busy-spinning.
                    if !thread_stop.load(Ordering::Relaxed) {
                        let wait_ms = if !pts_fifo.is_empty() { 1 } else { 4 };
                        if let Ok(guard) = mailbox.0.lock() {
                            if guard.latest.is_none() {
                                let _ = mailbox.1.wait_timeout(guard, Duration::from_millis(wait_ms));
                            }
                        }
                    }
                }

                let _ = (wall_start, dropped_not_accepting, idle_heartbeats);
                drop(mux_tx);
                if let Some(mh) = mux_handle {
                    let _ = mh.join();
                }

                let elapsed_s = wall_start.elapsed().as_secs_f64().max(0.001);
                let (wgc_events, wgc_dropped) = mailbox
                    .0
                    .lock()
                    .map(|mb| (mb.wgc_events, mb.wgc_dropped_stale))
                    .unwrap_or((0, 0));
                crate::logger::info(&format!(
                    "Native WGC capture stopped: submitted={submitted_frames} encoded={encoded_frames} wgc_events={wgc_events} wgc_dropped={wgc_dropped} not_accepting={dropped_not_accepting} idle_hb={idle_heartbeats} elapsed={elapsed_s:.2}s submit_fps={:.1} enc_fps={:.1}",
                    submitted_frames as f64 / elapsed_s,
                    encoded_frames as f64 / elapsed_s,
                ));

                close_wgc_source(&frame_pool, &session, token);
            })
            .map_err(|e| format!("Failed to spawn native capture thread: {e}"))?;

        let encoder_name = match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(name)) => name,
            Ok(Err(err)) => {
                stop_flag.store(true, Ordering::SeqCst);
                wake_signal.1.notify_all();
                let _ = handle.join();
                return Err(err);
            }
            Err(_) => {
                stop_flag.store(true, Ordering::SeqCst);
                wake_signal.1.notify_all();
                let _ = handle.join();
                return Err("Timed out initializing native WGC capture.".to_string());
            }
        };

        Ok(NativeVideoBridge {
            url: format!("tcp://127.0.0.1:{port}"),
            width: canvas_w,
            height: canvas_h,
            fps,
            encoder_name,
            handle: Some(handle),
            stop_flag,
            force_idr_flag,
            pending_switch,
            active_output_idx,
            monitor_switches,
            wake_signal,
            error_slot,
        })
    }

    pub fn start_native_capture_bridge(
        config: NativeCaptureConfig,
        stop_flag: Arc<AtomicBool>,
        session_t0_100ns: Arc<AtomicI64>,
    ) -> Result<NativeVideoBridge, String> {
        start_native_capture_bridge_impl(config, stop_flag, session_t0_100ns, None)
    }

    #[cfg(test)]
    pub fn start_native_capture_bridge_with_test_stall(
        config: NativeCaptureConfig,
        stop_flag: Arc<AtomicBool>,
        session_t0_100ns: Arc<AtomicI64>,
        stall_every_n: u64,
        stall_ms: u64,
    ) -> Result<NativeVideoBridge, String> {
        start_native_capture_bridge_impl(
            config,
            stop_flag,
            session_t0_100ns,
            Some((stall_every_n, stall_ms)),
        )
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn start_native_capture_bridge(
        _config: NativeCaptureConfig,
        _stop_flag: Arc<AtomicBool>,
        _session_t0_100ns: Arc<AtomicI64>,
    ) -> Result<NativeVideoBridge, String> {
        Err("Native WGC capture is only supported on Windows.".to_string())
    }

    pub fn has_hardware_mft_encoder(_codec: VideoCodec) -> bool {
        false
    }
}

pub fn has_hardware_mft_encoder(codec: VideoCodec) -> bool {
    imp::has_hardware_mft_encoder(codec)
}

pub fn start_native_capture_bridge(
    config: NativeCaptureConfig,
    stop_flag: Arc<AtomicBool>,
    session_t0_100ns: Arc<AtomicI64>,
) -> Result<NativeVideoBridge, String> {
    imp::start_native_capture_bridge(config, stop_flag, session_t0_100ns)
}

#[cfg(windows)]
pub fn physical_monitor_size(output_idx: u32) -> Option<(u32, u32)> {
    imp::physical_monitor_size(output_idx)
}

#[cfg(not(windows))]
pub fn physical_monitor_size(_output_idx: u32) -> Option<(u32, u32)> {
    None
}

#[cfg(all(test, windows))]
pub fn start_native_capture_bridge_with_test_stall(
    config: NativeCaptureConfig,
    stop_flag: Arc<AtomicBool>,
    session_t0_100ns: Arc<AtomicI64>,
    stall_every_n: u64,
    stall_ms: u64,
) -> Result<NativeVideoBridge, String> {
    imp::start_native_capture_bridge_with_test_stall(
        config,
        stop_flag,
        session_t0_100ns,
        stall_every_n,
        stall_ms,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_pts(b: &[u8]) -> u64 {
        let p0 = ((b[0] >> 1) & 0x07) as u64;
        let p1 = b[1] as u64;
        let p2 = ((b[2] >> 1) & 0x7F) as u64;
        let p3 = b[3] as u64;
        let p4 = ((b[4] >> 1) & 0x7F) as u64;
        (p0 << 30) | (p1 << 22) | (p2 << 15) | (p3 << 7) | p4
    }

    fn decode_pcr_base(b: &[u8]) -> u64 {
        ((b[0] as u64) << 25)
            | ((b[1] as u64) << 17)
            | ((b[2] as u64) << 9)
            | ((b[3] as u64) << 1)
            | ((b[4] as u64) >> 7)
    }

    #[test]
    fn mpeg_ts_muxer_preserves_irregular_real_100ns_pts_pcr_and_monotonicity() {
        let mut mux = MpegTsVideoMuxer::new();
        let fake_idr = [0u8, 0, 0, 1, 0x67, 0x42, 0x00, 0x1F, 0, 0, 0, 1, 0x65, 0x88];
        let fake_p = [0u8, 0, 0, 1, 0x41, 0x9A, 0x22, 0x33];
        // Irregular real timestamps (0, 11.1, 22.2, 55.5, 66.7 ms) + duplicate (66.7 ms) + backward (50 ms)
        let samples = [
            (0i64, true),
            (111_000, false),
            (222_000, false),
            (555_000, false),
            (667_000, false),
            (667_000, false),
            (500_000, false),
        ];

        let mut pts_list = Vec::new();
        let mut pcr_list = Vec::new();
        for (ts_100ns, is_key) in samples {
            let mut out = Vec::new();
            let frame = if is_key { &fake_idr[..] } else { &fake_p[..] };
            let emitted = mux
                .write_frame_real_100ns(&mut out, frame, ts_100ns, is_key)
                .unwrap();
            assert_eq!(out.len() % 188, 0);
            let vid_offset = if is_key { 376 } else { 0 };
            assert_eq!(out[vid_offset], 0x47);
            let pid = ((out[vid_offset + 1] as u16 & 0x1F) << 8) | out[vid_offset + 2] as u16;
            assert_eq!(pid, 0x0100);
            let afc = (out[vid_offset + 3] >> 4) & 0x03;
            let payload_start = if afc == 3 {
                let af_len = out[vid_offset + 4] as usize;
                let flags = out[vid_offset + 5];
                if (flags & 0x10) != 0 {
                    let pcr = decode_pcr_base(&out[vid_offset + 6..vid_offset + 12]);
                    assert!(pcr <= emitted);
                    pcr_list.push(pcr);
                }
                vid_offset + 5 + af_len
            } else {
                vid_offset + 4
            };
            assert_eq!(&out[payload_start..payload_start + 4], &[0x00, 0x00, 0x01, 0xE0]);
            let decoded_pts = decode_pts(&out[payload_start + 9..payload_start + 14]);
            assert_eq!(decoded_pts, emitted);
            pts_list.push(emitted);
        }

        assert_eq!(pts_list[0], 0);
        assert_eq!(pts_list[1], rel_100ns_to_pts_90k(111_000)); // 999
        assert_eq!(pts_list[2], rel_100ns_to_pts_90k(222_000)); // 1998
        assert_eq!(pts_list[3], rel_100ns_to_pts_90k(555_000)); // 4995 (spike preserved!)
        assert_eq!(pts_list[4], rel_100ns_to_pts_90k(667_000)); // 6003
        // Duplicate & backward clamped strictly forward by MIN_PTS_STEP_90K (90 = 1 ms)
        assert_eq!(pts_list[5], pts_list[4] + 90);
        assert_eq!(pts_list[6], pts_list[5] + 90);
        // PCR emitted on keyframe and again once delta >= 3600 (40 ms)
        assert!(pcr_list.len() >= 2, "expected PCR on keyframe and after 40ms spike: {pcr_list:?}");
        assert_eq!(pcr_list[0], 0);
    }

    #[test]
    fn frame_pacer_180hz_targets_early_vblank_stall_and_idle_idr() {
        let period_180 = 10_000_000i64 / 180;
        for (target_fps, expected_min, expected_max) in [
            (30u32, 29, 31),
            (60, 59, 61),
            (90, 89, 91),
            (120, 119, 121),
        ] {
            let mut pacer = FramePacer::new(target_fps, 1);
            let mut accepted = Vec::new();
            for i in 0..180i64 {
                // Simulate -0.05 ms early VBlank jitter on alternating ticks.
                let jitter = if i % 2 == 1 { -500 } else { 0 };
                let ts = (i * period_180 + jitter).max(0);
                if let Some(idr) = pacer.should_accept_frame(ts) {
                    accepted.push((ts, idr));
                }
            }
            assert!(
                accepted.len() >= expected_min && accepted.len() <= expected_max,
                "target={target_fps} accepted={} outside [{expected_min}, {expected_max}]",
                accepted.len()
            );
            assert!(accepted[0].1, "first frame must force IDR");
        }

        // 24 FPS movie on 60 FPS target passes every single movie frame with zero pulldown.
        let mut movie_pacer = FramePacer::new(60, 1);
        let movie_step = 10_000_000i64 / 24;
        for i in 0..24i64 {
            assert!(movie_pacer.should_accept_frame(i * movie_step).is_some());
        }

        // Stall re-anchors without bursting back-to-back catch-up frames.
        let mut stall_pacer = FramePacer::new(90, 1);
        assert_eq!(stall_pacer.should_accept_frame(0), Some(true));
        assert_eq!(stall_pacer.should_accept_frame(111_111), Some(false));
        assert_eq!(stall_pacer.should_accept_frame(222_222), Some(false));
        // 60 ms stall:
        assert_eq!(stall_pacer.should_accept_frame(822_222), Some(false));
        // Frame 2 ms later must NOT burst immediately:
        assert_eq!(stall_pacer.should_accept_frame(842_222), None);
        // Frame 11.1 ms later accepted cleanly:
        assert_eq!(stall_pacer.should_accept_frame(933_333), Some(false));

        // Idle desktop heartbeat fires >= 250 ms and forces IDR at >= 1.0 s.
        let mut idle_pacer = FramePacer::new(60, 1);
        assert_eq!(idle_pacer.should_accept_frame(0), Some(true));
        assert_eq!(idle_pacer.poll_idle_heartbeat(2_000_000), None); // 200 ms
        assert_eq!(idle_pacer.poll_idle_heartbeat(2_500_000), Some(false)); // 250 ms HB
        assert_eq!(idle_pacer.poll_idle_heartbeat(5_000_000), Some(false)); // 500 ms HB
        assert_eq!(idle_pacer.poll_idle_heartbeat(7_500_000), Some(false)); // 750 ms HB
        assert_eq!(idle_pacer.poll_idle_heartbeat(10_000_000), Some(true)); // 1.0 s IDR
    }

    #[test]
    fn computes_monotonic_mf_bitrates_for_fps_and_quality() {
        let (avg_30, max_30, _) = compute_mf_bitrates_bps((2560, 1440), 30, QualityProfile::High);
        let (avg_60, max_60, _) = compute_mf_bitrates_bps((2560, 1440), 60, QualityProfile::High);
        let (avg_90, max_90, _) = compute_mf_bitrates_bps((2560, 1440), 90, QualityProfile::High);
        let (avg_120, max_120, _) = compute_mf_bitrates_bps((2560, 1440), 120, QualityProfile::High);
        assert!(avg_30 < avg_60 && avg_60 < avg_90 && avg_90 < avg_120);
        assert!(max_30 < max_60 && max_60 < max_90 && max_90 < max_120);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live hardware WGC + MFT benchmark"]
    fn live_wgc_mft_benchmark_60_90_120() {
        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        for fps in [60u32, 90, 120] {
            let stop = Arc::new(AtomicBool::new(false));
            let t0 = Arc::new(AtomicI64::new(0));
            let mut bridge = start_native_capture_bridge(
                NativeCaptureConfig {
                    output_idx: 0,
                    canvas_override: None,
                    fps,
                    segment_duration_secs: 1,
                    quality_profile: QualityProfile::High,
                    codec: VideoCodec::H264,
                    draw_mouse: true,
                    overlay_source: None,
                    privacy_masked: None,
                    privacy_mask_state: None,
                },
                Arc::clone(&stop),
                Arc::clone(&t0),
            )
            .expect("native capture bridge start");

            let out = std::env::temp_dir().join(format!("clipper_wgc_bench_{fps}.mp4"));
            let mut cmd = std::process::Command::new(&ffmpeg);
            cmd.args([
                "-hide_banner",
                "-loglevel",
                "warning",
                "-y",
                "-analyzeduration",
                "200000",
                "-probesize",
                "524288",
                "-f",
                "mpegts",
                "-i",
                bridge.url(),
                "-c:v",
                "copy",
                "-fps_mode",
                "passthrough",
                "-bsf:v",
                "h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=0:aud=insert",
                "-t",
                "4",
                "-movflags",
                "+faststart",
            ])
            .arg(&out);
            let wall_t0 = Instant::now();
            let status = cmd.status().expect("ffmpeg mux");
            let wall = wall_t0.elapsed().as_secs_f64();
            bridge.stop();
            let err = bridge.take_error();
            let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
            let probe = std::process::Command::new(&ffmpeg)
                .args(["-hide_banner", "-i"])
                .arg(&out)
                .args(["-vf", "showinfo", "-an", "-f", "null", "-"])
                .output()
                .expect("probe");
            let p_err = String::from_utf8_lossy(&probe.stderr);
            let i_count = p_err.matches("type:I").count();
            let p_count = p_err.matches("type:P").count();
            let total_f = i_count + p_count;
            let color_line = p_err.lines().find(|l| l.contains("Stream #0:0")).unwrap_or("");
            println!(
                "WGC_BENCH fps={fps} enc='{}' res={}x{} wall={wall:.2}s frames={total_f} (I={i_count}, P={p_count}) bytes={size} err={err:?}\n  {color_line}",
                bridge.encoder_name(),
                bridge.width(),
                bridge.height(),
            );
            assert!(status.success(), "ffmpeg mux failed for {fps} fps");
            assert!(size > 10_000, "output too small for {fps} fps");
            let _ = std::fs::remove_file(&out);
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live Clip-Only D3D11 Input Overlay verification"]
    fn live_clip_only_d3d11_input_overlay_verify() {
        use windows::core::PCWSTR;
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        let ov_mgr = crate::input_overlay::InputOverlayManager::default();
        // Press W (bit 8) + LMB (bit 26) so bright amber pixels appear inside the bottom-left card.
        ov_mgr.publish_clip_only_test_frame(
            (1u64 << 8) | (1u64 << crate::input_overlay::BIT_MOUSE_LMB),
            crate::input_overlay::InputOverlayConfig {
                enabled: true,
                visibility: crate::settings::InputOverlayVisibility::ClipOnly,
                position: crate::settings::InputOverlayPosition::BottomLeft,
                scale_pct: 100,
                opacity_pct: 90,
                target_output_idx: 0,
            },
        );
        let class_w: Vec<u16> = "ClipperInputOverlay\0".encode_utf16().collect();
        let hwnd = unsafe { FindWindowW(PCWSTR(class_w.as_ptr()), None) };
        assert!(
            hwnd.is_err() || hwnd.unwrap().0.is_null(),
            "Clip-Only mode must NOT create a Win32 ClipperInputOverlay window"
        );

        let privacy_flag = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let t0 = Arc::new(AtomicI64::new(0));
        let mut bridge = start_native_capture_bridge(
            NativeCaptureConfig {
                output_idx: 0,
                canvas_override: None,
                fps: 60,
                segment_duration_secs: 1,
                quality_profile: QualityProfile::High,
                codec: VideoCodec::H264,
                draw_mouse: true,
                overlay_source: Some(ov_mgr.frame_source()),
                privacy_masked: Some(Arc::clone(&privacy_flag)),
                privacy_mask_state: None,
            },
            Arc::clone(&stop),
            Arc::clone(&t0),
        )
        .expect("native capture bridge start");

        let out_mp4 = std::env::temp_dir().join("clipper_clip_only_ov_test.mp4");
        let frame_rgb = std::env::temp_dir().join("clipper_clip_only_ov_frame.rgb");
        let status = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "warning",
                "-y",
                "-analyzeduration",
                "100000",
                "-probesize",
                "65536",
                "-fpsprobesize",
                "0",
                "-f",
                "mpegts",
                "-i",
                bridge.url(),
                "-c:v",
                "copy",
                "-fps_mode",
                "passthrough",
                "-t",
                "3",
                "-movflags",
                "+faststart",
            ])
            .arg(&out_mp4)
            .status()
            .expect("ffmpeg record");
        let w = bridge.width();
        let h = bridge.height();
        bridge.stop();
        assert!(status.success(), "ffmpeg mux failed");
        assert!(bridge.take_error().is_none(), "unexpected bridge error");

        // Verify zero decode errors and extract first frame RGB24.
        let decode_check = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-v", "error", "-i"])
            .arg(&out_mp4)
            .args(["-fps_mode", "passthrough", "-f", "null", "-"])
            .output()
            .expect("decode check");
        let dec_err = String::from_utf8_lossy(&decode_check.stderr);
        assert!(decode_check.status.success(), "decode failed: {dec_err}");
        assert!(
            !dec_err.lines().any(|l| {
                let low = l.to_ascii_lowercase();
                low.contains("error while decoding")
                    || low.contains("invalid data")
                    || low.contains("corrupt")
                    || low.contains("non-existing pps")
            }),
            "decode errors: {dec_err}"
        );

        let rgb_ok = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-v", "error", "-y", "-ss", "0.5", "-i"])
            .arg(&out_mp4)
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24"])
            .arg(&frame_rgb)
            .status()
            .expect("extract rgb frame");
        assert!(rgb_ok.success());
        let bytes = std::fs::read(&frame_rgb).expect("read rgb");
        let (ox, oy, ow, oh, _) = crate::input_overlay::compute_frame_overlay_rect(
            w,
            h,
            crate::settings::InputOverlayPosition::BottomLeft,
            100,
            90,
        );
        // Count bright amber-gold pixels (R > 180, G > 110, B < 90) inside the overlay rect!
        let mut amber_hits = 0usize;
        for y in oy.max(0)..(oy + oh).min(h as i32) {
            for x in ox.max(0)..(ox + ow).min(w as i32) {
                let idx = ((y as u32 * w + x as u32) * 3) as usize;
                let (r, g, b) = (bytes[idx], bytes[idx + 1], bytes[idx + 2]);
                if r > 175 && g > 105 && b < 100 {
                    amber_hits += 1;
                }
            }
        }
        println!(
            "CLIP_ONLY_D3D11_OV res={w}x{h} rect=({ox},{oy},{ow}x{oh}) amber_hits={amber_hits} decode_err=0 win32_hwnd=none"
        );
        assert!(
            amber_hits > 150,
            "expected pressed W+LMB amber overlay pixels inside encoded MP4 frame, got {amber_hits}"
        );
        let _ = std::fs::remove_file(&out_mp4);
        let _ = std::fs::remove_file(&frame_rgb);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live D3D11 Privacy Window Mask verification"]
    fn live_d3d11_privacy_mask_verify() {
        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        let mask_state = Arc::new(crate::privacy_mask::PrivacyMaskState::new());
        mask_state.set_rects_for_monitor(
            0,
            vec![crate::privacy_mask::NormalizedMaskRect {
                x0: 0.1,
                y0: 0.1,
                x1: 0.5,
                y1: 0.5,
            }],
        );
        let stop = Arc::new(AtomicBool::new(false));
        let t0 = Arc::new(AtomicI64::new(0));
        let mut bridge = start_native_capture_bridge(
            NativeCaptureConfig {
                output_idx: 0,
                canvas_override: None,
                fps: 60,
                segment_duration_secs: 1,
                quality_profile: QualityProfile::High,
                codec: VideoCodec::H264,
                draw_mouse: true,
                overlay_source: None,
                privacy_masked: None,
                privacy_mask_state: Some(Arc::clone(&mask_state)),
            },
            Arc::clone(&stop),
            Arc::clone(&t0),
        )
        .expect("start native capture bridge");

        let out_mp4 = std::env::temp_dir().join("clipper_privacy_mask_test.mp4");
        let frame_rgb = std::env::temp_dir().join("clipper_privacy_mask_frame.rgb");
        let status = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "warning",
                "-y",
                "-analyzeduration",
                "100000",
                "-probesize",
                "65536",
                "-fpsprobesize",
                "0",
                "-f",
                "mpegts",
                "-i",
                bridge.url(),
                "-c:v",
                "copy",
                "-fps_mode",
                "passthrough",
                "-t",
                "3",
                "-movflags",
                "+faststart",
            ])
            .arg(&out_mp4)
            .status()
            .expect("ffmpeg record");
        let w = bridge.width();
        let h = bridge.height();
        bridge.stop();
        assert!(status.success());
        assert!(bridge.take_error().is_none());

        let dec = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-v", "error", "-i"])
            .arg(&out_mp4)
            .args(["-fps_mode", "passthrough", "-f", "null", "-"])
            .output()
            .expect("decode check");
        let dec_stderr = String::from_utf8_lossy(&dec.stderr);
        assert!(dec.status.success(), "decode failed: {dec_stderr}");
        assert!(
            !dec_stderr.lines().any(|l| {
                let low = l.to_ascii_lowercase();
                low.contains("error while decoding")
                    || low.contains("invalid data")
                    || low.contains("corrupt")
                    || low.contains("non-existing pps")
            }),
            "unexpected h264 decode error: {dec_stderr}"
        );

        let rgb_ok = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-v", "error", "-y", "-ss", "0.5", "-i"])
            .arg(&out_mp4)
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24"])
            .arg(&frame_rgb)
            .status()
            .expect("extract frame");
        assert!(rgb_ok.success());
        let bytes = std::fs::read(&frame_rgb).expect("read rgb");

        let mut max_luma = 0u8;
        let mut checked = 0usize;
        for y in (h * 15 / 100)..(h * 45 / 100) {
            for x in (w * 15 / 100)..(w * 45 / 100) {
                let i = ((y * w + x) * 3) as usize;
                max_luma = max_luma.max(bytes[i]).max(bytes[i + 1]).max(bytes[i + 2]);
                checked += 1;
            }
        }
        println!(
            "PRIVACY_MASK_D3D11 res={w}x{h} checked_px={checked} max_rgb_in_mask={max_luma} restarts=0 decode_err=0"
        );
        assert!(max_luma <= 18, "masked region must be pure black (got max_rgb={max_luma})");
        let _ = std::fs::remove_file(&out_mp4);
        let _ = std::fs::remove_file(&frame_rgb);
    }

    #[test]
    fn computes_aspect_fit_rect_for_mixed_monitors() {
        assert_eq!(compute_aspect_fit_rect(2560, 1440, 2560, 1440), (0, 0, 2560, 1440));
        assert_eq!(compute_aspect_fit_rect(1920, 1080, 2560, 1440), (0, 0, 2560, 1440));
        // Ultrawide 2560x1080 -> 2560x1440 letterboxes vertically (centered, even dims)
        let (l, t, r, b) = compute_aspect_fit_rect(2560, 1080, 2560, 1440);
        assert_eq!((l, r), (0, 2560));
        assert_eq!(t, 180);
        assert_eq!(b - t, 1080);
        // Portrait 1080x1920 -> 2560x1440 pillarboxes horizontally
        let (pl, pt, pr, pb) = compute_aspect_fit_rect(1080, 1920, 2560, 1440);
        assert_eq!((pt, pb), (0, 1440));
        assert!(pl > 0 && pr < 2560 && ((pr - pl) % 2 == 0));
    }

    #[test]
    fn hevc_muxer_uses_stream_type_0x24_and_caches_vps_sps_pps() {
        let mut mux = MpegTsVideoMuxer::new_for_codec(VideoCodec::Hevc);
        // Annex-B HEVC NAL headers: VPS (32 -> 0x40), SPS (33 -> 0x42), PPS (34 -> 0x44), IDR (19 -> 0x26)
        let vps = [0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0xAA];
        let sps = [0x00, 0x00, 0x00, 0x01, 0x42, 0x01, 0xBB];
        let pps = [0x00, 0x00, 0x00, 0x01, 0x44, 0x01, 0xCC];
        let idr = [0x00, 0x00, 0x00, 0x01, 0x26, 0x01, 0xDD];
        let mut kf1 = Vec::new();
        kf1.extend_from_slice(&vps);
        kf1.extend_from_slice(&sps);
        kf1.extend_from_slice(&pps);
        kf1.extend_from_slice(&idr);
        assert!(MpegTsVideoMuxer::is_annex_b_idr_for_codec(VideoCodec::Hevc, &kf1));
        assert!(!MpegTsVideoMuxer::is_annex_b_idr_for_codec(VideoCodec::H264, &idr));
        assert!(mux.ensure_idr_sps_pps(&kf1).is_none()); // already complete

        // Subsequent IDR missing VPS/SPS/PPS gets cached headers prepended cleanly.
        let patched = mux.ensure_idr_sps_pps(&idr).expect("should prepend cached VPS/SPS/PPS");
        assert!(patched.starts_with(&vps));
        assert!(patched.ends_with(&idr));

        let mut out = Vec::new();
        mux.write_frame_real_100ns(&mut out, &kf1, 0, true).unwrap();
        // Second 188-byte TS packet is PMT (PID 0x1000) carrying stream_type 0x24.
        assert_eq!(out[188], 0x47);
        assert_eq!(out[188 + 1], 0x50);
        assert_eq!(out[188 + 2], 0x00);
        assert_eq!(out[188 + 17], 0x24);
    }

    #[test]
    fn h264_annex_b_inserts_sps_pps_after_leading_aud_without_duplicate() {
        let mut mux = MpegTsVideoMuxer::new_for_codec(VideoCodec::H264);
        let aud = [0x00, 0x00, 0x00, 0x01, 0x09, 0xF0];
        let sps = [0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x2A];
        let pps = [0x00, 0x00, 0x00, 0x01, 0x68, 0xEE, 0x3C, 0x80];
        let idr = [0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84];

        // Prime cache with full keyframe.
        let mut kf1 = Vec::new();
        kf1.extend_from_slice(&aud);
        kf1.extend_from_slice(&sps);
        kf1.extend_from_slice(&pps);
        kf1.extend_from_slice(&idr);
        assert!(mux.ensure_idr_sps_pps(&kf1).is_none());

        // IDR starting with AUD but missing SPS/PPS must keep AUD first: [AUD][SPS][PPS][IDR].
        let mut kf2 = Vec::new();
        kf2.extend_from_slice(&aud);
        kf2.extend_from_slice(&idr);
        let patched = mux.ensure_idr_sps_pps(&kf2).expect("must insert SPS/PPS after AUD");
        assert!(patched.starts_with(&aud));
        assert_eq!(&patched[aud.len()..aud.len() + sps.len()], &sps);
        assert_eq!(
            &patched[aud.len() + sps.len()..aud.len() + sps.len() + pps.len()],
            &pps
        );
        assert!(patched.ends_with(&idr));
        // Only one AUD exists in the patched access unit.
        let aud_count = patched
            .windows(aud.len())
            .filter(|w| *w == aud)
            .count();
        assert_eq!(aud_count, 1);
    }

    #[test]
    fn same_monitor_fullscreen_res_change_crops_and_fills_canvas() {
        // Post-hot-swap Display 2 -> Display 1 while CS2 is already in 1280x1024 Exclusive Fullscreen:
        // tex_w/h == active_w/h == 1280x1024, while registry monitor_native == 2560x1440.
        let (src_hs, dst_hs) = compute_video_processor_rects(
            1280, 1024, 1280, 1024, 2560, 1440, 2560, 1440,
        );
        assert_eq!(src_hs, (0, 0, 1280, 1024));
        assert_eq!(dst_hs, (0, 0, 2560, 1440));

        // CS2 1280x1024 4:3 Stretched inside a 1920x1080 texture pool on a 2560x1440 canvas.
        let (src, dst) = compute_video_processor_rects(
            1920, 1080, 1280, 1024, 1920, 1080, 2560, 1440,
        );
        assert_eq!(src, (0, 0, 1280, 1024));
        assert_eq!(dst, (0, 0, 2560, 1440));

        // CS2 1280x1024 inside a 2560x1440 texture pool on a 2560x1440 canvas.
        let (src2, dst2) = compute_video_processor_rects(
            2560, 1440, 1280, 1024, 2560, 1440, 2560, 1440,
        );
        assert_eq!(src2, (0, 0, 1280, 1024));
        assert_eq!(dst2, (0, 0, 2560, 1440));

        // Restored native 2560x1440 desktop.
        let (src3, dst3) = compute_video_processor_rects(
            2560, 1440, 2560, 1440, 2560, 1440, 2560, 1440,
        );
        assert_eq!(src3, (0, 0, 2560, 1440));
        assert_eq!(dst3, (0, 0, 2560, 1440));

        // Native vertical monitor (1080x1920, monitor_native == active) on 2560x1440 canvas
        // must preserve aspect ratio (pillarboxed horizontally).
        let (src_v, dst_v) = compute_video_processor_rects(
            1080, 1920, 1080, 1920, 1080, 1920, 2560, 1440,
        );
        assert_eq!(src_v, (0, 0, 1080, 1920));
        assert_eq!((dst_v.1, dst_v.3), (0, 1440));
        assert!(dst_v.0 > 0 && dst_v.2 < 2560, "native portrait monitor must pillarbox: {dst_v:?}");

        // Different-aspect monitor hot-swap at its native 3440x1440 ultrawide -> 2560x1440 canvas
        // must remain aspect-preserving (letterboxed vertically) instead of stretching.
        let (src4, dst4) = compute_video_processor_rects(
            3440, 1440, 3440, 1440, 3440, 1440, 2560, 1440,
        );
        assert_eq!(src4, (0, 0, 3440, 1440));
        assert_eq!(dst4.0, 0);
        assert_eq!(dst4.2, 2560);
        assert!(dst4.1 > 0 && dst4.3 < 1440, "ultrawide hot-swap must letterbox: {dst4:?}");
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live 6s NativeWgc HEVC capture test verifying bt709 metadata, A/V drift and 0 decode errors"]
    fn live_native_wgc_hevc_verify() {
        if !has_hardware_mft_encoder(VideoCodec::Hevc) {
            println!("HEVC_LIVE | skipped (no hardware HEVC MFT)");
            return;
        }
        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        let ffprobe = ffmpeg.with_file_name(
            ffmpeg
                .file_name()
                .unwrap()
                .to_string_lossy()
                .replace("ffmpeg", "ffprobe"),
        );
        let stop_v = Arc::new(AtomicBool::new(false));
        let stop_a = Arc::new(AtomicBool::new(false));
        let t0 = Arc::new(AtomicI64::new(0));
        let mut bridge = start_native_capture_bridge(
            NativeCaptureConfig {
                output_idx: 0,
                canvas_override: None,
                fps: 60,
                segment_duration_secs: 1,
                quality_profile: QualityProfile::High,
                codec: VideoCodec::Hevc,
                draw_mouse: true,
                overlay_source: None,
                privacy_masked: None,
                privacy_mask_state: None,
            },
            Arc::clone(&stop_v),
            Arc::clone(&t0),
        )
        .expect("start NativeWgc HEVC bridge");

        let mut sys = crate::audio::start_system_audio_bridge(Arc::clone(&stop_a), Arc::clone(&t0))
            .expect("start system audio bridge");

        let out_mp4 = std::env::temp_dir().join("clipper_hevc_live_test.mp4");
        let mut child = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-analyzeduration",
                "100000",
                "-probesize",
                "65536",
                "-fpsprobesize",
                "0",
                "-f",
                "mpegts",
                "-i",
                bridge.url(),
                "-f",
                sys.format().ffmpeg_sample_fmt(),
                "-ar",
                &sys.format().sample_rate.to_string(),
                "-ac",
                &sys.format().channels.to_string(),
                "-i",
                sys.url(),
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-c:v",
                "copy",
                "-fps_mode",
                "passthrough",
                "-bsf:v",
                "hevc_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=0:aud=insert",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-f",
                "mp4",
                "-movflags",
                "+faststart",
            ])
            .arg(&out_mp4)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn ffmpeg hevc");

        std::thread::sleep(Duration::from_secs(6));
        if let Some(mut stdin) = child.stdin.take() {
            let _ = std::io::Write::write_all(&mut stdin, b"q\n");
        }
        stop_v.store(true, Ordering::SeqCst);
        stop_a.store(true, Ordering::SeqCst);
        let status = child.wait().expect("wait ffmpeg hevc");
        bridge.stop();
        sys.stop();
        assert!(status.success(), "ffmpeg hevc failed: {status}");

        let dec = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(&out_mp4)
            .args(["-fps_mode", "passthrough", "-f", "null", "-"])
            .output()
            .unwrap();
        let dec_err_raw = String::from_utf8_lossy(&dec.stderr);
        let dec_errs: Vec<&str> = dec_err_raw
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.contains("non monotonically increasing dts to muxer"))
            .collect();

        let probe_bin = if ffprobe.is_file() { ffprobe } else { ffmpeg.clone() };
        let probe_out = if probe_bin != ffmpeg {
            let o = std::process::Command::new(&probe_bin)
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=codec_name,color_space,color_primaries,color_transfer,duration",
                    "-of",
                    "default=noprint_wrappers=1",
                ])
                .arg(&out_mp4)
                .output()
                .unwrap();
            String::from_utf8_lossy(&o.stdout).into_owned()
        } else {
            let o = std::process::Command::new(&ffmpeg)
                .args(["-hide_banner", "-i"])
                .arg(&out_mp4)
                .output()
                .unwrap();
            String::from_utf8_lossy(&o.stderr).into_owned()
        };

        let mut durations = Vec::new();
        for line in probe_out.lines() {
            if let Some(val) = line.strip_prefix("duration=") {
                if let Ok(d) = val.trim().parse::<f64>() {
                    durations.push(d);
                }
            }
        }
        let drift_ms = if durations.len() >= 2 {
            (durations[0] - durations[1]).abs() * 1000.0
        } else {
            0.0
        };
        println!(
            "HEVC_LIVE | decode_err={} drift={drift_ms:.1}ms | info={}",
            dec_errs.len(),
            probe_out.replace('\n', " ").replace('\r', "")
        );
        assert!(dec.status.success() && dec_errs.is_empty(), "decode_err: {dec_errs:?}");
        assert!(probe_out.contains("hevc"), "missing hevc codec in probe: {probe_out}");
        assert!(probe_out.contains("bt709"), "missing bt709 tag in probe: {probe_out}");
        assert!(drift_ms < 80.0, "HEVC A/V drift too high: {drift_ms:.1}ms");

        let _ = std::fs::remove_file(&out_mp4);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live 6s sparse/low-motion desktop capture test verifying 1.0x real-time speed, monotonic PTS, and 0 decode errors"]
    fn live_sparse_static_desktop_playback_speed_verify() {
        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        let ffprobe = ffmpeg.with_file_name(
            ffmpeg
                .file_name()
                .unwrap()
                .to_string_lossy()
                .replace("ffmpeg", "ffprobe"),
        );
        let stop_v = Arc::new(AtomicBool::new(false));
        let stop_a = Arc::new(AtomicBool::new(false));
        let t0 = Arc::new(AtomicI64::new(0));
        let mut bridge = start_native_capture_bridge(
            NativeCaptureConfig {
                output_idx: 0,
                canvas_override: None,
                fps: 60,
                segment_duration_secs: 1,
                quality_profile: QualityProfile::High,
                codec: VideoCodec::H264,
                draw_mouse: true,
                overlay_source: None,
                privacy_masked: None,
                privacy_mask_state: None,
            },
            Arc::clone(&stop_v),
            Arc::clone(&t0),
        )
        .expect("start NativeWgc H.264");
        let mut sys = crate::audio::start_system_audio_bridge(Arc::clone(&stop_a), Arc::clone(&t0))
            .expect("start WASAPI");

        let out_mp4 = std::env::temp_dir().join("clipper_sparse_speed_live_test.mp4");
        let _ = std::fs::remove_file(&out_mp4);
        let mut child = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-analyzeduration",
                "100000",
                "-probesize",
                "65536",
                "-fpsprobesize",
                "0",
                "-f",
                "mpegts",
                "-i",
                bridge.url(),
                "-f",
                sys.format().ffmpeg_sample_fmt(),
                "-ar",
                &sys.format().sample_rate.to_string(),
                "-ac",
                &sys.format().channels.to_string(),
                "-i",
                sys.url(),
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-c:v",
                "copy",
                "-fps_mode",
                "passthrough",
                "-bsf:v",
                "h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=0:aud=insert",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-f",
                "mp4",
                "-movflags",
                "+faststart",
            ])
            .arg(&out_mp4)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn ffmpeg sparse");

        std::thread::sleep(Duration::from_secs(6));
        if let Some(mut stdin) = child.stdin.take() {
            let _ = std::io::Write::write_all(&mut stdin, b"q\n");
        }
        stop_v.store(true, Ordering::SeqCst);
        stop_a.store(true, Ordering::SeqCst);
        let status = child.wait().expect("wait ffmpeg sparse");
        bridge.stop();
        sys.stop();
        assert!(status.success(), "ffmpeg sparse failed: {status}");

        let dec = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(&out_mp4)
            .args(["-fps_mode", "passthrough", "-f", "null", "-"])
            .output()
            .unwrap();
        let dec_err_raw = String::from_utf8_lossy(&dec.stderr);
        let dec_errs: Vec<&str> = dec_err_raw
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.contains("non monotonically increasing dts to muxer"))
            .collect();

        let ffprobe_bin = if ffprobe.is_file() {
            ffprobe
        } else {
            std::path::PathBuf::from("ffprobe")
        };
        let dur_out = std::process::Command::new(&ffprobe_bin)
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type,duration,avg_frame_rate,nb_frames",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(&out_mp4)
            .output()
            .unwrap();
        let dur_text = String::from_utf8_lossy(&dur_out.stdout);
        let durs: Vec<f64> = dur_text
            .lines()
            .filter_map(|l| l.strip_prefix("duration="))
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        assert!(durs.len() >= 2, "expected video + audio durations: {dur_text}");
        let vid_dur = durs[0];
        let aud_dur = durs[1];
        let ratio = vid_dur / aud_dur.max(0.001);

        let pkt_out = std::process::Command::new(&ffprobe_bin)
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "packet=pts_time",
                "-of",
                "csv=p=0",
            ])
            .arg(&out_mp4)
            .output()
            .unwrap();
        let mut prev_pts: Option<f64> = None;
        let mut nonmono = 0usize;
        let mut count = 0usize;
        let mut max_dt = 0.0f64;
        for line in String::from_utf8_lossy(&pkt_out.stdout).lines() {
            if let Ok(pts) = line.trim().parse::<f64>() {
                if let Some(prev) = prev_pts {
                    let dt = pts - prev;
                    if dt <= 0.0 {
                        nonmono += 1;
                    }
                    if dt > max_dt {
                        max_dt = dt;
                    }
                }
                prev_pts = Some(pts);
                count += 1;
            }
        }

        println!(
            "SPARSE_LIVE | vid={vid_dur:.3}s aud={aud_dur:.3}s ratio={ratio:.4} pkts={count} avg_fps={:.1} nonmono={nonmono} max_dt={max_dt:.3}s decode_err={}",
            count as f64 / vid_dur.max(0.001),
            dec_errs.len()
        );
        assert!(dec.status.success() && dec_errs.is_empty(), "decode_err: {dec_errs:?}");
        assert_eq!(nonmono, 0, "video PTS must be strictly monotonic");
        assert!((0.985..=1.015).contains(&ratio), "video/audio speed ratio out of range: {ratio}");
        assert!((vid_dur - aud_dur).abs() < 0.080, "A/V drift too high: {:.1}ms", (vid_dur - aud_dur).abs() * 1000.0);

        let _ = std::fs::remove_file(&out_mp4);
    }
}
