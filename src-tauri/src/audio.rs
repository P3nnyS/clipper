use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

pub const MIC_LEVEL_EVENT: &str = "mic-level";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

    pub fn is_compatible_with(self, other: AudioFormat) -> bool {
        self.sample_rate == other.sample_rate
            && self.channels == other.channels
            && self.is_float == other.is_float
            && self.bits_per_sample == other.bits_per_sample
    }
}

/// Returns `true` only when `CoInitializeEx` returned `S_OK` (0) or `S_FALSE` (1).
/// Never call `CoUninitialize` after `RPC_E_CHANGED_MODE` or any failure HRESULT.
pub(crate) fn should_uninitialize_com(hresult_code: i32) -> bool {
    hresult_code == 0 || hresult_code == 1
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioAvailability {
    pub system_audio_available: bool,
    pub mic_audio_available: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MicLevelPayload {
    pub rms: f32,
    pub peak: f32,
    pub clipped: bool,
}

pub struct AudioBridge {
    url: String,
    format: AudioFormat,
    handle: Option<JoinHandle<()>>,
    stop_flag: Arc<AtomicBool>,
}

impl AudioBridge {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn from_parts(
        url: String,
        format: AudioFormat,
        handle: JoinHandle<()>,
        stop_flag: Arc<AtomicBool>,
    ) -> Self {
        Self {
            url,
            format,
            handle: Some(handle),
            stop_flag,
        }
    }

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

pub struct MicLevelMonitor {
    active: Mutex<Option<(Arc<AtomicBool>, JoinHandle<()>)>>,
}

impl MicLevelMonitor {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }

    pub fn start(&self, app: AppHandle, mic_device_id: Option<String>) -> Result<(), String> {
        self.stop();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let handle = imp::start_mic_level_thread(app, mic_device_id, Arc::clone(&stop_flag))?;
        if let Ok(mut guard) = self.active.lock() {
            *guard = Some((stop_flag, handle));
        } else {
            stop_flag.store(true, Ordering::SeqCst);
            let _ = handle.join();
        }
        Ok(())
    }

    pub fn stop(&self) {
        let taken = self.active.lock().ok().and_then(|mut g| g.take());
        if let Some((flag, handle)) = taken {
            flag.store(true, Ordering::SeqCst);
            let _ = handle.join();
        }
    }
}

impl Drop for MicLevelMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    use windows::core::PCWSTR;
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::{
        eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice,
        IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY,
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
        DEVICE_STATE_ACTIVE, WAVEFORMATEX,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED, STGM_READ,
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
    const REOPEN_RETRY_INTERVAL: Duration = Duration::from_secs(2);
    const DISCONTINUITY_LOG_COOLDOWN: Duration = Duration::from_secs(5);

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init_mta() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Self {
                should_uninit: should_uninitialize_com(hr.0),
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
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

    unsafe fn read_pwstr_and_free(pwstr: windows::core::PWSTR) -> String {
        if pwstr.is_null() {
            return String::new();
        }
        let text = pwstr.to_string().unwrap_or_default();
        CoTaskMemFree(Some(pwstr.0.cast()));
        text
    }

    unsafe fn read_device_id(device: &IMMDevice) -> Option<String> {
        let pwstr = device.GetId().ok()?;
        let id = read_pwstr_and_free(pwstr);
        (!id.is_empty()).then_some(id)
    }

    unsafe fn read_device_friendly_name(device: &IMMDevice) -> String {
        let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
            return "Microphone".to_string();
        };
        let Ok(prop) = store.GetValue(&PKEY_Device_FriendlyName) else {
            return "Microphone".to_string();
        };
        if let Ok(pwstr) = PropVariantToStringAlloc(&prop) {
            let name = read_pwstr_and_free(pwstr);
            if !name.trim().is_empty() {
                return name.trim().to_string();
            }
        }
        "Microphone".to_string()
    }

    pub fn list_mic_devices() -> Vec<AudioDeviceInfo> {
        let _com = ComGuard::init_mta();
        let mut devices = Vec::new();
        unsafe {
            let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return devices;
            };
            let default_id = enumerator
                .GetDefaultAudioEndpoint(eCapture, eConsole)
                .ok()
                .and_then(|d| read_device_id(&d));
            let Ok(collection) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)
            else {
                return devices;
            };
            let count = collection.GetCount().unwrap_or(0);
            for i in 0..count {
                let Ok(device) = collection.Item(i) else {
                    continue;
                };
                let Some(id) = read_device_id(&device) else {
                    continue;
                };
                let name = read_device_friendly_name(&device);
                let is_default = default_id
                    .as_deref()
                    .is_some_and(|def| def.eq_ignore_ascii_case(&id));
                devices.push(AudioDeviceInfo {
                    id,
                    name,
                    is_default,
                });
            }
        }
        devices.sort_by(|a, b| {
            b.is_default
                .cmp(&a.is_default)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        devices
    }

    unsafe fn open_client(
        loopback: bool,
        device_id: Option<&str>,
    ) -> Result<(IAudioClient, RawMixFormat), String> {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|err| format!("Failed to create MMDeviceEnumerator: {err}"))?;

        let device: IMMDevice = if loopback {
            enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|err| format!("Default system audio output not found: {err}"))?
        } else if let Some(requested_id) = device_id.map(str::trim).filter(|s| !s.is_empty()) {
            let wide: Vec<u16> = OsString::from(requested_id)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            match enumerator.GetDevice(PCWSTR(wide.as_ptr())) {
                Ok(dev) => dev,
                Err(err) => {
                    crate::logger::warn(&format!(
                        "Selected mic device '{requested_id}' unavailable ({err}); falling back to default."
                    ));
                    enumerator
                        .GetDefaultAudioEndpoint(eCapture, eConsole)
                        .map_err(|e2| format!("Default microphone not found: {e2}"))?
                }
            }
        } else {
            enumerator
                .GetDefaultAudioEndpoint(eCapture, eConsole)
                .map_err(|err| format!("Default microphone not found: {err}"))?
        };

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

    /// Probes mix format quickly before spawning FFmpeg so exact `-ar`/`-ac`/`-f` args match.
    #[allow(dead_code)]
    pub fn probe_endpoint_format(
        loopback: bool,
        device_id: Option<&str>,
    ) -> Result<AudioFormat, String> {
        let _com = ComGuard::init_mta();
        let (_client, raw_fmt) = unsafe { open_client(loopback, device_id)? };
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

    fn accumulate_level_stats(
        data: *const u8,
        frames: usize,
        raw_fmt: &RawMixFormat,
        sum_sq: &mut f64,
        sample_count: &mut u64,
        peak: &mut f32,
    ) {
        let total = frames * usize::from(raw_fmt.format.channels);
        let src_bps = usize::from(raw_fmt.src_bits / 8).max(1);
        for i in 0..total {
            let ptr = unsafe { data.add(i * src_bps) };
            let sample: f32 = match (raw_fmt.src_is_float, raw_fmt.src_bits) {
                (true, 32) => unsafe { (ptr as *const f32).read_unaligned() },
                (false, 16) => (unsafe { (ptr as *const i16).read_unaligned() } as f32) / 32768.0,
                (false, 32) => (unsafe { (ptr as *const i32).read_unaligned() } as f32) / 2147483648.0,
                (false, 24) => {
                    let b0 = unsafe { *ptr } as i32;
                    let b1 = unsafe { *ptr.add(1) } as i32;
                    let b2 = unsafe { *ptr.add(2) as i8 } as i32;
                    let v = (b2 << 16) | (b1 << 8) | b0;
                    (v as f32) / 8388608.0
                }
                _ => 0.0,
            };
            let abs = sample.abs().min(4.0);
            if abs > *peak {
                *peak = abs;
            }
            *sum_sq += f64::from(abs) * f64::from(abs);
            *sample_count += 1;
        }
    }

    pub fn start_mic_level_thread(
        app: AppHandle,
        mic_device_id: Option<String>,
        stop_flag: Arc<AtomicBool>,
    ) -> Result<JoinHandle<()>, String> {
        thread::Builder::new()
            .name("clipper-mic-meter".to_string())
            .spawn(move || {
                let _com = ComGuard::init_mta();
                let Ok((client, raw_fmt)) = (unsafe { open_client(false, mic_device_id.as_deref()) })
                else {
                    let _ = app.emit(
                        MIC_LEVEL_EVENT,
                        MicLevelPayload {
                            rms: 0.0,
                            peak: 0.0,
                            clipped: false,
                        },
                    );
                    return;
                };
                let Ok(capture): Result<IAudioCaptureClient, _> = (unsafe { client.GetService() })
                else {
                    return;
                };
                if unsafe { client.Start() }.is_err() {
                    return;
                }

                let mut last_emit = Instant::now();
                let mut sum_sq: f64 = 0.0;
                let mut sample_count: u64 = 0;
                let mut peak: f32 = 0.0;

                while !stop_flag.load(Ordering::Relaxed) {
                    let mut read_err = false;
                    loop {
                        let packet_frames = match unsafe { capture.GetNextPacketSize() } {
                            Ok(n) => n,
                            Err(_) => {
                                read_err = true;
                                break;
                            }
                        };
                        if packet_frames == 0 {
                            break;
                        }
                        let mut data_ptr: *mut u8 = ptr::null_mut();
                        let mut frames_read: u32 = 0;
                        let mut flags: u32 = 0;
                        if unsafe {
                            capture.GetBuffer(&mut data_ptr, &mut frames_read, &mut flags, None, None)
                        }
                        .is_err()
                        {
                            read_err = true;
                            break;
                        }
                        let is_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0
                            || data_ptr.is_null();
                        if !is_silent {
                            accumulate_level_stats(
                                data_ptr.cast_const(),
                                frames_read as usize,
                                &raw_fmt,
                                &mut sum_sq,
                                &mut sample_count,
                                &mut peak,
                            );
                        } else {
                            sample_count += u64::from(frames_read) * u64::from(raw_fmt.format.channels);
                        }
                        let _ = unsafe { capture.ReleaseBuffer(frames_read) };
                    }
                    if read_err {
                        break;
                    }
                    if last_emit.elapsed() >= Duration::from_millis(60) {
                        let rms = if sample_count > 0 {
                            (sum_sq / sample_count as f64).sqrt().clamp(0.0, 1.0) as f32
                        } else {
                            0.0
                        };
                        let _ = app.emit(
                            MIC_LEVEL_EVENT,
                            MicLevelPayload {
                                rms,
                                peak: peak.clamp(0.0, 1.0),
                                clipped: peak >= 0.98,
                            },
                        );
                        sum_sq = 0.0;
                        sample_count = 0;
                        peak = 0.0;
                        last_emit = Instant::now();
                    }
                    thread::sleep(Duration::from_millis(20));
                }

                let _ = unsafe { client.Stop() };
                let _ = app.emit(
                    MIC_LEVEL_EVENT,
                    MicLevelPayload {
                        rms: 0.0,
                        peak: 0.0,
                        clipped: false,
                    },
                );
            })
            .map_err(|err| format!("Failed to start mic level monitor: {err}"))
    }

    pub fn start_bridge(
        loopback: bool,
        stop_flag: Arc<AtomicBool>,
        session_t0_100ns: Arc<AtomicI64>,
        device_id: Option<String>,
    ) -> Result<AudioBridge, String> {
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

        // Open and initialize IAudioClient once on the worker thread and send its format back
        // so we avoid opening/closing a redundant throwaway client just to probe mix format.
        let (fmt_tx, fmt_rx) = std::sync::mpsc::sync_channel::<Result<AudioFormat, String>>(1);

        let handle = thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || {
                let _com = ComGuard::init_mta();
                crate::power::boost_realtime_capture_thread();

                // Open and initialize IAudioClient once on the worker thread and send its format back
                // without calling Start() yet so WASAPI does not buffer stale pre-t0 audio while FFmpeg spawns.
                let initial = unsafe { open_client(loopback, device_id.as_deref()) }.and_then(
                    |(client, raw_fmt)| {
                        let capture: IAudioCaptureClient = unsafe { client.GetService() }
                            .map_err(|e| format!("WASAPI GetService error: {e}"))?;
                        Ok((client, capture, raw_fmt))
                    },
                );
                let (init_client, init_capture, init_raw_fmt) = match initial {
                    Ok(tuple) => tuple,
                    Err(err) => {
                        let _ = fmt_tx.send(Err(err));
                        return;
                    }
                };
                let format = init_raw_fmt.format;
                if fmt_tx.send(Ok(format)).is_err() {
                    return;
                }
                let mut active = Some((init_client, init_capture, init_raw_fmt));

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
                        Err(_) => {
                            return;
                        }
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

                let open_active = || -> Option<(IAudioClient, IAudioCaptureClient, RawMixFormat)> {
                    let (client, raw_fmt) = unsafe { open_client(loopback, device_id.as_deref()) }.ok()?;
                    if !raw_fmt.format.is_compatible_with(format) {
                        crate::logger::warn(&format!(
                            "Audio bridge ({thread_name}) reopened format {:?} incompatible with expected {:?}",
                            raw_fmt.format, format
                        ));
                        return None;
                    }
                    let capture: IAudioCaptureClient = unsafe { client.GetService() }.ok()?;
                    if unsafe { client.Start() }.is_err() {
                        return None;
                    }
                    Some((client, capture, raw_fmt))
                };
                let mut next_reopen_at = Instant::now() + REOPEN_RETRY_INTERVAL;
                let mut last_discontinuity_log: Option<Instant> = None;

                // Pre-allocate batch & silence buffers outside the capture loop to avoid steady-state allocations.
                let frame_bytes = format.bytes_per_frame();
                let batch_frames =
                    ((format.sample_rate as u64 * BATCH_DURATION.as_millis() as u64) / 1000).max(1)
                        as usize;
                let batch_bytes = batch_frames * frame_bytes;
                let max_pad_frames = batch_frames * 4;
                let mut send_buf = Vec::with_capacity(batch_bytes * 4);
                let silence_buf = vec![0u8; max_pad_frames * frame_bytes];
                let mut last_packet_at = Instant::now();
                // Start the already-initialized WASAPI client right at t0 anchoring so zero stale
                // pre-connect audio accumulates while FFmpeg initializes.
                if let Some((ref client, _, _)) = active {
                    if let Err(e) = unsafe { client.Start() } {
                        crate::logger::warn(&format!(
                            "Audio bridge ({thread_name}) failed to start client: {e}"
                        ));
                        active = None;
                    }
                }
                let now_100ns = crate::power::qpc_now_100ns();
                let t0_100ns = crate::power::anchor_session_t0(&session_t0_100ns, now_100ns);
                let mut total_frames_sent: u64 = 0;

                // If another stream (e.g. NativeWgc video) anchored t0 earlier, prepend exact
                // silence so raw PCM sample 0 aligns directly to the shared QPC origin.
                let gap_100ns = (now_100ns - t0_100ns).clamp(0, 20_000_000);
                if gap_100ns >= 100_000 {
                    let mut gap_frames =
                        ((gap_100ns as u128 * u128::from(format.sample_rate)) / 10_000_000)
                            as usize;
                    while gap_frames > 0 && !thread_stop.load(Ordering::Relaxed) {
                        let chunk = gap_frames.min(max_pad_frames);
                        let bytes = chunk * frame_bytes;
                        if !write_pcm_resilient(&mut stream, &silence_buf[..bytes]) {
                            let _ = stream.shutdown(std::net::Shutdown::Both);
                            drop(stream);
                            if let Some((client, _, _)) = active.take() {
                                let _ = unsafe { client.Stop() };
                            }
                            return;
                        }
                        total_frames_sent += chunk as u64;
                        gap_frames -= chunk;
                    }
                }

                while !thread_stop.load(Ordering::Relaxed) {
                    let mut read_any = false;
                    let mut disconnected_err: Option<String> = None;

                    if let Some((_, ref capture, ref raw_fmt)) = active {
                        loop {
                            let packet_frames = match unsafe { capture.GetNextPacketSize() } {
                                Ok(frames) => frames,
                                Err(err) => {
                                    disconnected_err =
                                        Some(format!("GetNextPacketSize failed: {err}"));
                                    break;
                                }
                            };
                            if packet_frames == 0 {
                                break;
                            }

                            let mut data_ptr: *mut u8 = ptr::null_mut();
                            let mut frames_read: u32 = 0;
                            let mut flags: u32 = 0;

                            if let Err(err) = unsafe {
                                capture.GetBuffer(
                                    &mut data_ptr,
                                    &mut frames_read,
                                    &mut flags,
                                    None,
                                    None,
                                )
                            } {
                                disconnected_err = Some(format!("GetBuffer failed: {err}"));
                                break;
                            }

                            if (flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32) != 0
                                && last_discontinuity_log
                                    .map_or(true, |t| t.elapsed() >= DISCONTINUITY_LOG_COOLDOWN)
                            {
                                last_discontinuity_log = Some(Instant::now());
                                crate::logger::warn(&format!(
                                    "Audio bridge ({thread_name}) reported AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY"
                                ));
                            }

                            let frames_usize = frames_read as usize;
                            let is_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0
                                || data_ptr.is_null();
                            if frames_usize > 0 {
                                if is_silent {
                                    let new_len = send_buf.len() + frames_usize * frame_bytes;
                                    send_buf.resize(new_len, 0);
                                } else {
                                    convert_packet_bytes(
                                        data_ptr.cast_const(),
                                        frames_usize,
                                        raw_fmt,
                                        &mut send_buf,
                                    );
                                }
                            }

                            let _ = unsafe { capture.ReleaseBuffer(frames_read) };
                            if frames_usize > 0 {
                                last_packet_at = Instant::now();
                                read_any = true;
                            }
                        }
                    } else if Instant::now() >= next_reopen_at {
                        next_reopen_at = Instant::now() + REOPEN_RETRY_INTERVAL;
                        if let Some(reopened) = open_active() {
                            crate::logger::info(&format!(
                                "Audio bridge ({thread_name}) reconnected after device change."
                            ));
                            active = Some(reopened);
                            last_packet_at = Instant::now();
                        }
                    }

                    if let Some(reason) = disconnected_err {
                        crate::logger::warn(&format!(
                            "Audio bridge ({thread_name}) disconnected ({reason}); will retry reconnect."
                        ));
                        if let Some((client, _, _)) = active.take() {
                            let _ = unsafe { client.Stop() };
                        }
                        next_reopen_at = Instant::now() + REOPEN_RETRY_INTERVAL;
                    }

                    // Fill real-time silence against the shared QPC clock when endpoint stops,
                    // disconnects, or falls >= 50 ms behind QPC (e.g. WASAPI discontinuity / USB drop).
                    let buffered_frames = (send_buf.len() / frame_bytes) as u64;
                    let elapsed_100ns =
                        (crate::power::qpc_now_100ns() - t0_100ns).max(0) as u128;
                    let expected_frames =
                        ((elapsed_100ns * u128::from(format.sample_rate)) / 10_000_000) as u64;
                    let deficit = expected_frames
                        .saturating_sub(total_frames_sent + buffered_frames);
                    let stall_pad = !read_any && last_packet_at.elapsed() >= BATCH_DURATION;
                    let drift_pad = deficit >= (u64::from(format.sample_rate) / 20);
                    if stall_pad || drift_pad {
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
                            let _ = stream.shutdown(std::net::Shutdown::Both);
                            drop(stream);
                            if let Some((client, _, _)) = active.take() {
                                let _ = unsafe { client.Stop() };
                            }
                            return;
                        }
                        send_buf.clear();
                        total_frames_sent += frames_in_chunk;
                    }

                    thread::sleep(POLL_SLEEP);
                }

                // Close the TCP socket immediately so FFmpeg receives clean EOF before WASAPI teardown.
                let _ = stream.shutdown(std::net::Shutdown::Both);
                drop(stream);

                if let Some((client, _, _)) = active.take() {
                    let _ = unsafe { client.Stop() };
                }
            })
            .map_err(|err| format!("Failed to start audio capture thread: {err}"))?;

        let format = match fmt_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(res) => res?,
            Err(_) => {
                stop_flag.store(true, Ordering::SeqCst);
                let _ = handle.join();
                return Err("Timed out opening WASAPI audio client.".to_string());
            }
        };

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

    pub fn list_mic_devices() -> Vec<AudioDeviceInfo> {
        Vec::new()
    }

    pub fn start_mic_level_thread(
        _app: AppHandle,
        _mic_device_id: Option<String>,
        _stop_flag: Arc<AtomicBool>,
    ) -> Result<JoinHandle<()>, String> {
        Err("WASAPI is only supported on Windows.".to_string())
    }

    pub fn start_bridge(
        _loopback: bool,
        _stop_flag: Arc<AtomicBool>,
        _session_t0_100ns: Arc<AtomicI64>,
        _device_id: Option<String>,
    ) -> Result<AudioBridge, String> {
        Err("WASAPI is only supported on Windows.".to_string())
    }
}

