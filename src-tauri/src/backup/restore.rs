use super::common::HASH_FILE_NAME;
use super::data::{build_save_paths, read_source_metadata};
use super::hashing::calculate_hash;
use super::index::{BackupStore, IndexEntry, lock_store};
use super::path_check::verify_backup_path;
use crate::atomic_file::create_temp;
use crate::filename_utils;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// Restores the slot of a backup folder to the save directory.
///
/// Only `gamesave_N.sav`, which is required, and `gamesave_N.sav.bak` are restored, where N comes
/// from the folder name.
pub fn restore_backup(backup_folder_path: &Path, target_save_dir: &Path) -> Result<(), String> {
    let _store_lock = lock_store();
    // Validate before any file is copied.
    let backup_folder_path = verify_backup_path(target_save_dir, backup_folder_path)?;
    let folder_name = backup_folder_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid backup folder name".to_string())?;
    let game_number = filename_utils::parse_backup_folder_name(folder_name)
        .ok_or_else(|| "Invalid backup folder name".to_string())?
        .game_number;

    let source = build_save_paths(&backup_folder_path, game_number);
    let live = build_save_paths(target_save_dir, game_number);
    if !source.main_path.is_file() {
        return Err("Backup has no main save file to restore".to_string());
    }
    let mut copies = vec![(source.main_path, live.main_path)];
    if source.bak_path.try_exists().map_err(|e| e.to_string())? {
        copies.push((source.bak_path, live.bak_path));
    }

    replace_files(&copies).map_err(|e| {
        log::error!("Failed to restore backup {:?}: {}", backup_folder_path, e);
        e.to_string()
    })?;
    log::info!(
        "Restored backup from {:?} to {:?}",
        backup_folder_path,
        target_save_dir
    );
    update_index_after_restore(
        &backup_folder_path,
        target_save_dir,
        game_number,
        folder_name,
    )
}

/// Replaces each target with its source. All sources are copied under temporary names before the
/// first rename, so a failed copy changes no target. Renames run from the last pair to the first.
///
/// A failed rename keeps the targets that were renamed before it: a restore whose main save cannot
/// be replaced leaves the restored `.bak` beside the old main save.
// known-limit: a crash during a restore can leave a `*.tmp` file in the save folder
fn replace_files(copies: &[(PathBuf, PathBuf)]) -> io::Result<()> {
    let mut staged = Vec::new();
    let result = copies
        .iter()
        .try_for_each(|(source, target)| {
            staged.push((copy_to_temp(source, target)?, target));
            Ok(())
        })
        .and_then(|()| {
            staged
                .iter()
                .rev()
                .try_for_each(|(temp, target)| fs::rename(temp, target))
        });
    if result.is_err() {
        // A renamed temporary file no longer exists, so its removal does nothing.
        for (temp, _) in &staged {
            let _ = fs::remove_file(temp);
        }
    }
    result
}

/// Copies `source` to a new temporary sibling of `target`, keeps the modified time, and flushes it.
/// The read-only attribute is not copied. A failed copy leaves no temporary file.
fn copy_to_temp(source: &Path, target: &Path) -> io::Result<PathBuf> {
    let mut input = File::open(source)?;
    let (mut output, temp) = create_temp(target)?;
    let result = io::copy(&mut input, &mut output)
        .and_then(|_| output.set_modified(input.metadata()?.modified()?))
        .and_then(|()| output.sync_all());
    drop(output);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map(|()| temp)
}

/// Updates the backup index after a successful restore when possible.
/// `backup_folder_path` is a path that `verify_backup_path` returned.
fn update_index_after_restore(
    backup_folder_path: &Path,
    target_save_dir: &Path,
    game_number: u32,
    folder_name: &str,
) -> Result<(), String> {
    let paths = build_save_paths(target_save_dir, game_number);
    if !paths.main_path.exists() {
        return Err("Restored main save file was not found after restore".to_string());
    }
    let source = read_source_metadata(&paths.main_path)?;

    let hash_path = backup_folder_path.join(HASH_FILE_NAME);
    let hash = if hash_path.exists() {
        fs::read_to_string(&hash_path)
            .map_err(|e| e.to_string())?
            .trim()
            .to_string()
    } else {
        String::new()
    };
    let hash = if hash.is_empty() {
        calculate_hash(&paths.main_path)?
    } else {
        hash
    };

    let mut store = BackupStore::new(target_save_dir)?;
    store.index.games.insert(
        game_number,
        IndexEntry::from_source(hash, &source, folder_name.to_string()),
    );
    store.save()
}
