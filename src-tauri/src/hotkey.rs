use std::str::FromStr;
use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    CaptureClip,
    CaptureScreenshot,
}

#[derive(Default)]
struct HotkeyState {
    clip_shortcut: Option<String>,
    screenshot_shortcut: Option<String>,
}

pub struct HotkeyManager {
    inner: Mutex<HotkeyState>,
}

impl Default for HotkeyManager {
    fn default() -> Self {
        Self {
            inner: Mutex::new(HotkeyState::default()),
        }
    }
}

pub fn parse_hotkey(spec: &str) -> Result<Shortcut, String> {
    let normalized = spec.trim();
    if normalized.is_empty() {
        return Err("Kısayol boş olamaz.".to_string());
    }
    Shortcut::from_str(normalized)
        .map_err(|err| format!("Geçersiz kısayol kombinasyonu ('{normalized}'): {err}"))
}

fn replace_shortcut(
    app: &AppHandle,
    slot: &mut Option<String>,
    other_slot: &Option<String>,
    new_hotkey: &str,
) -> Result<String, String> {
    let new_shortcut = parse_hotkey(new_hotkey)?;

    if let Some(other) = other_slot.as_deref() {
        if let Ok(other_sc) = parse_hotkey(other) {
            if other_sc == new_shortcut {
                return Err(format!(
                    "'{new_hotkey}' kısayolu zaten diğer eylem için kullanılıyor."
                ));
            }
        }
    }

    let prev = slot.clone();
    if prev.as_deref() == Some(new_hotkey) && app.global_shortcut().is_registered(new_shortcut) {
        return Ok(new_hotkey.to_string());
    }

    if let Some(prev_str) = prev.as_deref() {
        if let Ok(prev_shortcut) = parse_hotkey(prev_str) {
            let _ = app.global_shortcut().unregister(prev_shortcut);
        }
    }

    match app.global_shortcut().register(new_shortcut) {
        Ok(()) => {
            *slot = Some(new_hotkey.to_string());
            Ok(new_hotkey.to_string())
        }
        Err(err) => {
            // Roll back so the user keeps the previous working shortcut.
            if let Some(prev_str) = prev.as_deref() {
                if let Ok(prev_shortcut) = parse_hotkey(prev_str) {
                    let _ = app.global_shortcut().register(prev_shortcut);
                }
            }
            Err(format!(
                "'{new_hotkey}' kısayolu kaydedilemedi (başka bir uygulama kullanıyor olabilir): {err}"
            ))
        }
    }
}

/// Registers the clip capture shortcut and cleanly replaces the previous one.
pub fn apply_hotkey(app: &AppHandle, new_hotkey: &str) -> Result<String, String> {
    let manager = app.state::<HotkeyManager>();
    let mut guard = manager
        .inner
        .lock()
        .map_err(|_| "Kısayol durumu kilitlenemedi.".to_string())?;
    let other = guard.screenshot_shortcut.clone();
    replace_shortcut(app, &mut guard.clip_shortcut, &other, new_hotkey)
}

/// Registers the screenshot shortcut and cleanly replaces the previous one.
pub fn apply_screenshot_hotkey(app: &AppHandle, new_hotkey: &str) -> Result<String, String> {
    let manager = app.state::<HotkeyManager>();
    let mut guard = manager
        .inner
        .lock()
        .map_err(|_| "Kısayol durumu kilitlenemedi.".to_string())?;
    let other = guard.clip_shortcut.clone();
    replace_shortcut(app, &mut guard.screenshot_shortcut, &other, new_hotkey)
}

/// Matches a pressed global shortcut against the registered clip/screenshot actions.
pub fn resolve_action(app: &AppHandle, pressed: &Shortcut) -> Option<HotkeyAction> {
    let manager = app.try_state::<HotkeyManager>()?;
    let guard = manager.inner.lock().ok()?;
    if let Some(clip) = guard.clip_shortcut.as_deref() {
        if let Ok(sc) = parse_hotkey(clip) {
            if &sc == pressed {
                return Some(HotkeyAction::CaptureClip);
            }
        }
    }
    if let Some(shot) = guard.screenshot_shortcut.as_deref() {
        if let Ok(sc) = parse_hotkey(shot) {
            if &sc == pressed {
                return Some(HotkeyAction::CaptureScreenshot);
            }
        }
    }
    None
}

/// Temporarily unregisters active shortcuts while the user records a new hotkey in the UI.
pub fn suspend_hotkey(app: &AppHandle) {
    let Some(manager) = app.try_state::<HotkeyManager>() else {
        return;
    };
    if let Ok(guard) = manager.inner.lock() {
        for spec in [
            guard.clip_shortcut.as_deref(),
            guard.screenshot_shortcut.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if let Ok(shortcut) = parse_hotkey(spec) {
                let _ = app.global_shortcut().unregister(shortcut);
            }
        }
    };
}

/// Re-registers stored shortcuts after key capture is cancelled or completed.
pub fn resume_hotkey(app: &AppHandle) -> Result<(), String> {
    let Some(manager) = app.try_state::<HotkeyManager>() else {
        return Ok(());
    };
    let (clip, shot) = {
        let guard = manager
            .inner
            .lock()
            .map_err(|_| "Kısayol durumu kilitlenemedi.".to_string())?;
        (guard.clip_shortcut.clone(), guard.screenshot_shortcut.clone())
    };
    let mut first_err: Option<String> = None;
    for spec in [clip, shot].into_iter().flatten() {
        let shortcut = parse_hotkey(&spec)?;
        if !app.global_shortcut().is_registered(shortcut) {
            if let Err(err) = app.global_shortcut().register(shortcut) {
                if first_err.is_none() {
                    first_err = Some(format!("Kısayol yeniden etkinleştirilemedi ({spec}): {err}"));
                }
            }
        }
    }
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

pub fn unregister_all(app: &AppHandle) {
    let _ = app.global_shortcut().unregister_all();
    if let Some(manager) = app.try_state::<HotkeyManager>() {
        if let Ok(mut guard) = manager.inner.lock() {
            guard.clip_shortcut = None;
            guard.screenshot_shortcut = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_global_hotkeys() {
        assert!(parse_hotkey("Alt+F10").is_ok());
        assert!(parse_hotkey("Ctrl+Shift+F10").is_ok());
        assert!(parse_hotkey("Ctrl+Shift+F11").is_ok());
        assert!(parse_hotkey("Ctrl+Shift+S").is_ok());
        assert!(parse_hotkey("F9").is_ok());
        assert!(parse_hotkey("").is_err());
    }
}
