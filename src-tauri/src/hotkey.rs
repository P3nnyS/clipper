use std::str::FromStr;
use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

pub struct HotkeyManager {
    active_shortcut: Mutex<Option<String>>,
}

impl Default for HotkeyManager {
    fn default() -> Self {
        Self {
            active_shortcut: Mutex::new(None),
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

/// Registers the requested global shortcut and cleanly replaces the previous one.
/// Rolls back to the previous shortcut if registration fails.
pub fn apply_hotkey(app: &AppHandle, new_hotkey: &str) -> Result<String, String> {
    let new_shortcut = parse_hotkey(new_hotkey)?;
    let manager = app.state::<HotkeyManager>();
    let mut guard = manager
        .active_shortcut
        .lock()
        .map_err(|_| "Kısayol durumu kilitlenemedi.".to_string())?;

    let prev = guard.clone();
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
            *guard = Some(new_hotkey.to_string());
            Ok(new_hotkey.to_string())
        }
        Err(err) => {
            // Roll back so the user keeps a working shortcut.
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

/// Temporarily unregisters the active shortcut while the user records a new hotkey in the UI.
pub fn suspend_hotkey(app: &AppHandle) {
    let Some(manager) = app.try_state::<HotkeyManager>() else {
        return;
    };
    if let Ok(guard) = manager.active_shortcut.lock() {
        if let Some(active) = guard.as_deref() {
            if let Ok(shortcut) = parse_hotkey(active) {
                let _ = app.global_shortcut().unregister(shortcut);
            }
        }
    };
}

/// Re-registers the stored active shortcut after key capture is cancelled or completed.
pub fn resume_hotkey(app: &AppHandle) -> Result<(), String> {
    let Some(manager) = app.try_state::<HotkeyManager>() else {
        return Ok(());
    };
    let active = manager
        .active_shortcut
        .lock()
        .map_err(|_| "Kısayol durumu kilitlenemedi.".to_string())?
        .clone();
    if let Some(spec) = active {
        let shortcut = parse_hotkey(&spec)?;
        if !app.global_shortcut().is_registered(shortcut) {
            app.global_shortcut()
                .register(shortcut)
                .map_err(|err| format!("Kısayol yeniden etkinleştirilemedi: {err}"))?;
        }
    }
    Ok(())
}

pub fn unregister_all(app: &AppHandle) {
    let _ = app.global_shortcut().unregister_all();
    if let Some(manager) = app.try_state::<HotkeyManager>() {
        if let Ok(mut guard) = manager.active_shortcut.lock() {
            *guard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_global_hotkeys() {
        assert!(parse_hotkey("Alt+F10").is_ok());
        assert!(parse_hotkey("Ctrl+Shift+S").is_ok());
        assert!(parse_hotkey("F9").is_ok());
        assert!(parse_hotkey("").is_err());
    }
}
