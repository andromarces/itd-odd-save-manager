use super::create::{rename_to_staging_dir, retry_transient};
use super::data::BackupInfo;
use super::index::{BackupIndex, BackupStore, lock_store};
use super::listing::get_backups;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Deletes a specific backup folder. The folder is renamed to a staging name first: a failed rename
/// returns the error and leaves every file. After the rename the backup counts as deleted, and what
/// cannot be removed is left for `remove_stale_staging_dirs`.
fn delete_backup_folder(backup_folder_path: &Path) -> Result<(), String> {
    if !backup_folder_path.exists() {
        return Err("Backup folder does not exist".to_string());
    }

    // Safety check: Ensure we are deleting a directory
    if !backup_folder_path.is_dir() {
        return Err("Path is not a directory".to_string());
    }

    let renamed = rename_to_staging_dir(backup_folder_path).map_err(|e| e.to_string())?;
    if let Err(e) = retry_transient(|| fs::remove_dir_all(&renamed)) {
        log::warn!(
            "Failed to remove deleted backup, left as {:?} for a later app start: {}",
            renamed,
            e
        );
    }
    log::info!("Deleted backup folder: {:?}", backup_folder_path);

    Ok(())
}

/// Deletes one backup folder of `save_dir` and prunes its index entries. An index that cannot be
/// read is an error, and the folder stays. An error after the delete says that the index was not
/// updated.
pub fn delete_backup(save_dir: &Path, backup_folder_path: &Path) -> Result<(), String> {
    let folder_name = backup_folder_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let _store_lock = lock_store();

    if !backup_folder_path.exists() {
        return Err("Backup folder does not exist".to_string());
    }
    // A guard only: an index that cannot be read stops the operation before the delete.
    BackupStore::load_if_exists(save_dir)?;
    delete_backup_folder(backup_folder_path)?;

    // Loaded again, so that a change of the index during the delete is kept.
    let update = || -> Result<(), String> {
        if let Some(mut store) = BackupStore::load_if_exists(save_dir)? {
            store.index.prune_deleted(&folder_name);
            store.save()?;
        }
        Ok(())
    };
    update()
        .map_err(|e| format!("The backup was deleted, but the backup index was not updated: {e}"))
}

/// Batch deletes backups based on criteria and returns the number deleted.
///
/// A folder that cannot be deleted does not stop the batch. The index is saved only when a backup
/// was deleted. A failed folder or a failed index save gives an error that states both counts.
pub fn delete_backups_batch(
    save_dir: &Path,
    target_games: &[u32],
    keep_latest: bool,
    delete_locked: bool,
) -> Result<usize, String> {
    let _store_lock = lock_store();
    let mut backups = get_backups(save_dir, false, None)?;
    let mut deleted_count = 0;
    let mut failed_count = 0;
    let mut store_opt = BackupStore::load_if_exists(save_dir)?;

    // Group backups by game number
    // backups are already sorted newest first
    let mut games_backups: HashMap<u32, Vec<BackupInfo>> = HashMap::new();
    for backup in backups.drain(..) {
        games_backups
            .entry(backup.game_number)
            .or_default()
            .push(backup);
    }

    for &game_number in target_games {
        if let Some(game_list) = games_backups.get(&game_number) {
            let candidates = if keep_latest {
                // Skip the first one (newest), consider the rest
                if game_list.is_empty() {
                    &[]
                } else {
                    &game_list[1..]
                }
            } else {
                // Consider all
                &game_list[..]
            };

            for backup in candidates {
                if backup.locked && !delete_locked {
                    continue;
                }

                let path = PathBuf::from(&backup.path);
                if let Err(e) = delete_backup_folder(&path) {
                    log::error!("Failed to delete backup {:?}: {}", path, e);
                    failed_count += 1;
                } else {
                    if let Some(ref mut store) = store_opt {
                        store.index.prune_deleted(&backup.filename);
                    }
                    deleted_count += 1;
                }
            }
        }
    }

    let saved = match store_opt {
        Some(ref store) if deleted_count > 0 => store.save(),
        _ => Ok(()),
    };

    if failed_count == 0 && saved.is_ok() {
        return Ok(deleted_count);
    }

    let backups = |count: usize| if count == 1 { "backup" } else { "backups" };
    let mut message = format!(
        "Deleted {deleted_count} {}. {failed_count} {} could not be deleted.",
        backups(deleted_count),
        backups(failed_count)
    );
    if let Err(e) = saved {
        message.push_str(&format!(" The backup index could not be saved: {e}"));
    }
    Err(message)
}

/// Enforces the backup limit for a specific game, pruning the index for any deleted backups.
/// A `limit` of 0 means no limit: nothing is deleted.
/// A folder that cannot be deleted is logged, keeps its index entries, and does not stop the rest.
pub(crate) fn enforce_backup_limit(
    game_number: u32,
    limit: usize,
    all_backups: &[BackupInfo],
    index: &mut BackupIndex,
) {
    if limit == 0 {
        return;
    }

    let mut game_backups = all_backups
        .iter()
        .filter(|b| b.game_number == game_number && !b.locked)
        .cloned()
        .collect::<Vec<_>>();

    if game_backups.len() >= limit {
        let keep_count = limit - 1;

        if game_backups.len() > keep_count {
            let to_delete = game_backups.split_off(keep_count);
            log::info!(
                "Enforcing limit ({}): Deleting {} old backups for game {} to make room.",
                limit,
                to_delete.len(),
                game_number
            );

            for backup in to_delete {
                let path = PathBuf::from(&backup.path);
                if path.exists() {
                    match delete_backup_folder(&path) {
                        Ok(()) => index.prune_deleted(&backup.filename),
                        Err(e) => log::error!("Failed to delete backup {:?}: {}", path, e),
                    }
                }
            }
        }
    }
}
