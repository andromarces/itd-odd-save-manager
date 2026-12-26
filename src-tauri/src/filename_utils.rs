use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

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
    if !filename.starts_with("gamesave_") {
        return None;
    }

    // Expected format: gamesave_{N}.sav or gamesave_{N}.sav.bak

    let rest = &filename["gamesave_".len()..];

    // Find the first dot, which should end the number part
    let dot_index = rest.find('.')?;

    let number_str = &rest[..dot_index];
    let game_number = number_str.parse::<u32>().ok()?;

    let suffix = &rest[dot_index..];

    if suffix == ".sav" {
        Some(SaveFileInfo {
            game_number,
            is_bak: false,
        })
    } else if suffix == ".sav.bak" {
        Some(SaveFileInfo {
            game_number,
            is_bak: true,
        })
    } else {
        None
    }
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

/// Normalizes a path to a directory.
///
/// Logic:
/// 1. If path points to an existing file, return its parent.
/// 2. If path does not exist but has an extension (looks like a file), return its parent.
/// 3. Otherwise, return the path as is (assuming it is a directory).
///
/// # Arguments
///
/// * `path` - The path to normalize.
///
/// # Returns
///
/// * `Result<PathBuf, String>` - The normalized directory path.
pub fn normalize_to_directory(path: &Path) -> Result<PathBuf, String> {
    if path.is_file() || (!path.exists() && path.extension().is_some()) {
        path.parent()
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
pub fn format_backup_folder_name<Tz: TimeZone>(game_number: u32, timestamp: DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let display_number = game_number + 1;
    let timestamp_str = timestamp.format(BACKUP_TIMESTAMP_FORMAT).to_string();
    format!(
        "{}{}{}{}",
        BACKUP_FOLDER_PREFIX, display_number, BACKUP_FOLDER_SEPARATOR, timestamp_str
    )
}

/// Resolves the instant of a backup.
///
/// Returns `modified` (the modified time of the copied main save), with its fraction of a second,
/// when it formats to `base_name`, the folder name without its suffix. The name has a resolution of
/// one second, and so has the comparison. Otherwise returns `named`, the instant read from the name,
/// because an archive or sync tool can change a file time. Only the file time tells the two passes
/// of the hour that repeats when daylight saving time ends apart.
pub(crate) fn resolve_backup_instant<Tz: TimeZone>(
    game_number: u32,
    base_name: &str,
    named: DateTime<Tz>,
    modified: Option<SystemTime>,
) -> DateTime<Tz>
where
    Tz::Offset: std::fmt::Display,
{
    modified
        .map(|time| DateTime::<Utc>::from(time).with_timezone(&named.timezone()))
        .filter(|time| format_backup_folder_name(game_number, time.clone()) == base_name)
        .unwrap_or(named)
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
    pub timestamp: DateTime<Local>,
}

/// Parses a backup folder name to extract game number and timestamp.
///
/// Accepts the optional suffix of `split_backup_suffix`. If parsing fails, returns None. The
/// timestamp of a repeated local hour is its first pass; see `resolve_backup_instant`.
pub fn parse_backup_folder_name(folder_name: &str) -> Option<BackupFolderInfo> {
    let (base_name, _) = split_backup_suffix(folder_name)?;
    let (prefix, date_part) = base_name.split_once(BACKUP_FOLDER_SEPARATOR)?;

    let stripped_prefix = prefix.strip_prefix(BACKUP_FOLDER_PREFIX)?;
    let display_number = stripped_prefix.parse::<u32>().ok()?;
    // Internal game number is 0-based
    let game_number = display_number.saturating_sub(1);

    if let Ok(naive_dt) = NaiveDateTime::parse_from_str(date_part, BACKUP_TIMESTAMP_FORMAT) {
        match Local.from_local_datetime(&naive_dt) {
            chrono::LocalResult::Single(dt) => Some(BackupFolderInfo {
                game_number,
                timestamp: dt,
            }),
            chrono::LocalResult::Ambiguous(dt1, _) => Some(BackupFolderInfo {
                game_number,
                timestamp: dt1,
            }),
            chrono::LocalResult::None => None,
        }
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::listing::sort_newest_first;
    use crate::backup::BackupInfo;
    use chrono::LocalResult;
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
    }

    #[test]
    fn test_backup_folder_formatting_and_parsing() {
        // Use a fixed time for testing
        let dt = Local.timestamp_opt(1706173200, 0).unwrap(); // Jan 25 2024 12:00:00 PM roughly
        let game_number = 1; // Game 2

        let folder_name = format_backup_folder_name(game_number, dt);
        // Check format roughly (depends on locale, but chrono format is explicit)
        // "%d-%b-%Y %I-%M-%S %p"
        assert!(folder_name.starts_with("Game 2 - "));

        let parsed = parse_backup_folder_name(&folder_name).expect("Failed to parse");
        assert_eq!(parsed.game_number, game_number);
        // Allow for some second precision loss if any, but string format is second precise
        assert_eq!(parsed.timestamp.timestamp(), dt.timestamp());
    }

    /// US Eastern around the end of daylight saving time in 2026: 01:00 to 02:00 happens twice.
    #[derive(Clone, Copy)]
    struct FallBackZone;

    fn at(hour: u32) -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 11, 1)
            .unwrap()
            .and_hms_opt(hour, 0, 0)
            .unwrap()
    }

    fn hours_west(hours: i32) -> chrono::FixedOffset {
        chrono::FixedOffset::west_opt(hours * 3600).unwrap()
    }

    impl TimeZone for FallBackZone {
        type Offset = chrono::FixedOffset;

        fn from_offset(_: &Self::Offset) -> Self {
            Self
        }

        fn offset_from_local_date(&self, _: &chrono::NaiveDate) -> LocalResult<Self::Offset> {
            unimplemented!("dates are not used")
        }

        fn offset_from_local_datetime(
            &self,
            local: &chrono::NaiveDateTime,
        ) -> LocalResult<Self::Offset> {
            if *local < at(1) {
                LocalResult::Single(hours_west(4))
            } else if *local < at(2) {
                LocalResult::Ambiguous(hours_west(4), hours_west(5))
            } else {
                LocalResult::Single(hours_west(5))
            }
        }

        fn offset_from_utc_date(&self, _: &chrono::NaiveDate) -> Self::Offset {
            unimplemented!("dates are not used")
        }

        fn offset_from_utc_datetime(&self, utc: &chrono::NaiveDateTime) -> Self::Offset {
            hours_west(if *utc < at(6) { 4 } else { 5 })
        }
    }

    /// Resolves a `Game 1` folder in the test zone, from its local time and a file time.
    fn resolve(local_time: &str, modified: Option<&str>) -> String {
        let base = format!("Game 1 - 01-Nov-2026 {local_time}");
        let naive = NaiveDateTime::parse_from_str(&base[9..], BACKUP_TIMESTAMP_FORMAT).unwrap();
        let named = FallBackZone.from_local_datetime(&naive).earliest().unwrap();
        let modified = modified.map(|m| SystemTime::from(DateTime::parse_from_rfc3339(m).unwrap()));
        resolve_backup_instant(0, &base, named, modified).to_rfc3339()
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

    /// Requirement: a file time that does not match the folder name is not trusted.
    /// Not redundant: covers the fallback that an archive or sync tool needs.
    #[test]
    fn test_unmatched_modified_time_falls_back_to_name() {
        assert_eq!(
            resolve("01-30-00 AM", Some("2027-03-05T12:00:00Z")),
            "2026-11-01T01:30:00-04:00"
        );
        assert_eq!(resolve("01-30-00 AM", None), "2026-11-01T01:30:00-04:00");
    }

    /// Requirement: backups across the end of daylight saving time are listed newest first.
    /// Not redundant: the local text of these two instants sorts the wrong way.
    #[test]
    fn test_backups_across_dst_end_sort_by_instant() {
        let backup = |local_time: &str, modified: &str| BackupInfo {
            path: String::new(),
            filename: format!("Game 1 - 01-Nov-2026 {local_time}"),
            original_filename: String::new(),
            original_path: String::new(),
            size: 0,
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
