use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("Uygulama durumu kilitlenemedi.")]
    StatePoisoned,

    #[error("Kayıt motoru hatası: {0}")]
    Recorder(String),

    #[error("Ayar hatası: {0}")]
    Settings(String),

    #[error("Kısayol hatası: {0}")]
    Hotkey(String),

    #[error("Klip hatası: {0}")]
    Clip(String),

    #[error("Tauri hatası: {0}")]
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
