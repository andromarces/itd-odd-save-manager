use super::cleanup::enforce_backup_limit;
use super::common::{HASH_FILE_NAME, LOCKED_FILE_NAME};
use super::data::{BackupInfo, SavePaths, SourceMetadata, build_save_paths, read_source_metadata};
use super::hashing::calculate_hash;
use super::index::{BackupIndex, IndexEntry};
#[cfg(test)]
use super::index::{BackupStore, lock_store};
#[cfg(test)]
use super::listing::get_backups;
use crate::filename_utils;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// Name prefix of a staging folder, which holds a backup that is being created or deleted. The
/// full name is `.staging-{process id}-{counter}`, which never parses as a backup folder name.
const STAGING_PREFIX: &str = ".staging-";

/// Returns the process id in a name that `claim_staging_name` builds, or None for any other name.
fn staging_dir_process(name: &str) -> Option<&str> {
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let (process, counter) = name.strip_prefix(STAGING_PREFIX)?.split_once('-')?;
    (is_number(process) && is_number(counter)).then_some(process)
}

/// Calls `claim` with staging paths directly inside `backup_root` until it succeeds, and returns
/// that path. `claim` returns `AlreadyExists` for a name in use.
fn claim_staging_name(
    backup_root: &Path,
    mut claim: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    for counter in 1_u32.. {
        let path = backup_root.join(format!("{STAGING_PREFIX}{}-{counter}", std::process::id()));
        match retry_transient(|| claim(&path)) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("No free staging folder name"))
}

/// Creates a new, empty staging folder directly inside `backup_root`, so that the rename to the
/// final name stays on one volume. A leftover folder is never reused.
fn create_staging_dir(backup_root: &Path) -> Result<PathBuf, String> {
    claim_staging_name(backup_root, |path| fs::create_dir(path)).map_err(|e| e.to_string())
}

