use std::f32::consts::PI;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

#[cfg(windows)]
#[link(name = "winmm")]
extern "system" {
    fn PlaySoundW(psz_sound: *const u8, hmod: *mut core::ffi::c_void, fdw_sound: u32) -> i32;
}

#[cfg(windows)]
const SND_ASYNC: u32 = 0x0001;
#[cfg(windows)]
const SND_NODEFAULT: u32 = 0x0002;
#[cfg(windows)]
const SND_MEMORY: u32 = 0x0004;

/// Generates the built-in crisp two-note chime WAV (16-bit mono PCM @ 44.1 kHz).
pub fn build_default_chime_wav() -> Vec<u8> {
    let sample_rate: u32 = 44_100;
    let duration_secs: f32 = 0.28;
    let total_samples = (sample_rate as f32 * duration_secs) as usize;
    let mut pcm = Vec::with_capacity(total_samples * 2);

    for i in 0..total_samples {
        let t = i as f32 / sample_rate as f32;
        let sample = if t < 0.095 {
            let env = (t / 0.008).min(1.0) * (-t * 16.0).exp();
            (2.0 * PI * 880.0 * t).sin() * env * 0.22
        } else {
            let t2 = t - 0.095;
            let env = (t2 / 0.008).min(1.0) * (-t2 * 13.0).exp();
            (2.0 * PI * 1174.66 * t2).sin() * env * 0.24
        };
        let s16 = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        pcm.extend_from_slice(&s16.to_le_bytes());
    }

    let data_size = pcm.len() as u32;
    let file_size = 36 + data_size;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&file_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    wav.extend_from_slice(&pcm);
    wav
}

const KSDATAFORMAT_SUBTYPE_PCM: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: [u8; 16] = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WavSampleEncoding {
    PcmU8,
    PcmI16,
    PcmI24,
    PcmI32,
    Float32,
}

/// Scales samples inside a PCM/IEEE-float WAV buffer by `volume_pct` (0..=200%)
/// with clamping protection to prevent wrap-around distortion. Always validates
/// format headers even when `volume_pct == 100`.
pub fn scale_wav_volume(raw_wav: &[u8], volume_pct: u32) -> Result<Vec<u8>, String> {
    if raw_wav.len() < 44 || &raw_wav[0..4] != b"RIFF" || &raw_wav[8..12] != b"WAVE" {
        return Err("Invalid WAV file (missing RIFF/WAVE header).".to_string());
    }

    let mut out = raw_wav.to_vec();
    let gain = (volume_pct.min(200) as f32) / 100.0;
    let mut pos = 12usize;
    let mut audio_format: Option<u16> = None;
    let mut bits_per_sample: Option<u16> = None;
    let mut subformat_guid: Option<[u8; 16]> = None;
    let mut data_range: Option<(usize, usize)> = None;

    while pos + 8 <= out.len() {
        let chunk_id = &out[pos..pos + 4];
        let chunk_size = u32::from_le_bytes([
            out[pos + 4],
            out[pos + 5],
            out[pos + 6],
            out[pos + 7],
        ]) as usize;
        let payload_start = pos + 8;
        let payload_end = payload_start.saturating_add(chunk_size).min(out.len());

        if chunk_id == b"fmt " && payload_end - payload_start >= 16 {
            audio_format = Some(u16::from_le_bytes([
                out[payload_start],
                out[payload_start + 1],
            ]));
            bits_per_sample = Some(u16::from_le_bytes([
                out[payload_start + 14],
                out[payload_start + 15],
            ]));
            if payload_end - payload_start >= 40 {
                let mut guid = [0u8; 16];
                guid.copy_from_slice(&out[payload_start + 24..payload_start + 40]);
                subformat_guid = Some(guid);
            }
        } else if chunk_id == b"data" {
            data_range = Some((payload_start, payload_end));
        }

        let padded_size = chunk_size + (chunk_size & 1);
        pos = match payload_start.checked_add(padded_size) {
            Some(next) if next > pos => next,
            _ => break,
        };
    }

    let (start, end) =
        data_range.ok_or_else(|| "WAV file missing 'data' chunk.".to_string())?;

    let encoding = match (audio_format, bits_per_sample) {
        (Some(1), Some(8)) => WavSampleEncoding::PcmU8,
        (Some(1), Some(16)) => WavSampleEncoding::PcmI16,
        (Some(1), Some(24)) => WavSampleEncoding::PcmI24,
        (Some(1), Some(32)) => WavSampleEncoding::PcmI32,
        (Some(3), Some(32)) => WavSampleEncoding::Float32,
        (Some(0xFFFE), Some(bits)) => match (subformat_guid, bits) {
            (Some(g), 8) if g == KSDATAFORMAT_SUBTYPE_PCM => WavSampleEncoding::PcmU8,
            (Some(g), 16) if g == KSDATAFORMAT_SUBTYPE_PCM => WavSampleEncoding::PcmI16,
            (Some(g), 24) if g == KSDATAFORMAT_SUBTYPE_PCM => WavSampleEncoding::PcmI24,
            (Some(g), 32) if g == KSDATAFORMAT_SUBTYPE_PCM => WavSampleEncoding::PcmI32,
            (Some(g), 32) if g == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT => WavSampleEncoding::Float32,
            _ => {
                return Err(
                    "Unsupported WAVE_FORMAT_EXTENSIBLE subtype or bit depth.".to_string()
                );
            }
        },
        _ => {
            return Err(
                "Unsupported WAV format (use 8/16/24/32-bit PCM or 32-bit float).".to_string()
            );
        }
    };

    if volume_pct == 100 {
        return Ok(out);
    }

    match encoding {
        WavSampleEncoding::PcmU8 => {
            for b in &mut out[start..end] {
                let centered = (*b as f32) - 128.0;
                *b = (centered * gain + 128.0).round().clamp(0.0, 255.0) as u8;
            }
        }
        WavSampleEncoding::PcmI16 => {
            let mut i = start;
            while i + 2 <= end {
                let sample = i16::from_le_bytes([out[i], out[i + 1]]) as f32;
                let scaled = (sample * gain).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                let bytes = scaled.to_le_bytes();
                out[i] = bytes[0];
                out[i + 1] = bytes[1];
                i += 2;
            }
        }
        WavSampleEncoding::PcmI24 => {
            const MIN_I24: f64 = -8_388_608.0;
            const MAX_I24: f64 = 8_388_607.0;
            let g = (volume_pct.min(200) as f64) / 100.0;
            let mut i = start;
            while i + 3 <= end {
                let raw = ((out[i] as i32)
                    | ((out[i + 1] as i32) << 8)
                    | ((out[i + 2] as i32) << 16))
                    << 8
                    >> 8;
                let scaled = ((raw as f64) * g).round().clamp(MIN_I24, MAX_I24) as i32;
                let bytes = scaled.to_le_bytes();
                out[i] = bytes[0];
                out[i + 1] = bytes[1];
                out[i + 2] = bytes[2];
                i += 3;
            }
        }
        WavSampleEncoding::PcmI32 => {
            let g = (volume_pct.min(200) as f64) / 100.0;
            let mut i = start;
            while i + 4 <= end {
                let sample = i32::from_le_bytes([out[i], out[i + 1], out[i + 2], out[i + 3]]);
                let scaled =
                    ((sample as f64) * g).round().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
                out[i..i + 4].copy_from_slice(&scaled.to_le_bytes());
                i += 4;
            }
        }
        WavSampleEncoding::Float32 => {
            let mut i = start;
            while i + 4 <= end {
                let sample = f32::from_le_bytes([out[i], out[i + 1], out[i + 2], out[i + 3]]);
                let scaled = (sample * gain).clamp(-1.0, 1.0);
                out[i..i + 4].copy_from_slice(&scaled.to_le_bytes());
                i += 4;
            }
        }
    }

    Ok(out)
}

