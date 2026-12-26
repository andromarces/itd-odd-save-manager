use super::cleanup::enforce_backup_limit;
use super::common::HASH_FILE_NAME;
use super::data::{build_save_paths, read_source_metadata, BackupInfo, SavePaths, SourceMetadata};
use super::hashing::calculate_hash;
#[cfg(test)]
use super::index::BackupStore;
use super::index::{BackupIndex, IndexEntry};
#[cfg(test)]
use super::listing::get_backups;
use crate::filename_utils;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Name prefix of a staging folder. The full name is `.staging-{process id}-{counter}`, which
/// never parses as a backup folder name.
const STAGING_PREFIX: &str = ".staging-";

/// Returns true for a name that `create_staging_dir` writes.
fn is_staging_dir_name(name: &str) -> bool {
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    name.strip_prefix(STAGING_PREFIX)
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(process, counter)| is_number(process) && is_number(counter))
}

/// Creates a new, empty staging folder directly inside `backup_root`, so that the rename to the
/// final name stays on one volume. A leftover folder is never reused.
fn create_staging_dir(backup_root: &Path) -> Result<PathBuf, String> {
    for counter in 1_u32.. {
        let path = backup_root.join(format!("{STAGING_PREFIX}{}-{counter}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("No free staging folder name".to_string())
}

/// Removes the staging folders that a crash left in `backup_root`. A failure is logged only.
/// Must not run while a backup is being created.
pub(crate) fn remove_stale_staging_dirs(backup_root: &Path) {
    let entries = match fs::read_dir(backup_root) {
        Ok(entries) => entries,
        Err(e) => {
            log::warn!("Failed to look for leftover staging folders: {}", e);
            return;
        }
    };
    for entry in entries.flatten() {
        // `file_type` does not follow a link, so a linked folder is left alone.
        if entry.file_type().is_ok_and(|t| t.is_dir())
            && is_staging_dir_name(&entry.file_name().to_string_lossy())
        {
            log::warn!("Removing leftover staging folder {:?}", entry.path());
            remove_staging_dir(&entry.path());
        }
    }
}

/// Removes a staging folder and logs a failure.
fn remove_staging_dir(path: &Path) {
    if let Err(e) = fs::remove_dir_all(path) {
        log::error!("Failed to remove staging folder {:?}: {}", path, e);
    }
}

/// Renames the staging folder to `base_name`, or to `base_name (2)`, `(3)`, and so on, and returns
/// the name used. An existing path is never replaced.
fn publish_staging_dir(
    backup_root: &Path,
    staging: &Path,
    base_name: &str,
) -> Result<String, String> {
    let mut name = base_name.to_string();
    for suffix in 2_u32.. {
        let target = backup_root.join(&name);
        // `symlink_metadata` also reports a dangling link as an existing path.
        match fs::symlink_metadata(&target) {
            Ok(_) => name = format!("{base_name} ({suffix})"),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                fs::rename(staging, &target).map_err(|e| e.to_string())?;
                return Ok(name);
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("No free backup folder name".to_string())
}

/// Creates a complete backup folder and returns its name. The files are staged first, so a failure
/// leaves no partial backup folder.
fn create_backup_folder(
    paths: &SavePaths,
    backup_root: &Path,
    base_name: &str,
    hash: &str,
) -> Result<String, String> {
    let staging = create_staging_dir(backup_root)?;
    let result = copy_save_files(paths, &staging)
        .and_then(|()| write_hash_file(&staging, hash))
        .and_then(|()| publish_staging_dir(backup_root, &staging, base_name));
    if result.is_err() {
        remove_staging_dir(&staging);
    }
    result
}

/// Copies the relevant save files into the target directory.
fn copy_save_files(paths: &SavePaths, target_dir: &Path) -> Result<(), String> {
    fs::copy(&paths.main_path, target_dir.join(&paths.main_filename)).map_err(|e| e.to_string())?;
    if paths.bak_path.exists() {
        fs::copy(&paths.bak_path, target_dir.join(&paths.bak_filename))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Writes the hash marker file into the target directory.
fn write_hash_file(target_dir: &Path, hash: &str) -> Result<(), String> {
    fs::write(target_dir.join(HASH_FILE_NAME), hash).map_err(|e| e.to_string())
}

/// Updates the backup index after a successful backup.
fn update_index_after_backup(
    index: &mut BackupIndex,
    game_number: u32,
    hash: String,
    source: &SourceMetadata,
    folder_name: String,
) {
    index.games.insert(
        game_number,
        IndexEntry::from_source(hash, source, folder_name),
    );
}

/// Resolves the content hash, short circuiting when index metadata matches.
fn resolve_hash(
    index: &BackupIndex,
    game_number: u32,
    source: &SourceMetadata,
    main_path: &Path,
) -> Result<(String, bool), String> {
    if let Some(entry) = index.games.get(&game_number) {
        if entry.last_source_size == source.size
            && entry.last_source_modified == source.modified_nanos
        {
            log::debug!(
                "Metadata match for game {}: skipping hash calculation.",
                game_number
            );
            return Ok((entry.last_hash.clone(), false));
        }
    }

    let hash = calculate_hash(main_path)?;
    Ok((hash, true))
}

/// Checks if the current save matches the index metadata (fast deduplication).
fn is_duplicate_by_index(
    index: &mut BackupIndex,
    backup_root: &Path,
    game_number: u32,
    hash: &str,
    calculated: bool,
    source: &SourceMetadata,
) -> bool {
    if let Some(entry) = index.games.get(&game_number).cloned() {
        if entry.last_hash == hash {
            let last_backup_full_path = backup_root.join(&entry.last_backup_path);
            if last_backup_full_path.exists() {
                if calculated
                    && (entry.last_source_size != source.size
                        || entry.last_source_modified != source.modified_nanos)
                {
                    index.games.insert(
                        game_number,
                        IndexEntry::from_source(
                            hash.to_string(),
                            source,
                            entry.last_backup_path.clone(),
                        ),
                    );
                }

                log::info!(
                    "Duplicate backup found for game {} (index match), skipping.",
                    game_number
                );
                return true;
            }

            log::warn!(
                "Index pointed to missing backup {:?}, forcing new backup.",
                last_backup_full_path
            );
        }
    }
    false
}

/// Checks if the current save matches any existing backup content (fallback deduplication).
fn is_duplicate_by_content(
    index: &mut BackupIndex,
    game_number: u32,
    hash: &str,
    source: &SourceMetadata,
    backups: &[BackupInfo],
) -> bool {
    for backup in backups {
        if backup.game_number == game_number && backup.hash == hash {
            log::info!(
                "Duplicate backup found for game {} in existing backup {}, skipping.",
                game_number,
                backup.filename
            );

            // Update index to point to this backup for future fast-path metadata matches
            index.games.insert(
                game_number,
                IndexEntry::from_source(hash.to_string(), source, backup.filename.clone()),
            );
            return true;
        }
    }
    false
}

/// Internal implementation of perform_backup_for_game that accepts a mutable index.
pub(crate) fn perform_backup_for_game_internal(
    save_dir: &Path,
    backup_root: &Path,
    game_number: u32,
    index: &mut BackupIndex,
    limit: usize,
    backups: &[BackupInfo],
) -> Result<Option<PathBuf>, String> {
    let paths = build_save_paths(save_dir, game_number);
    if !paths.main_path.exists() {
        if paths.bak_path.exists() {
            log::info!(
                "Only .bak exists for game {}, skipping backup.",
                game_number
            );
        } else {
            log::info!(
                "Main save file not found for game {}, skipping backup.",
                game_number
            );
        }
        return Ok(None);
    }

    let source = read_source_metadata(&paths.main_path)?;
    let (hash, calculated) = resolve_hash(index, game_number, &source, &paths.main_path)?;

    // 1. Optimistic duplicate check (Index only)
    if is_duplicate_by_index(index, backup_root, game_number, &hash, calculated, &source) {
        return Ok(None);
    }

    // 2. Fallback duplicate check (Content scan)
    if is_duplicate_by_content(index, game_number, &hash, &source, backups) {
        return Ok(None);
    }

    // 3. Create the backup
    let base_name = filename_utils::format_backup_folder_name(game_number, source.modified_dt);
    let folder_name = create_backup_folder(&paths, backup_root, &base_name, &hash)?;
    let target_dir = backup_root.join(&folder_name);

    // 4. Enforce the limit, only now that the new backup is complete. `backups` was listed before
    // it existed, but can still name it when that folder was removed after the listing.
    let older: Vec<BackupInfo> = backups
        .iter()
        .filter(|backup| backup.filename != folder_name)
        .cloned()
        .collect();
    if let Err(e) = enforce_backup_limit(game_number, limit, &older, index) {
        log::error!(
            "Failed to enforce backup limit for game {}: {}",
            game_number,
            e
        );
    }
    update_index_after_backup(index, game_number, hash, &source, folder_name);

    Ok(Some(target_dir))
}

/// Backs up a specific game slot by directory and game number.
#[cfg(test)]
pub fn perform_backup_for_game(
    save_dir: &Path,
    game_number: u32,
    limit: usize,
) -> Result<Option<PathBuf>, String> {
    if !save_dir.exists() {
        return Err(format!("Save directory does not exist: {:?}", save_dir));
    }

    let mut store = BackupStore::new(save_dir)?;
    let backups = get_backups(save_dir, true, Some(game_number)).unwrap_or_default();

    let result = perform_backup_for_game_internal(
        save_dir,
        &store.root,
        game_number,
        &mut store.index,
        limit,
        &backups,
    )?;

    store.save()?;

    Ok(result)
}
