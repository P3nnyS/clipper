use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub is_float: bool,
    pub bits_per_sample: u16,
}

impl AudioFormat {
    pub fn ffmpeg_sample_fmt(self) -> &'static str {
        if self.is_float && self.bits_per_sample == 32 {
            "f32le"
        } else {
            "s16le"
        }
    }

    pub fn bytes_per_frame(self) -> usize {
        let bytes_per_sample = if self.is_float && self.bits_per_sample == 32 {
            4
        } else {
            2
        };
        usize::from(self.channels) * bytes_per_sample
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioAvailability {
    pub system_audio_available: bool,
    pub mic_audio_available: bool,
}

pub struct AudioBridge {
    url: String,
    format: AudioFormat,
    handle: Option<JoinHandle<()>>,
    stop_flag: Arc<AtomicBool>,
}

impl AudioBridge {
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AudioBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ptr;

    use windows::Win32::Media::Audio::{
        eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED,
    };

    const WAVE_FORMAT_PCM: u16 = 1;
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
    // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: {00000003-0000-0010-8000-00aa00389b71}
    const SUBTYPE_IEEE_FLOAT_BYTES: [u8; 16] = [
        0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b,
        0x71,
    ];
    const REFTIMES_PER_200MS: i64 = 2_000_000;
    const BATCH_DURATION: Duration = Duration::from_millis(30);
    const POLL_SLEEP: Duration = Duration::from_millis(15);

    struct ComGuard;

    impl ComGuard {
        fn init_mta() -> Self {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            Self
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }

    struct RawMixFormat {
        ptr: *mut WAVEFORMATEX,
        format: AudioFormat,
        src_is_float: bool,
        src_bits: u16,
    }

    impl Drop for RawMixFormat {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                unsafe {
                    CoTaskMemFree(Some(self.ptr.cast()));
                }
            }
        }
    }

    unsafe fn parse_mix_format(ptr: *mut WAVEFORMATEX) -> Result<RawMixFormat, String> {
        if ptr.is_null() {
            return Err("WASAPI mix format returned null.".to_string());
        }
        let wf = &*ptr;
        let channels = wf.nChannels.max(1);
        let sample_rate = wf.nSamplesPerSec.max(8_000);
        let src_bits = wf.wBitsPerSample;

        let src_is_float = if wf.wFormatTag == WAVE_FORMAT_IEEE_FLOAT {
            true
        } else if wf.wFormatTag == WAVE_FORMAT_PCM {
            false
        } else if wf.wFormatTag == WAVE_FORMAT_EXTENSIBLE && wf.cbSize >= 22 {
            // SubFormat GUID sits at offset 24 inside WAVEFORMATEXTENSIBLE (after 18-byte WAVEFORMATEX + 6 bytes).
            let subformat_ptr = (ptr as *const u8).add(24);
            let subformat = std::slice::from_raw_parts(subformat_ptr, 16);
            subformat == SUBTYPE_IEEE_FLOAT_BYTES
        } else {
            false
        };

        let out_is_float = src_is_float && src_bits == 32;
        let out_bits = if out_is_float { 32 } else { 16 };

        Ok(RawMixFormat {
            ptr,
            format: AudioFormat {
                sample_rate,
                channels,
                is_float: out_is_float,
                bits_per_sample: out_bits,
            },
            src_is_float,
            src_bits,
        })
    }

    unsafe fn open_default_client(loopback: bool) -> Result<(IAudioClient, RawMixFormat), String> {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|err| format!("Failed to create MMDeviceEnumerator: {err}"))?;

        let data_flow = if loopback { eRender } else { eCapture };
        let device = enumerator
            .GetDefaultAudioEndpoint(data_flow, eConsole)
            .map_err(|err| {
                if loopback {
                    format!("Default system audio output not found: {err}")
                } else {
                    format!("Default microphone not found: {err}")
                }
            })?;

        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|err| format!("Failed to activate IAudioClient: {err}"))?;

        let format_ptr = client
            .GetMixFormat()
            .map_err(|err| format!("WASAPI GetMixFormat error: {err}"))?;
        let raw_fmt = parse_mix_format(format_ptr)?;

        let stream_flags = if loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            0
        };

        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                stream_flags,
                REFTIMES_PER_200MS,
                0,
                raw_fmt.ptr,
                None,
            )
            .map_err(|err| format!("WASAPI Initialize error: {err}"))?;

        Ok((client, raw_fmt))
    }

    pub fn probe_audio_devices() -> AudioAvailability {
        let _com = ComGuard::init_mta();
        let system_audio_available = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .and_then(|e| e.GetDefaultAudioEndpoint(eRender, eConsole))
                .is_ok()
        };
        let mic_audio_available = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .and_then(|e| e.GetDefaultAudioEndpoint(eCapture, eConsole))
                .is_ok()
        };
        AudioAvailability {
            system_audio_available,
            mic_audio_available,
        }
    }

    /// Probes default mix format quickly before spawning FFmpeg so exact `-ar`/`-ac`/`-f` args match.
    pub fn probe_endpoint_format(loopback: bool) -> Result<AudioFormat, String> {
        let _com = ComGuard::init_mta();
        let (_client, raw_fmt) = unsafe { open_default_client(loopback)? };
        Ok(raw_fmt.format)
    }

    fn convert_packet_bytes(
        data: *const u8,
        frames: usize,
        raw_fmt: &RawMixFormat,
        out: &mut Vec<u8>,
    ) {
        let samples = frames * usize::from(raw_fmt.format.channels);
        if raw_fmt.format.is_float {
            let byte_len = samples * 4;
            let slice = unsafe { std::slice::from_raw_parts(data, byte_len) };
            out.extend_from_slice(slice);
            return;
        }

        if !raw_fmt.src_is_float && raw_fmt.src_bits == 16 {
            let byte_len = samples * 2;
            let slice = unsafe { std::slice::from_raw_parts(data, byte_len) };
            out.extend_from_slice(slice);
            return;
        }

        // Convert 24-bit/32-bit integer or non-standard float PCM to s16le cleanly.
        let src_bytes_per_sample = usize::from(raw_fmt.src_bits / 8).max(1);
        for i in 0..samples {
            let sample_ptr = unsafe { data.add(i * src_bytes_per_sample) };
            let s16: i16 = match (raw_fmt.src_is_float, raw_fmt.src_bits) {
                (true, 32) => {
                    let f = unsafe { (sample_ptr as *const f32).read_unaligned() };
                    (f.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
                }
                (false, 32) => {
                    let v = unsafe { (sample_ptr as *const i32).read_unaligned() };
                    (v >> 16) as i16
                }
                (false, 24) => {
                    let b0 = unsafe { *sample_ptr } as i32;
                    let b1 = unsafe { *sample_ptr.add(1) } as i32;
                    let b2 = unsafe { *sample_ptr.add(2) as i8 } as i32;
                    let v = (b2 << 16) | (b1 << 8) | b0;
                    (v >> 8) as i16
                }
                _ => 0,
            };
            out.extend_from_slice(&s16.to_le_bytes());
        }
    }

    pub fn start_bridge(
        loopback: bool,
        stop_flag: Arc<AtomicBool>,
        session_t0_100ns: Arc<AtomicI64>,
    ) -> Result<AudioBridge, String> {
        let format = probe_endpoint_format(loopback)?;
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|err| format!("Failed to open audio loopback socket: {err}"))?;
        let port = listener
            .local_addr()
            .map_err(|err| format!("Failed to read socket port: {err}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|err| format!("Failed to set socket nonblocking: {err}"))?;

        let thread_stop = Arc::clone(&stop_flag);
        let thread_name = if loopback {
            "clipper-wasapi-loopback"
        } else {
            "clipper-wasapi-mic"
        };

        let handle = thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || {
                let _com = ComGuard::init_mta();
                crate::power::boost_realtime_capture_thread();

                // Wait for FFmpeg to connect (bounded timeout so orphaned threads never linger).
                let accept_deadline = Instant::now() + Duration::from_secs(10);
                let mut stream = loop {
                    if thread_stop.load(Ordering::Relaxed) || Instant::now() >= accept_deadline {
                        return;
                    }
                    match listener.accept() {
                        Ok((stream, _addr)) => break stream,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => return,
                    }
                };
                drop(listener);
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(false);
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

                let write_pcm_resilient = |s: &mut std::net::TcpStream, data: &[u8]| -> bool {
                    let mut written = 0usize;
                    while written < data.len() {
                        if thread_stop.load(Ordering::Relaxed) {
                            return false;
                        }
                        match s.write(&data[written..]) {
                            Ok(0) => return false,
                            Ok(n) => written += n,
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    std::io::ErrorKind::WouldBlock
                                        | std::io::ErrorKind::TimedOut
                                        | std::io::ErrorKind::Interrupted
                                ) =>
                            {
                                continue;
                            }
                            Err(e) => {
                                crate::logger::warn(&format!(
                                    "Audio bridge ({thread_name}) stopped on write error: {e}"
                                ));
                                return false;
                            }
                        }
                    }
                    true
                };

                let Ok((client, raw_fmt)) = (unsafe { open_default_client(loopback) }) else {
                    return;
                };
                let Ok(capture): Result<IAudioCaptureClient, _> = (unsafe { client.GetService() })
                else {
                    return;
                };
                if unsafe { client.Start() }.is_err() {
                    return;
                }

                // Pre-allocate batch & silence buffers outside the capture loop to avoid steady-state allocations.
                let frame_bytes = raw_fmt.format.bytes_per_frame();
                let batch_frames =
                    ((raw_fmt.format.sample_rate as u64 * BATCH_DURATION.as_millis() as u64)
                        / 1000)
                        .max(1) as usize;
                let batch_bytes = batch_frames * frame_bytes;
                let max_pad_frames = batch_frames * 4;
                let mut send_buf = Vec::with_capacity(batch_bytes * 4);
                let silence_buf = vec![0u8; max_pad_frames * frame_bytes];
                let mut last_packet_at = Instant::now();
                let now_100ns = crate::power::qpc_now_100ns();
                let t0_100ns = crate::power::anchor_session_t0(&session_t0_100ns, now_100ns);
                let mut total_frames_sent: u64 = 0;

                // If another stream (e.g. NativeWgc video) anchored t0 earlier, prepend exact
                // silence so raw PCM sample 0 aligns directly to the shared QPC origin.
                let gap_100ns = (now_100ns - t0_100ns).clamp(0, 20_000_000);
                if gap_100ns >= 100_000 {
                    let mut gap_frames =
                        ((gap_100ns as u128 * u128::from(raw_fmt.format.sample_rate)) / 10_000_000)
                            as usize;
                    while gap_frames > 0 && !thread_stop.load(Ordering::Relaxed) {
                        let chunk = gap_frames.min(max_pad_frames);
                        let bytes = chunk * frame_bytes;
                        if !write_pcm_resilient(&mut stream, &silence_buf[..bytes]) {
                            let _ = unsafe { client.Stop() };
                            return;
                        }
                        total_frames_sent += chunk as u64;
                        gap_frames -= chunk;
                    }
                }

                while !thread_stop.load(Ordering::Relaxed) {
                    let mut read_any = false;
                    loop {
                        let packet_frames = match unsafe { capture.GetNextPacketSize() } {
                            Ok(frames) => frames,
                            Err(_) => break,
                        };
                        if packet_frames == 0 {
                            break;
                        }

                        let mut data_ptr: *mut u8 = ptr::null_mut();
                        let mut frames_read: u32 = 0;
                        let mut flags: u32 = 0;

                        if unsafe {
                            capture.GetBuffer(
                                &mut data_ptr,
                                &mut frames_read,
                                &mut flags,
                                None,
                                None,
                            )
                        }
                        .is_err()
                        {
                            break;
                        }

                        let frames_usize = frames_read as usize;
                        let is_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0
                            || data_ptr.is_null();
                        if is_silent {
                            let new_len = send_buf.len() + frames_usize * frame_bytes;
                            send_buf.resize(new_len, 0);
                        } else {
                            convert_packet_bytes(
                                data_ptr.cast_const(),
                                frames_usize,
                                &raw_fmt,
                                &mut send_buf,
                            );
                        }

                        let _ = unsafe { capture.ReleaseBuffer(frames_read) };
                        last_packet_at = Instant::now();
                        read_any = true;
                    }

                    // Fill real-time silence against the shared QPC clock when render endpoint stops emitting packets.
                    if !read_any && last_packet_at.elapsed() >= BATCH_DURATION {
                        let buffered_frames = (send_buf.len() / frame_bytes) as u64;
                        let elapsed_100ns =
                            (crate::power::qpc_now_100ns() - t0_100ns).max(0) as u128;
                        let expected_frames =
                            ((elapsed_100ns * u128::from(raw_fmt.format.sample_rate)) / 10_000_000)
                                as u64;
                        let deficit = expected_frames
                            .saturating_sub(total_frames_sent + buffered_frames);
                        let pad_frames = (deficit as usize).min(max_pad_frames);
                        if pad_frames > 0 {
                            let pad_bytes = pad_frames * frame_bytes;
                            send_buf.extend_from_slice(&silence_buf[..pad_bytes]);
                        }
                    }

                    // Flush in larger 30 ms chunks to cut TCP syscall and FFmpeg demuxer overhead.
                    if send_buf.len() >= batch_bytes {
                        let frames_in_chunk = (send_buf.len() / frame_bytes) as u64;
                        if !write_pcm_resilient(&mut stream, &send_buf) {
                            let _ = unsafe { client.Stop() };
                            return;
                        }
                        send_buf.clear();
                        total_frames_sent += frames_in_chunk;
                    }

                    thread::sleep(POLL_SLEEP);
                }

                let _ = unsafe { client.Stop() };
            })
            .map_err(|err| format!("Failed to start audio capture thread: {err}"))?;

        Ok(AudioBridge {
            url: format!("tcp://127.0.0.1:{port}"),
            format,
            handle: Some(handle),
            stop_flag,
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn probe_audio_devices() -> AudioAvailability {
        AudioAvailability::default()
    }

    pub fn start_bridge(
        _loopback: bool,
        _stop_flag: Arc<AtomicBool>,
        _session_t0_100ns: Arc<AtomicI64>,
    ) -> Result<AudioBridge, String> {
        Err("WASAPI is only supported on Windows.".to_string())
    }
}

pub fn probe_audio_devices() -> AudioAvailability {
    imp::probe_audio_devices()
}

pub fn start_system_audio_bridge(
    stop_flag: Arc<AtomicBool>,
    session_t0_100ns: Arc<AtomicI64>,
) -> Result<AudioBridge, String> {
    imp::start_bridge(true, stop_flag, session_t0_100ns)
}

pub fn start_mic_audio_bridge(
    stop_flag: Arc<AtomicBool>,
    session_t0_100ns: Arc<AtomicI64>,
) -> Result<AudioBridge, String> {
    imp::start_bridge(false, stop_flag, session_t0_100ns)
}