pub fn validate_custom_sound_path(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if crate::settings::is_unc_path(trimmed) {
        return Err("Network UNC paths are not allowed for custom sound files.".to_string());
    }
    let path = Path::new(trimmed);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if ext.as_deref() != Some("wav") {
        return Err("Only .wav files are supported for custom confirmation sounds.".to_string());
    }
    Ok(())
}

fn load_wav_bytes(custom_path: &str) -> Result<Vec<u8>, String> {
    let trimmed = custom_path.trim();
    if trimmed.is_empty() {
        static DEFAULT_WAV: OnceLock<Vec<u8>> = OnceLock::new();
        return Ok(DEFAULT_WAV.get_or_init(build_default_chime_wav).clone());
    }

    validate_custom_sound_path(trimmed)?;
    let path = Path::new(trimmed);
    let meta = std::fs::metadata(path)
        .map_err(|_| format!("Custom sound file not found: {trimmed}"))?;
    if !meta.is_file() {
        return Err(format!("Custom sound file not found: {trimmed}"));
    }
    if meta.len() > 10 * 1024 * 1024 {
        return Err("Custom WAV file is too large (max 10 MB).".to_string());
    }
    std::fs::read(path).map_err(|err| format!("Failed to load sound file: {err}"))
}

/// Plays the built-in chime or custom `.wav` asynchronously scaled by `volume_pct`.
/// Keeps the active WAV buffer alive in static storage while `PlaySoundW(SND_ASYNC)` reads it.
pub fn play_clip_sound(volume_pct: u32, custom_path: &str) -> Result<(), String> {
    if volume_pct == 0 {
        return Ok(());
    }

    let raw = match load_wav_bytes(custom_path) {
        Ok(bytes) => bytes,
        Err(err) => {
            // If a custom WAV moved/broke during hotkey capture, fall back cleanly to default chime.
            if !custom_path.trim().is_empty() {
                return Err(err);
            }
            build_default_chime_wav()
        }
    };
    let scaled = scale_wav_volume(&raw, volume_pct)?;

    #[cfg(windows)]
    {
        static ACTIVE_BUFFER: OnceLock<Mutex<Option<Vec<u8>>>> = OnceLock::new();
        let store = ACTIVE_BUFFER.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = store.lock() {
            // Stop previous async playback before replacing the backing memory buffer.
            unsafe {
                let _ = PlaySoundW(core::ptr::null(), core::ptr::null_mut(), 0);
            }
            *guard = Some(scaled);
            if let Some(ref buf) = *guard {
                unsafe {
                    let _ = PlaySoundW(
                        buf.as_ptr(),
                        core::ptr::null_mut(),
                        SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
                    );
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = scaled;
    }

    Ok(())
}

/// Best-effort chime trigger for clip capture; falls back to built-in chime if custom file fails.
pub fn play_clip_saved_chime(volume_pct: u32, custom_path: &str) {
    if play_clip_sound(volume_pct, custom_path).is_err() && !custom_path.trim().is_empty() {
        let _ = play_clip_sound(volume_pct, "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_16bit_pcm_wav_with_clamping_protection() {
        let wav = build_default_chime_wav();
        let doubled = scale_wav_volume(&wav, 200).unwrap();
        let silenced = scale_wav_volume(&wav, 0).unwrap();
        assert_eq!(wav.len(), doubled.len());
        assert_eq!(wav.len(), silenced.len());

        // Check sample data region (offset 44+) is silenced at 0%
        assert!(silenced[44..].iter().all(|&b| b == 0));

        // Verify clamping when sample is near i16::MAX
        let mut loud = build_default_chime_wav();
        let max_bytes = (30_000i16).to_le_bytes();
        loud[44] = max_bytes[0];
        loud[45] = max_bytes[1];
        let clamped = scale_wav_volume(&loud, 200).unwrap();
        let val = i16::from_le_bytes([clamped[44], clamped[45]]);
        assert_eq!(val, i16::MAX);
    }

    #[test]
    fn rejects_non_wav_payload() {
        assert!(scale_wav_volume(b"not a valid wav file", 100).is_err());
    }

    fn build_wav(format_tag: u16, bits: u16, guid: Option<[u8; 16]>, data: &[u8]) -> Vec<u8> {
        let fmt_size: u32 = if guid.is_some() { 40 } else { 16 };
        let byte_rate = 48_000u32 * (bits as u32 / 8);
        let block_align = bits / 8;
        let riff_size = 4 + (8 + fmt_size) + (8 + data.len() as u32);
        let mut wav = Vec::with_capacity((8 + riff_size) as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&riff_size.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&fmt_size.to_le_bytes());
        wav.extend_from_slice(&format_tag.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&bits.to_le_bytes());
        if let Some(g) = guid {
            wav.extend_from_slice(&22u16.to_le_bytes()); // cbSize
            wav.extend_from_slice(&bits.to_le_bytes()); // wValidBitsPerSample
            wav.extend_from_slice(&1u32.to_le_bytes()); // dwChannelMask
            wav.extend_from_slice(&g);
        }
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(data);
        wav
    }

    #[test]
    fn scales_24bit_pcm_wav_and_clamps() {
        let mut data = Vec::new();
        let pos_sample: i32 = 1_000_000;
        let hot_sample: i32 = 7_000_000;
        let neg_sample: i32 = -5_000_000;
        for s in [pos_sample, hot_sample, neg_sample] {
            let b = s.to_le_bytes();
            data.extend_from_slice(&[b[0], b[1], b[2]]);
        }
        let wav = build_wav(1, 24, None, &data);
        let scaled = scale_wav_volume(&wav, 150).unwrap();
        let start = 44;
        let read_i24 = |off: usize| -> i32 {
            ((scaled[off] as i32)
                | ((scaled[off + 1] as i32) << 8)
                | ((scaled[off + 2] as i32) << 16))
                << 8
                >> 8
        };
        assert_eq!(read_i24(start), 1_500_000);
        assert_eq!(read_i24(start + 3), 8_388_607);
        assert_eq!(read_i24(start + 6), -7_500_000);
    }

    #[test]
    fn distinguishes_32bit_extensible_float_vs_integer_pcm() {
        let float_data = 0.4f32.to_le_bytes();
        let wav_f = build_wav(0xFFFE, 32, Some(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT), &float_data);
        let scaled_f = scale_wav_volume(&wav_f, 200).unwrap();
        let val_f = f32::from_le_bytes(scaled_f[68..72].try_into().unwrap());
        assert!((val_f - 0.8).abs() < 1e-5);

        let int_data = 1_000_000_000i32.to_le_bytes();
        let wav_i = build_wav(0xFFFE, 32, Some(KSDATAFORMAT_SUBTYPE_PCM), &int_data);
        let scaled_i = scale_wav_volume(&wav_i, 150).unwrap();
        let val_i = i32::from_le_bytes(scaled_i[68..72].try_into().unwrap());
        assert_eq!(val_i, 1_500_000_000);

        // Unsupported format must fail even at volume_pct == 100.
        let bad_wav = build_wav(7, 16, None, &[0u8; 4]);
        assert!(scale_wav_volume(&bad_wav, 100).is_err());
    }
}
