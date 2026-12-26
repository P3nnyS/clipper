use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

pub const LIBRARY_META_FILE_NAME: &str = "library_meta.json";
pub const LIBRARY_META_CHANGED_EVENT: &str = "library-meta-changed";
const MAX_TAG_LEN: usize = 24;
const MAX_TAGS_PER_ITEM: usize = 12;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaMetaEntry {
    pub favorite: bool,
    pub tags: Vec<String>,
    pub markers: Vec<f64>,
}

impl MediaMetaEntry {
    pub fn is_empty(&self) -> bool {
        !self.favorite && self.tags.is_empty() && self.markers.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibraryMetaStore {
    pub entries: HashMap<String, MediaMetaEntry>,
}

pub struct LibraryMetaManager {
    path: PathBuf,
    store: Mutex<LibraryMetaStore>,
}

impl LibraryMetaManager {
    pub fn load(path: PathBuf) -> Self {
        let store = load_library_meta(&path);
        Self {
            path,
            store: Mutex::new(store),
        }
    }

    pub fn snapshot(&self) -> HashMap<String, MediaMetaEntry> {
        self.store
            .lock()
            .map(|g| g.entries.clone())
            .unwrap_or_default()
    }

    pub fn set_favorite(&self, id: &str, favorite: bool) -> Result<HashMap<String, MediaMetaEntry>, String> {
        let mut guard = self.store.lock().map_err(|_| "Failed to lock library metadata.".to_string())?;
        set_favorite_in_store(&mut guard, id, favorite);
        save_library_meta(&self.path, &guard)?;
        Ok(guard.entries.clone())
    }

    pub fn set_tags(&self, id: &str, tags: Vec<String>) -> Result<HashMap<String, MediaMetaEntry>, String> {
        let mut guard = self.store.lock().map_err(|_| "Failed to lock library metadata.".to_string())?;
        set_tags_in_store(&mut guard, id, tags);
        save_library_meta(&self.path, &guard)?;
        Ok(guard.entries.clone())
    }

    pub fn bulk_update(
        &self,
        ids: &[String],
        favorite: Option<bool>,
        add_tag: Option<&str>,
    ) -> Result<HashMap<String, MediaMetaEntry>, String> {
        let mut guard = self.store.lock().map_err(|_| "Failed to lock library metadata.".to_string())?;
        for id in ids {
            if let Some(fav) = favorite {
                set_favorite_in_store(&mut guard, id, fav);
            }
            if let Some(tag) = add_tag {
                add_tag_in_store(&mut guard, id, tag);
            }
        }
        save_library_meta(&self.path, &guard)?;
        Ok(guard.entries.clone())
    }

    #[allow(dead_code)]
    pub fn add_markers(&self, id: &str, markers: Vec<f64>) -> Result<HashMap<String, MediaMetaEntry>, String> {
        let mut guard = self.store.lock().map_err(|_| "Failed to lock library metadata.".to_string())?;
        add_markers_in_store(&mut guard, id, markers);
        save_library_meta(&self.path, &guard)?;
        Ok(guard.entries.clone())
    }

    pub fn remove_ids(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.store.lock() {
            let mut changed = false;
            for id in ids {
                if guard.entries.remove(id).is_some() {
                    changed = true;
                }
            }
            if changed {
                let _ = save_library_meta(&self.path, &guard);
            }
        }
    }
}

pub fn library_meta_file_path(app: &AppHandle) -> PathBuf {
    if let Ok(config_dir) = app.path().app_config_dir() {
        return config_dir.join(LIBRARY_META_FILE_NAME);
    }
    if let Ok(data_dir) = app.path().app_data_dir() {
        return data_dir.join(LIBRARY_META_FILE_NAME);
    }
    PathBuf::from(LIBRARY_META_FILE_NAME)
}

pub fn sanitize_tag(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean: String = trimmed.chars().take(MAX_TAG_LEN).collect();
    Some(clean)
}

pub fn sanitize_tags(raw_tags: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in raw_tags {
        let Some(clean) = sanitize_tag(&raw) else {
            continue;
        };
        if out.iter().any(|existing| existing.eq_ignore_ascii_case(&clean)) {
            continue;
        }
        out.push(clean);
        if out.len() >= MAX_TAGS_PER_ITEM {
            break;
        }
    }
    out
}

pub fn set_favorite_in_store(store: &mut LibraryMetaStore, id: &str, favorite: bool) {
    let key = id.trim();
    if key.is_empty() {
        return;
    }
    let entry = store.entries.entry(key.to_string()).or_default();
    entry.favorite = favorite;
    if entry.is_empty() {
        store.entries.remove(key);
    }
}

pub fn set_tags_in_store(store: &mut LibraryMetaStore, id: &str, raw_tags: Vec<String>) {
    let key = id.trim();
    if key.is_empty() {
        return;
    }
    let cleaned = sanitize_tags(raw_tags);
    let entry = store.entries.entry(key.to_string()).or_default();
    entry.tags = cleaned;
    if entry.is_empty() {
        store.entries.remove(key);
    }
}

pub fn add_tag_in_store(store: &mut LibraryMetaStore, id: &str, raw_tag: &str) {
    let key = id.trim();
    let Some(clean) = sanitize_tag(raw_tag) else {
        return;
    };
    if key.is_empty() {
        return;
    }
    let entry = store.entries.entry(key.to_string()).or_default();
    if entry.tags.len() >= MAX_TAGS_PER_ITEM {
        return;
    }
    if !entry.tags.iter().any(|t| t.eq_ignore_ascii_case(&clean)) {
        entry.tags.push(clean);
    }
}

#[allow(dead_code)]
pub fn add_markers_in_store(store: &mut LibraryMetaStore, id: &str, raw_markers: Vec<f64>) {
    let key = id.trim();
    if key.is_empty() {
        return;
    }
    let mut valid: Vec<f64> = raw_markers
        .into_iter()
        .filter(|m| m.is_finite() && *m >= 0.0)
        .map(|m| (m * 100.0).round() / 100.0)
        .collect();
    if valid.is_empty() {
        return;
    }
    let entry = store.entries.entry(key.to_string()).or_default();
    entry.markers.append(&mut valid);
    entry.markers.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    entry.markers.dedup_by(|a, b| (*a - *b).abs() < 0.05);
}

pub fn load_library_meta(path: &Path) -> LibraryMetaStore {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| {
            serde_json::from_str::<LibraryMetaStore>(raw.trim_start_matches('\u{feff}')).ok()
        })
        .unwrap_or_default()
}

pub fn save_library_meta(path: &Path, store: &LibraryMetaStore) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("Failed to create metadata folder: {err}"))?;
    }
    let json = serde_json::to_string_pretty(store)
        .map_err(|err| format!("Failed to serialize library_meta.json: {err}"))?;
    let tmp_path = path.with_extension("json.tmp");
    std::fs::write(&tmp_path, json)
        .map_err(|err| format!("Failed to write temporary library_meta.json: {err}"))?;
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("Failed to update library_meta.json: {err}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn persists_favorites_tags_markers_and_cleans_empty_entries() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_libmeta_test_{nonce}"));
        let file = dir.join("library_meta.json");
        let id = "clips/Valorant_2026-12-26_12-00-00.mp4";

        let manager = LibraryMetaManager::load(file.clone());
        let after_fav = manager.set_favorite(id, true).unwrap();
        assert!(after_fav[id].favorite);

        let after_tags = manager
            .set_tags(
                id,
                vec![
                    "  Ace  ".to_string(),
                    "ace".to_string(),
                    "Clutch Moment".to_string(),
                    "   ".to_string(),
                ],
            )
            .unwrap();
        assert_eq!(after_tags[id].tags, vec!["Ace", "Clutch Moment"]);

        let after_markers = manager.add_markers(id, vec![12.345, 4.1, 12.36]).unwrap();
        assert_eq!(after_markers[id].markers, vec![4.1, 12.35]);

        // Reload from disk and verify full durability.
        let reloaded = load_library_meta(&file);
        assert!(reloaded.entries[id].favorite);
        assert_eq!(reloaded.entries[id].tags, vec!["Ace", "Clutch Moment"]);
        assert_eq!(reloaded.entries[id].markers, vec![4.1, 12.35]);

        // Bulk update adds tag & toggles favorite across multiple IDs.
        let id2 = "clips/Desktop_2026-12-26_12-05-00.mp4";
        let bulk = manager
            .bulk_update(&[id.to_string(), id2.to_string()], Some(false), Some("Highlight"))
            .unwrap();
        assert!(!bulk[id].favorite);
        assert!(bulk[id].tags.contains(&"Highlight".to_string()));
        assert_eq!(bulk[id2].tags, vec!["Highlight"]);

        // Clearing favorite + tags on an entry with no markers removes the entry cleanly.
        let cleaned = manager.set_tags(id2, Vec::new()).unwrap();
        assert!(!cleaned.contains_key(id2));

        // Removing IDs (delete / storage limit cleanup) deletes entry from disk.
        manager.remove_ids(&[id.to_string()]);
        let after_del = load_library_meta(&file);
        assert!(!after_del.entries.contains_key(id));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_safely_when_library_meta_corrupt_or_missing() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_libmeta_corrupt_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("library_meta.json");
        std::fs::write(&file, "{broken").unwrap();

        let store = load_library_meta(&file);
        assert!(store.entries.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