pub fn probe_audio_devices() -> AudioAvailability {
    imp::probe_audio_devices()
}

pub fn list_mic_devices() -> Vec<AudioDeviceInfo> {
    imp::list_mic_devices()
}

pub fn start_system_audio_bridge(
    stop_flag: Arc<AtomicBool>,
    session_t0_100ns: Arc<AtomicI64>,
) -> Result<AudioBridge, String> {
    imp::start_bridge(true, stop_flag, session_t0_100ns, None)
}

pub fn start_mic_audio_bridge(
    stop_flag: Arc<AtomicBool>,
    session_t0_100ns: Arc<AtomicI64>,
    mic_device_id: Option<String>,
) -> Result<AudioBridge, String> {
    imp::start_bridge(false, stop_flag, session_t0_100ns, mic_device_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_uninitializes_com_on_s_ok_or_s_false() {
        assert!(should_uninitialize_com(0)); // S_OK
        assert!(should_uninitialize_com(1)); // S_FALSE
        assert!(!should_uninitialize_com(0x8001_0106_u32 as i32)); // RPC_E_CHANGED_MODE
        assert!(!should_uninitialize_com(0x8000_4005_u32 as i32)); // E_FAIL
    }

    #[test]
    fn checks_audio_format_compatibility_strictly() {
        let base = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
            is_float: true,
            bits_per_sample: 32,
        };
        assert!(base.is_compatible_with(base));
        assert!(!base.is_compatible_with(AudioFormat {
            sample_rate: 44_100,
            ..base
        }));
        assert!(!base.is_compatible_with(AudioFormat {
            channels: 1,
            ..base
        }));
        assert!(!base.is_compatible_with(AudioFormat {
            is_float: false,
            bits_per_sample: 16,
            ..base
        }));
    }
}
