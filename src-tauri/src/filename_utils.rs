use jiff::{
    SignedDuration, Timestamp, ZonedDateTime, civil,
    tz::{AmbiguousOffset, Offset, TimeZone},
};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const SAVE_FILE_PREFIX: &str = "gamesave_";
const SAVE_FILE_EXTENSION: &str = ".sav";
/// Follows the file name of a main save in the name of its backup copy.
pub(crate) const BAK_FILE_EXTENSION: &str = ".bak";

/// Returns the file name of the main save of a zero-based game number.
pub(crate) fn save_file_name(game_number: u32) -> String {
    format!("{SAVE_FILE_PREFIX}{game_number}{SAVE_FILE_EXTENSION}")
}

/// Represents parsed information from a game save filename.
#[derive(Debug, PartialEq, Eq)]
pub struct SaveFileInfo {
    /// The zero-based game number extracted from the filename.
    pub game_number: u32,
    /// True if the file is a backup (.bak), false if it is the main save (.sav).
    pub is_bak: bool,
}

/// Parses a filename string to extract game number and file type.
///
/// Expects filenames in the format `gamesave_{N}.sav` or `gamesave_{N}.sav.bak`.
///
/// # Arguments
///
/// * `filename` - The filename to parse.
///
/// # Returns
///
/// * `Option<SaveFileInfo>` - The parsed info if valid, or None.
pub fn parse_filename(filename: &str) -> Option<SaveFileInfo> {
    let rest = filename.strip_prefix(SAVE_FILE_PREFIX)?;

    // The first dot ends the number part
    let (number, extension) = rest.split_at(rest.find('.')?);
    let game_number = number.parse::<u32>().ok()?;
    let is_bak = match extension.strip_prefix(SAVE_FILE_EXTENSION)? {
        "" => false,
        BAK_FILE_EXTENSION => true,
        _ => return None,
    };

    Some(SaveFileInfo {
        game_number,
        is_bak,
    })
}

/// Parses a file path to extract game save information.
///
/// # Arguments
///
/// * `path` - The path to the file.
///
/// # Returns
///
/// * `Option<SaveFileInfo>` - The parsed info if valid, or None.
pub fn parse_path(path: &Path) -> Option<SaveFileInfo> {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(parse_filename)
}

/// Maps a path to a candidate directory, without a check of the result.
///
/// Logic:
/// 1. If path points to an existing file, return its parent.
/// 2. If path does not exist but has an extension (looks like a file), return its parent.
/// 3. Otherwise, return the path as is (assuming it is a directory).
///
/// A file path without a parent folder is an error.
///
/// # Arguments
///
/// * `path` - The path to normalize.
///
/// # Returns
///
/// * `Result<PathBuf, String>` - The normalized path. It is not checked to be an existing folder:
///   it can be missing, or it can be a file, for example for a missing "other.sav" directly under
///   an existing file.
pub fn normalize_to_directory(path: &Path) -> Result<PathBuf, String> {
    if path.is_file() || (!path.exists() && path.extension().is_some()) {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .ok_or_else(|| "Invalid file path: has no parent".to_string())
    } else {
        Ok(path.to_path_buf())
    }
}

const BACKUP_FOLDER_PREFIX: &str = "Game ";
const BACKUP_FOLDER_SEPARATOR: &str = " - ";
const BACKUP_TIMESTAMP_FORMAT: &str = "%d-%b-%Y %I-%M-%S %p";

/// Formats a backup folder name for a specific game and timestamp.
///
/// Format: "Game {N} - {Timestamp}"
/// where Timestamp is "dd-MMM-yyyy hh-mm-ss AM"
pub fn format_backup_folder_name(game_number: u32, timestamp: &ZonedDateTime) -> String {
    let display_number = game_number + 1;
    let timestamp_str = timestamp.strftime(BACKUP_TIMESTAMP_FORMAT).to_string();
    format!(
        "{}{}{}{}",
        BACKUP_FOLDER_PREFIX, display_number, BACKUP_FOLDER_SEPARATOR, timestamp_str
    )
}

/// The zone of folder names, for their format and their parse. The Windows setting is read at each
/// call: `jiff` also picks up a zone change while the app runs, after at most 5 minutes.
pub(crate) fn folder_name_zone() -> TimeZone {
    #[cfg(windows)]
    let read = read_daylight_setting();
    #[cfg(not(windows))]
    let read = None;
    choose_folder_name_zone(read, TimeZone::system())
}

/// `read` is `DynamicDaylightTimeDisabled` and `Bias` (minutes, UTC = local + `Bias`), or `None`
/// if Windows gave neither. `jiff` does not read the setting, so `system` applies daylight saving
/// time also when it is off.
fn choose_folder_name_zone(read: Option<(bool, i32)>, system: TimeZone) -> TimeZone {
    let Some((true, bias)) = read else {
        return system;
    };
    bias.checked_mul(-60)
        .and_then(|seconds| Offset::from_seconds(seconds).ok())
        .map_or(system, TimeZone::fixed)
}

/// A failed read is logged once per process, not once for each listed folder.
#[cfg(windows)]
fn read_daylight_setting() -> Option<(bool, i32)> {
    use windows_sys::Win32::System::Time::{
        DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation, TIME_ZONE_ID_INVALID,
    };

    let mut info = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: `info` is a writable struct of the type that the call fills.
    if unsafe { GetDynamicTimeZoneInformation(&mut info) } == TIME_ZONE_ID_INVALID {
        let error = std::io::Error::last_os_error();
        static WARNING: std::sync::Once = std::sync::Once::new();
        WARNING.call_once(|| {
            log::warn!("Folder names keep daylight saving time: no Windows time zone: {error}");
        });
        return None;
    }
    Some((info.DynamicDaylightTimeDisabled != 0, info.Bias))
}

