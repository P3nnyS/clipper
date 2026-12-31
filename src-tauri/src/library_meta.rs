use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

pub const LIBRARY_META_FILE_NAME: &str = "library_meta.json";
pub const LIBRARY_META_CHANGED_EVENT: &str = "library-meta-changed";
const MAX_TAG_LEN: usize = 24;
const MAX_TAGS_PER_ITEM: usize = 12;
const MAX_ALBUM_NAME_LEN: usize = 32;
const MAX_ALBUMS: usize = 50;

pub const ALBUM_COLORS: &[&str] = &[
    "#f5a623",
    "#38bdf8",
    "#34d399",
    "#fb7185",
    "#a78bfa",
    "#fb923c",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaMetaEntry {
    pub favorite: bool,
    pub tags: Vec<String>,
    pub markers: Vec<f64>,
    pub album_ids: Vec<String>,
}

impl MediaMetaEntry {
    pub fn is_empty(&self) -> bool {
        !self.favorite && self.tags.is_empty() && self.markers.is_empty() && self.album_ids.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibraryMetaStore {
    pub entries: HashMap<String, MediaMetaEntry>,
    pub albums: Vec<Album>,
}

pub fn normalize_media_id_key(id: &str) -> String {
    let norm = id.trim().replace('\\', "/");
    #[cfg(windows)]
    {
        norm.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        norm
    }
}

fn find_entry_key(entries: &HashMap<String, MediaMetaEntry>, id: &str) -> Option<String> {
    let trimmed = id.trim();
    if entries.contains_key(trimmed) {
        return Some(trimmed.to_string());
    }
    let needle = normalize_media_id_key(trimmed);
    entries
        .keys()
        .find(|k| normalize_media_id_key(k) == needle)
        .cloned()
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

    pub fn favorite_ids(&self) -> std::collections::HashSet<String> {
        self.store
            .lock()
            .map(|g| {
                g.entries
                    .iter()
                    .filter(|(_, entry)| entry.favorite)
                    .map(|(k, _)| normalize_media_id_key(k))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn albums_snapshot(&self) -> Vec<Album> {
        self.store
            .lock()
            .map(|g| g.albums.clone())
            .unwrap_or_default()
    }

    pub fn create_album(&self, name: &str, color: Option<&str>) -> Result<Vec<Album>, String> {
        let mut guard = self.store.lock().map_err(|_| "Failed to lock library metadata.".to_string())?;
        create_album_in_store(&mut guard, name, color)?;
        save_library_meta(&self.path, &guard)?;
        Ok(guard.albums.clone())
    }

    pub fn rename_album(&self, id: &str, name: &str) -> Result<Vec<Album>, String> {
        let mut guard = self.store.lock().map_err(|_| "Failed to lock library metadata.".to_string())?;
        rename_album_in_store(&mut guard, id, name)?;
        save_library_meta(&self.path, &guard)?;
        Ok(guard.albums.clone())
    }

    pub fn delete_album(&self, id: &str) -> Result<Vec<Album>, String> {
        let mut guard = self.store.lock().map_err(|_| "Failed to lock library metadata.".to_string())?;
        delete_album_in_store(&mut guard, id);
        save_library_meta(&self.path, &guard)?;
        Ok(guard.albums.clone())
    }

    pub fn set_media_albums(
        &self,
        id: &str,
        album_ids: Vec<String>,
    ) -> Result<HashMap<String, MediaMetaEntry>, String> {
        let mut guard = self.store.lock().map_err(|_| "Failed to lock library metadata.".to_string())?;
        set_media_albums_in_store(&mut guard, id, album_ids);
        save_library_meta(&self.path, &guard)?;
        Ok(guard.entries.clone())
    }

    pub fn bulk_add_to_album(
        &self,
        ids: &[String],
        album_id: &str,
    ) -> Result<HashMap<String, MediaMetaEntry>, String> {
        let mut guard = self.store.lock().map_err(|_| "Failed to lock library metadata.".to_string())?;
        bulk_add_to_album_in_store(&mut guard, ids, album_id)?;
        save_library_meta(&self.path, &guard)?;
        Ok(guard.entries.clone())
    }

    pub fn bulk_remove_from_album(
        &self,
        ids: &[String],
        album_id: &str,
    ) -> Result<HashMap<String, MediaMetaEntry>, String> {
        let mut guard = self.store.lock().map_err(|_| "Failed to lock library metadata.".to_string())?;
        bulk_remove_from_album_in_store(&mut guard, ids, album_id)?;
        save_library_meta(&self.path, &guard)?;
        Ok(guard.entries.clone())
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
            let needles: std::collections::HashSet<String> =
                ids.iter().map(|id| normalize_media_id_key(id)).collect();
            let before = guard.entries.len();
            guard
                .entries
                .retain(|k, _| !needles.contains(&normalize_media_id_key(k)));
            if guard.entries.len() != before {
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
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return;
    }
    let key = find_entry_key(&store.entries, trimmed).unwrap_or_else(|| trimmed.to_string());
    let entry = store.entries.entry(key.clone()).or_default();
    entry.favorite = favorite;
    if entry.is_empty() {
        store.entries.remove(&key);
    }
}

pub fn set_tags_in_store(store: &mut LibraryMetaStore, id: &str, raw_tags: Vec<String>) {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return;
    }
    let cleaned = sanitize_tags(raw_tags);
    let key = find_entry_key(&store.entries, trimmed).unwrap_or_else(|| trimmed.to_string());
    let entry = store.entries.entry(key.clone()).or_default();
    entry.tags = cleaned;
    if entry.is_empty() {
        store.entries.remove(&key);
    }
}

pub fn add_tag_in_store(store: &mut LibraryMetaStore, id: &str, raw_tag: &str) {
    let trimmed = id.trim();
    let Some(clean) = sanitize_tag(raw_tag) else {
        return;
    };
    if trimmed.is_empty() {
        return;
    }
    let key = find_entry_key(&store.entries, trimmed).unwrap_or_else(|| trimmed.to_string());
    let entry = store.entries.entry(key).or_default();
    if entry.tags.len() >= MAX_TAGS_PER_ITEM {
        return;
    }
    if !entry.tags.iter().any(|t| t.eq_ignore_ascii_case(&clean)) {
        entry.tags.push(clean);
    }
}

pub fn add_markers_in_store(store: &mut LibraryMetaStore, id: &str, raw_markers: Vec<f64>) {
    let trimmed = id.trim();
    if trimmed.is_empty() {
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
    let key = find_entry_key(&store.entries, trimmed).unwrap_or_else(|| trimmed.to_string());
    let entry = store.entries.entry(key).or_default();
    entry.markers.append(&mut valid);
    entry.markers.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    entry.markers.dedup_by(|a, b| (*a - *b).abs() < 0.05);
}

pub fn sanitize_album_name(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(MAX_ALBUM_NAME_LEN).collect())
}

pub fn sanitize_album_color(raw: Option<&str>, fallback_idx: usize) -> String {
    if let Some(c) = raw.map(str::trim) {
        if c.len() == 7
            && c.starts_with('#')
            && c.bytes().skip(1).all(|b| b.is_ascii_hexdigit())
        {
            return c.to_ascii_lowercase();
        }
    }
    ALBUM_COLORS[fallback_idx % ALBUM_COLORS.len()].to_string()
}

pub fn create_album_in_store(
    store: &mut LibraryMetaStore,
    raw_name: &str,
    raw_color: Option<&str>,
) -> Result<Album, String> {
    if store.albums.len() >= MAX_ALBUMS {
        return Err("Maximum album limit reached.".to_string());
    }
    let name = sanitize_album_name(raw_name)
        .ok_or_else(|| "Album name cannot be empty.".to_string())?;
    let color = sanitize_album_color(raw_color, store.albums.len());
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut id = format!("alb_{nonce}");
    while store.albums.iter().any(|a| a.id == id) {
        id.push('x');
    }
    let album = Album { id, name, color };
    store.albums.push(album.clone());
    Ok(album)
}

pub fn rename_album_in_store(
    store: &mut LibraryMetaStore,
    album_id: &str,
    raw_name: &str,
) -> Result<(), String> {
    let name = sanitize_album_name(raw_name)
        .ok_or_else(|| "Album name cannot be empty.".to_string())?;
    let album = store
        .albums
        .iter_mut()
        .find(|a| a.id == album_id.trim())
        .ok_or_else(|| "Album not found.".to_string())?;
    album.name = name;
    Ok(())
}

/// Removes an album from the store and strips its ID from every entry's `album_ids`
/// without touching any media file on disk.
pub fn delete_album_in_store(store: &mut LibraryMetaStore, album_id: &str) {
    let target = album_id.trim();
    store.albums.retain(|a| a.id != target);
    let mut empty_keys = Vec::new();
    for (key, entry) in store.entries.iter_mut() {
        entry.album_ids.retain(|aid| aid != target);
        if entry.is_empty() {
            empty_keys.push(key.clone());
        }
    }
    for key in empty_keys {
        store.entries.remove(&key);
    }
}

pub fn set_media_albums_in_store(
    store: &mut LibraryMetaStore,
    id: &str,
    raw_album_ids: Vec<String>,
) {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut valid_ids: Vec<String> = Vec::new();
    for raw in raw_album_ids {
        let aid = raw.trim();
        if !store.albums.iter().any(|a| a.id == aid) {
            continue;
        }
        if !valid_ids.iter().any(|existing| existing == aid) {
            valid_ids.push(aid.to_string());
        }
    }
    let key = find_entry_key(&store.entries, trimmed).unwrap_or_else(|| trimmed.to_string());
    let entry = store.entries.entry(key.clone()).or_default();
    entry.album_ids = valid_ids;
    if entry.is_empty() {
        store.entries.remove(&key);
    }
}

pub fn bulk_add_to_album_in_store(
    store: &mut LibraryMetaStore,
    ids: &[String],
    album_id: &str,
) -> Result<(), String> {
    let aid = album_id.trim();
    if !store.albums.iter().any(|a| a.id == aid) {
        return Err("Album not found.".to_string());
    }
    for raw_id in ids {
        let trimmed = raw_id.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = find_entry_key(&store.entries, trimmed).unwrap_or_else(|| trimmed.to_string());
        let entry = store.entries.entry(key).or_default();
        if !entry.album_ids.iter().any(|existing| existing == aid) {
            entry.album_ids.push(aid.to_string());
        }
    }
    Ok(())
}

pub fn bulk_remove_from_album_in_store(
    store: &mut LibraryMetaStore,
    ids: &[String],
    album_id: &str,
) -> Result<(), String> {
    let aid = album_id.trim();
    if !store.albums.iter().any(|a| a.id == aid) {
        return Err("Album not found.".to_string());
    }
    for raw_id in ids {
        let trimmed = raw_id.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(key) = find_entry_key(&store.entries, trimmed) else {
            continue;
        };
        let should_drop = if let Some(entry) = store.entries.get_mut(&key) {
            entry.album_ids.retain(|existing| existing != aid);
            entry.is_empty()
        } else {
            false
        };
        if should_drop {
            store.entries.remove(&key);
        }
    }
    Ok(())
}

fn backup_corrupt_meta_file(path: &Path, reason: &str) {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(LIBRARY_META_FILE_NAME);
    let mut backup = path.with_file_name(format!("{fname}.corrupt.{ts}.bak"));
    if backup.exists() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        backup = path.with_file_name(format!("{fname}.corrupt.{ts}_{nanos}.bak"));
    }
    let res = std::fs::rename(path, &backup).or_else(|_| std::fs::copy(path, &backup).map(|_| ()));
    match res {
        Ok(()) => crate::logger::warn(&format!(
            "Corrupt {fname} ({reason}); backed up to {}",
            backup.display()
        )),
        Err(err) => crate::logger::warn(&format!(
            "Corrupt {fname} ({reason}); backup failed: {err}"
        )),
    }
}

pub fn load_library_meta(path: &Path) -> LibraryMetaStore {
    if !path.is_file() {
        return LibraryMetaStore::default();
    }
    let raw = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            backup_corrupt_meta_file(path, &format!("read error: {err}"));
            return LibraryMetaStore::default();
        }
    };
    match serde_json::from_str::<LibraryMetaStore>(raw.trim_start_matches('\u{feff}')) {
        Ok(store) => store,
        Err(err) => {
            backup_corrupt_meta_file(path, &format!("parse error: {err}"));
            LibraryMetaStore::default()
        }
    }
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
    fn falls_back_safely_and_backs_up_when_library_meta_corrupt() {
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
        assert!(store.albums.is_empty());

        let backups: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("library_meta.json.corrupt.") && n.ends_with(".bak"))
            })
            .collect();
        assert_eq!(backups.len(), 1, "corrupt metadata must be backed up to .bak");
        assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), "{broken");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn cleans_and_updates_entries_case_insensitively_on_windows() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_libmeta_ci_{nonce}"));
        let file = dir.join("library_meta.json");

        let manager = LibraryMetaManager::load(file.clone());
        let orig = "clips/Valorant_Ace.mp4";
        let _ = manager.set_favorite(orig, true).unwrap();
        let updated = manager
            .set_tags("CLIPS\\VALORANT_ACE.MP4", vec!["Clutch".to_string()])
            .unwrap();
        assert_eq!(updated.len(), 1, "case-variant must reuse existing entry");
        assert!(updated[orig].favorite);
        assert_eq!(updated[orig].tags, vec!["Clutch"]);
        assert!(manager.favorite_ids().contains("clips/valorant_ace.mp4"));

        manager.remove_ids(&["clips/valorant_ace.mp4".to_string()]);
        assert!(manager.snapshot().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manages_custom_albums_and_preserves_media_on_delete() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("clipper_albums_test_{nonce}"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("library_meta.json");
        let media_file = dir.join("Clip_1.mp4");
        std::fs::write(&media_file, b"dummy").unwrap();
        let id1 = "clips/Clip_1.mp4";
        let id2 = "exports/Anim_1.gif";

        let manager = LibraryMetaManager::load(file.clone());
        let albums = manager.create_album("  Best  Plays ", Some("#38BDF8")).unwrap();
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].name, "Best Plays");
        assert_eq!(albums[0].color, "#38bdf8");
        let alb_id = albums[0].id.clone();

        let albums = manager.rename_album(&alb_id, "Valorant Clutches").unwrap();
        assert_eq!(albums[0].name, "Valorant Clutches");

        let entries = manager
            .set_media_albums(id1, vec![alb_id.clone(), "nonexistent".to_string()])
            .unwrap();
        assert_eq!(entries[id1].album_ids, vec![alb_id.clone()]);

        let entries = manager
            .bulk_add_to_album(&[id1.to_string(), id2.to_string()], &alb_id)
            .unwrap();
        assert_eq!(entries[id1].album_ids.len(), 1);
        assert_eq!(entries[id2].album_ids, vec![alb_id.clone()]);

        // Single removal via set_media_albums drops empty entry cleanly while preserving file.
        let entries = manager.set_media_albums(id1, Vec::new()).unwrap();
        assert!(!entries.contains_key(id1));
        assert!(entries.contains_key(id2));
        assert!(media_file.is_file());

        // Re-add id1, then bulk remove both from album.
        let _ = manager
            .bulk_add_to_album(&[id1.to_string(), id2.to_string()], &alb_id)
            .unwrap();
        let entries = manager
            .bulk_remove_from_album(&[id1.to_string(), id2.to_string()], &alb_id)
            .unwrap();
        assert!(!entries.contains_key(id1));
        assert!(!entries.contains_key(id2));
        assert!(media_file.is_file());

        // Re-add id1/id2 to verify delete_album cleanup too.
        let _ = manager
            .bulk_add_to_album(&[id1.to_string(), id2.to_string()], &alb_id)
            .unwrap();

        let remaining = manager.delete_album(&alb_id).unwrap();
        assert!(remaining.is_empty());
        assert!(!manager.snapshot().contains_key(id1));
        assert!(!manager.snapshot().contains_key(id2));
        // Deleting an album must NEVER remove media files on disk.
        assert!(media_file.is_file());

        let reloaded = load_library_meta(&file);
        assert!(reloaded.albums.is_empty());
        assert!(reloaded.entries.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
