use std::str::FromStr;
use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    CaptureClip,
    CaptureScreenshot,
    ToggleManualRecord,
    AddBookmark,
}

#[derive(Default)]
struct HotkeyState {
    clip_shortcut: Option<String>,
    screenshot_shortcut: Option<String>,
    manual_record_shortcut: Option<String>,
    bookmark_shortcut: Option<String>,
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
        return Err("Hotkey cannot be empty.".to_string());
    }
    Shortcut::from_str(normalized)
        .map_err(|err| format!("Invalid hotkey combination ('{normalized}'): {err}"))
}

fn replace_shortcut(
    app: &AppHandle,
    slot: &mut Option<String>,
    other_slots: &[Option<String>],
    new_hotkey: &str,
) -> Result<String, String> {
    let new_shortcut = parse_hotkey(new_hotkey)?;

    for other in other_slots.iter().filter_map(|s| s.as_deref()) {
        if let Ok(other_sc) = parse_hotkey(other) {
            if other_sc == new_shortcut {
                return Err(format!(
                    "'{new_hotkey}' is already used by another action."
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
                "Failed to register '{new_hotkey}' (it may be in use by another app): {err}"
            ))
        }
    }
}

fn apply_optional_shortcut(
    app: &AppHandle,
    slot: &mut Option<String>,
    other_slots: &[Option<String>],
    new_hotkey: &str,
) -> Result<bool, String> {
    let trimmed = new_hotkey.trim();
    if trimmed.is_empty() {
        if let Some(prev_str) = slot.take() {
            if let Ok(prev_sc) = parse_hotkey(&prev_str) {
                let _ = app.global_shortcut().unregister(prev_sc);
            }
        }
        return Ok(false);
    }
    replace_shortcut(app, slot, other_slots, trimmed)?;
    Ok(true)
}

/// Registers the clip capture shortcut and cleanly replaces the previous one.
pub fn apply_hotkey(app: &AppHandle, new_hotkey: &str) -> Result<String, String> {
    let manager = app.state::<HotkeyManager>();
    let mut guard = manager
        .inner
        .lock()
        .map_err(|_| "Failed to lock hotkey state.".to_string())?;
    let others = [
        guard.screenshot_shortcut.clone(),
        guard.manual_record_shortcut.clone(),
        guard.bookmark_shortcut.clone(),
    ];
    replace_shortcut(app, &mut guard.clip_shortcut, &others, new_hotkey)
}

/// Registers the screenshot shortcut and cleanly replaces the previous one.
pub fn apply_screenshot_hotkey(app: &AppHandle, new_hotkey: &str) -> Result<String, String> {
    let manager = app.state::<HotkeyManager>();
    let mut guard = manager
        .inner
        .lock()
        .map_err(|_| "Failed to lock hotkey state.".to_string())?;
    let others = [
        guard.clip_shortcut.clone(),
        guard.manual_record_shortcut.clone(),
        guard.bookmark_shortcut.clone(),
    ];
    replace_shortcut(app, &mut guard.screenshot_shortcut, &others, new_hotkey)
}

/// Registers or clears the optional manual recording toggle shortcut.
pub fn apply_manual_record_hotkey(app: &AppHandle, new_hotkey: &str) -> Result<bool, String> {
    let manager = app.state::<HotkeyManager>();
    let mut guard = manager
        .inner
        .lock()
        .map_err(|_| "Failed to lock hotkey state.".to_string())?;
    let others = [
        guard.clip_shortcut.clone(),
        guard.screenshot_shortcut.clone(),
        guard.bookmark_shortcut.clone(),
    ];
    apply_optional_shortcut(app, &mut guard.manual_record_shortcut, &others, new_hotkey)
}

/// Registers or clears the optional bookmark marker shortcut.
pub fn apply_bookmark_hotkey(app: &AppHandle, new_hotkey: &str) -> Result<bool, String> {
    let manager = app.state::<HotkeyManager>();
    let mut guard = manager
        .inner
        .lock()
        .map_err(|_| "Failed to lock hotkey state.".to_string())?;
    let others = [
        guard.clip_shortcut.clone(),
        guard.screenshot_shortcut.clone(),
        guard.manual_record_shortcut.clone(),
    ];
    apply_optional_shortcut(app, &mut guard.bookmark_shortcut, &others, new_hotkey)
}

/// Matches a pressed global shortcut against all registered actions.
pub fn resolve_action(app: &AppHandle, pressed: &Shortcut) -> Option<HotkeyAction> {
    let manager = app.try_state::<HotkeyManager>()?;
    let guard = manager.inner.lock().ok()?;
    for (slot, action) in [
        (guard.clip_shortcut.as_deref(), HotkeyAction::CaptureClip),
        (
            guard.screenshot_shortcut.as_deref(),
            HotkeyAction::CaptureScreenshot,
        ),
        (
            guard.manual_record_shortcut.as_deref(),
            HotkeyAction::ToggleManualRecord,
        ),
        (guard.bookmark_shortcut.as_deref(), HotkeyAction::AddBookmark),
    ] {
        if let Some(spec) = slot {
            if let Ok(sc) = parse_hotkey(spec) {
                if &sc == pressed {
                    return Some(action);
                }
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
            guard.manual_record_shortcut.as_deref(),
            guard.bookmark_shortcut.as_deref(),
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
    let specs = {
        let guard = manager
            .inner
            .lock()
            .map_err(|_| "Failed to lock hotkey state.".to_string())?;
        [
            guard.clip_shortcut.clone(),
            guard.screenshot_shortcut.clone(),
            guard.manual_record_shortcut.clone(),
            guard.bookmark_shortcut.clone(),
        ]
    };
    let first_err = {
        let mut first_err: Option<String> = None;
        for spec in specs.into_iter().flatten() {
            let shortcut = parse_hotkey(&spec)?;
            if !app.global_shortcut().is_registered(shortcut) {
                if let Err(err) = app.global_shortcut().register(shortcut) {
                    if first_err.is_none() {
                        first_err = Some(format!("Failed to re-enable hotkey ({spec}): {err}"));
                    }
                }
            }
        }
        first_err
    };
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// Ensures all 4 configured shortcuts remain registered after a single shortcut is rebound
/// (e.g. while `suspend_hotkey` temporarily unregistered the other 3).
pub fn ensure_all_registered(app: &AppHandle) -> (bool, bool, bool, bool) {
    let Some(manager) = app.try_state::<HotkeyManager>() else {
        return (false, false, false, false);
    };
    let specs = match manager.inner.lock() {
        Ok(guard) => [
            guard.clip_shortcut.clone(),
            guard.screenshot_shortcut.clone(),
            guard.manual_record_shortcut.clone(),
            guard.bookmark_shortcut.clone(),
        ],
        Err(_) => return (false, false, false, false),
    };
    let mut results = [false; 4];
    for (idx, opt_spec) in specs.into_iter().enumerate() {
        if let Some(spec) = opt_spec {
            if let Ok(sc) = parse_hotkey(&spec) {
                if app.global_shortcut().is_registered(sc)
                    || app.global_shortcut().register(sc).is_ok()
                {
                    results[idx] = true;
                }
            }
        }
    }
    (results[0], results[1], results[2], results[3])
}

/// Pure helper used to verify that updating one slot after suspending all 4 restores all 4.
#[cfg(test)]
fn rebind_one_and_restore_all<F>(
    slots: &mut [Option<String>; 4],
    registered: &mut [bool; 4],
    slot_idx: usize,
    new_spec: &str,
    mut register_fn: F,
) -> Result<(), String>
where
    F: FnMut(&str) -> bool,
{
    let sc = parse_hotkey(new_spec)?;
    for (i, other) in slots.iter().enumerate() {
        if i == slot_idx {
            continue;
        }
        if let Some(ref spec) = other {
            if parse_hotkey(spec)? == sc {
                return Err(format!("'{new_spec}' is already used by another action."));
            }
        }
    }
    if !register_fn(new_spec) {
        return Err(format!("Failed to register '{new_spec}'."));
    }
    slots[slot_idx] = Some(new_spec.to_string());
    registered[slot_idx] = true;
    for (i, slot) in slots.iter().enumerate() {
        if let Some(ref spec) = slot {
            if !registered[i] {
                registered[i] = register_fn(spec);
            }
        }
    }
    Ok(())
}

pub fn unregister_all(app: &AppHandle) {
    let _ = app.global_shortcut().unregister_all();
    if let Some(manager) = app.try_state::<HotkeyManager>() {
        if let Ok(mut guard) = manager.inner.lock() {
            guard.clip_shortcut = None;
            guard.screenshot_shortcut = None;
            guard.manual_record_shortcut = None;
            guard.bookmark_shortcut = None;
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

    #[test]
    fn rebinding_one_hotkey_restores_all_four_suspended_shortcuts() {
        let mut slots = [
            Some("Ctrl+Shift+F10".to_string()),
            Some("Ctrl+Shift+F11".to_string()),
            Some("F7".to_string()),
            Some("F8".to_string()),
        ];
        // Simulate suspend_hotkey(): all 4 temporarily unregistered.
        let mut registered = [false; 4];
        let mut reg_calls = Vec::new();
        rebind_one_and_restore_all(&mut slots, &mut registered, 0, "F9", |spec| {
            reg_calls.push(spec.to_string());
            true
        })
        .expect("rebind should succeed");

        assert_eq!(slots[0].as_deref(), Some("F9"));
        assert_eq!(slots[1].as_deref(), Some("Ctrl+Shift+F11"));
        assert_eq!(slots[2].as_deref(), Some("F7"));
        assert_eq!(slots[3].as_deref(), Some("F8"));
        assert_eq!(registered, [true, true, true, true]);
        assert!(reg_calls.contains(&"F9".to_string()));
        assert!(reg_calls.contains(&"Ctrl+Shift+F11".to_string()));
        assert!(reg_calls.contains(&"F7".to_string()));
        assert!(reg_calls.contains(&"F8".to_string()));
    }
}
