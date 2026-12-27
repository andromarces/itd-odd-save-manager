use super::common::{BACKUP_DIR_NAME, HASH_FILE_NAME, LOCKED_FILE_NAME};
use super::data::BackupInfo;
use super::index::BackupStore;
use crate::filename_utils;
use jiff::{Timestamp, tz::TimeZone};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

#[cfg(test)]
thread_local! {
    /// Games whose backup folders fail the metadata read, simulating a per-folder I/O error.
    pub(crate) static FAILING_GAMES: std::cell::RefCell<HashSet<u32>> =
        std::cell::RefCell::new(HashSet::new());
}

/// Why a listing failed.
#[derive(Debug)]
pub enum ListingError {
    /// `.backups` itself is missing or could not be read.
    Root(String),
    /// One backup folder in it could not be read.
    Folder(String),
}

impl From<ListingError> for String {
    fn from(error: ListingError) -> Self {
        match error {
            ListingError::Root(message) | ListingError::Folder(message) => message,
        }
    }
}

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
/// per-folder reads: main-save existence check, metadata read, locked-marker check, and hash read.
///
/// Does not read the index, so `note` is `None` for each backup. A missing `.backups` is an error.
pub fn get_backups_for_games(
    save_dir: &Path,
    include_hash: bool,
    games: &HashSet<u32>,
) -> Result<Vec<BackupInfo>, ListingError> {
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
) -> Result<Vec<BackupInfo>, ListingError> {
    let mut backups = Vec::new();
    let root_error =
        |e: std::io::Error| ListingError::Root(format!("The backup folder could not be read: {e}"));
    #[cfg(test)]
    crate::atomic_file::failing_reads::check(backup_root).map_err(root_error)?;

    for entry in fs::read_dir(backup_root).map_err(root_error)? {
        let entry = entry.map_err(root_error)?;
        let path = entry.path();

        if path.is_dir() {
            let folder_name = entry.file_name().to_string_lossy().to_string();
            if let Some(info) =
                backup_info_from_folder(&path, &folder_name, include_hash, game_filter)
                    .map_err(ListingError::Folder)?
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
///
/// Backups with the same folder name before the suffix and an instant in the same second are one
/// group. When a time of a group is not intact, each backup of the group sorts as its latest intact
/// instant, or as its latest instant when none is intact, so the suffix decides. A true file time
/// of a group is not later than the newest backup of the group. A time is not intact when its
/// fraction of a second is 0 or 999_999_999 ns: each rounded or name-only result of
/// `resolve_backup_instant` is such a time, a file time in whole seconds counts too, and an NTFS
/// time, in steps of 100 ns, is never 999_999_999 ns.
pub(crate) fn sort_newest_first(backups: &mut [BackupInfo]) {
    // known-limit: the offset in `modified` has whole minutes, so the order is exact only for dates
    // after January 1972. Before 1970 the fraction of a `Timestamp` is negative, so the groups below
    // can also be wrong.
    let instant = |backup: &BackupInfo| backup.modified.parse::<Timestamp>().ok();
    let group = |backup: &BackupInfo, time: Timestamp| {
        let base =
            filename_utils::split_backup_suffix(&backup.filename).map(|(base, _)| base.to_string());
        (base, time.as_second())
    };

    // known-limit: a backup of another name in the same second can sort above the newest backup of
    // a group, when that one is rounded to the end of the second and the group has an intact time.
    // Two names can be listed in one second, for example after a change of the zone, for a renamed
    // folder, or when a time comes only from the name.
    // Per group: whether a time is not intact, and the largest (intact, nanosecond).
    let mut groups = HashMap::new();
    for backup in backups.iter() {
        if let Some(time) = instant(backup) {
            let nanosecond = time.subsec_nanosecond();
            let own = (!matches!(nanosecond, 0 | 999_999_999), nanosecond);
            let (lost, latest) = groups.entry(group(backup, time)).or_insert((false, own));
            *lost |= !own.0;
            *latest = own.max(*latest);
        }
    }

    backups.sort_by_cached_key(|backup| {
        let time = instant(backup).map(|time| {
            let nanosecond = match groups.get(&group(backup, time)) {
                Some(&(true, (_, latest))) => latest,
                _ => time.subsec_nanosecond(),
            };
            (time.as_second(), nanosecond)
        });
        Reverse((
            time,
            filename_utils::split_backup_name(&backup.filename).map(|(_, local)| local),
            filename_utils::split_backup_suffix(&backup.filename).map(|(_, suffix)| suffix),
            backup.filename.clone(),
        ))
    });
}

/// Builds a BackupInfo from a backup folder if it matches the naming contract.
pub(crate) fn backup_info_from_folder(
    path: &Path,
    folder_name: &str,
    include_hash: bool,
    game_filter: Option<&HashSet<u32>>,
) -> Result<Option<BackupInfo>, String> {
    let Some(info) = filename_utils::parse_backup_folder_name(folder_name) else {
        return Ok(None);
    };

    if let Some(filter) = game_filter
        && !filter.contains(&info.game_number)
    {
        return Ok(None);
    }

    let main_filename = filename_utils::save_file_name(info.game_number);
    let main_file_path = path.join(&main_filename);
    if !main_file_path.exists() {
        log::warn!(
            "Skipping backup folder {:?} because main save is missing.",
            path
        );
        return Ok(None);
    }

    #[cfg(test)]
    if FAILING_GAMES.with(|games| games.borrow().contains(&info.game_number)) {
        return Err(format!("injected metadata failure for {:?}", path));
    }

    let metadata = fs::metadata(&main_file_path).map_err(|e| e.to_string())?;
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

    Ok(Some(BackupInfo {
        path: path.to_string_lossy().to_string(),
        filename: folder_name.to_string(),
        original_filename: main_filename,
        modified: filename_utils::format_modified(&instant),
        game_number: info.game_number,
        locked,
        hash,
        note: None,
    }))
}
