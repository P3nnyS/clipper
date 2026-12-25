use std::f32::consts::PI;

#[cfg(windows)]
use std::sync::OnceLock;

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

/// Generates a crisp, subtle two-note chime WAV in memory (no external audio assets needed).
#[cfg(windows)]
fn build_clip_saved_wav() -> Vec<u8> {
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
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // AudioFormat = PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // Mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // ByteRate
    wav.extend_from_slice(&2u16.to_le_bytes()); // BlockAlign
    wav.extend_from_slice(&16u16.to_le_bytes()); // BitsPerSample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    wav.extend_from_slice(&pcm);
    wav
}

/// Plays a gentle non-blocking notification chime when a clip is saved.
pub fn play_clip_saved_chime() {
    #[cfg(windows)]
    {
        static CHIME_WAV: OnceLock<Vec<u8>> = OnceLock::new();
        let wav = CHIME_WAV.get_or_init(build_clip_saved_wav);
        unsafe {
            let _ = PlaySoundW(
                wav.as_ptr(),
                core::ptr::null_mut(),
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = PI;
    }
}