/// Renames `folder` to a free staging name in its parent folder, and returns the new path. An
/// existing entry is never replaced.
pub(super) fn rename_to_staging_dir(folder: &Path) -> io::Result<PathBuf> {
    let parent = folder
        .parent()
        .ok_or_else(|| io::Error::other("Backup folder has no parent folder"))?;
    claim_staging_name(parent, |path| match fs::symlink_metadata(path) {
        Ok(_) => Err(ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => fs::rename(folder, path),
        Err(e) => Err(e),
    })
}

/// Removes the staging folders that a crash or a failed delete left in `backup_root`. A failure is
/// logged only.
/// A folder of the current process is kept, so a folder that this process writes is never removed.
/// Its name carries another process id at a later app start.
pub(crate) fn remove_stale_staging_dirs(backup_root: &Path) {
    let entries = match fs::read_dir(backup_root) {
        Ok(entries) => entries,
        Err(e) => {
            log::warn!("Failed to look for leftover staging folders: {}", e);
            return;
        }
    };
    let own_process = std::process::id().to_string();
    for entry in entries.flatten() {
        // `file_type` does not follow a link, so a linked folder is left alone.
        if entry.file_type().is_ok_and(|t| t.is_dir())
            && staging_dir_process(&entry.file_name().to_string_lossy())
                .is_some_and(|process| process != own_process)
        {
            log::warn!("Removing leftover staging folder {:?}", entry.path());
            remove_staging_dir(&entry.path());
        }
    }
}

/// Runs `operation` up to 10 times, 50 ms apart, while it fails in a way that another open handle
/// (virus scanner, indexer, sync client) causes. Returns the last result.
/// Only for a step whose input cannot change between attempts: a step on files inside `.backups`,
/// or on a staged restore file.
pub(super) fn retry_transient<T>(mut operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 1..10 {
        match operation() {
            // Raw error 32 is the Windows sharing violation, which has no `ErrorKind`.
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::DirectoryNotEmpty
                ) || (cfg!(windows) && e.raw_os_error() == Some(32)) =>
            {
                thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
    operation()
}

/// Removes a staging folder and logs a failure.
fn remove_staging_dir(path: &Path) {
    if let Err(e) = retry_transient(|| fs::remove_dir_all(path)) {
        log::error!("Failed to remove staging folder {:?}: {}", path, e);
    }
}

/// Renames the staging folder to `base_name`, or to `base_name (2)`, `(3)`, and so on, and returns
/// the name used. The name is looked up before the rename, so a name that exists at that time is
/// never picked, and a backup folder with content is never replaced. Each attempt of
/// `retry_transient` looks the name up again, so a name that was taken in between is skipped.
fn publish_staging_dir(backup_root: &Path, staging: &Path, base_name: &str) -> io::Result<String> {
    retry_transient(|| {
        let mut name = base_name.to_string();
        for suffix in 2_u32.. {
            let target = backup_root.join(&name);
            // `symlink_metadata` also reports a dangling link as an existing path.
            match fs::symlink_metadata(&target) {
                Ok(_) => name = format!("{base_name} ({suffix})"),
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    fs::rename(staging, &target)?;
                    return Ok(name);
                }
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("No free backup folder name"))
    })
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
        .and_then(|()| {
            publish_staging_dir(backup_root, &staging, base_name).map_err(|e| e.to_string())
        });
    if result.is_err() {
        remove_staging_dir(&staging);
    }
    result
}

/// Copies the relevant save files into the target directory. Each copy gets one attempt, because a
/// later attempt can read a newer save than the hash, the metadata, or the other file.
fn copy_save_files(paths: &SavePaths, target_dir: &Path) -> Result<(), String> {
    fs::copy(&paths.main_path, target_dir.join(&paths.main_filename)).map_err(|e| e.to_string())?;
    if paths.bak_path.try_exists().map_err(|e| e.to_string())? {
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
    if let Some(entry) = index.games.get(&game_number)
        && entry.last_source_size == source.size
        && entry.last_source_modified == source.modified_nanos
    {
        log::debug!(
            "Metadata match for game {}: skipping hash calculation.",
            game_number
        );
        return Ok((entry.last_hash.clone(), false));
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
    if let Some(entry) = index.games.get(&game_number).cloned()
        && entry.last_hash == hash
    {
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
    if !paths.main_path.try_exists().map_err(|e| e.to_string())? {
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
    let base_name = filename_utils::format_backup_folder_name(game_number, &source.modified_dt);
    let folder_name = create_backup_folder(&paths, backup_root, &base_name, &hash)?;
    let target_dir = backup_root.join(&folder_name);
    log::info!("Created backup for game {}: {:?}", game_number, target_dir);

    // 4. Enforce the limit, only now that the new backup is complete. `backups` was listed before
    // the copy: it can name the new folder when that folder was removed after the listing, and a
    // backup can have been locked since.
    let older: Vec<BackupInfo> = backups
        .iter()
        .filter(|backup| {
            let marker = Path::new(&backup.path).join(LOCKED_FILE_NAME);
            // An unreadable marker keeps the backup.
            backup.filename != folder_name && matches!(marker.try_exists(), Ok(false))
        })
        .cloned()
        .collect();
    enforce_backup_limit(game_number, limit, &older, index);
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

    let _store_lock = lock_store();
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use tempfile::tempdir;

    /// Requirement: a failure that a short-lived handle causes is retried until it passes.
    /// Not redundant: no other test makes an operation fail and then succeed.
    #[test]
    fn test_retry_transient_retries_held_handle_errors() {
        let mut transient = vec![
            io::Error::from(ErrorKind::PermissionDenied),
            io::Error::from(ErrorKind::DirectoryNotEmpty),
        ];
        // ERROR_SHARING_VIOLATION, which has no `ErrorKind` of its own.
        if cfg!(windows) {
            transient.push(io::Error::from_raw_os_error(32));
        }
        for error in transient {
            let label = format!("{error:?}");
            let mut failure = Some(error);
            let result = retry_transient(|| failure.take().map_or(Ok(()), Err));
            assert!(result.is_ok(), "{label} must be retried");
        }
    }

    /// Requirement: the Windows error of a rename over a held file counts as transient.
    /// Not redundant: the other retry tests build their errors and do not take one from Windows.
    #[cfg(windows)]
    #[test]
    fn test_retry_transient_retries_a_rename_over_a_held_file() {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ_AND_WRITE: u32 = 0x1 | 0x2;

        let dir = tempdir().unwrap();
        let (source, target) = (dir.path().join("new"), dir.path().join("live"));
        fs::write(&source, "new").unwrap();
        fs::write(&target, "old").unwrap();
        let mut held = Some(
            fs::File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ_AND_WRITE)
                .open(&target)
                .unwrap(),
        );
        let mut attempts = 0;

        retry_transient(|| {
            attempts += 1;
            let result = fs::rename(&source, &target);
            drop(held.take());
            result
        })
        .unwrap();

        assert_eq!(attempts, 2);
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
    }

    /// Requirement: the retry is bounded and other errors are returned at once.
    /// Not redundant: guards the limits that the success case does not reach.
    #[test]
    fn test_retry_transient_is_bounded_and_selective() {
        for (kind, attempts) in [(ErrorKind::NotFound, 1), (ErrorKind::PermissionDenied, 10)] {
            let mut calls = 0;
            let result = retry_transient(|| {
                calls += 1;
                Err::<(), _>(io::Error::from(kind))
            });
            assert_eq!(result.unwrap_err().kind(), kind);
            assert_eq!(calls, attempts, "{kind:?}");
        }
    }

    /// Requirement: a failed check of a save or its `.bak` file is an error, not a missing file.
    /// Not redundant: the other tests use paths that can be checked.
    #[test]
    fn test_failed_existence_check_is_an_error() {
        let dir = tempdir().unwrap();
        let backup_root = dir.path().join("backups");
        fs::create_dir(&backup_root).unwrap();
        fs::write(dir.path().join("gamesave_0.sav"), "data").unwrap();
        // A NUL byte makes the check fail on every platform.
        let unreadable = dir.path().join("bad\0name");

        let mut index = BackupIndex::default();
        let main =
            perform_backup_for_game_internal(&unreadable, &backup_root, 0, &mut index, 100, &[]);
        let mut paths = build_save_paths(dir.path(), 0);
        paths.bak_path = unreadable.clone();
        let bak = create_backup_folder(&paths, &backup_root, "name", "hash");

        assert_eq!((main.is_err(), bak.is_err()), (true, true));
        assert_eq!(fs::read_dir(&backup_root).unwrap().count(), 0);
    }

    /// Requirement: a failed publish returns the error and removes the staging folder.
    /// Not redundant: the failed-copy test stops before the publish step.
    #[test]
    fn test_failed_publish_removes_staging_folder() {
        let dir = tempdir().unwrap();
        let backup_root = dir.path().join("backups");
        fs::create_dir(&backup_root).unwrap();
        fs::write(dir.path().join("gamesave_0.sav"), "data").unwrap();
        let paths = build_save_paths(dir.path(), 0);

        // The missing parent folder makes the rename fail.
        let result = create_backup_folder(&paths, &backup_root, "missing/name", "hash");

        assert!(result.is_err());
        assert_eq!(fs::read_dir(&backup_root).unwrap().count(), 0);
    }
}
