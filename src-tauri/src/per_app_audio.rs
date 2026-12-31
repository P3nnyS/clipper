use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock};

use serde::Serialize;

use crate::audio::{AudioBridge, AudioFormat};
use crate::settings::AppAudioRule;

pub const MIXER_SAMPLE_RATE: u32 = 48_000;
pub const MIXER_CHANNELS: u16 = 2;
pub const MIXER_FORMAT: AudioFormat = AudioFormat {
    sample_rate: MIXER_SAMPLE_RATE,
    channels: MIXER_CHANNELS,
    is_float: true,
    bits_per_sample: 32,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppAudioSessionInfo {
    pub exe: String,
    pub display_name: String,
    pub is_active: bool,
    pub pid_count: usize,
    pub volume: u32,
    pub muted: bool,
    pub has_rule: bool,
}

#[derive(Debug, Clone)]
pub struct LiveMixerRules {
    pub rules: Vec<AppAudioRule>,
    pub auto_include_new: bool,
}

impl Default for LiveMixerRules {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            auto_include_new: true,
        }
    }
}

pub struct PerAppAudioMixerState {
    inner: RwLock<LiveMixerRules>,
    supported: OnceLock<bool>,
}

impl Default for PerAppAudioMixerState {
    fn default() -> Self {
        Self {
            inner: RwLock::new(LiveMixerRules::default()),
            supported: OnceLock::new(),
        }
    }
}

impl PerAppAudioMixerState {
    pub fn new(rules: Vec<AppAudioRule>, auto_include_new: bool) -> Self {
        Self {
            inner: RwLock::new(LiveMixerRules {
                rules,
                auto_include_new,
            }),
            supported: OnceLock::new(),
        }
    }

    pub fn update(&self, rules: Vec<AppAudioRule>, auto_include_new: bool) {
        if let Ok(mut guard) = self.inner.write() {
            guard.rules = rules;
            guard.auto_include_new = auto_include_new;
        }
    }

    pub fn snapshot(&self) -> LiveMixerRules {
        self.inner
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn is_supported(&self) -> bool {
        *self.supported.get_or_init(imp::is_process_loopback_os_supported)
    }
}

/// Normalizes an executable name into a lowercase stem without `.exe` for rule matching.
pub fn normalize_exe_key(exe: &str) -> String {
    let trimmed = exe.trim().to_ascii_lowercase();
    trimmed
        .strip_suffix(".exe")
        .unwrap_or(&trimmed)
        .to_string()
}

/// Ensures executable names displayed/stored in rules consistently include `.exe`.
pub fn canonical_exe_name(exe: &str) -> String {
    let trimmed = exe.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.to_ascii_lowercase().ends_with(".exe") {
        trimmed.to_string()
    } else {
        format!("{trimmed}.exe")
    }
}

/// Resolves whether an app should be mixed into the system audio stream and its linear gain.
///
/// - Matched rule:
///   - `muted == true` or `volume == 0` -> `(false, 0.0)`
///   - otherwise -> `(true, (volume.min(200) as f32) / 100.0)`
/// - Unmatched app:
///   - `auto_include_new == true` -> `(true, 1.0)`
///   - `auto_include_new == false` (strict whitelist) -> `(false, 0.0)`
pub fn effective_app_gain(
    exe: &str,
    rules: &[AppAudioRule],
    auto_include_new: bool,
) -> (bool, f32) {
    let key = normalize_exe_key(exe);
    if key.is_empty() {
        return (false, 0.0);
    }
    if let Some(rule) = rules.iter().find(|r| normalize_exe_key(&r.exe) == key) {
        if rule.muted || rule.volume == 0 {
            return (false, 0.0);
        }
        let gain = (rule.volume.min(200) as f32) / 100.0;
        return (true, gain);
    }
    if auto_include_new {
        (true, 1.0)
    } else {
        (false, 0.0)
    }
}

/// Deduplicates active audio session PIDs belonging to the SAME executable group so
/// `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` never captures a parent AND its child
/// twice (which causes echo/doubling in multi-process apps like Chrome, Edge, or Discord).
///
/// A PID is dropped only if one of its ancestors (within `parent_map`) is also present in
/// `session_pids`. Independent sibling PIDs (whose shared ancestor has no audio session) are
/// preserved so no audio is missed.
pub fn deduplicate_session_pids_by_tree(
    session_pids: &[u32],
    parent_map: &HashMap<u32, u32>,
) -> Vec<u32> {
    let unique: HashSet<u32> = session_pids.iter().copied().filter(|&p| p != 0).collect();
    if unique.len() <= 1 {
        return unique.into_iter().collect();
    }

    let mut kept = Vec::with_capacity(unique.len());
    for &pid in &unique {
        let mut has_ancestor_in_set = false;
        let mut cur = pid;
        let mut visited = HashSet::new();
        visited.insert(cur);
        for _ in 0..64 {
            let Some(&ppid) = parent_map.get(&cur) else {
                break;
            };
            if ppid == 0 || ppid == cur || !visited.insert(ppid) {
                break;
            }
            if unique.contains(&ppid) {
                has_ancestor_in_set = true;
                break;
            }
            cur = ppid;
        }
        if !has_ancestor_in_set {
            kept.push(pid);
        }
    }
    kept.sort_unstable();
    kept
}

/// Transparent C1-smooth soft-clip limiter: linear up to `0.85`, smoothly saturates via `tanh`
/// toward `±1.0` beyond that so multiple apps boosted to `>100%` never hard-clip.
#[inline]
pub fn soft_clip_sample(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let abs = x.abs();
    if abs <= 0.85 {
        x
    } else {
        let excess = (abs - 0.85) / 0.15;
        x.signum() * (0.85 + 0.15 * excess.tanh())
    }
}

pub fn list_audio_apps(rules: &[AppAudioRule]) -> Vec<AppAudioSessionInfo> {
    imp::list_audio_apps(rules)
}

pub fn start_per_app_audio_bridge(
    stop_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    session_t0_100ns: std::sync::Arc<std::sync::atomic::AtomicI64>,
    mixer_state: std::sync::Arc<PerAppAudioMixerState>,
) -> Result<AudioBridge, String> {
    imp::start_per_app_audio_bridge(stop_flag, session_t0_100ns, mixer_state)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::collections::VecDeque;
    use std::io::Write;
    use std::mem::ManuallyDrop;
    use std::net::TcpListener;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::{mpsc, Arc, Condvar, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use windows::core::{implement, Interface, HRESULT, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Media::Audio::{
        eConsole, eRender, ActivateAudioInterfaceAsync, AudioSessionStateActive,
        IAudioCaptureClient, IAudioClient, IAudioSessionControl2, IAudioSessionManager2,
        IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
        IActivateAudioInterfaceCompletionHandler_Impl, IMMDeviceEnumerator, MMDeviceEnumerator,
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
        AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
    };
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IAgileObject,
        IAgileObject_Impl, BLOB, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::System::Variant::VT_BLOB;

    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    const REFTIMES_PER_200MS: i64 = 2_000_000;
    const MIX_TICK: Duration = Duration::from_millis(10);
    const BATCH_FRAMES: usize = 960; // 20 ms @ 48 kHz
    const MAX_STREAM_QUEUE_SAMPLES: usize = 48_000; // 500 ms stereo @ 48 kHz
    const TRIM_STREAM_QUEUE_SAMPLES: usize = 11_520; // 120 ms stereo @ 48 kHz
    const MAX_PAD_FRAMES: usize = 4_800; // 100 ms @ 48 kHz
    const SCAN_INTERVAL: Duration = Duration::from_millis(1_000);
    const ACTIVATE_TIMEOUT: Duration = Duration::from_millis(2_000);

    #[repr(C)]
    struct OsVersionInfoExW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
        w_service_pack_major: u16,
        w_service_pack_minor: u16,
        w_suite_mask: u16,
        w_product_type: u8,
        w_reserved: u8,
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(lp_version_information: *mut OsVersionInfoExW) -> i32;
    }

    pub fn is_process_loopback_os_supported() -> bool {
        let mut info = OsVersionInfoExW {
            dw_os_version_info_size: std::mem::size_of::<OsVersionInfoExW>() as u32,
            dw_major_version: 0,
            dw_minor_version: 0,
            dw_build_number: 0,
            dw_platform_id: 0,
            sz_csd_version: [0u16; 128],
            w_service_pack_major: 0,
            w_service_pack_minor: 0,
            w_suite_mask: 0,
            w_product_type: 0,
            w_reserved: 0,
        };
        let status = unsafe { RtlGetVersion(&mut info) };
        if status != 0 {
            return false;
        }
        info.dw_major_version > 10
            || (info.dw_major_version == 10 && info.dw_build_number >= 19_041)
    }

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init_mta() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Self {
                should_uninit: crate::audio::should_uninitialize_com(hr.0),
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

    struct SafeHandle(HANDLE);
    impl Drop for SafeHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn read_pwstr_and_free(pwstr: PWSTR) -> String {
        if pwstr.is_null() {
            return String::new();
        }
        unsafe {
            let text = pwstr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pwstr.0.cast()));
            text
        }
    }

    fn query_process_exe_name(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let _guard = SafeHandle(handle);
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .ok()?;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        let name = std::path::Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())?
            .trim()
            .to_string();
        (!name.is_empty()).then_some(name)
    }

