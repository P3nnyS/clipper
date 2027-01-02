use std::path::{Component, Path, PathBuf};

use crate::library;
use crate::settings;

pub const ALLOWED_CLIPBOARD_MEDIA_EXTS: &[&str] = &["mp4", "png", "gif"];

/// Validates that `raw_path` is an existing, non-UNC, non-thumbnail media file (`.mp4`, `.png`,
/// `.gif`) strictly inside `clips_dir`, and returns a clean non-verbatim display path suitable
/// for Win32 `CF_HDROP` (`DROPFILES`).
pub fn validate_clipboard_media_path(clips_dir: &Path, raw_path: &Path) -> Result<PathBuf, String> {
    let raw_str = raw_path.to_string_lossy();
    if raw_str.trim().is_empty() {
        return Err("File path cannot be empty.".to_string());
    }
    if settings::is_unc_path(&raw_str) {
        return Err("Network UNC paths cannot be copied to the clipboard.".to_string());
    }

    let canonical_root = clips_dir
        .canonicalize()
        .map_err(|err| format!("Failed to access clips folder: {err}"))?;
    let canonical_target = library::ensure_path_within_dir(clips_dir, raw_path)?;
    if !canonical_target.is_file() {
        return Err("Only files can be copied to the clipboard.".to_string());
    }

    if let Ok(rel) = canonical_target.strip_prefix(&canonical_root) {
        if rel.components().any(|c| match c {
            Component::Normal(name) => name
                .to_string_lossy()
                .eq_ignore_ascii_case(library::THUMBS_DIR_NAME),
            _ => false,
        }) {
            return Err("Thumbnail cache files cannot be copied.".to_string());
        }
    }

    let file_name_lower = canonical_target
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if file_name_lower.ends_with(".part.mp4")
        || file_name_lower.ends_with(".part.png")
        || file_name_lower.ends_with(".part.gif")
    {
        return Err("Incomplete temporary files cannot be copied.".to_string());
    }

    let ext = canonical_target
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !ALLOWED_CLIPBOARD_MEDIA_EXTS.contains(&ext.as_str()) {
        return Err("Unsupported file type. Only .mp4, .png, and .gif files are allowed.".to_string());
    }

    Ok(strip_verbatim_prefix(&canonical_target))
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let raw = path.to_string_lossy();
        if let Some(stripped) = raw.strip_prefix("\\\\?\\") {
            return PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

/// Encodes a single file path into a Win32 `CF_HDROP` (`DROPFILES` + UTF-16LE double-null
/// terminated path list) byte buffer.
///
/// `DROPFILES` layout (20 bytes, little-endian):
/// - `0..4`:   `pFiles` (`u32` = `20`)
/// - `4..8`:   `pt.x` (`i32` = `0`)
/// - `8..12`:  `pt.y` (`i32` = `0`)
/// - `12..16`: `fNC` (`i32` = `0`)
/// - `16..20`: `fWide` (`i32` = `1` for Unicode UTF-16LE)
pub fn build_cf_hdrop_bytes(clean_path: &Path) -> Result<Vec<u8>, String> {
    let text = clean_path.to_string_lossy();
    if text.trim().is_empty() {
        return Err("File path cannot be empty.".to_string());
    }
    if text.encode_utf16().any(|c| c == 0) {
        return Err("File path contains an invalid null character.".to_string());
    }

    let utf16: Vec<u16> = text.encode_utf16().collect();
    let mut buf = Vec::with_capacity(20 + (utf16.len() + 2) * 2);
    buf.extend_from_slice(&20u32.to_le_bytes()); // pFiles
    buf.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    buf.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    buf.extend_from_slice(&0i32.to_le_bytes()); // fNC
    buf.extend_from_slice(&1u32.to_le_bytes()); // fWide = TRUE (UTF-16LE)
    for unit in utf16 {
        buf.extend_from_slice(&unit.to_le_bytes());
    }
    // Double UTF-16 null terminator (end of string + end of path list).
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    Ok(buf)
}

/// Validates and places a single media file (`.mp4`, `.png`, `.gif`) onto the Windows clipboard
/// as `CF_HDROP` so the user can press `Ctrl+V` directly in Discord, WhatsApp, or Explorer.
pub fn copy_media_file_to_clipboard(clips_dir: &Path, raw_path: &Path) -> Result<(), String> {
    let clean_path = validate_clipboard_media_path(clips_dir, raw_path)?;
    let payload = build_cf_hdrop_bytes(&clean_path)?;
    imp::write_cf_hdrop(&payload)
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    const CF_HDROP_FORMAT: u32 = 15;

    pub fn write_cf_hdrop(payload: &[u8]) -> Result<(), String> {
        unsafe {
            let mut opened = false;
            for _ in 0..4 {
                if OpenClipboard(None).is_ok() {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            if !opened {
                return Err("Failed to open Windows clipboard.".to_string());
            }

            let hmem = match GlobalAlloc(GMEM_MOVEABLE, payload.len()) {
                Ok(mem) => mem,
                Err(err) => {
                    let _ = CloseClipboard();
                    return Err(format!("Failed to allocate clipboard memory: {err}"));
                }
            };

            let dst = GlobalLock(hmem);
            if dst.is_null() {
                let _ = GlobalFree(Some(hmem));
                let _ = CloseClipboard();
                return Err("Failed to lock clipboard memory.".to_string());
            }

            core::ptr::copy_nonoverlapping(payload.as_ptr(), dst.cast::<u8>(), payload.len());
            let _ = GlobalUnlock(hmem);

            if EmptyClipboard().is_err() {
                let _ = GlobalFree(Some(hmem));
                let _ = CloseClipboard();
                return Err("Failed to clear Windows clipboard.".to_string());
            }

            // Ownership transfers to the clipboard ONLY when SetClipboardData succeeds.
            let set_res = SetClipboardData(CF_HDROP_FORMAT, Some(HANDLE(hmem.0)));
            let _ = CloseClipboard();
            if set_res.is_err() {
                let _ = GlobalFree(Some(hmem));
                return Err("Failed to place file on Windows clipboard.".to_string());
            }
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn write_cf_hdrop(_payload: &[u8]) -> Result<(), String> {
        Err("CF_HDROP file clipboard copy is only supported on Windows.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_dir(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn validates_allowed_media_paths_and_rejects_unsafe_targets() {
        let root = unique_dir("clipper_cf_hdrop_root");
        let outside = unique_dir("clipper_cf_hdrop_out");
        let clips = library::clips_subdir(&root);
        let thumbs = clips.join(library::THUMBS_DIR_NAME);
        let shots = library::screenshots_subdir(&root);
        let exports = library::exports_subdir(&root);
        std::fs::create_dir_all(&thumbs).unwrap();
        std::fs::create_dir_all(&shots).unwrap();
        std::fs::create_dir_all(&exports).unwrap();

        let valid_mp4 = clips.join("Game_2027-01-02_01-00-00.mp4");
        let valid_png = shots.join("Shot.png");
        let valid_gif = exports.join("Highlight.gif");
        let bad_ext = clips.join("notes.txt");
        let bad_part = clips.join("temp.part.mp4");
        let thumb_png = thumbs.join("Shot.png");
        let outside_mp4 = outside.join("outside.mp4");
        for f in [
            &valid_mp4,
            &valid_png,
            &valid_gif,
            &bad_ext,
            &bad_part,
            &thumb_png,
            &outside_mp4,
        ] {
            std::fs::write(f, b"data").unwrap();
        }

        let validated_mp4 = validate_clipboard_media_path(&root, &valid_mp4).unwrap();
        assert!(!validated_mp4.to_string_lossy().starts_with("\\\\?\\"));
        assert!(validate_clipboard_media_path(&root, &valid_png).is_ok());
        assert!(validate_clipboard_media_path(&root, &valid_gif).is_ok());

        // Reject directory, .thumbs, disallowed extensions, partial temps, missing, outside, UNC.
        assert!(validate_clipboard_media_path(&root, &clips).is_err());
        assert!(validate_clipboard_media_path(&root, &thumb_png).is_err());
        assert!(validate_clipboard_media_path(&root, &bad_ext).is_err());
        assert!(validate_clipboard_media_path(&root, &bad_part).is_err());
        assert!(validate_clipboard_media_path(&root, &clips.join("missing.mp4")).is_err());
        assert!(validate_clipboard_media_path(&root, &outside_mp4).is_err());
        assert!(validate_clipboard_media_path(&root, Path::new(r"\\server\share\clip.mp4")).is_err());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn builds_valid_utf16_double_null_cf_hdrop_payload() {
        let sample = Path::new(r"E:\Clipper\clips\Oyun_2027-01-02_01-00-00.mp4");
        let bytes = build_cf_hdrop_bytes(sample).unwrap();

        assert!(bytes.len() > 24);
        assert_eq!(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]), 20);
        assert_eq!(i32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]), 0);
        assert_eq!(i32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]), 0);
        assert_eq!(i32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]), 0);
        assert_eq!(u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]), 1);

        let units: Vec<u16> = bytes[20..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert!(units.len() >= 3);
        assert_eq!(&units[units.len() - 2..], &[0, 0]);
        let decoded = String::from_utf16(&units[..units.len() - 2]).unwrap();
        assert_eq!(decoded, sample.to_string_lossy());
    }
}
