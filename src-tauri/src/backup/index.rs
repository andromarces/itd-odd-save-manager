use super::common::{BACKUP_DIR_NAME, INDEX_FILE_NAME};
use super::data::SourceMetadata;
use crate::atomic_file::{Loaded, load_json, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

static STORE_LOCK: Mutex<()> = Mutex::new(());

/// Locks the backup store. An operation that changes the index, or checks and then changes a
/// backup folder, holds the guard across its existence check, listing, marker check, index load,
/// change, and save. The path validation of a Tauri command runs before the lock, so the
/// operation checks existence again under it.
///
/// The lock is not reentrant: only an outer operation takes it, never `BackupStore`,
/// `load_index`, `save_index`, or a listing. It is the innermost lock: a holder takes no other
/// application lock, and never calls `FileWatcher::start` or `stop`, which join a thread that
/// takes this lock.
pub(crate) fn lock_store() -> MutexGuard<'static, ()> {
    STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
pub(crate) struct BackupIndex {
    // Sorted maps give equal indexes equal bytes, so an unchanged index is not written again.
    pub(crate) games: BTreeMap<u32, IndexEntry>,
    #[serde(default)]
    pub(crate) notes: BTreeMap<String, String>,
}

impl BackupIndex {
    /// Removes all index entries associated with a deleted backup folder.
    pub(crate) fn prune_deleted(&mut self, folder_name: &str) {
        self.notes.remove(folder_name);
        self.games
            .retain(|_, entry| entry.last_backup_path != folder_name);
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub(crate) struct IndexEntry {
    pub(crate) last_hash: String,
    pub(crate) last_source_size: u64,
    pub(crate) last_source_modified: u128, // Unix timestamp in nanoseconds
    pub(crate) last_backup_path: String,   // Relative folder name of the last backup
}

impl IndexEntry {
    /// Builds an entry from a content hash and the source file metadata.
    /// `SourceMetadata::modified_nanos` maps to `last_source_modified`.
    pub(crate) fn from_source(hash: String, source: &SourceMetadata, folder_name: String) -> Self {
        Self {
            last_hash: hash,
            last_source_size: source.size,
            last_source_modified: source.modified_nanos,
            last_backup_path: folder_name,
        }
    }
}

/// Ensures the backup root directory exists and returns its path.
pub(crate) fn ensure_backup_root(save_dir: &Path) -> Result<PathBuf, String> {
    let backup_root = save_dir.join(BACKUP_DIR_NAME);
    if !backup_root.exists() {
        fs::create_dir_all(&backup_root).map_err(|e| e.to_string())?;
    }
    Ok(backup_root)
}

/// Returns whether `backup_root` exists. A failed check is an error, not a missing folder.
pub(crate) fn backup_root_exists(backup_root: &Path) -> Result<bool, String> {
    backup_root
        .try_exists()
        .map_err(|e| format!("The backup folder could not be read: {e}"))
}

/// Wrapper for backup index operations.
pub(crate) struct BackupStore {
    pub(crate) root: PathBuf,
    pub(crate) index: BackupIndex,
}

impl BackupStore {
    /// Initializes the backup store, creating the backup directory if it does not exist. An index
    /// that cannot be read is an error.
    pub(crate) fn new(save_dir: &Path) -> Result<Self, String> {
        let root = ensure_backup_root(save_dir)?;
        let index = load_index(&root)?;
        Ok(Self { root, index })
    }

    /// Loads the backup store if the backup directory exists.
    /// Does NOT create the directory if it's missing. A directory that cannot be checked, or an
    /// index that cannot be read, is an error.
    pub(crate) fn load_if_exists(save_dir: &Path) -> Result<Option<Self>, String> {
        let root = save_dir.join(BACKUP_DIR_NAME);
        if !backup_root_exists(&root)? {
            return Ok(None);
        }
        let index = load_index(&root)?;
        Ok(Some(Self { root, index }))
    }

    /// Saves the current index to the backup directory.
    pub(crate) fn save(&self) -> Result<(), String> {
        save_index(&self.root, &self.index)
    }
}

/// Loads the backup index from the given backup root directory.
/// Returns a default index if the file is missing or damaged. A damaged file is logged at error
/// level and left in place. The next save preserves it before replacing it (see `write_atomic`).
///
/// A file that cannot be read is an error. The caller must then save no index.
pub(crate) fn load_index(backup_root: &Path) -> Result<BackupIndex, String> {
    let path = backup_root.join(INDEX_FILE_NAME);
    load_json(&path, "Backup index")
        .map(Loaded::unwrap_or_default)
        .map_err(|e| {
            log::error!("Failed to read Backup index file {:?}: {}", path, e);
            format!("The backup index could not be read: {e}")
        })
}

/// Saves the given index to the backup root directory using an atomic write.
///
/// The write of an empty index is skipped when `index.json` is definitely absent and `backup_root`
/// is a directory after that check. In each other case the writer runs, which does not create
/// `backup_root`.
pub(crate) fn save_index(backup_root: &Path, index: &BackupIndex) -> Result<(), String> {
    let index_path = backup_root.join(INDEX_FILE_NAME);
    // An absent file already loads as an empty index. A missing root also makes the file absent,
    // so the root is checked last.
    if index.games.is_empty()
        && index.notes.is_empty()
        && matches!(index_path.try_exists(), Ok(false))
        && backup_root.is_dir()
    {
        return Ok(());
    }
    let content = serde_json::to_string(index).map_err(|e| e.to_string())?;
    write_atomic::<BackupIndex>(&index_path, content.as_bytes()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    /// Verifies a saved index loads back unchanged.
    #[test]
    fn test_index_round_trip() {
        let dir = tempdir().unwrap();
        let mut index = BackupIndex::default();
        index.notes.insert("folder".to_string(), "note".to_string());
        save_index(dir.path(), &index).unwrap();

        let loaded = load_index(dir.path()).unwrap();
        assert_eq!(loaded.notes.get("folder").map(String::as_str), Some("note"));
        assert!(!fs::read_dir(dir.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        }));
    }

    /// Requirement: an index that an earlier version wrote still loads, in any key order and
    /// without a `notes` key. Not redundant: the other load tests read bytes of this version.
    #[test]
    fn test_load_index_of_earlier_format() {
        let dir = tempdir().unwrap();
        let entry = |folder: &str| {
            format!(
                r#"{{"last_hash":"h","last_source_size":1,"last_source_modified":1700000000000000000,"last_backup_path":"{folder}"}}"#
            )
        };
        let games = format!(r#""games":{{"10":{},"2":{}}}"#, entry("ten"), entry("two"));

        for (content, notes) in [
            (format!(r#"{{"notes":{{"b":"2","a":"1"}},{games}}}"#), 2),
            (format!("{{{games}}}"), 0),
        ] {
            fs::write(dir.path().join(INDEX_FILE_NAME), &content).unwrap();

            let loaded = load_index(dir.path()).unwrap();

            assert_eq!(loaded.games[&2].last_backup_path, "two", "{content}");
            assert_eq!(loaded.games[&10].last_backup_path, "ten", "{content}");
            assert_eq!(loaded.notes.len(), notes, "{content}");
        }
    }

    /// Requirement: saving an empty index to a missing root is an error and creates no root.
    /// Not redundant: the other empty index saves have a root.
    #[test]
    fn test_save_empty_index_without_root_fails() {
        let dir = tempdir().unwrap();
        let root = dir.path().join(BACKUP_DIR_NAME);

        assert!(save_index(&root, &BackupIndex::default()).is_err());
        assert!(!root.exists());
    }

    /// Verifies a missing index loads as empty and creates no quarantine file.
    #[test]
    fn test_load_index_missing() {
        let dir = tempdir().unwrap();
        let loaded = load_index(dir.path()).unwrap();
        assert!(loaded.games.is_empty() && loaded.notes.is_empty());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// Verifies a corrupt index loads empty, and a later save preserves the damaged bytes.
    #[test]
    fn test_load_index_corrupt_is_preserved_on_save() {
        let dir = tempdir().unwrap();
        let index_path = dir.path().join(INDEX_FILE_NAME);
        fs::write(&index_path, b"{\"games\": {").unwrap();

        let loaded = load_index(dir.path()).unwrap();
        assert!(loaded.games.is_empty() && loaded.notes.is_empty());
        assert_eq!(fs::read(&index_path).unwrap(), b"{\"games\": {");

        save_index(dir.path(), &loaded).unwrap();
        let preserved: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p != &index_path)
            .collect();
        assert_eq!(preserved.len(), 1);
        assert_eq!(fs::read(&preserved[0]).unwrap(), b"{\"games\": {");
    }
}
