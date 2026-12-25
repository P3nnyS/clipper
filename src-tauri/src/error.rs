use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("Failed to lock application state.")]
    StatePoisoned,

    #[error("Capture engine error: {0}")]
    Recorder(String),

    #[error("Settings error: {0}")]
    Settings(String),

    #[error("Hotkey error: {0}")]
    Hotkey(String),

    #[error("Clip error: {0}")]
    Clip(String),

    #[error("Tauri error: {0}")]
    Tauri(#[from] tauri::Error),
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}
