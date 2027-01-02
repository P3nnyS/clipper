use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Windows process creation flag preventing a flashing console window for background FFmpeg calls.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Windows priority class flag keeping offline exports from competing with games.
#[cfg(windows)]
pub const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

/// Windows normal priority class for real-time capture so games never starve live frame pacing.
#[cfg(windows)]
pub const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;

/// Returns Win32 creation flags for live capture (`CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS`).
/// Never uses `BELOW_NORMAL_PRIORITY_CLASS`, preventing frame starvation under active game load.
pub fn live_capture_creation_flags() -> u32 {
    #[cfg(windows)]
    {
        CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Returns Win32 creation flags for offline exports (`CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS`).
pub fn offline_export_creation_flags() -> u32 {
    #[cfg(windows)]
    {
        CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Applies `CREATE_NO_WINDOW` on Windows so spawned FFmpeg processes run invisibly.
pub fn configure_background_command(cmd: &mut Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Applies `CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS` for real-time live capture (`Buffer` / `Manual`).
pub fn configure_live_capture_command(cmd: &mut Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(live_capture_creation_flags());
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Applies `CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS` for offline exports (`Trim`, `Crop`, `GIF`, `Target Size`).
pub fn configure_offline_export_command(cmd: &mut Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(offline_export_creation_flags());
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FfmpegStatus {
    SidecarReady {
        path: String,
        version: String,
    },
    SystemDetected {
        path: String,
        version: String,
    },
    Missing {
        reason: String,
    },
}

impl FfmpegStatus {
    pub fn binary_path(&self) -> Option<PathBuf> {
        match self {
            Self::SidecarReady { path, .. } | Self::SystemDetected { path, .. } => {
                Some(PathBuf::from(path))
            }
            Self::Missing { .. } => None,
        }
    }
}

/// Resolves the embedded FFmpeg sidecar binary path across dev, test, and bundled layouts.
pub fn resolve_sidecar_path() -> Option<PathBuf> {
    let target_exe = if cfg!(windows) {
        "ffmpeg-x86_64-pc-windows-msvc.exe"
    } else {
        "ffmpeg"
    };
    let plain_exe = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };

    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(exe_dir) = current_exe.parent() {
            // Tauri externalBin places the sidecar next to the app executable as ffmpeg.exe.
            let candidates = [
                exe_dir.join(plain_exe),
                exe_dir.join(target_exe),
                exe_dir.join("binaries").join(plain_exe),
                exe_dir.join("binaries").join(target_exe),
            ];
            for candidate in candidates {
                if candidate.is_file()
                    && candidate
                        .metadata()
                        .map(|m| m.len() > 0)
                        .unwrap_or(false)
                {
                    return Some(candidate);
                }
            }
        }
    }

    // In debug/test builds, check the source tree's sidecar directory directly.
    #[cfg(debug_assertions)]
    {
        let manifest_candidate = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("binaries")
            .join(target_exe);
        if manifest_candidate.is_file()
            && manifest_candidate
                .metadata()
                .map(|m| m.len() > 0)
                .unwrap_or(false)
        {
            return Some(manifest_candidate);
        }
    }

    None
}

fn find_system_ffmpeg() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

const VERSION_PROBE_TIMEOUT: Duration = Duration::from_millis(3500);
const MAX_VERSION_STDOUT_BYTES: usize = 16 * 1024;

fn read_ffmpeg_version(binary: &Path) -> Result<String, String> {
    let mut cmd = Command::new(binary);
    cmd.args(["-hide_banner", "-version"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    configure_background_command(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("Failed to run FFmpeg: {err}"))?;

    let stdout_pipe = child.stdout.take();
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout_pipe {
            let _ = pipe.take(MAX_VERSION_STDOUT_BYTES as u64).read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let deadline = Instant::now() + VERSION_PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("FFmpeg version check timed out.".to_string());
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("Failed to wait for FFmpeg: {err}"));
            }
        }
    };

    let stdout = stdout_thread.join().unwrap_or_default();
    let exit_status = status?;

    if !exit_status.success() {
        return Err(format!("FFmpeg exit code: {exit_status}"));
    }

    let first_line = stdout.lines().next().unwrap_or_default();
    Ok(parse_version_line(first_line))
}

pub fn parse_version_line(line: &str) -> String {
    if let Some(rest) = line.strip_prefix("ffmpeg version ") {
        rest.split_whitespace().next().unwrap_or("unknown").to_string()
    } else if line.trim().is_empty() {
        "unknown".to_string()
    } else {
        line.trim().to_string()
    }
}

/// Verifies the bundled sidecar FFmpeg binary first, falling back to PATH if missing or broken.
pub fn verify_ffmpeg() -> FfmpegStatus {
    let mut sidecar_err: Option<String> = None;
    if let Some(sidecar) = resolve_sidecar_path() {
        match read_ffmpeg_version(&sidecar) {
            Ok(version) => {
                return FfmpegStatus::SidecarReady {
                    path: sidecar.to_string_lossy().into_owned(),
                    version,
                };
            }
            Err(reason) => {
                crate::logger::warn(&format!(
                    "Bundled FFmpeg sidecar verification failed ({reason}); trying system PATH fallback."
                ));
                sidecar_err = Some(reason);
            }
        }
    }

    if let Some(system_bin) = find_system_ffmpeg() {
        return match read_ffmpeg_version(&system_bin) {
            Ok(version) => FfmpegStatus::SystemDetected {
                path: system_bin.to_string_lossy().into_owned(),
                version,
            },
            Err(reason) => FfmpegStatus::Missing {
                reason: format!("Failed to verify system FFmpeg: {reason}"),
            },
        };
    }

    if let Some(reason) = sidecar_err {
        return FfmpegStatus::Missing {
            reason: format!("Failed to verify bundled sidecar: {reason}"),
        };
    }

    FfmpegStatus::Missing {
        reason: "src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe not found.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gyan_ffmpeg_version_line() {
        let line =
            "ffmpeg version 9.1-essentials_build-www.gyan.dev Copyright (c) 2000-2026 the FFmpeg developers";
        assert_eq!(parse_version_line(line), "9.1-essentials_build-www.gyan.dev");
    }

    #[test]
    fn verifies_embedded_sidecar_binary() {
        let status = verify_ffmpeg();
        assert!(
            matches!(status, FfmpegStatus::SidecarReady { .. }),
            "expected SidecarReady, got {status:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn separates_live_capture_normal_priority_from_offline_export_below_normal() {
        let live = live_capture_creation_flags();
        let offline = offline_export_creation_flags();

        assert_ne!(live & CREATE_NO_WINDOW, 0);
        assert_ne!(live & NORMAL_PRIORITY_CLASS, 0);
        assert_eq!(
            live & BELOW_NORMAL_PRIORITY_CLASS,
            0,
            "live capture must NOT use BELOW_NORMAL_PRIORITY_CLASS"
        );

        assert_ne!(offline & CREATE_NO_WINDOW, 0);
        assert_ne!(
            offline & BELOW_NORMAL_PRIORITY_CLASS,
            0,
            "offline export must keep BELOW_NORMAL_PRIORITY_CLASS"
        );
    }
}