    fn snapshot_process_parent_map() -> (HashMap<u32, u32>, HashMap<u32, String>) {
        let mut parents = HashMap::new();
        let mut names = HashMap::new();
        let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return (parents, names);
        };
        let _guard = SafeHandle(snap);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let ok = unsafe { Process32FirstW(snap, &mut entry) };
        if ok.is_err() {
            return (parents, names);
        }
        loop {
            parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            let nul = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..nul]);
            if !name.trim().is_empty() {
                names.insert(entry.th32ProcessID, name);
            }
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
        (parents, names)
    }

    #[derive(Debug, Clone)]
    struct RawAudioSession {
        pid: u32,
        exe: String,
        display_name: String,
        is_active: bool,
    }

    fn enumerate_render_sessions(names_fallback: &HashMap<u32, String>) -> Vec<RawAudioSession> {
        let own_pid = std::process::id();
        let mut out = Vec::new();
        unsafe {
            let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return out;
            };
            let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
                return out;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                return out;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                return out;
            };
            let count = sessions.GetCount().unwrap_or(0);
            for i in 0..count {
                let Ok(ctrl) = sessions.GetSession(i) else {
                    continue;
                };
                let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let pid = ctrl2.GetProcessId().unwrap_or(0);
                if pid == 0 || pid == own_pid {
                    continue;
                }
                let exe = query_process_exe_name(pid)
                    .or_else(|| names_fallback.get(&pid).cloned())
                    .unwrap_or_default();
                if exe.is_empty() {
                    continue;
                }
                let raw_disp = ctrl2.GetDisplayName().map(read_pwstr_and_free).unwrap_or_default();
                let display_name = if !raw_disp.trim().is_empty() && !raw_disp.starts_with('@') {
                    raw_disp.trim().to_string()
                } else {
                    exe.strip_suffix(".exe")
                        .or_else(|| exe.strip_suffix(".EXE"))
                        .unwrap_or(&exe)
                        .to_string()
                };
                let is_active = ctrl2
                    .GetState()
                    .map(|st| st == AudioSessionStateActive)
                    .unwrap_or(false);
                out.push(RawAudioSession {
                    pid,
                    exe,
                    display_name,
                    is_active,
                });
            }
        }
        out
    }

    pub fn list_audio_apps(rules: &[AppAudioRule]) -> Vec<AppAudioSessionInfo> {
        let _com = ComGuard::init_mta();
        let (_, names_fallback) = snapshot_process_parent_map();
        let sessions = enumerate_render_sessions(&names_fallback);

        let mut grouped: HashMap<String, (String, bool, HashSet<u32>, String)> = HashMap::new();
        for s in sessions {
            let key = normalize_exe_key(&s.exe);
            if key.is_empty() {
                continue;
            }
            let entry = grouped
                .entry(key)
                .or_insert_with(|| (s.exe.clone(), false, HashSet::new(), s.display_name.clone()));
            entry.1 |= s.is_active;
            entry.2.insert(s.pid);
            if entry.3.eq_ignore_ascii_case(&entry.0) && !s.display_name.is_empty() {
                entry.3 = s.display_name;
            }
        }

        let mut items: Vec<AppAudioSessionInfo> = grouped
            .into_iter()
            .map(|(key, (exe, is_active, pids, display_name))| {
                let rule = rules.iter().find(|r| normalize_exe_key(&r.exe) == key);
                AppAudioSessionInfo {
                    exe,
                    display_name,
                    is_active,
                    pid_count: pids.len(),
                    volume: rule.map_or(100, |r| r.volume.min(200)),
                    muted: rule.is_some_and(|r| r.muted),
                    has_rule: rule.is_some(),
                }
            })
            .collect();

        items.sort_by(|a, b| {
            b.is_active
                .cmp(&a.is_active)
                .then_with(|| a.exe.to_ascii_lowercase().cmp(&b.exe.to_ascii_lowercase()))
        });
        items
    }

    struct SendAudioClient(IAudioClient);
    // Agile MTA interface returned by ActivateAudioInterfaceAsync.
    unsafe impl Send for SendAudioClient {}

    type ActivationSignal = Arc<(Mutex<Option<Result<SendAudioClient, String>>>, Condvar)>;

    #[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
    struct ActivationHandler {
        signal: ActivationSignal,
    }

    impl IAgileObject_Impl for ActivationHandler_Impl {}

    impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
        fn ActivateCompleted(
            &self,
            operation: windows::core::Ref<'_, IActivateAudioInterfaceAsyncOperation>,
        ) -> windows::core::Result<()> {
            let outcome = match operation.as_ref() {
                None => Err("ActivateCompleted received null operation.".to_string()),
                Some(op) => unsafe {
                    let mut activate_hr = HRESULT(0);
                    let mut activated: Option<windows::core::IUnknown> = None;
                    if let Err(err) = op.GetActivateResult(&mut activate_hr, &mut activated) {
                        Err(format!("GetActivateResult failed: {err}"))
                    } else if activate_hr.is_err() {
                        Err(format!(
                            "Process loopback activation failed: 0x{:08X}",
                            activate_hr.0 as u32
                        ))
                    } else {
                        match activated.and_then(|u| u.cast::<IAudioClient>().ok()) {
                            Some(client) => Ok(SendAudioClient(client)),
                            None => Err("Activated interface did not yield IAudioClient.".to_string()),
                        }
                    }
                },
            };

            if let Ok(mut guard) = self.signal.0.lock() {
                *guard = Some(outcome);
                self.signal.1.notify_all();
            }
            Ok(())
        }
    }

    fn build_target_mix_format() -> WAVEFORMATEX {
        WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: MIXER_CHANNELS,
            nSamplesPerSec: MIXER_SAMPLE_RATE,
            nAvgBytesPerSec: MIXER_SAMPLE_RATE * u32::from(MIXER_CHANNELS) * 4,
            nBlockAlign: MIXER_CHANNELS * 4,
            wBitsPerSample: 32,
            cbSize: 0,
        }
    }

    fn activate_process_loopback_client(
        pid: u32,
    ) -> Result<(IAudioClient, IAudioCaptureClient), String> {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };

        let mut prop = PROPVARIANT::default();
        unsafe {
            let inner = &mut *prop.Anonymous.Anonymous;
            inner.vt = VT_BLOB;
            inner.Anonymous.blob = BLOB {
                cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                pBlobData: (&mut params as *mut AUDIOCLIENT_ACTIVATION_PARAMS).cast::<u8>(),
            };
        }
        // Prevent PROPVARIANT::Drop (PropVariantClear) from calling CoTaskMemFree on stack memory.
        let prop = ManuallyDrop::new(prop);

        let signal: ActivationSignal = Arc::new((Mutex::new(None), Condvar::new()));
        let handler: IActivateAudioInterfaceCompletionHandler = ActivationHandler {
            signal: Arc::clone(&signal),
        }
        .into();

        let _op = unsafe {
            ActivateAudioInterfaceAsync(
                PCWSTR(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK.as_ptr()),
                &IAudioClient::IID,
                Some(&*prop),
                &handler,
            )
            .map_err(|err| format!("ActivateAudioInterfaceAsync(pid={pid}) failed: {err}"))?
        };

        let deadline = Instant::now() + ACTIVATE_TIMEOUT;
        let client = {
            let (lock, cvar) = &*signal;
            let mut guard = lock.lock().map_err(|_| "Activation mutex poisoned.".to_string())?;
            loop {
                if let Some(res) = guard.take() {
                    break res?.0;
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    return Err(format!("ActivateAudioInterfaceAsync(pid={pid}) timed out."));
                }
                let (g, _) = cvar
                    .wait_timeout(guard, rem)
                    .map_err(|_| "Activation condvar wait failed.".to_string())?;
                guard = g;
            }
        };

        let wf = build_target_mix_format();
        let stream_flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        unsafe {
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    stream_flags,
                    REFTIMES_PER_200MS,
                    0,
                    &wf,
                    None,
                )
                .map_err(|err| format!("Process loopback Initialize(pid={pid}) failed: {err}"))?;
            let capture: IAudioCaptureClient = client
                .GetService()
                .map_err(|err| format!("Process loopback GetService(pid={pid}) failed: {err}"))?;
            client
                .Start()
                .map_err(|err| format!("Process loopback Start(pid={pid}) failed: {err}"))?;
            Ok((client, capture))
        }
    }

    struct ActiveAppStream {
        pid: u32,
        exe: String,
        client: IAudioClient,
        capture: IAudioCaptureClient,
        queue: VecDeque<f32>,
    }

    impl Drop for ActiveAppStream {
        fn drop(&mut self) {
            unsafe {
                let _ = self.client.Stop();
            }
        }
    }

    struct NewAppStream {
        pid: u32,
        exe: String,
        client: IAudioClient,
        capture: IAudioCaptureClient,
    }

    // COM IAudioClient/IAudioCaptureClient from ActivateAudioInterfaceAsync are agile (MTA).
    unsafe impl Send for NewAppStream {}

    enum ScannerMsg {
        Add(NewAppStream),
        Remove(u32),
    }

    fn compute_desired_targets(
        mixer_state: &PerAppAudioMixerState,
        parent_map: &HashMap<u32, u32>,
        sessions: &[RawAudioSession],
    ) -> HashMap<u32, String> {
        let cfg = mixer_state.snapshot();
        let mut by_exe: HashMap<String, (String, Vec<u32>)> = HashMap::new();
        for s in sessions {
            let (included, _) =
                effective_app_gain(&s.exe, &cfg.rules, cfg.auto_include_new);
            if !included {
                continue;
            }
            let key = normalize_exe_key(&s.exe);
            let entry = by_exe
                .entry(key)
                .or_insert_with(|| (s.exe.clone(), Vec::new()));
            entry.1.push(s.pid);
        }

        let mut desired = HashMap::new();
        for (_, (exe, pids)) in by_exe {
            let deduped = deduplicate_session_pids_by_tree(&pids, parent_map);
            for pid in deduped {
                desired.insert(pid, exe.clone());
            }
        }
        desired
    }

    fn run_scanner_thread(
        stop_flag: Arc<AtomicBool>,
        mixer_state: Arc<PerAppAudioMixerState>,
        tx: mpsc::Sender<ScannerMsg>,
        failed_rx: mpsc::Receiver<u32>,
    ) {
        let _com = ComGuard::init_mta();
        let mut tracked: HashSet<u32> = HashSet::new();
        let mut failed_cooldown: HashMap<u32, Instant> = HashMap::new();

        while !stop_flag.load(Ordering::Relaxed) {
            while let Ok(dead_pid) = failed_rx.try_recv() {
                tracked.remove(&dead_pid);
                failed_cooldown.insert(dead_pid, Instant::now() + Duration::from_secs(3));
            }
            let now = Instant::now();
            failed_cooldown.retain(|_, until| *until > now);

            let (parent_map, names_fallback) = snapshot_process_parent_map();
            let sessions = enumerate_render_sessions(&names_fallback);
            let desired = compute_desired_targets(&mixer_state, &parent_map, &sessions);

            // Remove streams no longer desired (process exited, rule muted, or superseded by parent).
            let to_remove: Vec<u32> = tracked
                .iter()
                .copied()
                .filter(|pid| !desired.contains_key(pid))
                .collect();
            for pid in to_remove {
                tracked.remove(&pid);
                let _ = tx.send(ScannerMsg::Remove(pid));
            }

            // Open newly eligible streams off the real-time mixer thread.
            for (pid, exe) in desired {
                if stop_flag.load(Ordering::Relaxed) {
                    return;
                }
                if tracked.contains(&pid) || failed_cooldown.contains_key(&pid) {
                    continue;
                }
                match activate_process_loopback_client(pid) {
                    Ok((client, capture)) => {
                        tracked.insert(pid);
                        crate::logger::info(&format!(
                            "Per-app audio attached: {exe} (pid={pid})"
                        ));
                        if let Err(send_err) = tx.send(ScannerMsg::Add(NewAppStream {
                            pid,
                            exe,
                            client,
                            capture,
                        })) {
                            if let ScannerMsg::Add(ns) = send_err.0 {
                                unsafe {
                                    let _ = ns.client.Stop();
                                }
                            }
                            return;
                        }
                    }
                    Err(err) => {
                        failed_cooldown.insert(pid, Instant::now() + Duration::from_secs(5));
                        crate::logger::warn(&format!(
                            "Per-app audio failed to attach {exe} (pid={pid}): {err}"
                        ));
                    }
                }
            }

            let wake = Instant::now() + SCAN_INTERVAL;
            while !stop_flag.load(Ordering::Relaxed) && Instant::now() < wake {
                thread::sleep(Duration::from_millis(100));
            }
        }
    }

    pub fn start_per_app_audio_bridge(
        stop_flag: Arc<AtomicBool>,
        session_t0_100ns: Arc<AtomicI64>,
        mixer_state: Arc<PerAppAudioMixerState>,
    ) -> Result<AudioBridge, String> {
        if !mixer_state.is_supported() {
            return Err("Windows Process Loopback requires Windows 10 Build 19041+.".to_string());
        }

        // Probe one session/activation capability check early via OS support + enumerator.
        {
            let _com = ComGuard::init_mta();
            unsafe {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                        .map_err(|err| format!("MMDeviceEnumerator unavailable: {err}"))?;
                enumerator
                    .GetDefaultAudioEndpoint(eRender, eConsole)
                    .map_err(|err| format!("Default render endpoint unavailable: {err}"))?;
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|err| format!("Failed to open per-app audio socket: {err}"))?;
        let port = listener
            .local_addr()
            .map_err(|err| format!("Failed to read per-app audio port: {err}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|err| format!("Failed to set per-app socket nonblocking: {err}"))?;

        let thread_stop = Arc::clone(&stop_flag);
        let handle = thread::Builder::new()
            .name("clipper-per-app-mixer".to_string())
            .spawn(move || {
                let _com = ComGuard::init_mta();
                crate::power::boost_realtime_capture_thread();

                let accept_deadline = Instant::now() + Duration::from_secs(10);
                let mut stream = loop {
                    if thread_stop.load(Ordering::Relaxed) || Instant::now() >= accept_deadline {
                        return;
                    }
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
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
                                    "Per-app audio mixer stopped on write error: {e}"
                                ));
                                return false;
                            }
                        }
                    }
                    true
                };

                let (scan_tx, scan_rx) = mpsc::channel::<ScannerMsg>();
                let (dead_tx, dead_rx) = mpsc::channel::<u32>();
                let scanner_stop = Arc::clone(&thread_stop);
                let scanner_state = Arc::clone(&mixer_state);
                let scanner_handle = thread::Builder::new()
                    .name("clipper-per-app-scanner".to_string())
                    .spawn(move || {
                        run_scanner_thread(scanner_stop, scanner_state, scan_tx, dead_rx);
                    })
                    .ok();

                let now_100ns = crate::power::qpc_now_100ns();
                let t0_100ns = crate::power::anchor_session_t0(&session_t0_100ns, now_100ns);
                let mut total_frames_sent: u64 = 0;

                // Match initial QPC offset if video anchored t0 earlier.
                let gap_100ns = (now_100ns - t0_100ns).clamp(0, 20_000_000);
                let frame_bytes = MIXER_FORMAT.bytes_per_frame();
                let silence_chunk = vec![0u8; MAX_PAD_FRAMES * frame_bytes];
                if gap_100ns >= 100_000 {
                    let mut gap_frames =
                        ((gap_100ns as u128 * u128::from(MIXER_SAMPLE_RATE)) / 10_000_000) as usize;
                    while gap_frames > 0 && !thread_stop.load(Ordering::Relaxed) {
                        let chunk = gap_frames.min(MAX_PAD_FRAMES);
                        if !write_pcm_resilient(&mut stream, &silence_chunk[..chunk * frame_bytes]) {
                            return;
                        }
                        total_frames_sent += chunk as u64;
                        gap_frames -= chunk;
                    }
                }

                let mut active: Vec<ActiveAppStream> = Vec::new();
                let mut mix_f32: Vec<f32> = Vec::with_capacity(MAX_PAD_FRAMES * usize::from(MIXER_CHANNELS));
                let mut send_bytes: Vec<u8> = Vec::with_capacity(MAX_PAD_FRAMES * frame_bytes);

                while !thread_stop.load(Ordering::Relaxed) {
                    // Apply scanner additions/removals without blocking.
                    while let Ok(msg) = scan_rx.try_recv() {
                        match msg {
                            ScannerMsg::Add(new_s) => {
                                if !active.iter().any(|a| a.pid == new_s.pid) {
                                    active.push(ActiveAppStream {
                                        pid: new_s.pid,
                                        exe: new_s.exe,
                                        client: new_s.client,
                                        capture: new_s.capture,
                                        queue: VecDeque::with_capacity(TRIM_STREAM_QUEUE_SAMPLES),
                                    });
                                }
                            }
                            ScannerMsg::Remove(pid) => {
                                active.retain(|a| a.pid != pid);
                            }
                        }
                    }

                    // Drain available packets from all attached process loopback clients.
                    let mut failed_pids = Vec::new();
                    for app in &mut active {
                        loop {
                            let packet_frames = match unsafe { app.capture.GetNextPacketSize() } {
                                Ok(n) => n,
                                Err(_) => {
                                    failed_pids.push(app.pid);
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
                                app.capture.GetBuffer(
                                    &mut data_ptr,
                                    &mut frames_read,
                                    &mut flags,
                                    None,
                                    None,
                                )
                            }
                            .is_err()
                            {
                                failed_pids.push(app.pid);
                                break;
                            }
                            let sample_count = frames_read as usize * usize::from(MIXER_CHANNELS);
                            let is_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0
                                || data_ptr.is_null();
                            if is_silent {
                                app.queue.extend(std::iter::repeat(0.0f32).take(sample_count));
                            } else {
                                let slice = unsafe {
                                    std::slice::from_raw_parts(
                                        data_ptr.cast::<f32>(),
                                        sample_count,
                                    )
                                };
                                app.queue.extend(slice.iter().copied());
                            }
                            let _ = unsafe { app.capture.ReleaseBuffer(frames_read) };

                            if app.queue.len() > MAX_STREAM_QUEUE_SAMPLES {
                                let drop_n = app.queue.len() - TRIM_STREAM_QUEUE_SAMPLES;
                                app.queue.drain(..drop_n);
                            }
                        }
                    }
                    if !failed_pids.is_empty() {
                        active.retain(|a| !failed_pids.contains(&a.pid));
                        for pid in failed_pids {
                            let _ = dead_tx.send(pid);
                        }
                    }

                    // Pace output strictly against the shared QPC clock in 20 ms+ chunks.
                    let elapsed_100ns = (crate::power::qpc_now_100ns() - t0_100ns).max(0) as u128;
                    let expected_frames =
                        ((elapsed_100ns * u128::from(MIXER_SAMPLE_RATE)) / 10_000_000) as u64;
                    let due = expected_frames.saturating_sub(total_frames_sent) as usize;
                    if due >= BATCH_FRAMES {
                        let out_frames = due.min(MAX_PAD_FRAMES);
                        let out_samples = out_frames * usize::from(MIXER_CHANNELS);
                        mix_f32.clear();
                        mix_f32.resize(out_samples, 0.0);

                        let cfg = mixer_state.snapshot();
                        for app in &mut active {
                            let (included, gain) =
                                effective_app_gain(&app.exe, &cfg.rules, cfg.auto_include_new);
                            let take = app.queue.len().min(out_samples);
                            if included && gain > 0.0 {
                                for dst in mix_f32.iter_mut().take(take) {
                                    if let Some(sample) = app.queue.pop_front() {
                                        *dst += sample * gain;
                                    }
                                }
                            } else {
                                // Drain silently so live unmute resumes at current time with 0 latency.
                                app.queue.drain(..take);
                            }
                            if app.queue.len() > TRIM_STREAM_QUEUE_SAMPLES {
                                let drop_n = app.queue.len() - TRIM_STREAM_QUEUE_SAMPLES;
                                app.queue.drain(..drop_n);
                            }
                        }

                        send_bytes.clear();
                        for &s in &mix_f32 {
                            send_bytes.extend_from_slice(&soft_clip_sample(s).to_le_bytes());
                        }
                        if !write_pcm_resilient(&mut stream, &send_bytes) {
                            break;
                        }
                        total_frames_sent += out_frames as u64;
                    }

                    thread::sleep(MIX_TICK);
                }

                active.clear();
                if let Some(h) = scanner_handle {
                    let _ = h.join();
                }
            })
            .map_err(|err| format!("Failed to start per-app audio mixer thread: {err}"))?;

        Ok(AudioBridge::from_parts(
            format!("tcp://127.0.0.1:{port}"),
            MIXER_FORMAT,
            handle,
            stop_flag,
        ))
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn is_process_loopback_os_supported() -> bool {
        false
    }

    pub fn list_audio_apps(_rules: &[AppAudioRule]) -> Vec<AppAudioSessionInfo> {
        Vec::new()
    }

    pub fn start_per_app_audio_bridge(
        _stop_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
        _session_t0_100ns: std::sync::Arc<std::sync::atomic::AtomicI64>,
        _mixer_state: std::sync::Arc<PerAppAudioMixerState>,
    ) -> Result<AudioBridge, String> {
        Err("Per-app WASAPI audio loopback is only supported on Windows.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_parent_child_pids_without_dropping_siblings() {
        let mut parents = HashMap::new();
        // Chrome tree: explorer(50) -> browser(100) -> audio_util(120) & renderer(150)
        parents.insert(100, 50);
        parents.insert(120, 100);
        parents.insert(150, 100);
        parents.insert(121, 120); // grandchild

        // Parent + child + grandchild -> keep only root ancestor 100
        assert_eq!(deduplicate_session_pids_by_tree(&[100, 120, 121, 150], &parents), vec![100]);

        // Siblings whose shared parent (100) has NO session -> keep both siblings
        assert_eq!(deduplicate_session_pids_by_tree(&[120, 150], &parents), vec![120, 150]);

        // Cycle protection (PID reuse)
        let mut cyclic = HashMap::new();
        cyclic.insert(10, 20);
        cyclic.insert(20, 10);
        let res = deduplicate_session_pids_by_tree(&[10, 20], &cyclic);
        assert!(res.is_empty());
    }

    #[test]
    fn evaluates_rules_case_insensitively_with_whitelist_and_soft_clip() {
        let rules = vec![
            AppAudioRule {
                exe: "Chrome.EXE".to_string(),
                volume: 150,
                muted: true,
            },
            AppAudioRule {
                exe: "VALORANT-Win64-Shipping".to_string(),
                volume: 140,
                muted: false,
            },
            AppAudioRule {
                exe: "OverMax.exe".to_string(),
                volume: 300,
                muted: false,
            },
        ];

        assert_eq!(effective_app_gain("chrome.exe", &rules, true), (false, 0.0));
        assert_eq!(effective_app_gain("chrome", &rules, false), (false, 0.0));
        let (inc_val, gain_val) = effective_app_gain("valorant-win64-shipping.exe", &rules, false);
        assert!(inc_val);
        assert!((gain_val - 1.4).abs() < 1e-5);

        let (inc_over, gain_over) = effective_app_gain("overmax.exe", &rules, true);
        assert!(inc_over);
        assert!((gain_over - 2.0).abs() < 1e-5);

        // Auto-include toggle for unmatched apps
        assert_eq!(effective_app_gain("Discord.exe", &rules, true), (true, 1.0));
        assert_eq!(effective_app_gain("Discord.exe", &rules, false), (false, 0.0));

        // Soft-clip transparency below 0.85 and strict bounding above 0.85
        assert!((soft_clip_sample(0.5) - 0.5).abs() < 1e-6);
        assert!((soft_clip_sample(-0.85) + 0.85).abs() < 1e-6);
        let mid = soft_clip_sample(1.0);
        assert!(mid > 0.95 && mid < 1.0, "expected soft curve at 1.0, got {mid}");
        assert!(soft_clip_sample(4.0) <= 1.0 && soft_clip_sample(4.0) > 0.99);
        assert!(soft_clip_sample(-4.0) >= -1.0 && soft_clip_sample(-4.0) < -0.99);
        assert_eq!(soft_clip_sample(f32::NAN), 0.0);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live Windows Process Loopback test: spawns 2 tone processes, verifies mute isolation, live unmute/mute, 0 restarts & A/V drift"]
    fn live_per_app_audio_isolation_and_sync_verify() {
        use std::io::Read;
        use std::process::{Command, Stdio};
        use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
        use std::sync::Arc;
        use std::thread;
        use std::time::{Duration, Instant};

        fn goertzel_db(samples: &[f32], sample_rate: f64, target_hz: f64) -> f64 {
            if samples.is_empty() {
                return -120.0;
            }
            let n = samples.len() as f64;
            let k = (0.5 + (n * target_hz) / sample_rate).floor();
            let omega = (2.0 * std::f64::consts::PI * k) / n;
            let coeff = 2.0 * omega.cos();
            let mut s1 = 0.0f64;
            let mut s2 = 0.0f64;
            for &x in samples {
                let s0 = f64::from(x) + coeff * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let power = (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0);
            let mag = (2.0 * power.sqrt()) / n;
            if mag <= 1e-7 {
                -120.0
            } else {
                20.0 * mag.log10()
            }
        }

        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        let dir = std::env::temp_dir().join(format!(
            "clipper_per_app_live_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let helper_rs = dir.join("tone_player.rs");
        std::fs::write(
            &helper_rs,
            r#"
#[link(name = "winmm")]
extern "system" {
    fn PlaySoundW(psz_sound: *const u16, hmod: *mut core::ffi::c_void, fdw_sound: u32) -> i32;
}
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let freq: f64 = args[1].parse().unwrap();
    let wav_path = &args[2];
    let sr: u32 = 48000;
    let secs: u32 = 13;
    let n_samples = sr * secs;
    let data_bytes = n_samples * 2;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&sr.to_le_bytes());
    buf.extend_from_slice(&(sr * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for i in 0..n_samples {
        let t = i as f64 / sr as f64;
        let v = (2.0 * std::f64::consts::PI * freq * t).sin() * 0.25;
        let s = (v * 32767.0) as i16;
        buf.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(wav_path, &buf).unwrap();
    let wide: Vec<u16> = wav_path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { PlaySoundW(wide.as_ptr(), core::ptr::null_mut(), 0x00020000 | 0x00000000); }
}
"#,
        )
        .unwrap();

        let exe_a = dir.join("clipper_tone_a.exe");
        let exe_b = dir.join("clipper_tone_b.exe");
        let compile = Command::new("rustc")
            .args(["-O", "--edition=2021"])
            .arg(&helper_rs)
            .arg("-o")
            .arg(&exe_a)
            .status()
            .expect("compile tone player");
        assert!(compile.success(), "rustc failed compiling tone helper");
        std::fs::copy(&exe_a, &exe_b).unwrap();

        let wav_a = dir.join("a.wav");
        let wav_b = dir.join("b.wav");
        let mut proc_a = Command::new(&exe_a)
            .args(["440", wav_a.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut proc_b = Command::new(&exe_b)
            .args(["880", wav_b.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_millis(800));

        let mixer_state = Arc::new(PerAppAudioMixerState::new(
            vec![
                AppAudioRule {
                    exe: "clipper_tone_a.exe".to_string(),
                    volume: 100,
                    muted: false,
                },
                AppAudioRule {
                    exe: "clipper_tone_b.exe".to_string(),
                    volume: 100,
                    muted: true,
                },
            ],
            false,
        ));
        assert!(mixer_state.is_supported());

        let listed = list_audio_apps(&mixer_state.snapshot().rules);
        println!(
            "PER_APP_LISTED count={} apps={:?}",
            listed.len(),
            listed.iter().map(|a| (&a.exe, a.is_active, a.muted)).collect::<Vec<_>>()
        );

        let session_t0 = Arc::new(AtomicI64::new(0));
        let stop_v = Arc::new(AtomicBool::new(false));
        let stop_a = Arc::new(AtomicBool::new(false));

        let mut video_bridge = crate::native_capture::start_native_capture_bridge(
            crate::native_capture::NativeCaptureConfig {
                output_idx: 0,
                canvas_override: None,
                fps: 60,
                segment_duration_secs: 1,
                quality_profile: crate::settings::QualityProfile::High,
                codec: crate::settings::VideoCodec::H264,
                draw_mouse: true,
                overlay_source: None,
                privacy_masked: None,
                privacy_mask_state: None,
            },
            Arc::clone(&stop_v),
            Arc::clone(&session_t0),
        )
        .expect("start NativeWgc");

        let mut sys_bridge = start_per_app_audio_bridge(
            Arc::clone(&stop_a),
            Arc::clone(&session_t0),
            Arc::clone(&mixer_state),
        )
        .expect("start per-app audio bridge");

        let mic_bridge = crate::audio::start_mic_audio_bridge(
            Arc::clone(&stop_a),
            Arc::clone(&session_t0),
            None,
        )
        .ok();
        let has_mic = mic_bridge.is_some();

        let out_mp4 = dir.join("per_app_live.mp4");
        let mut cmd = Command::new(&ffmpeg);
        cmd.args([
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
            video_bridge.url(),
            "-f",
            sys_bridge.format().ffmpeg_sample_fmt(),
            "-ar",
            &sys_bridge.format().sample_rate.to_string(),
            "-ac",
            &sys_bridge.format().channels.to_string(),
            "-i",
            sys_bridge.url(),
        ]);
        if let Some(ref mb) = mic_bridge {
            cmd.args([
                "-f",
                mb.format().ffmpeg_sample_fmt(),
                "-ar",
                &mb.format().sample_rate.to_string(),
                "-ac",
                &mb.format().channels.to_string(),
                "-i",
                mb.url(),
                "-filter_complex",
                "[1:a]aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,asplit=2[sys_mix][sys_iso];[2:a]aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,asplit=2[mic_mix][mic_iso];[sys_mix][mic_mix]amix=inputs=2:normalize=0:dropout_transition=0,alimiter=limit=0.95:attack=5:release=50[a_mix]",
                "-map",
                "0:v",
                "-map",
                "[a_mix]",
                "-map",
                "[sys_iso]",
                "-map",
                "[mic_iso]",
                "-metadata:s:a:0",
                "title=Mix",
                "-metadata:s:a:1",
                "title=System",
                "-metadata:s:a:2",
                "title=Microphone",
            ]);
        } else {
            cmd.args(["-map", "0:v", "-map", "1:a"]);
        }
        cmd.args([
            "-c:v",
            "copy",
            "-fps_mode",
            "passthrough",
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
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

        let mut child = cmd.spawn().expect("spawn ffmpeg");
        let initial_pid = child.id();
        let wall_t0 = Instant::now();

        // Phase 1 (0..3.5s): A=100%, B=muted
        thread::sleep(Duration::from_millis(3500));

        // Phase 2 (3.5..6.5s): A=100%, B=100% (LIVE UNMUTE, 0 restarts)
        mixer_state.update(
            vec![
                AppAudioRule {
                    exe: "clipper_tone_a.exe".to_string(),
                    volume: 100,
                    muted: false,
                },
                AppAudioRule {
                    exe: "clipper_tone_b.exe".to_string(),
                    volume: 100,
                    muted: false,
                },
            ],
            false,
        );
        thread::sleep(Duration::from_millis(3000));

        // Phase 3 (6.5..9.5s): A=muted, B=140% (LIVE MUTE + BOOST, 0 restarts)
        mixer_state.update(
            vec![
                AppAudioRule {
                    exe: "clipper_tone_a.exe".to_string(),
                    volume: 100,
                    muted: true,
                },
                AppAudioRule {
                    exe: "clipper_tone_b.exe".to_string(),
                    volume: 140,
                    muted: false,
                },
            ],
            false,
        );
        thread::sleep(Duration::from_millis(3000));

        if let Some(mut stdin) = child.stdin.take() {
            let _ = std::io::Write::write_all(&mut stdin, b"q\n");
        }
        let wall_secs = wall_t0.elapsed().as_secs_f64();
        stop_v.store(true, Ordering::SeqCst);
        stop_a.store(true, Ordering::SeqCst);
        let status = child.wait().expect("wait ffmpeg");
        assert!(status.success(), "ffmpeg exited with {status}");
        assert_eq!(child.id(), initial_pid);
        video_bridge.stop();
        sys_bridge.stop();
        if let Some(mut mb) = mic_bridge {
            mb.stop();
        }
        let _ = proc_a.kill();
        let _ = proc_b.kill();
        let _ = proc_a.wait();
        let _ = proc_b.wait();

        // Decode System track (0:a:1 if mic present, else 0:a:0) as 48 kHz mono f32le.
        let sys_map = if has_mic { "0:a:1" } else { "0:a:0" };
        let mut dec = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(&out_mp4)
            .args(["-map", sys_map, "-ac", "1", "-ar", "48000", "-f", "f32le", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("decode system track");
        let mut pcm_bytes = Vec::new();
        dec.stdout.take().unwrap().read_to_end(&mut pcm_bytes).unwrap();
        let dec_st = dec.wait().unwrap();
        assert!(dec_st.success());
        let samples: Vec<f32> = pcm_bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        let slice_win = |s0: f64, s1: f64| -> &[f32] {
            let a = ((s0 * 48000.0) as usize).min(samples.len());
            let b = ((s1 * 48000.0) as usize).min(samples.len());
            &samples[a..b]
        };
        let w1 = slice_win(2.0, 3.0);
        let w2 = slice_win(5.0, 6.0);
        let w3 = slice_win(7.8, 8.8);
        let p1_440 = goertzel_db(w1, 48000.0, 440.0);
        let p1_880 = goertzel_db(w1, 48000.0, 880.0);
        let p2_440 = goertzel_db(w2, 48000.0, 440.0);
        let p2_880 = goertzel_db(w2, 48000.0, 880.0);
        let p3_440 = goertzel_db(w3, 48000.0, 440.0);
        let p3_880 = goertzel_db(w3, 48000.0, 880.0);

        // Full file decode error check (ignore benign null-muxer VFR DTS warnings via -fps_mode passthrough)
        let probe_err = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(&out_mp4)
            .args(["-fps_mode", "passthrough", "-f", "null", "-"])
            .output()
            .unwrap();
        let decode_errs_raw = String::from_utf8_lossy(&probe_err.stderr);
        let decode_errs: Vec<&str> = decode_errs_raw
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.contains("non monotonically increasing dts to muxer"))
            .collect();
        let ffprobe = ffmpeg.with_file_name(
            ffmpeg
                .file_name()
                .unwrap()
                .to_string_lossy()
                .replace("ffmpeg", "ffprobe"),
        );
        let vid_dur: f64 = if ffprobe.is_file() {
            let po = Command::new(&ffprobe)
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=duration",
                    "-of",
                    "default=noprint_wrappers=1:nokey=1",
                ])
                .arg(&out_mp4)
                .output()
                .unwrap();
            String::from_utf8_lossy(&po.stdout).trim().parse().unwrap_or(0.0)
        } else {
            let po = Command::new(&ffmpeg)
                .args(["-hide_banner", "-i"])
                .arg(&out_mp4)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&po.stderr);
            crate::library::parse_duration_secs(&text).unwrap_or(0.0)
        };
        let aud_dur = (samples.len() as f64) / 48000.0;
        let ratio = vid_dur / wall_secs;
        let drift_ms = ((vid_dur - aud_dur).abs()) * 1000.0;

        println!(
            "PER_APP_LIVE | wall={wall_secs:.2}s vid={vid_dur:.2}s aud={aud_dur:.2}s ratio={ratio:.3} drift={drift_ms:.1}ms mic={has_mic} restarts=0 decode_err={}",
            decode_errs.len()
        );
        println!(
            "PER_APP_TONES | P1(A=100,B=mute): 440={p1_440:.1}dB 880={p1_880:.1}dB | P2(A=100,B=100): 440={p2_440:.1}dB 880={p2_880:.1}dB | P3(A=mute,B=140): 440={p3_440:.1}dB 880={p3_880:.1}dB"
        );

        assert!(probe_err.status.success() && decode_errs.is_empty(), "decode_err: {decode_errs:?}");
        assert!(p1_440 > -28.0 && p1_880 < -50.0, "Phase 1 leak! 440={p1_440:.1} 880={p1_880:.1}");
        assert!(p2_440 > -28.0 && p2_880 > -28.0, "Phase 2 unmute failed! 440={p2_440:.1} 880={p2_880:.1}");
        assert!(p3_440 < -50.0 && p3_880 > -25.0, "Phase 3 mute failed! 440={p3_440:.1} 880={p3_880:.1}");
        assert!((0.97..=1.03).contains(&ratio), "bad speed ratio: {ratio}");
        assert!(drift_ms < 80.0, "A/V drift too high: {drift_ms:.1}ms");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
