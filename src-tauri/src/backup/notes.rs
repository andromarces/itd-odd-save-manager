use super::common::{BACKUP_DIR_NAME, LOCKED_FILE_NAME};
use super::index::{BackupStore, load_index, lock_store};
use std::fs;
use std::path::Path;

/// Sets or unsets the lock status for a backup folder.
///
/// Returns an error, and changes no file, if the index cannot be read.
pub fn set_backup_lock(backup_folder_path: &Path, locked: bool) -> Result<(), String> {
    let _store_lock = lock_store();
    if !backup_folder_path.exists() {
        return Err("Backup folder does not exist".to_string());
    }
    if let Some(backup_root) = backup_folder_path.parent() {
        load_index(backup_root)?;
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

/// Sets or updates a note for a specific backup. A missing or blank note clears it.
///
/// Returns an error if the check under the store lock finds no backup folder, if `.backups` is
/// missing when the index is loaded, or if the index cannot be read. Does not create `.backups`.
pub fn set_backup_note(
    save_dir: &Path,
    folder_name: &str,
    note: Option<String>,
) -> Result<(), String> {
    let note = note.as_deref().map(str::trim).filter(|n| !n.is_empty());
    let _store_lock = lock_store();

    if !save_dir.join(BACKUP_DIR_NAME).join(folder_name).exists() {
        return Err("Backup folder does not exist".to_string());
    }
    // Not `BackupStore::new`, which creates `.backups` again if it disappeared after the check.
    let mut store = BackupStore::load_if_exists(save_dir)?
        .ok_or_else(|| "Backup folder does not exist".to_string())?;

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