/// Resolves the instant of a backup.
///
/// Returns `modified` (the modified time of the copied main save), with its fraction of a second,
/// in the zone of `named`, when one of these is true:
/// - It formats to `base_name`, the folder name without its suffix, in the zone of `named` or in
///   `system`, the zone of `jiff`. The name has a resolution of one second, and so has the
///   comparison. With automatic daylight saving time off, `system` matches the original file time
///   of a name that was written with daylight saving time.
/// - It is finer than 10 ms and the name states it at another zone offset; see
///   `is_named_at_another_offset`. Such a time is trusted even when a tool changed it.
///
/// Else, when `modified` is an even whole second and the second 1 or 2 s before it formats to
/// `base_name` in one of these zones, returns the instant of that second that is nearest to
/// `named`: its start, or its last nanosecond. A copy through FAT32 or an Explorer ZIP file rounds
/// a time up in this way and loses the original fraction. Each instant of the second sorts right
/// against the true instant of a backup of another second, and the nearest one keeps each right
/// order that `named` gives against an intact time of the same second. `sort_newest_first` replaces
/// the instant when an intact time has the same second and the same name before the suffix.
///
/// Otherwise returns `named`, the instant read from the name, because a copy or a sync tool can
/// change a file time. Only the file time tells the two passes of the hour that repeats when
/// daylight saving time ends apart.
///
/// A result that is rounded or read from the name has a fraction of a second of 0 or 999_999_999 ns,
/// which `sort_newest_first` relies on.
pub(crate) fn resolve_backup_instant(
    game_number: u32,
    base_name: &str,
    named: ZonedDateTime,
    modified: Option<SystemTime>,
    system: &TimeZone,
) -> ZonedDateTime {
    let names = |time: &ZonedDateTime| {
        let formats = |time| format_backup_folder_name(game_number, time) == base_name;
        formats(time) || formats(&time.with_time_zone(system.clone()))
    };
    let before_rounding = |time: &ZonedDateTime| {
        if time.subsec_nanosecond() != 0 || time.timestamp().as_second() % 2 != 0 {
            return None;
        }
        [1, 2]
            .into_iter()
            .filter_map(|seconds| time.checked_sub(SignedDuration::from_secs(seconds)).ok())
            .find(|earlier| names(earlier))
            .and_then(|second| {
                let end = second.checked_add(SignedDuration::from_nanos(999_999_999));
                Some(named.clone().clamp(second, end.ok()?))
            })
    };
    // known-limit: the backup limit and "Delete all except latest" can take the wrong newest backup.
    // Known cases without a time zone change:
    // - A backup made in daylight saving time, or in the repeated time at its end, whose file time
    //   no rule above accepts, can be listed late or early by about the shift (1 h, 30 min on Lord
    //   Howe Island). Examples: a tool moved the time to an earlier second or more than 2 s later,
    //   or the time is coarse and the name was written with the setting off and is read with it on.
    //   It can then also sort wrong against a neighbor with an accepted file time, also when the two
    //   names alone give the right order.
    // - A coarse time that a tool moved by about the shift is accepted when it matches the name in
    //   the other pass of the repeated hour or, with the setting off, in the other zone. The
    //   rounding rule also accepts an even second that is 1 or 2 s after such a match.
    // - A finer time that a tool moved by whole quarter hours can be trusted, and can err by more
    //   than the shift.
    // - A new backup took the name of a deleted folder of its second, such as the name without a
    //   suffix, while a folder with a higher suffix stayed. When the two are listed in the same
    //   second and a time of that name and second is not intact, the suffix lists the newer backup
    //   as the older one.
    modified
        .and_then(|time| Timestamp::try_from(time).ok())
        .map(|time| time.to_zoned_datetime(named.time_zone().clone()))
        .and_then(|time| {
            if names(&time) || is_named_at_another_offset(base_name, time.timestamp()) {
                Some(time)
            } else {
                before_rounding(&time)
            }
        })
        .unwrap_or(named)
}

/// Returns true when `modified` is finer than 10 ms and the local time of `base_name` is that
/// instant at some zone offset: the fraction of `modified` is no whole multiple of 10 ms, and the
/// name, read as UTC, is from -12 to +14 hours after its whole seconds, in whole multiples of 15
/// minutes. NTFS stores steps of 100 ns. FAT, exFAT, and the DOS time of a ZIP file store steps of
/// 10 ms or coarser and can return a time shifted by an offset, so such a time never counts.
/// In the zone data after January 1972, the one other offset is -10:40 (`Pacific/Kiritimati` up to
/// 1979), which counts too.
fn is_named_at_another_offset(base_name: &str, modified: Timestamp) -> bool {
    let Some((_, local)) = split_backup_name(base_name) else {
        return false;
    };
    let Ok(local_as_utc) = TimeZone::UTC.to_timestamp(local) else {
        return false;
    };
    let offset = local_as_utc.as_second() - modified.as_second();
    // known-limit: in an hour in which the Windows rules and the IANA rules differ, a name written
    // under the Windows rules does not show its file time. A coarse original file time then falls
    // back to the name, so two backups of that hour can sort in the wrong order.
    modified.subsec_nanosecond() % 10_000_000 != 0
        && (offset % (15 * 60) == 0 || offset == -(10 * 3600 + 40 * 60))
        && (-12 * 3600..=14 * 3600).contains(&offset)
}

/// Formats an instant as RFC 3339 with a numeric offset and no time zone annotation, which
/// `new Date()` in the UI can parse. A fraction of a second has 3, 6, or 9 digits, and is left out
/// when it is zero.
pub(crate) fn format_modified(instant: &ZonedDateTime) -> String {
    let precision = match instant.subsec_nanosecond() {
        0 => 0,
        nanos if nanos % 1_000_000 == 0 => 3,
        nanos if nanos % 1_000 == 0 => 6,
        _ => 9,
    };
    format!(
        "{:.precision$}",
        instant.timestamp().display_with_offset(instant.offset())
    )
}

/// Splits the optional ` (N)` suffix off a backup folder name. A name without a suffix has
/// suffix 1. Returns `None` for a suffix in a form that the app does not write.
pub(crate) fn split_backup_suffix(folder_name: &str) -> Option<(&str, u32)> {
    let Some(rest) = folder_name.strip_suffix(')') else {
        return Some((folder_name, 1));
    };
    let (base, digits) = rest.rsplit_once(" (")?;
    let suffix = digits.parse::<u32>().ok()?;
    (suffix >= 2 && suffix.to_string() == digits).then_some((base, suffix))
}

/// Parsed result from a backup folder name.
#[derive(Debug, PartialEq, Eq)]
pub struct BackupFolderInfo {
    pub game_number: u32,
    pub timestamp: ZonedDateTime,
}

/// Parses a backup folder name to extract game number and timestamp.
///
/// Accepts the optional suffix of `split_backup_suffix`. If parsing fails, returns None. The
/// timestamp of a repeated local hour is its first pass; see `resolve_backup_instant`. A local
/// time that a clock change skips reads as the first instant after the gap, so it never reads later
/// than a later local time.
pub fn parse_backup_folder_name(folder_name: &str) -> Option<BackupFolderInfo> {
    parse_backup_folder_name_in(folder_name, folder_name_zone())
}

/// Splits a backup folder name into its game number and the local date and time that it states.
/// Accepts the optional suffix of `split_backup_suffix`.
pub(crate) fn split_backup_name(folder_name: &str) -> Option<(u32, civil::DateTime)> {
    let (base_name, _) = split_backup_suffix(folder_name)?;
    let (prefix, date_part) = base_name.split_once(BACKUP_FOLDER_SEPARATOR)?;

    let stripped_prefix = prefix.strip_prefix(BACKUP_FOLDER_PREFIX)?;
    let display_number = stripped_prefix.parse::<u32>().ok()?;
    // Internal game number is 0-based, so the number 0 names no game
    let game_number = display_number.checked_sub(1)?;

    // `strptime` reads only ASCII white space, and a renamed folder can hold another kind.
    let date_part = date_part.replace(char::is_whitespace, " ");
    let local = civil::DateTime::strptime(BACKUP_TIMESTAMP_FORMAT, &date_part).ok()?;
    Some((game_number, local))
}

