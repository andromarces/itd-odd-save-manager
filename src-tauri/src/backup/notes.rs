use super::common::LOCKED_FILE_NAME;
use super::index::{lock_store, BackupStore};
use std::fs;
use std::path::Path;

/// Sets or unsets the lock status for a backup folder.
pub fn set_backup_lock(backup_folder_path: &Path, locked: bool) -> Result<(), String> {
    let _store_lock = lock_store();
    if !backup_folder_path.exists() {
        return Err("Backup folder does not exist".to_string());
    }

    let lock_file = backup_folder_path.join(LOCKED_FILE_NAME);

    if locked {
        if !lock_file.exists() {
            fs::write(&lock_file, "").map_err(|e| e.to_string())?;
        }
    } else if lock_file.exists() {
        fs::remove_file(&lock_file).map_err(|e| e.to_string())?;
    }

    Ok(())
}

/// Sets or updates a note for a specific backup. A missing or blank note clears it, which never
/// creates the backup folder.
pub fn set_backup_note(
    save_dir: &Path,
    folder_name: &str,
    note: Option<String>,
) -> Result<(), String> {
    let note = note.as_deref().map(str::trim).filter(|n| !n.is_empty());
    let _store_lock = lock_store();

    let mut store = match note {
        Some(_) => BackupStore::new(save_dir)?,
        None => match BackupStore::load_if_exists(save_dir)? {
            Some(store) => store,
            None => return Ok(()),
        },
    };

    match note {
        Some(n) => {
            store
                .index
                .notes
                .insert(folder_name.to_string(), n.to_string());
        }
        None => {
            store.index.notes.remove(folder_name);
        }
    }

    store.save()
}
