use tauri::{
    image::Image,
    menu::{MenuBuilder, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, Wry,
};

use crate::error::AppError;
use crate::i18n;
use crate::recorder;
use crate::state::{AppState, RecordingStatus};
use crate::window;

pub const TRAY_ID: &str = "clipper-main-tray";

const MENU_OPEN_ID: &str = "open_ui";
const MENU_TOGGLE_PAUSE_ID: &str = "toggle_pause";
const MENU_QUIT_ID: &str = "quit_app";

const ICON_ACTIVE_BYTES: &[u8] = include_bytes!("../icons/tray-active.png");
const ICON_PAUSED_BYTES: &[u8] = include_bytes!("../icons/tray-paused.png");
const ICON_NEUTRAL_BYTES: &[u8] = include_bytes!("../icons/32x32.png");

/// Stores dynamic menu item handles so the tray stays synchronized with recorder state and language.
pub struct TrayHandles {
    pub open_item: MenuItem<Wry>,
    pub toggle_pause_item: MenuItem<Wry>,
    pub quit_item: MenuItem<Wry>,
}

fn load_tray_icon(status: RecordingStatus, show_badge: bool) -> Result<Image<'static>, AppError> {
    let bytes = if !show_badge {
        ICON_NEUTRAL_BYTES
    } else {
        match status {
            RecordingStatus::Active | RecordingStatus::Starting => ICON_ACTIVE_BYTES,
            RecordingStatus::Paused | RecordingStatus::Error => ICON_PAUSED_BYTES,
        }
    };
    Ok(Image::from_bytes(bytes)?.to_owned())
}

/// Creates and registers the Clipper system tray icon and right-click context menu.
pub fn setup_tray(app: &AppHandle) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let snapshot = state.snapshot(app)?;
    let lang = snapshot.settings.language.as_str();
    let s = i18n::strings(lang);

    let open_item = MenuItem::with_id(app, MENU_OPEN_ID, s.open_ui, true, None::<&str>)?;
    let toggle_pause_item = MenuItem::with_id(
        app,
        MENU_TOGGLE_PAUSE_ID,
        snapshot.recording_status.tray_menu_label(lang),
        true,
        None::<&str>,
    )?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT_ID, s.quit, true, None::<&str>)?;

    let menu = MenuBuilder::new(app)
        .items(&[&open_item, &toggle_pause_item, &separator, &quit_item])
        .build()?;

    let initial_icon = load_tray_icon(
        snapshot.recording_status,
        snapshot.settings.show_tray_status_badge,
    )?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(initial_icon)
        .tooltip(snapshot.recording_status.tooltip(lang))
        .menu(&menu)
        // Right-click opens context menu; left-click restores the UI directly.
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_OPEN_ID => {
                window::show_main_window(app);
            }
            MENU_TOGGLE_PAUSE_ID => {
                let app_handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = recorder::toggle_recording(&app_handle).await;
                });
            }
            MENU_QUIT_ID => {
                let state = app.state::<AppState>();
                window::request_quit(app, &state);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            let app = tray.app_handle();
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    window::show_main_window(app);
                }
                _ => {}
            }
        })
        .build(app)?;

    app.manage(TrayHandles {
        open_item,
        toggle_pause_item,
        quit_item,
    });
    state.set_tray_active(true);

    Ok(())
}

/// Synchronizes localized tray menu labels, tooltip, and status badge icon live without restart.
pub fn sync_tray(app: &AppHandle, status: RecordingStatus, show_badge: bool) {
    let lang = app
        .try_state::<AppState>()
        .map(|s| s.current_settings().language)
        .unwrap_or_else(|| i18n::DEFAULT_LANGUAGE.to_string());
    let s = i18n::strings(&lang);

    if let Some(handles) = app.try_state::<TrayHandles>() {
        let _ = handles.open_item.set_text(s.open_ui);
        let _ = handles.toggle_pause_item.set_text(status.tray_menu_label(&lang));
        let _ = handles.quit_item.set_text(s.quit);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(status.tooltip(&lang)));
        if let Ok(icon) = load_tray_icon(status, show_badge) {
            let _ = tray.set_icon(Some(icon));
        }
    }
}