fn parse_backup_folder_name_in(folder_name: &str, zone: TimeZone) -> Option<BackupFolderInfo> {
    let (game_number, local) = split_backup_name(folder_name)?;
    let resolved = zone.to_ambiguous_zoned_datetime(local);
    let timestamp = if let AmbiguousOffset::Gap { .. } = resolved.offset() {
        // The earlier reading is before the gap, so the next transition ends the gap.
        let before_gap = resolved.earlier().ok()?.timestamp();
        let gap_end = zone.following(before_gap).next()?.timestamp();
        gap_end.to_zoned_datetime(zone)
    } else {
        resolved.compatible().ok()?
    };
    Some(BackupFolderInfo {
        game_number,
        timestamp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::BackupInfo;
    use crate::backup::{BackupIndex, enforce_backup_limit, sort_newest_first};
    use std::fs::File;
    use tempfile::tempdir;

    /// Tests parsing of valid .sav filenames.
    #[test]
    fn test_parse_filename_valid_sav() {
        assert_eq!(
            parse_filename("gamesave_0.sav"),
            Some(SaveFileInfo {
                game_number: 0,
                is_bak: false
            })
        );
        assert_eq!(
            parse_filename("gamesave_123.sav"),
            Some(SaveFileInfo {
                game_number: 123,
                is_bak: false
            })
        );
    }

    /// Tests parsing of valid .sav.bak filenames.
    #[test]
    fn test_parse_filename_valid_bak() {
        assert_eq!(
            parse_filename("gamesave_0.sav.bak"),
            Some(SaveFileInfo {
                game_number: 0,
                is_bak: true
            })
        );
        assert_eq!(
            parse_filename("gamesave_5.sav.bak"),
            Some(SaveFileInfo {
                game_number: 5,
                is_bak: true
            })
        );
    }

    /// Tests that invalid filenames return None.
    #[test]
    fn test_parse_filename_invalid() {
        assert_eq!(parse_filename("gamesave_abc.sav"), None);
        assert_eq!(parse_filename("other_0.sav"), None);
        assert_eq!(parse_filename("gamesave_0.txt"), None);
        assert_eq!(parse_filename("gamesave_0"), None);
        assert_eq!(parse_filename("gamesave_.sav"), None); // No number
        assert_eq!(parse_filename("gamesave_0.sav.other"), None);
    }

    /// Tests parsing from a full path.
    #[test]
    fn test_parse_path() {
        let p = PathBuf::from("base").join("subdir").join("gamesave_1.sav");
        assert_eq!(
            parse_path(&p),
            Some(SaveFileInfo {
                game_number: 1,
                is_bak: false
            })
        );

        let bak = PathBuf::from("base")
            .join("subdir")
            .join("gamesave_1.sav.bak");
        assert_eq!(
            parse_path(&bak),
            Some(SaveFileInfo {
                game_number: 1,
                is_bak: true
            })
        );

        assert_eq!(
            parse_path(Path::new("gamesave_1.sav")),
            Some(SaveFileInfo {
                game_number: 1,
                is_bak: false
            })
        );
        assert_eq!(
            parse_path(Path::new("gamesave_1.sav.bak")),
            Some(SaveFileInfo {
                game_number: 1,
                is_bak: true
            })
        );
        assert_eq!(parse_path(Path::new("other.txt")), None);
        assert_eq!(parse_path(Path::new("gamesave_abc.sav")), None);
    }

    /// Tests path normalization logic.
    #[test]
    fn test_normalize_to_directory() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let dir_path = temp_dir.path();

        // 1. Existing Directory
        assert_eq!(
            normalize_to_directory(dir_path).unwrap(),
            dir_path.to_path_buf()
        );

        // 2. Existing File
        let file_path = dir_path.join("test.sav");
        File::create(&file_path).unwrap();
        assert_eq!(
            normalize_to_directory(&file_path).unwrap(),
            dir_path.to_path_buf()
        );

        // 3. Non-existent file (has extension)
        let future_file = dir_path.join("future.sav");
        assert_eq!(
            normalize_to_directory(&future_file).unwrap(),
            dir_path.to_path_buf()
        );

        // 4. Non-existent directory (no extension)
        let future_dir = dir_path.join("future_dir");
        assert_eq!(normalize_to_directory(&future_dir).unwrap(), future_dir);

        // 5. Bare file name, whose parent is empty
        assert!(normalize_to_directory(Path::new("future.sav")).is_err());
    }

    /// Requirement: a folder with the number 0, which the app never writes, is not a backup.
    /// Not redundant: the other parse tests use numbers from 1.
    #[test]
    fn test_backup_folder_number_zero_is_rejected() {
        let name = "Game 0 - 01-Jan-2024 10-00-00 AM";
        assert!(parse_backup_folder_name(name).is_none());
    }

    #[test]
    fn test_backup_folder_formatting_and_parsing() {
        // Use a fixed time for testing
        let dt = Timestamp::from_second(1706173200)
            .unwrap()
            .to_zoned_datetime(folder_name_zone()); // Jan 25 2024 12:00:00 PM roughly
        let game_number = 1; // Game 2

        let folder_name = format_backup_folder_name(game_number, &dt);
        // Check format roughly (depends on locale, but the format is explicit)
        // "%d-%b-%Y %I-%M-%S %p"
        assert!(folder_name.starts_with("Game 2 - "));

        let parsed = parse_backup_folder_name(&folder_name).expect("Failed to parse");
        assert_eq!(parsed.game_number, game_number);
        // Allow for some second precision loss if any, but string format is second precise
        assert_eq!(
            parsed.timestamp.timestamp().as_second(),
            dt.timestamp().as_second()
        );
    }

    /// Requirement: the folder names of existing backups, at local times that exist, parse and
    /// format back to the same text.
    /// Not redundant: the other tests do not compare the text, and none reads 12 AM or 12 PM.
    #[test]
    fn test_existing_folder_names_round_trip() {
        for name in [
            "Game 1 - 15-Jan-2026 12-00-00 AM",
            "Game 1 - 15-Jan-2026 12-00-00 PM",
            "Game 2 - 25-Jan-2024 09-05-07 AM",
            "Game 2 - 15-Jul-2025 11-59-59 PM",
            "Game 10 - 15-Sep-2025 12-59-59 AM",
        ] {
            let parsed = parse_backup_folder_name_in(name, us_eastern()).expect(name);
            assert_eq!(
                format_backup_folder_name(parsed.game_number, &parsed.timestamp),
                name
            );
        }
    }

    /// Requirement: a local time that a clock change skips resolves to the first instant after the
    /// gap, a later time as ADR 0003 states, so the backup is listed.
    /// Not redundant: the other tests read local times that exist once or twice.
    #[test]
    fn test_skipped_local_time_resolves_later() {
        let parsed =
            parse_backup_folder_name_in("Game 1 - 08-Mar-2026 02-30-00 AM", us_eastern()).unwrap();
        assert_eq!(
            format_modified(&parsed.timestamp),
            "2026-03-08T03:00:00-04:00"
        );
    }

    /// US Eastern: daylight saving time starts on 8 March and ends on 1 November 2026.
    fn us_eastern() -> TimeZone {
        TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap()
    }

    /// Resolves a `Game 1` folder in the test zone, from its local time and a file time.
    fn resolve(local_time: &str, modified: Option<&str>) -> String {
        let base = format!("Game 1 - 01-Nov-2026 {local_time}");
        let named = parse_backup_folder_name_in(&base, us_eastern())
            .unwrap()
            .timestamp;
        let modified =
            modified.map(|m| SystemTime::try_from(m.parse::<Timestamp>().unwrap()).unwrap());
        let system = us_eastern();
        format_modified(&resolve_backup_instant(0, &base, named, modified, &system))
    }

    /// Requirement: the modified time tells the two passes of a repeated hour apart.
    /// Not redundant: the folder name alone always reads as the first pass.
    #[test]
    fn test_repeated_hour_resolves_from_modified_time() {
        assert_eq!(
            resolve("01-30-00 AM", Some("2026-11-01T06:30:00.750Z")),
            "2026-11-01T01:30:00.750-05:00"
        );
        assert_eq!(
            resolve("01-30-00 AM", Some("2026-11-01T05:30:00Z")),
            "2026-11-01T01:30:00-04:00"
        );
    }

    /// Requirement: a file time rounded up to an even second selects the pass of a repeated hour,
    /// also when the rounding crosses the end of the first pass.
    /// Not redundant: only here does the rounding cross the end of the first pass.
    #[test]
    fn test_rounded_time_selects_the_pass_of_a_repeated_hour() {
        // The second pass. The name alone reads as the first.
        assert_eq!(
            resolve("01-30-00 AM", Some("2026-11-01T06:30:02Z")),
            "2026-11-01T01:30:00-05:00"
        );
        // The first pass, with the setting off. The name alone reads as the second.
        for (name, modified, listed) in [
            (
                "01-Nov-2026 01-30-01 AM",
                "2026-11-01T05:30:02Z",
                "2026-11-01T00:30:01.999999999-05:00",
            ),
            // The file time is 01:00:00 of the second pass.
            (
                "01-Nov-2026 01-59-59 AM",
                "2026-11-01T06:00:00Z",
                "2026-11-01T00:59:59.999999999-05:00",
            ),
        ] {
            assert_eq!(
                resolve_with_setting_off(name, modified),
                listed,
                "{name} {modified}"
            );
        }
    }

    /// Requirement: a file time that no rule accepts is not trusted.
    /// Not redundant: covers the fallback that an archive or sync tool needs.
    #[test]
    fn test_unmatched_modified_time_falls_back_to_name() {
        assert_eq!(
            resolve("01-30-00 AM", Some("2027-03-05T12:00:00Z")),
            "2026-11-01T01:30:00-04:00"
        );
        assert_eq!(resolve("01-30-00 AM", None), "2026-11-01T01:30:00-04:00");
    }

    /// Requirement: intact file times order backups whose names were written under other zone
    /// rules than the ones in use.
    /// Not redundant: in the other order tests the names and the reader share their rules.
    #[test]
    fn test_names_from_another_offset_sort_by_file_time() {
        // Written at UTC+12, then at UTC an hour later, and both read at UTC.
        let older = "Game 1 - 15-Jan-2026 12-00-00 PM";
        let newer = "Game 1 - 15-Jan-2026 01-00-00 AM";
        let mut backups = [
            (older, "2026-01-15T00:00:00.2501234Z"),
            (newer, "2026-01-15T01:00:00.7501234Z"),
        ]
        .map(|(name, modified)| {
            let modified = modified.parse::<Timestamp>().unwrap();
            listed_with(
                Path::new(name),
                TimeZone::UTC,
                &TimeZone::UTC,
                SystemTime::try_from(modified).unwrap(),
            )
        });

        sort_newest_first(&mut backups);

        assert_eq!(backups.map(|backup| backup.filename), [newer, older]);
    }

    /// Requirement: a file time shifted by an hour, in whole seconds or in steps of 10 ms as FAT,
    /// exFAT, and ZIP DOS times store them, is not trusted.
    /// Not redundant: it covers times in steps of 10 ms that are a whole offset away from the name.
    #[test]
    fn test_coarse_time_an_hour_off_falls_back_to_name() {
        for modified in [
            "2026-11-01T18:00:00Z",
            "2026-11-01T18:00:00.010Z",
            "2026-11-01T18:00:00.250Z",
        ] {
            assert_eq!(
                resolve("12-00-00 PM", Some(modified)),
                "2026-11-01T12:00:00-05:00",
                "{modified}"
            );
        }
    }

    /// Lists a `Game 1` folder in US Eastern with automatic daylight saving time off, and returns
    /// the listed time. A name written in daylight saving time reads an hour late from the name
    /// alone, so an accepted file time shows.
    fn resolve_with_setting_off(name: &str, modified: &str) -> String {
        let zone = choose_folder_name_zone(Some((true, 300)), us_eastern());
        let modified = SystemTime::try_from(modified.parse::<Timestamp>().unwrap()).unwrap();
        let path = PathBuf::from(format!("Game 1 - {name}"));
        listed_with(&path, zone, &us_eastern(), modified).modified
    }

    /// Requirement: a coarse time counts as rounded up only when it is an even whole second at most
    /// 2 s after the named second.
    /// Not redundant: it checks that a value just outside each of these limits is rejected.
    #[test]
    fn test_coarse_time_outside_the_rounding_limits_falls_back_to_name() {
        // Written in daylight saving time at 17:30:00 UTC. The name alone reads as 18:30:00 UTC.
        for (modified, listed) in [
            // Within the limits.
            (
                "2026-07-15T17:30:02Z",
                "2026-07-15T12:30:00.999999999-05:00",
            ),
            // An odd second, more than 2 s later, an earlier second, and a fraction.
            ("2026-07-15T17:30:01Z", "2026-07-15T13:30:00-05:00"),
            ("2026-07-15T17:30:04Z", "2026-07-15T13:30:00-05:00"),
            ("2026-07-15T17:29:58Z", "2026-07-15T13:30:00-05:00"),
            ("2026-07-15T17:30:02.010Z", "2026-07-15T13:30:00-05:00"),
        ] {
            assert_eq!(
                resolve_with_setting_off("15-Jul-2026 01-30-00 PM", modified),
                listed,
                "{modified}"
            );
        }
    }

    /// Requirement: a coarse time one hour off, also with 1 or 2 s more, is not taken for a rounded
    /// time.
    /// Not redundant: in the other hour test, a match a whole hour away gives the same time as the
    /// name alone.
    #[test]
    fn test_rounded_time_an_hour_off_falls_back_to_name() {
        // Early, with the setting off. The name alone reads as 18:30 UTC.
        for (name, modified, listed) in [
            (
                "15-Jul-2026 01-30-00 PM",
                "2026-07-15T16:30:00Z",
                "2026-07-15T13:30:00-05:00",
            ),
            (
                "15-Jul-2026 01-30-00 PM",
                "2026-07-15T16:30:02Z",
                "2026-07-15T13:30:00-05:00",
            ),
            (
                "15-Jul-2026 01-30-01 PM",
                "2026-07-15T16:30:02Z",
                "2026-07-15T13:30:01-05:00",
            ),
        ] {
            assert_eq!(
                resolve_with_setting_off(name, modified),
                listed,
                "{name} {modified}"
            );
        }
        // Late, an hour after the second pass of a repeated hour. The name alone reads as the first.
        for (local_time, modified, listed) in [
            (
                "01-30-00 AM",
                "2026-11-01T07:30:00Z",
                "2026-11-01T01:30:00-04:00",
            ),
            (
                "01-30-00 AM",
                "2026-11-01T07:30:02Z",
                "2026-11-01T01:30:00-04:00",
            ),
            (
                "01-30-01 AM",
                "2026-11-01T07:30:02Z",
                "2026-11-01T01:30:01-04:00",
            ),
        ] {
            assert_eq!(
                resolve(local_time, Some(modified)),
                listed,
                "{local_time} {modified}"
            );
        }
    }

    /// Requirement: a file time finer than 10 ms is trusted only when the name is a whole multiple
    /// of 15 minutes from -12 to +14 hours away from it in UTC.
    /// Not redundant: the other tests do not reach the limits of this rule.
    #[test]
    fn test_offset_between_name_and_file_time_is_limited() {
        let read = |modified| resolve("12-00-00 PM", Some(modified));
        // +14 and -12 hours are the ends of the range.
        assert_eq!(
            read("2026-10-31T22:00:00.5001234Z"),
            "2026-10-31T18:00:00.500123400-04:00"
        );
        assert_eq!(
            read("2026-11-02T00:00:00.5001234Z"),
            "2026-11-01T19:00:00.500123400-05:00"
        );
        // +14:15, -12:15, and a difference of 5 hours and 5 minutes.
        for modified in [
            "2026-10-31T21:45:00.5001234Z",
            "2026-11-02T00:15:00.5001234Z",
            "2026-11-01T17:05:00.5001234Z",
        ] {
            assert_eq!(read(modified), "2026-11-01T12:00:00-05:00", "{modified}");
        }
    }

    /// Requirement: the offset -10:40 of `Pacific/Kiritimati` up to 1979 counts as a zone offset.
    /// Not redundant: it is no multiple of 15 minutes.
    #[test]
    fn test_offset_of_kiritimati_before_1979_is_accepted() {
        assert_eq!(
            resolve("12-00-00 PM", Some("2026-11-01T22:40:00.5001234Z")),
            "2026-11-01T17:40:00.500123400-05:00"
        );
    }

    /// Requirement: a file time out of the range of `jiff` falls back to the name without a panic.
    /// Not redundant: the other fallback cases use a file time that `jiff` can represent.
    #[test]
    fn test_out_of_range_modified_time_falls_back_to_name() {
        let named = parse_backup_folder_name_in("Game 1 - 01-Nov-2026 01-30-00 AM", us_eastern())
            .unwrap()
            .timestamp;
        // The year is after 9999, the last year of `jiff`.
        let far = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(300_000_000_000);
        let resolved = resolve_backup_instant(
            0,
            "Game 1 - 01-Nov-2026 01-30-00 AM",
            named.clone(),
            Some(far),
            &us_eastern(),
        );
        assert_eq!(resolved, named);
    }

    /// Requirement: a renamed folder with a no-break space in place of a space still parses.
    /// Not redundant: `strptime` reads only ASCII white space.
    #[test]
    fn test_parse_backup_folder_name_accepts_other_white_space() {
        let name = "Game 1 - 25-Jan-2024\u{a0}09-05-07\u{a0}PM";
        assert_eq!(
            parse_backup_folder_name(name),
            parse_backup_folder_name("Game 1 - 25-Jan-2024 09-05-07 PM")
        );
        assert!(parse_backup_folder_name(name).is_some());
    }

    /// Requirement: backups across the end of daylight saving time are listed newest first.
    /// Not redundant: the local text of these two instants sorts the wrong way.
    #[test]
    fn test_backups_across_dst_end_sort_by_instant() {
        let backup = |local_time: &str, modified: &str| BackupInfo {
            path: String::new(),
            filename: format!("Game 1 - 01-Nov-2026 {local_time}"),
            original_filename: String::new(),
            modified: resolve(local_time, Some(modified)),
            game_number: 0,
            locked: false,
            hash: String::new(),
            note: None,
        };
        let older = backup("01-30-00 AM", "2026-11-01T05:30:00Z");
        let newer = backup("01-10-00 AM", "2026-11-01T06:10:00Z");
        let mut backups = [older.clone(), newer.clone()];

        sort_newest_first(&mut backups);

        assert_eq!(backups[0].filename, newer.filename);
        assert_eq!(backups[1].filename, older.filename);
    }

    /// Australian Eastern: daylight saving time (+11) ends on 5 April and starts on 4 October 2026.
    fn australian_eastern() -> TimeZone {
        TimeZone::posix("AEST-10AEDT,M10.1.0,M4.1.0/3").unwrap()
    }

    /// Requirement: with automatic daylight saving time on, or when the read fails, folder names
    /// use the system zone.
    /// Not redundant: no other test passes the chooser the setting on or a failed read.
    #[test]
    fn test_folder_name_zone_stays_the_system_zone() {
        for read in [Some((false, -600)), None] {
            assert_eq!(
                choose_folder_name_zone(read, australian_eastern()),
                australian_eastern(),
                "{read:?}"
            );
        }
    }

    /// Requirement: with automatic daylight saving time off, folder names use the fixed offset
    /// that is the negative of `Bias`, west and east of UTC.
    /// Not redundant: it checks the offset for each sign of `Bias` and for a part of an hour.
    #[test]
    fn test_folder_name_zone_with_setting_off_is_fixed() {
        // Minutes, as Windows states them: US Eastern, India, and Nepal.
        for (bias, noon_utc) in [
            (300, "2026-07-15T12:00:00-05:00"),
            (-330, "2026-07-15T12:00:00+05:30"),
            (-345, "2026-07-15T12:00:00+05:45"),
        ] {
            let zone = choose_folder_name_zone(Some((true, bias)), australian_eastern());
            let noon = civil::date(2026, 7, 15).at(12, 0, 0, 0);
            assert_eq!(
                format_modified(&noon.to_zoned_datetime(zone).unwrap()),
                noon_utc
            );
        }
    }

    /// Requirement: a `Bias` out of the range of `jiff` keeps the system zone without a panic.
    /// Not redundant: the other zone tests use offsets that exist.
    #[test]
    fn test_folder_name_zone_with_out_of_range_bias() {
        for bias in [i32::MIN, i32::MAX, 100_000] {
            assert_eq!(
                choose_folder_name_zone(Some((true, bias)), australian_eastern()),
                australian_eastern()
            );
        }
    }

    /// Requirement: with the setting off, a backup of a daylight saving period is named with the
    /// standard offset, and the name reads back to the same instant.
    /// Not redundant: no other test formats and parses a name with a given setting of off.
    #[test]
    fn test_name_with_setting_off_uses_standard_offset() {
        let zone = choose_folder_name_zone(Some((true, -600)), australian_eastern());
        let instant: Timestamp = "2026-01-15T00:00:00Z".parse().unwrap();

        let name = format_backup_folder_name(0, &instant.to_zoned_datetime(zone.clone()));

        assert_eq!(name, "Game 1 - 15-Jan-2026 10-00-00 AM");
        let parsed = parse_backup_folder_name_in(&name, zone).unwrap();
        assert_eq!(parsed.timestamp.timestamp(), instant);
    }

    /// Requirement: with the setting off, backups named with the daylight saving offset and
    /// backups named after with the standard offset are listed newest first, with the time of the
    /// Windows clock, when the file time is the original one, fine or in whole seconds, or, for
    /// backups of different seconds, is rounded up to an even second.
    /// Not redundant: it checks both the order and the listed time of names written at +11 and +10.
    #[test]
    fn test_names_from_before_the_setting_was_read_keep_their_order() {
        let zone = choose_folder_name_zone(Some((true, -600)), australian_eastern());
        // Each pair is a name written at +11 and a newer name written at +10. The text of the older
        // name is the later time.
        for [
            (older, older_time, older_listed),
            (newer, newer_time, newer_listed),
        ] in [
            // Named before the setting was read, then 30 minutes later.
            [
                (
                    "Game 1 - 15-Jan-2026 11-00-00 AM",
                    "2026-01-15T00:00:00.2501234Z",
                    "2026-01-15T10:00:00.250123400+10:00",
                ),
                (
                    "Game 1 - 15-Jan-2026 10-30-00 AM",
                    "2026-01-15T00:30:00.7501234Z",
                    "2026-01-15T10:30:00.750123400+10:00",
                ),
            ],
            // Copies with whole seconds, both named by the system zone around the end of daylight
            // saving time.
            [
                (
                    "Game 1 - 05-Apr-2026 02-50-00 AM",
                    "2026-04-04T15:50:00Z",
                    "2026-04-05T01:50:00+10:00",
                ),
                (
                    "Game 1 - 05-Apr-2026 02-10-00 AM",
                    "2026-04-04T16:10:00Z",
                    "2026-04-05T02:10:00+10:00",
                ),
            ],
            // The same days, with file times rounded up by 1 s and by 2 s.
            [
                (
                    "Game 1 - 05-Apr-2026 02-50-01 AM",
                    "2026-04-04T15:50:02Z",
                    "2026-04-05T01:50:01.999999999+10:00",
                ),
                (
                    "Game 1 - 05-Apr-2026 02-10-00 AM",
                    "2026-04-04T16:10:02Z",
                    "2026-04-05T02:10:00+10:00",
                ),
            ],
        ] {
            let mut backups = [(older, older_time), (newer, newer_time)].map(|(name, time)| {
                let time = time.parse::<Timestamp>().unwrap();
                listed_with(
                    Path::new(name),
                    zone.clone(),
                    &australian_eastern(),
                    SystemTime::try_from(time).unwrap(),
                )
            });

            sort_newest_first(&mut backups);

            assert_eq!(
                backups.map(|backup| (backup.filename, backup.modified)),
                [(newer, newer_listed), (older, older_listed)]
                    .map(|(name, listed)| (name.to_string(), listed.to_string()))
            );
        }
    }

    /// Requirement: a backup with a rounded file time does not sort after a newer backup that is
    /// named 1 s later and has an intact file time.
    /// Not redundant: its names are 1 s apart, so an order by the rounded time is wrong here.
    #[test]
    fn test_rounded_time_sorts_before_a_name_one_second_later() {
        let zone = choose_folder_name_zone(Some((true, -600)), australian_eastern());
        let older = "Game 1 - 15-Jan-2026 11-00-00 AM";
        let newer = "Game 1 - 15-Jan-2026 11-00-01 AM";
        let mut backups = [
            (older, "2026-01-15T00:00:02Z"),
            (newer, "2026-01-15T00:00:01.5001234Z"),
        ]
        .map(|(name, modified)| {
            let modified = modified.parse::<Timestamp>().unwrap();
            listed_with(
                Path::new(name),
                zone.clone(),
                &australian_eastern(),
                SystemTime::try_from(modified).unwrap(),
            )
        });

        sort_newest_first(&mut backups);

        assert_eq!(backups.map(|backup| backup.filename), [newer, older]);
    }

    /// Requirement: two backups of one second are listed in the order of their suffixes when the
    /// file time of one or both is rounded, cut to a whole second, or accepted by no rule.
    /// Not redundant: its rows vary which file time is not intact, how it was lost, and the side to
    /// which the name alone reads.
    #[test]
    fn test_rounded_time_keeps_the_order_within_its_second() {
        for (zone, name, older_time, newer_time) in [
            // The setting is off and the name alone reads late. The newer copy is rounded.
            (
                choose_folder_name_zone(Some((true, 300)), us_eastern()),
                "Game 1 - 15-Jul-2026 01-30-00 PM",
                "2026-07-15T17:30:00.100Z",
                "2026-07-15T17:30:02Z",
            ),
            // The second pass of a repeated hour, so the name alone reads early. The older copy is
            // rounded.
            (
                us_eastern(),
                "Game 1 - 01-Nov-2026 01-30-00 AM",
                "2026-11-01T06:30:02Z",
                "2026-11-01T06:30:00.800Z",
            ),
            // The setting is off and the name alone reads late. The older copy is rounded.
            (
                choose_folder_name_zone(Some((true, 300)), us_eastern()),
                "Game 1 - 15-Jul-2026 01-30-00 PM",
                "2026-07-15T17:30:02Z",
                "2026-07-15T17:30:00.800Z",
            ),
            // The second pass of a repeated hour, so the name alone reads early. The newer copy is
            // rounded.
            (
                us_eastern(),
                "Game 1 - 01-Nov-2026 01-30-00 AM",
                "2026-11-01T06:30:00.800Z",
                "2026-11-01T06:30:02Z",
            ),
            // No rule accepts the newer file time, so only the name gives its time.
            (
                us_eastern(),
                "Game 1 - 01-Nov-2026 01-30-00 AM",
                "2026-11-01T05:30:00.800Z",
                "2027-03-05T12:00:00Z",
            ),
            // The newer copy cut its file time to a whole second.
            (
                us_eastern(),
                "Game 1 - 01-Nov-2026 01-30-00 AM",
                "2026-11-01T05:30:00.800Z",
                "2026-11-01T05:30:00Z",
            ),
            // No time is intact. The setting is off and the name alone reads late, so the rounded
            // older time is the end of the second. The newer copy cut its time to a whole second.
            (
                choose_folder_name_zone(Some((true, 300)), us_eastern()),
                "Game 1 - 15-Jul-2026 01-30-00 PM",
                "2026-07-15T17:30:02Z",
                "2026-07-15T17:30:00Z",
            ),
        ] {
            let [older, newer] = [name.to_string(), format!("{name} (2)")];
            let mut backups = [(&older, older_time), (&newer, newer_time)].map(|(name, time)| {
                let time = time.parse::<Timestamp>().unwrap();
                listed_with(
                    Path::new(name),
                    zone.clone(),
                    &us_eastern(),
                    SystemTime::try_from(time).unwrap(),
                )
            });

            sort_newest_first(&mut backups);

            assert_eq!(
                backups.map(|backup| backup.filename),
                [newer, older],
                "{older_time} {newer_time}"
            );
        }
    }

    /// Requirement: a backup of another name in the second of a group sorts against the latest
    /// intact instant of the group, or against its latest instant when none is intact, and each
    /// input order gives the same list.
    /// Not redundant: only here does a backup of another name meet a name and second with exactly
    /// two backups.
    #[test]
    fn test_third_backup_of_a_near_time_keeps_one_order() {
        let older = "Game 1 - 15-Jul-2026 01-30-00 PM";
        let newer = "Game 1 - 15-Jul-2026 01-30-00 PM (2)";
        let third = "Game 1 - 15-Jul-2026 12-30-00 PM";
        // With the setting off, `01-30-00 PM` reads late and `third` matches its file time.
        let setting_off = choose_folder_name_zone(Some((true, 300)), us_eastern());
        for (zone, older_time, newer_time, third_time, listed_order) in [
            // The newer time is rounded to the start of the second.
            (
                us_eastern(),
                "2026-07-15T17:30:00.8001234Z",
                "2026-07-15T17:30:02Z",
                "2026-07-15T17:30:00.5001234Z",
                [newer, older, third],
            ),
            // The older time is rounded to the end of the second, after the third one.
            (
                setting_off.clone(),
                "2026-07-15T17:30:02Z",
                "2026-07-15T17:30:00.8001234Z",
                "2026-07-15T17:30:00.9001234Z",
                [third, newer, older],
            ),
            // No time of the group is intact: the end and the start of the second.
            (
                setting_off,
                "2026-07-15T17:30:02Z",
                "2026-07-15T17:30:00Z",
                "2026-07-15T17:30:00.5001234Z",
                [newer, older, third],
            ),
        ] {
            let backups = [
                (older, older_time),
                (newer, newer_time),
                (third, third_time),
            ]
            .map(|(name, time)| {
                let time = time.parse::<Timestamp>().unwrap();
                listed_with(
                    Path::new(name),
                    zone.clone(),
                    &us_eastern(),
                    SystemTime::try_from(time).unwrap(),
                )
            });

            for input in [
                [0, 1, 2],
                [0, 2, 1],
                [1, 0, 2],
                [1, 2, 0],
                [2, 0, 1],
                [2, 1, 0],
            ] {
                let mut listed = input.map(|index| backups[index].clone());

                sort_newest_first(&mut listed);

                assert_eq!(
                    listed.map(|backup| backup.filename),
                    listed_order,
                    "{older_time} {newer_time} {input:?}"
                );
            }
        }
    }

    /// Requirement: a group with two intact times and a rounded one sorts against a backup of
    /// another name as the latest intact time of the group.
    /// Not redundant: only here does a group have more than one intact time together with a time
    /// that is not intact.
    #[test]
    fn test_group_sorts_at_its_latest_intact_time() {
        let first = "Game 1 - 15-Jul-2026 01-30-00 PM";
        let second = "Game 1 - 15-Jul-2026 01-30-00 PM (2)";
        let third = "Game 1 - 15-Jul-2026 01-30-00 PM (3)";
        let other = "Game 1 - 15-Jul-2026 12-30-00 PM";
        let mut backups = [
            (first, "2026-07-15T17:30:00.2001234Z"),
            (second, "2026-07-15T17:30:00.8001234Z"),
            (third, "2026-07-15T17:30:02Z"),
            (other, "2026-07-15T17:30:00.5001234Z"),
        ]
        .map(|(name, time)| {
            let time = time.parse::<Timestamp>().unwrap();
            listed_with(
                Path::new(name),
                us_eastern(),
                &us_eastern(),
                SystemTime::try_from(time).unwrap(),
            )
        });

        // Both input orders, so neither the first nor the last intact time of the input will do.
        for _ in 0..2 {
            backups.reverse();
            let mut listed = backups.clone();

            sort_newest_first(&mut listed);

            assert_eq!(
                listed.map(|backup| backup.filename),
                [third, second, first, other]
            );
        }
    }

    /// Requirement: a backup alone in its name and second keeps its own instant when its time is
    /// not intact.
    /// Not redundant: only here does the order need such a backup to keep an instant at the end of
    /// its second.
    #[test]
    fn test_rounded_time_of_a_single_name_keeps_its_instant() {
        // The setting is off and the name alone reads late, so the time is the end of the second.
        let newer = "Game 1 - 15-Jul-2026 01-30-00 PM";
        let older = "Game 1 - 15-Jul-2026 12-30-00 PM";
        let mut backups = [
            (older, "2026-07-15T17:30:00.5001234Z"),
            (newer, "2026-07-15T17:30:02Z"),
        ]
        .map(|(name, time)| {
            let time = time.parse::<Timestamp>().unwrap();
            listed_with(
                Path::new(name),
                choose_folder_name_zone(Some((true, 300)), us_eastern()),
                &us_eastern(),
                SystemTime::try_from(time).unwrap(),
            )
        });

        sort_newest_first(&mut backups);

        assert_eq!(backups.map(|backup| backup.filename), [newer, older]);
    }

    /// Requirement: folder names that differ, here by a no-break space, do not form a group,
    /// though they state the same local time.
    /// Not redundant: the other tests of one second use names with ordinary spaces.
    #[test]
    fn test_names_with_another_space_do_not_form_a_group() {
        // A renamed folder, with a file time that no rule accepts.
        let older = "Game 1 - 01-Nov-2026 01-30-00\u{a0}AM";
        let newer = "Game 1 - 01-Nov-2026 01-30-00 AM";
        let mut backups = [
            (older, "2027-03-05T12:00:00Z"),
            (newer, "2026-11-01T05:30:00.800Z"),
        ]
        .map(|(name, time)| {
            let time = time.parse::<Timestamp>().unwrap();
            listed_with(
                Path::new(name),
                us_eastern(),
                &us_eastern(),
                SystemTime::try_from(time).unwrap(),
            )
        });

        sort_newest_first(&mut backups);

        assert_eq!(backups.map(|backup| backup.filename), [newer, older]);
    }

    /// Requirement: a rounded file time in the second pass of a repeated hour does not change the
    /// order of the same name in the first pass.
    /// Not redundant: only here do two seconds of one name have backups, so the second must be part
    /// of what decides which backups form one group.
    #[test]
    fn test_passes_of_a_repeated_hour_do_not_share_a_second() {
        // The name without a suffix was reused in the first pass, so it is newer than ` (2)`.
        let reused = "Game 1 - 01-Nov-2026 01-30-00 AM";
        let second = "Game 1 - 01-Nov-2026 01-30-00 AM (2)";
        let third = "Game 1 - 01-Nov-2026 01-30-00 AM (3)";
        let mut backups = [
            (second, "2026-11-01T05:30:00.200Z"),
            (reused, "2026-11-01T05:30:00.800Z"),
            (third, "2026-11-01T06:30:02Z"),
        ]
        .map(|(name, time)| {
            let time = time.parse::<Timestamp>().unwrap();
            listed_with(
                Path::new(name),
                us_eastern(),
                &us_eastern(),
                SystemTime::try_from(time).unwrap(),
            )
        });

        sort_newest_first(&mut backups);

        assert_eq!(
            backups.map(|backup| backup.filename),
            [third, reused, second]
        );
    }

    /// Lists a folder as the listing does, in `zone`, with a file time that does not match its name.
    fn listed(path: &Path, zone: TimeZone) -> BackupInfo {
        // Whole seconds, so it is not taken for a file time written under another offset.
        let unmatched = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        listed_with(path, zone.clone(), &zone, unmatched)
    }

    /// Lists a folder as the listing does, in `zone` on a machine with the zone `system`, with the
    /// given file time.
    fn listed_with(
        path: &Path,
        zone: TimeZone,
        system: &TimeZone,
        modified: SystemTime,
    ) -> BackupInfo {
        let name = path.file_name().unwrap().to_str().unwrap();
        let info = parse_backup_folder_name_in(name, zone).unwrap();
        let (base, _) = split_backup_suffix(name).unwrap();
        let instant = resolve_backup_instant(
            info.game_number,
            base,
            info.timestamp,
            Some(modified),
            system,
        );
        BackupInfo {
            path: path.to_string_lossy().to_string(),
            filename: name.to_string(),
            original_filename: String::new(),
            modified: format_modified(&instant),
            game_number: info.game_number,
            locked: false,
            hash: String::new(),
            note: None,
        }
    }

    /// Returns the names, newest first, of folders listed in `zone`.
    fn newest_first(names: &[&str], zone: TimeZone) -> Vec<String> {
        let mut backups: Vec<_> = names
            .iter()
            .map(|name| listed(Path::new(name), zone.clone()))
            .collect();
        sort_newest_first(&mut backups);
        backups.into_iter().map(|backup| backup.filename).collect()
    }

    /// Requirement: a skipped local time does not sort after a later local time.
    /// Not redundant: the other order tests use local times that exist.
    #[test]
    fn test_skipped_local_time_sorts_before_later_name() {
        let older = "Game 1 - 08-Mar-2026 02-55-00 AM";
        let newer = "Game 1 - 08-Mar-2026 03-05-00 AM";
        assert_eq!(newest_first(&[older, newer], us_eastern()), [newer, older]);
    }

    /// Requirement: names in one gap share one instant and are ordered by local time.
    /// Not redundant: the suffix of the older name is higher, so the suffix order is wrong here.
    #[test]
    fn test_names_in_one_gap_sort_by_local_time() {
        let older = "Game 1 - 08-Mar-2026 02-10-00 AM (2)";
        let newer = "Game 1 - 08-Mar-2026 02-50-00 AM";
        assert_eq!(newest_first(&[older, newer], us_eastern()), [newer, older]);
    }

    /// Requirement: equal instants are ordered by the local date and time as values.
    /// Not redundant: `12-30-00 AM` sorts after `01-00-00 AM` as text.
    #[test]
    fn test_equal_instants_sort_by_local_time_value() {
        // Daylight saving time starts at midnight here, so 00:00 to 01:00 is skipped.
        let zone = TimeZone::posix("EST5EDT,M3.2.0/0,M11.1.0/0").unwrap();
        let older = "Game 1 - 08-Mar-2026 12-30-00 AM";
        let newer = "Game 1 - 08-Mar-2026 01-00-00 AM";
        assert_eq!(newest_first(&[older, newer], zone), [newer, older]);
    }

    /// Requirement: the backup limit keeps the newer of a skipped and a later local time.
    /// Not redundant: covers the deletion that depends on the order.
    #[test]
    fn test_backup_limit_keeps_name_after_skipped_time() {
        let dir = tempdir().unwrap();
        let folders = ["02-55-00 AM", "03-05-00 AM"]
            .map(|time| dir.path().join(format!("Game 1 - 08-Mar-2026 {time}")));
        for folder in &folders {
            std::fs::create_dir(folder).unwrap();
        }
        let mut backups = [
            listed(&folders[0], us_eastern()),
            listed(&folders[1], us_eastern()),
        ];
        sort_newest_first(&mut backups);

        // A limit of 2 keeps one old backup, to make room for the next one.
        enforce_backup_limit(0, 2, &backups, &mut BackupIndex::default());

        assert!(!folders[0].exists(), "the older folder is deleted");
        assert!(folders[1].exists(), "the newer folder survives");
    }

    /// Requirement: the parser accepts the suffix that the app writes.
    /// Not redundant: the round-trip test covers only unsuffixed names.
    #[test]
    fn test_parse_backup_folder_name_accepts_suffix() {
        let plain = parse_backup_folder_name("Game 2 - 01-Jan-2024 10-00-00 AM").unwrap();
        for suffix in [" (2)", " (10)"] {
            let parsed =
                parse_backup_folder_name(&format!("Game 2 - 01-Jan-2024 10-00-00 AM{suffix}"))
                    .unwrap_or_else(|| panic!("suffix {suffix:?} must parse"));
            assert_eq!(parsed.game_number, plain.game_number);
            assert_eq!(parsed.timestamp, plain.timestamp);
        }
    }

    /// Requirement: existing names still parse and no other suffix form is accepted.
    /// Not redundant: guards the limits of the optional suffix.
    #[test]
    fn test_parse_backup_folder_name_rejects_malformed_suffix() {
        assert!(parse_backup_folder_name("Game 1 - 25-Jan-2024 09-05-07 PM").is_some());
        for suffix in [
            " (0)",
            " (1)",
            " (02)",
            " (+2)",
            " (-2)",
            " ( 2)",
            " (2) ",
            " (2)(3)",
            " (2) (3)",
            " ()",
            " (a)",
            "(2)",
            " 2",
            " (99999999999)",
        ] {
            let name = format!("Game 1 - 01-Jan-2024 10-00-00 AM{suffix}");
            assert_eq!(parse_backup_folder_name(&name), None, "{name:?}");
        }
    }
}
