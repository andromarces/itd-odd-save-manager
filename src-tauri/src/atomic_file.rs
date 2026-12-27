// ITD ODD Save Manager by andromarces

use crate::startup_log::startup_log;
use serde::de::DeserializeOwned;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Counter that makes temporary file names unique within the process.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Returns a sibling path of `path` with `suffix` appended to the file name.
fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Returns a process-unique sibling temporary path for `path`.
fn unique_temp_path(path: &Path) -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    sibling_with_suffix(path, &format!(".{}.{}.tmp", std::process::id(), n))
}

/// Creates a new sibling temporary file. `create_new` guarantees that this call owns the file.
pub(crate) fn create_temp(path: &Path) -> io::Result<(File, PathBuf)> {
    loop {
        let tmp_path = unique_temp_path(path);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(file) => return Ok((file, tmp_path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

fn timestamp() -> String {
    jiff::Timestamp::now()
        .strftime("%Y%m%dT%H%M%S%3f")
        .to_string()
}

/// Copies `bytes` to a new sibling `<name>.corrupt-<stamp>[-n]`.
/// `create_new` with a retry on the next suffix guarantees that an existing file is never replaced.
fn preserve_copy(path: &Path, bytes: &[u8], stamp: &str) -> io::Result<PathBuf> {
    let mut n = 0u32;
    loop {
        let suffix = if n == 0 {
            format!(".corrupt-{stamp}")
        } else {
            format!(".corrupt-{stamp}-{n}")
        };
        let target = sibling_with_suffix(path, &suffix);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut dest) => {
                let written = dest.write_all(bytes).and_then(|()| dest.sync_all());
                if written.is_err() {
                    let _ = fs::remove_file(&target);
                }
                return written.map(|()| target);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Writes `contents` to `path` so that readers see either the old or the new file, never a partial one.
/// A file that already holds `contents` is not written again.
///
/// If `path` already holds a file that does not parse as `T`, the bytes are first copied to
/// `<name>.corrupt-<timestamp>[-n]`. If that copy fails, or the file cannot be read, the save
/// returns an error and leaves `path` untouched.
///
/// Data then goes to a unique sibling `<name>.<pid>.<n>.tmp` file (same directory, so the rename
/// stays on one filesystem), is flushed to disk, then renamed over `path`. Only the temporary file
/// that this call created is removed on failure. The parent directory is not fsynced.
// known-limit: the target can change between the validity read and the rename
pub(crate) fn write_atomic<T: DeserializeOwned>(path: &Path, contents: &[u8]) -> io::Result<()> {
    write_atomic_with_stamp::<T>(path, contents, &timestamp())
}

fn write_atomic_with_stamp<T: DeserializeOwned>(
    path: &Path,
    contents: &[u8],
    stamp: &str,
) -> io::Result<()> {
    match fs::read(path) {
        Ok(existing) if existing == contents => return Ok(()),
        Ok(existing) => {
            if serde_json::from_slice::<T>(&existing).is_err() {
                let preserved = preserve_copy(path, &existing, stamp).inspect_err(|e| {
                    startup_log!(Error, "Failed to preserve damaged file {:?}: {}", path, e)
                })?;
                startup_log!(
                    Error,
                    "Damaged file {:?} preserved at {:?}",
                    path,
                    preserved
                );
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            startup_log!(Error, "Failed to read {:?} before overwrite: {}", path, e);
            return Err(e);
        }
    }

    replace_file(path, contents)
}

/// A temporary file written and flushed, ready to replace a target file.
pub(crate) struct PreparedReplace {
    tmp_path: PathBuf,
}

impl PreparedReplace {
    /// Renames the temporary file over `target`.
    pub(crate) fn commit(self, target: &Path) -> io::Result<()> {
        let result = fs::rename(&self.tmp_path, target);
        if result.is_err() {
            let _ = fs::remove_file(&self.tmp_path);
        }
        // Drop also tries to remove; harmless after rename or after the removal above.
        std::mem::forget(self);
        result
    }
}

impl Drop for PreparedReplace {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.tmp_path);
    }
}

/// Writes `contents` to a temporary sibling of `path` and flushes it.
pub(crate) fn prepare_replace(path: &Path, contents: &[u8]) -> io::Result<PreparedReplace> {
    let (mut file, tmp_path) = create_temp(path)?;
    let result = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(PreparedReplace { tmp_path })
}

/// Replaces `path` through a flushed sibling temporary file and a rename, with no check of the old
/// content. A failure leaves `path` untouched.
pub(crate) fn replace_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    prepare_replace(path, contents)?.commit(path)
}

/// Injects read failures for one path on the current thread, into `load_json` and the listing of
/// `.backups`, which includes the metadata read of each main save.
#[cfg(test)]
pub(crate) mod failing_reads {
    use std::cell::RefCell;
    use std::io;
    use std::path::{Path, PathBuf};

    struct Failure {
        path: PathBuf,
        /// Reads that still pass.
        pass: usize,
        /// Reads that then fail.
        fail: usize,
        /// Whether each read after those finds no file.
        then_missing: bool,
    }

    thread_local! {
        static SEAM: RefCell<Option<Failure>> = const { RefCell::new(None) };
    }

    /// Removes the failure on drop, so a panic cannot leak it to a later test.
    #[must_use]
    pub(crate) struct Guard;

    impl Drop for Guard {
        fn drop(&mut self) {
            SEAM.with(|seam| seam.borrow_mut().take());
        }
    }

    /// After `pass` reads of `path`, the next `fail` reads of it fail with an injected error.
    pub(crate) fn inject(path: &Path, pass: usize, fail: usize) -> Guard {
        set(path, pass, fail, false)
    }

    /// The next read of `path` fails with an injected error, and each later read finds no file.
    pub(crate) fn inject_then_missing(path: &Path) -> Guard {
        set(path, 0, 1, true)
    }

    fn set(path: &Path, pass: usize, fail: usize, then_missing: bool) -> Guard {
        let failure = Failure {
            path: path.to_path_buf(),
            pass,
            fail,
            then_missing,
        };
        SEAM.with(|seam| *seam.borrow_mut() = Some(failure));
        Guard
    }

    /// Also matches the canonical form of a path, which a restore uses.
    fn same_file(a: &Path, b: &Path) -> bool {
        a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
    }

    pub(crate) fn check(path: &Path) -> io::Result<()> {
        SEAM.with(|seam| match seam.borrow_mut().as_mut() {
            Some(failure) if same_file(&failure.path, path) => {
                if failure.pass > 0 {
                    failure.pass -= 1;
                } else if failure.fail > 0 {
                    failure.fail -= 1;
                    return Err(io::Error::other("injected read failure"));
                } else if failure.then_missing {
                    return Err(io::ErrorKind::NotFound.into());
                }
                Ok(())
            }
            _ => Ok(()),
        })
    }
}

fn read_json_file(path: &Path) -> io::Result<Vec<u8>> {
    #[cfg(test)]
    failing_reads::check(path)?;
    fs::read(path)
}

/// The result of `load_json` for a file that could be read or is not there.
pub(crate) enum Loaded<T> {
    Value(T),
    Missing,
    /// The file does not parse as `T`.
    Damaged,
}

impl<T: Default> Loaded<T> {
    /// Gives the default value for a missing or damaged file.
    pub(crate) fn unwrap_or_default(self) -> T {
        match self {
            Self::Value(value) => value,
            Self::Missing | Self::Damaged => T::default(),
        }
    }
}

/// Loads and parses a JSON file. Returns `Err` if it cannot be read, which is each read error other
/// than not found.
///
/// A file is damaged when it does not parse as `T`, for example a truncated file or a file that is
/// not valid UTF-8 where the data is read. It is logged at error level and left in place. The next
/// `write_atomic` preserves it before replacing it. A file that cannot be read is not logged here:
/// the caller logs it, and must not save a value in its place.
pub(crate) fn load_json<T: DeserializeOwned>(path: &Path, label: &str) -> io::Result<Loaded<T>> {
    let bytes = match read_json_file(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            startup_log!(Info, "{} file not found at {:?}", label, path);
            return Ok(Loaded::Missing);
        }
        Err(e) => return Err(e),
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Ok(Loaded::Value(value)),
        Err(e) => {
            // A data error quotes the unexpected value, which can be note text.
            let detail = if e.is_data() {
                format!("unexpected data at line {} column {}", e.line(), e.column())
            } else {
                e.to_string()
            };
            startup_log!(
                Error,
                "Failed to parse {} file {:?}: {}",
                label,
                path,
                detail
            );
            Ok(Loaded::Damaged)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use tempfile::tempdir;

    fn dir_entries(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect()
    }

    /// Returns every entry in `dir` other than `path`.
    fn others(dir: &Path, path: &Path) -> Vec<PathBuf> {
        dir_entries(dir).into_iter().filter(|p| p != path).collect()
    }

    /// Verifies a write creates the file, replaces valid content, and leaves no sibling.
    #[test]
    fn test_write_atomic_round_trip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("data.json");
        write_atomic::<Value>(&path, br#"{"a":1}"#).unwrap();
        write_atomic::<Value>(&path, br#"{"a":2}"#).unwrap();
        assert_eq!(
            load_json::<Value>(&path, "test")
                .unwrap()
                .unwrap_or_default()["a"],
            2
        );
        assert_eq!(dir_entries(dir.path()), vec![path]);
    }

    /// Verifies a missing file loads as None without creating anything.
    #[test]
    fn test_load_json_missing() {
        let dir = tempdir().unwrap();
        let loaded = load_json::<Value>(&dir.path().join("data.json"), "test");
        assert!(matches!(loaded, Ok(Loaded::Missing)));
        assert!(dir_entries(dir.path()).is_empty());
    }

    /// Verifies a failed write leaves the target intact and creates no temporary file.
    #[test]
    fn test_write_atomic_failure_preserves_target() {
        let dir = tempdir().unwrap();
        // A directory at the target path cannot be read or replaced.
        let path = dir.path().join("data.json");
        fs::create_dir(&path).unwrap();
        assert!(write_atomic::<Value>(&path, b"{}").is_err());
        assert!(path.is_dir());
        assert_eq!(dir_entries(dir.path()), vec![path]);
    }

    /// Verifies a rename that fails after the temporary file exists removes it and keeps the target.
    /// Windows refuses to rename over a read-only file, so this runs in the `rust-tests (windows-2025)` CI job.
    #[cfg(windows)]
    #[test]
    fn test_write_atomic_late_failure_removes_temp_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("data.json");
        fs::write(&path, br#"{"a":1}"#).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&path, perms.clone()).unwrap();

        let result = write_atomic::<Value>(&path, br#"{"a":2}"#);

        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "test cleanup restores write access before assertions; Windows-only path"
        )]
        perms.set_readonly(false);
        fs::set_permissions(&path, perms).unwrap();
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), br#"{"a":1}"#);
        assert_eq!(dir_entries(dir.path()), vec![path]);
    }

    /// Verifies temporary names never collide.
    #[test]
    fn test_temp_names_are_unique() {
        let path = Path::new("data.json");
        assert_ne!(unique_temp_path(path), unique_temp_path(path));

        let dir = tempdir().unwrap();
        let target = dir.path().join("data.json");
        let (_file, first) = create_temp(&target).unwrap();
        let (_file2, second) = create_temp(&target).unwrap();
        assert_ne!(first, second);
    }

    /// Verifies loading a corrupt file returns None and leaves the file untouched.
    #[test]
    fn test_load_json_corrupt_is_left_in_place() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("data.json");
        fs::write(&path, b"{trunc").unwrap();
        assert!(matches!(
            load_json::<Value>(&path, "test"),
            Ok(Loaded::Damaged)
        ));
        assert_eq!(fs::read(&path).unwrap(), b"{trunc");
        assert_eq!(dir_entries(dir.path()), vec![path]);
    }

    /// Verifies a normal save after a corrupt load succeeds and leaves one preserved copy.
    #[test]
    fn test_save_after_corrupt_load_preserves_copy() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("data.json");
        fs::write(&path, b"{trunc").unwrap();
        assert!(matches!(
            load_json::<Value>(&path, "test"),
            Ok(Loaded::Damaged)
        ));

        write_atomic::<Value>(&path, b"{}").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{}");
        let preserved = others(dir.path(), &path);
        assert_eq!(preserved.len(), 1);
        assert_eq!(fs::read(&preserved[0]).unwrap(), b"{trunc");
    }

    /// Verifies invalid UTF-8 is preserved byte for byte before the save replaces it.
    #[test]
    fn test_invalid_utf8_is_preserved() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("data.json");
        fs::write(&path, [0xff, 0xfe, 0xfd]).unwrap();
        assert!(matches!(
            load_json::<Value>(&path, "test"),
            Ok(Loaded::Damaged)
        ));

        write_atomic::<Value>(&path, b"{}").unwrap();
        let preserved = others(dir.path(), &path);
        assert_eq!(preserved.len(), 1);
        assert_eq!(fs::read(&preserved[0]).unwrap(), [0xff, 0xfe, 0xfd]);
    }

    /// Verifies a destination collision keeps both copies.
    #[test]
    fn test_preserve_collision_keeps_both_copies() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("data.json");
        let first = preserve_copy(&path, b"first", "stamp").unwrap();
        let second = preserve_copy(&path, b"second", "stamp").unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), b"first");
        assert_eq!(fs::read(&second).unwrap(), b"second");
    }

    /// Verifies a failed preservation returns an error and leaves the original bytes.
    #[test]
    fn test_failed_preservation_leaves_original() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("data.json");
        fs::write(&path, b"{trunc").unwrap();
        // A stamp with a path separator points into a missing directory, so the copy fails.
        let result = write_atomic_with_stamp::<Value>(&path, b"{}", "no/such/dir");
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{trunc");
        assert_eq!(dir_entries(dir.path()), vec![path]);
    }

    /// Requirement: the error entry for a wrongly typed file holds no file content, such as note text.
    /// Not redundant: the other damaged-file tests use syntax errors and do not observe the log.
    #[test]
    fn test_load_json_data_error_does_not_log_file_content() {
        use std::collections::HashMap;

        let dir = tempdir().unwrap();
        let path = dir.path().join("data.json");
        fs::write(&path, br#"{"notes":"private note"}"#).unwrap();

        let (loaded, entries) = crate::test_log::capture(|| {
            load_json::<HashMap<String, HashMap<String, String>>>(&path, "test")
        });

        assert!(matches!(loaded, Ok(Loaded::Damaged)));
        assert!(
            matches!(&entries[..], [(log::Level::Error, m)] if !m.contains("private note")),
            "unexpected entries: {entries:#?}"
        );
    }
}
