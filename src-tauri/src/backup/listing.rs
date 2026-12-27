use super::common::{BACKUP_DIR_NAME, HASH_FILE_NAME, LOCKED_FILE_NAME};
use super::data::BackupInfo;
use super::index::BackupStore;
use crate::filename_utils;
use jiff::{Timestamp, tz::TimeZone};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

/// Lists all backups available in the .backups directory, newest first.
pub fn get_backups(
    save_dir: &Path,
    include_hash: bool,
    game_filter: Option<u32>,
) -> Result<Vec<BackupInfo>, String> {
    let games = game_filter.map(|game| HashSet::from([game]));
    list_backups(save_dir, include_hash, games.as_ref())
}

/// Lists backups of the given games, newest first, with a single enumeration of the .backups
/// directory.
///
/// Each entry still gets a directory check. Folders of other games are then rejected before the
/// per-folder reads: main-save metadata read, locked-marker check, and hash read.
///
/// Does not read the index, so `note` is `None` for each backup. A missing `.backups` is an error.
pub fn get_backups_for_games(
    save_dir: &Path,
    include_hash: bool,
    games: &HashSet<u32>,
) -> Result<Vec<BackupInfo>, String> {
    list_folders(&save_dir.join(BACKUP_DIR_NAME), include_hash, Some(games))
}

/// Shared listing with notes; `None` lists every game. An index that cannot be read is an error.
fn list_backups(
    save_dir: &Path,
    include_hash: bool,
    game_filter: Option<&HashSet<u32>>,
) -> Result<Vec<BackupInfo>, String> {
    let store = match BackupStore::load_if_exists(save_dir)? {
        Some(s) => s,
        None => return Ok(Vec::new()),
    };

    let mut backups = list_folders(&store.root, include_hash, game_filter)?;
    for info in &mut backups {
        info.note = store.index.notes.get(&info.filename).cloned();
    }

    Ok(backups)
}

/// Lists the backup folders of `backup_root`, newest first and without notes. The backup limit and
/// the batch delete depend on this order. A missing root is an error.
pub(super) fn list_folders(
    backup_root: &Path,
    include_hash: bool,
    game_filter: Option<&HashSet<u32>>,
) -> Result<Vec<BackupInfo>, String> {
    let mut backups = Vec::new();
    let root_error = |e: std::io::Error| format!("The backup folder could not be read: {e}");
    #[cfg(test)]
    crate::atomic_file::failing_reads::check(backup_root).map_err(root_error)?;

    for entry in fs::read_dir(backup_root).map_err(root_error)? {
        let entry = entry.map_err(root_error)?;
        let path = entry.path();

        if path.is_dir() {
            let folder_name = entry.file_name().to_string_lossy().to_string();
            if let Some(info) =
                backup_info_from_folder(&path, &folder_name, include_hash, game_filter)
            {
                backups.push(info);
            }
        }
    }

    sort_newest_first(&mut backups);

    Ok(backups)
}

/// Orders backups newest first, by instant and not by the text of `modified`. Equal instants, such
/// as names in one skipped hour, are ordered by the local date and time of the folder name, then by
/// folder suffix as a number, then by folder name.
pub(crate) fn sort_newest_first(backups: &mut [BackupInfo]) {
    backups.sort_by_cached_key(|backup| {
        Reverse((
            // known-limit: the offset in `modified` has whole minutes, so the order is exact only for
            // dates after January 1972.
            backup.modified.parse::<Timestamp>().ok(),
            filename_utils::split_backup_name(&backup.filename).map(|(_, local)| local),
            filename_utils::split_backup_suffix(&backup.filename).map(|(_, suffix)| suffix),
            backup.filename.clone(),
        ))
    });
}

/// Builds a BackupInfo from a backup folder if it matches the naming contract. A folder whose main
/// save metadata cannot be read is skipped with a warning.
pub(crate) fn backup_info_from_folder(
    path: &Path,
    folder_name: &str,
    include_hash: bool,
    game_filter: Option<&HashSet<u32>>,
) -> Option<BackupInfo> {
    let info = filename_utils::parse_backup_folder_name(folder_name)?;

    if let Some(filter) = game_filter
        && !filter.contains(&info.game_number)
    {
        return None;
    }

    let main_filename = filename_utils::save_file_name(info.game_number);
    let main_file_path = path.join(&main_filename);
    let read_metadata = || {
        #[cfg(test)]
        crate::atomic_file::failing_reads::check(&main_file_path)?;
        fs::metadata(&main_file_path)
    };
    let metadata = match read_metadata() {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            log::warn!(
                "Skipping backup folder {:?} because main save is missing.",
                path
            );
            return None;
        }
        Err(e) => {
            log::warn!(
                "Skipping backup folder {:?} because main save cannot be read: {}",
                path,
                e
            );
            return None;
        }
    };

    let base_name =
        filename_utils::split_backup_suffix(folder_name).map_or(folder_name, |(base, _)| base);
    let instant = filename_utils::resolve_backup_instant(
        info.game_number,
        base_name,
        info.timestamp,
        metadata.modified().ok(),
        &TimeZone::system(),
    );

    let locked = path.join(LOCKED_FILE_NAME).exists();
    let hash = if include_hash {
        fs::read_to_string(path.join(HASH_FILE_NAME))
            .map(|h| h.trim().to_string())
            .unwrap_or_default()
    } else {
        String::new()
    };

    Some(BackupInfo {
        path: path.to_string_lossy().to_string(),
        filename: folder_name.to_string(),
        original_filename: main_filename,
        modified: filename_utils::format_modified(&instant),
        game_number: info.game_number,
        locked,
        hash,
        note: None,
    })
}
