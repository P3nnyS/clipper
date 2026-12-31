use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager};

const MAX_LOG_BYTES: u64 = 1_048_576; // 1 MiB
const LOG_DIR_NAME: &str = "logs";
const LOG_FILE_NAME: &str = "clipper.log";
const LOG_BACKUP_NAME: &str = "clipper.log.1";

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock() -> &'static Mutex<()> {
    LOG_LOCK.get_or_init(|| Mutex::new(()))
}

fn format_timestamp_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86_400;
    let sod = secs % 86_400;
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;
    let ss = sod % 60;

    // Howard Hinnant civil-from-days algorithm (UTC, zero dependencies).
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

fn rotate_if_needed(path: &Path) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.len() < MAX_LOG_BYTES {
        return;
    }
    let backup = path.with_file_name(LOG_BACKUP_NAME);
    let _ = fs::remove_file(&backup);
    let _ = fs::rename(path, &backup);
}

fn write_line_to(path: &Path, level: &str, msg: &str) {
    let Ok(_guard) = lock().lock() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    rotate_if_needed(path);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let ts = format_timestamp_utc();
        let clean = msg.replace(['\r', '\n'], " ");
        let _ = writeln!(file, "[{ts}] [{level}] {clean}");
    }
}

pub fn log_dir(app: &AppHandle) -> PathBuf {
    let base = app
        .path()
        .app_local_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("clipper_logs"));
    base.join(LOG_DIR_NAME)
}

pub fn init(app: &AppHandle) {
    let path = log_dir(app).join(LOG_FILE_NAME);
    let _ = LOG_PATH.set(path);
    info(&format!(
        "Clipper v{} logger initialized ({})",
        app.package_info().version,
        std::env::consts::OS
    ));
}

pub fn info(msg: &str) {
    if let Some(path) = LOG_PATH.get() {
        write_line_to(path, "INFO", msg);
    }
}

pub fn warn(msg: &str) {
    if let Some(path) = LOG_PATH.get() {
        write_line_to(path, "WARN", msg);
    }
}

pub fn error(msg: &str) {
    if let Some(path) = LOG_PATH.get() {
        write_line_to(path, "ERROR", msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_log_file_at_size_limit() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_log_test_{nonce}"));
        let log_file = dir.join(LOG_FILE_NAME);
        let backup_file = dir.join(LOG_BACKUP_NAME);
        fs::create_dir_all(&dir).unwrap();
        fs::write(&log_file, vec![b'x'; MAX_LOG_BYTES as usize + 16]).unwrap();

        write_line_to(&log_file, "INFO", "after rotation");
        assert!(backup_file.is_file());
        let content = fs::read_to_string(&log_file).unwrap();
        assert!(content.contains("[INFO] after rotation"));

        let _ = fs::remove_dir_all(&dir);
    }
}
