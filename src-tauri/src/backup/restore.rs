use super::common::HASH_FILE_NAME;
use super::create::retry_transient;
use super::data::{build_save_paths, read_source_metadata};
use super::hashing::calculate_hash;
use super::index::{IndexEntry, load_index, lock_store, save_index};
use super::path_check::verify_backup_path;
use crate::atomic_file::create_temp;
use crate::filename_utils;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// Restores the slot of a backup folder to the save directory.
///
/// Only `gamesave_N.sav`, which is required, and `gamesave_N.sav.bak` are restored, where N comes
/// from the folder name. A live save that links to an existing file stays a link, and the target
/// file gets the restored content. A dangling link is replaced by the restored file.
///
/// An index that cannot be read is an error, and no file is copied. An error after the copy says that
/// the index was not updated.
pub fn restore_backup(backup_folder_path: &Path, target_save_dir: &Path) -> Result<(), String> {
    let _store_lock = lock_store();
    // Resolved once, so that a link that changes its target cannot redirect a later step.
    let target_save_dir = &target_save_dir
        .canonicalize()
        .map_err(|_| "Invalid save path".to_string())?;
    // Validate before any file is copied.
    let backup_folder_path = verify_backup_path(target_save_dir, backup_folder_path)?;
    let folder_name = backup_folder_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid backup folder name".to_string())?;
    let game_number = filename_utils::parse_backup_folder_name(folder_name)
        .ok_or_else(|| "Invalid backup folder name".to_string())?
        .game_number;
    let backup_root = backup_folder_path
        .parent()
        .ok_or_else(|| "Backup directory not found".to_string())?;
    // A guard only: an index that cannot be read stops the operation before the copy. The index is
    // loaded again after the copy, so that a change of it during the copy is kept.
    load_index(backup_root)?;

    let source = build_save_paths(&backup_folder_path, game_number);
    let live = build_save_paths(target_save_dir, game_number);
    if !source.main_path.is_file() {
        return Err("Backup has no main save file to restore".to_string());
    }
    let mut slot_files = vec![(source.main_path, live.main_path)];
    match fs::metadata(&source.bak_path) {
        Ok(bak) if bak.is_file() => slot_files.push((source.bak_path, live.bak_path)),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let copies = slot_files
        .into_iter()
        .map(|(source, live)| Ok((source, write_target(live)?)))
        .collect::<io::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;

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
    .map_err(|e| format!("The backup was restored, but the backup index was not updated: {e}"))
}

/// Returns the file at the end of the links of `path`, or `path` itself when that file is missing.
fn write_target(path: PathBuf) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(path),
        resolved => resolved,
    }
}

/// Replaces each target with its source. All sources are copied under temporary names before the
/// first rename, so a failed copy changes no target. Renames run from the last pair to the first.
///
/// A failed copy or rename removes the temporary files. One that still cannot be removed after the
/// retries stays and is logged. Only a rename and a removal are tried again, a copy is not.
///
/// A failed rename keeps the targets that were renamed before it: a restore whose main save cannot
/// be replaced leaves the restored `.bak` beside the old main save.
// known-limit: a crash during a restore can leave a `*.tmp` file beside a live save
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
                .try_for_each(|(temp, target)| retry_transient(|| fs::rename(temp, target)))
        });
    if result.is_err() {
        // A renamed temporary file no longer exists, so its removal does nothing.
        for (temp, _) in &staged {
            remove_temp(temp);
        }
    }
    result
}

/// Copies `source` to a new temporary sibling of `target`, keeps the modified time, and flushes it.
/// The read-only attribute is not copied. A failed copy is not tried again. Its temporary file is
/// removed, or stays and is logged when the removal fails.
fn copy_to_temp(source: &Path, target: &Path) -> io::Result<PathBuf> {
    let mut input = File::open(source)?;
    let (mut output, temp) = create_temp(target)?;
    let result = io::copy(&mut input, &mut output)
        .and_then(|_| output.set_modified(input.metadata()?.modified()?))
        .and_then(|()| output.sync_all());
    drop(output);
    if result.is_err() {
        remove_temp(&temp);
    }
    result.map(|()| temp)
}

/// Removes a temporary file that still exists, and tries again for a short time. A file that still
/// cannot be removed stays and is logged.
fn remove_temp(temp: &Path) {
    match retry_transient(|| fs::remove_file(temp)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            log::error!("Failed to remove temporary file {:?}: {}", temp, e);
        }
        _ => {}
    }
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

    // The verified `.backups` folder, so the entry goes where the files came from. The save does not
    // create a folder that is gone.
    let backup_root = backup_folder_path
        .parent()
        .ok_or_else(|| "Backup directory not found".to_string())?;
    let entry = IndexEntry::from_source(hash, &source, folder_name.to_string());
    let mut index = load_index(backup_root)?;
    // An equal entry is no change, also when a save would write other bytes.
    if index.games.get(&game_number) == Some(&entry) {
        return Ok(());
    }
    index.games.insert(game_number, entry);
    save_index(backup_root, &index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    /// Requirement: the index update of a restore fails when `.backups` is gone and does not
    /// create it again.
    /// Not redundant: no restore test can remove `.backups` between the copy and the index update.
    #[test]
    fn test_index_update_does_not_create_the_backup_folder() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("gamesave_0.sav"), "restored").unwrap();
        let gone = dir.path().join(".backups").join("gone");

        let result = update_index_after_restore(&gone, dir.path(), 0, "gone");

        assert!(result.is_err());
        assert!(!dir.path().join(".backups").exists());
    }

    /// Requirement: a temporary file that cannot be removed gives one error entry with its path, and
    /// a file that is already gone gives none.
    /// Not redundant: no restore test can hold a temporary file, whose name it cannot know in time.
    #[cfg(windows)]
    #[test]
    fn test_temporary_file_removal_logs_only_a_lasting_failure() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempdir().unwrap();
        let held_path = dir.path().join("held.tmp");
        fs::write(&held_path, "data").unwrap();
        let _held = File::options()
            .read(true)
            .share_mode(0)
            .open(&held_path)
            .unwrap();

        let ((), entries) = crate::test_log::capture(|| {
            remove_temp(&dir.path().join("gone.tmp"));
            remove_temp(&held_path);
        });

        assert!(
            matches!(&entries[..], [(log::Level::Error, m)] if m.contains("held.tmp")),
            "unexpected entries: {entries:#?}"
        );
    }
}
