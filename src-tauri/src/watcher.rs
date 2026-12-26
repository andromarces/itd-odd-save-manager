// ITD ODD Save Manager by andromarces

use crate::backup::common::BACKUP_DIR_NAME;
use crate::backup::{
    ListingError, ensure_backup_root, load_index, lock_store, perform_backup_for_game_internal,
    remove_stale_staging_dirs, save_index,
};
use crate::filename_utils;
use log::{error, info, warn};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

// Default debounce duration to coalesce rapid writes
const DEBOUNCE_DURATION: Duration = Duration::from_secs(2);

type BackupCallback = Arc<dyn Fn() + Send + Sync + 'static>;

/// Watches for file system changes in the save directory.
pub struct FileWatcher {
    /// The running watcher and its debounce thread. The only application lock that the thread
    /// takes is the backup store lock (`lock_store`), which no holder keeps across a join, so a
    /// join cannot deadlock. Lock order: `path_changes`, then the config mutex or `active`, and
    /// the store lock last.
    active: Mutex<Option<(RecommendedWatcher, thread::JoinHandle<()>)>>,
    path_changes: Mutex<()>,
    limit: Arc<AtomicUsize>,
    on_backup: OnceLock<BackupCallback>,
}

impl FileWatcher {
    /// Creates a new, inactive FileWatcher instance with the given backup limit.
    pub fn new(limit: usize) -> Self {
        Self {
            active: Mutex::new(None),
            path_changes: Mutex::new(()),
            limit: Arc::new(AtomicUsize::new(limit)),
            on_backup: OnceLock::new(),
        }
    }

    /// Sets the callback invoked after a batch creates one or more backups. Only the first call
    /// has an effect, and only watchers started after it use the callback.
    pub fn set_on_backup(&self, on_backup: impl Fn() + Send + Sync + 'static) {
        if self.on_backup.set(Arc::new(on_backup)).is_err() {
            warn!("Backup callback is already set");
        }
    }

    /// Sets the backup limit that each later batch reads, the running watcher included.
    pub fn set_limit(&self, limit: usize) {
        self.limit.store(limit, Ordering::SeqCst);
    }

    /// Returns the limit that the next batch reads.
    #[cfg(test)]
    pub(crate) fn limit(&self) -> usize {
        self.limit.load(Ordering::SeqCst)
    }

    /// Serializes "read the save path, then start" sequences, so a start cannot use a path that
    /// another caller replaced. Lock order: take this before the config mutex, never after it.
    pub fn lock_path_changes(&self) -> MutexGuard<'_, ()> {
        self.path_changes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts watching the specified path, after stopping any current watcher. A file path
    /// watches its folder. A missing or unreadable path is an error.
    pub fn start(&self, path: PathBuf) -> Result<(), String> {
        self.stop();

        let (tx, rx) = channel();

        let mut watcher = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        })
        .map_err(|e| e.to_string())?;

        // Resolved after `stop`, so a path that vanished during the join is an error.
        let watch_target = resolve_watch_target(&path)?;

        if let Err(e) = watcher.watch(&watch_target, RecursiveMode::NonRecursive) {
            return Err(format!("Failed to watch path: {}", e));
        }

        let limit = self.limit.clone();
        let on_backup = self.on_backup.get().cloned();
        let handle = thread::spawn(move || {
            debounce_loop(rx, watch_target, limit, on_backup);
        });

        *self.lock_active() = Some((watcher, handle));

        info!(
            "Started watching: {:?} (limit: {})",
            path,
            self.limit.load(Ordering::SeqCst)
        );
        Ok(())
    }

    /// Stops the current watcher, if active, and waits for the debounce thread to exit.
    ///
    /// Dropping the watcher disconnects the event channel, which ends the debounce loop. The
    /// join waits for a batch that runs, or that starts before the channel closes.
    pub fn stop(&self) {
        let active = self.lock_active().take();
        if let Some((watcher, handle)) = active {
            // The drop must come first: the thread exits only when the channel disconnects.
            drop(watcher);
            info!("Stopped watching");
            if let Err(e) = handle.join() {
                error!("Debounce thread panicked during shutdown: {:?}", e);
            }
        }
    }

    fn lock_active(&self) -> MutexGuard<'_, Option<(RecommendedWatcher, thread::JoinHandle<()>)>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Returns the folder to watch for `path`, from one read of its metadata. A missing path is an
/// error and never resolves to its parent.
pub(crate) fn resolve_watch_target(path: &Path) -> Result<PathBuf, String> {
    let metadata = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("Save path does not exist: {}", path.display()),
        _ => format!("Cannot read save path {}: {}", path.display(), e),
    })?;
    if metadata.is_dir() {
        return Ok(path.to_path_buf());
    }
    path.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("Save path has no parent folder: {}", path.display()))
}

/// Executes backups for a set of games with a shared index load and save.
///
/// Returns `true` if at least one backup was successfully created. Holds the backup store lock
/// until the index is saved. An empty set only removes leftover staging folders, and creates
/// nothing.
///
/// Empties `game_numbers`, except for the games that the batch could not check: all of them when
/// the index or `.backups` cannot be created or read. The caller's next batch covers those games.
fn perform_batch_backups(save_dir: &Path, game_numbers: &mut HashSet<u32>, limit: usize) -> bool {
    let _store_lock = lock_store();
    if game_numbers.is_empty() {
        let backup_root = save_dir.join(BACKUP_DIR_NAME);
        if backup_root.is_dir() {
            remove_stale_staging_dirs(&backup_root);
        }
        return false;
    }

    let mut backups_created = false;
    let mut unchecked = HashSet::new();
    if let Ok(backup_root) = ensure_backup_root(save_dir).inspect_err(|e| {
        error!(
            "Failed to create the backup folder in {:?}: {}",
            save_dir, e
        )
    }) {
        let mut index = match load_index(&backup_root) {
            Ok(index) => index,
            Err(e) => {
                error!("No backup is made until the next change: {}", e);
                return false;
            }
        };
        remove_stale_staging_dirs(&backup_root);
        let loaded = index.clone();

        // One enumeration for the whole batch. Each game only reads and prunes its own
        // backups, so the shared list stays valid across iterations.
        let shared = crate::backup::get_backups_for_games(save_dir, true, game_numbers);
        // An unreadable `.backups` must not count as an empty one: the batch would then make a
        // duplicate and skip the limit.
        if let Err(ListingError::Root(e)) = &shared {
            error!("No backup is made until the next change: {}", e);
            return false;
        }
        if let Err(ListingError::Folder(e)) = &shared {
            warn!(
                "Shared backup listing failed ({}); listing each game separately.",
                e
            );
        }

        for &game_number in game_numbers.iter() {
            // A listing error must only affect the game that owns the failing folder, so on
            // failure each game lists on its own, as before the shared listing.
            let own_listing;
            let backups = match &shared {
                Ok(all) => all,
                Err(_) => {
                    own_listing = match crate::backup::get_backups_for_games(
                        save_dir,
                        true,
                        &HashSet::from([game_number]),
                    ) {
                        Ok(backups) => backups,
                        Err(ListingError::Folder(e)) => {
                            warn!("Backup listing failed for game {}: {}", game_number, e);
                            Vec::new()
                        }
                        Err(ListingError::Root(e)) => {
                            error!(
                                "No backup for game {} until the next change: {}",
                                game_number, e
                            );
                            unchecked.insert(game_number);
                            continue;
                        }
                    };
                    &own_listing
                }
            };
            match perform_backup_for_game_internal(
                save_dir,
                &backup_root,
                game_number,
                &mut index,
                limit,
                backups,
            ) {
                Ok(Some(_)) => backups_created = true,
                Ok(None) => {}
                Err(e) => error!("Backup failed for game {}: {}", game_number, e),
            }
        }
        if index != loaded
            && let Err(e) = save_index(&backup_root, &index)
        {
            error!("Failed to persist backup index: {}", e);
        }
        game_numbers.retain(|game| unchecked.contains(game));
    }
    backups_created
}

/// Performs an immediate scan of the directory and backs up any existing save files.
///
/// Returns `true` if at least one backup was successfully created during the scan.
pub(crate) fn scan_and_backup_existing(save_dir: &Path, limit: usize) -> bool {
    scan_into(save_dir, limit, &mut HashSet::new())
}

/// Like `scan_and_backup_existing`, but leaves the games in `pending_games` when the index or
/// `.backups` cannot be created or read.
fn scan_into(save_dir: &Path, limit: usize, pending_games: &mut HashSet<u32>) -> bool {
    if let Ok(entries) = std::fs::read_dir(save_dir)
        .inspect_err(|e| error!("Failed to read the save folder {:?}: {}", save_dir, e))
    {
        let entries = entries.filter_map(|entry| {
            entry
                .inspect_err(|e| error!("Failed to read an entry of {:?}: {}", save_dir, e))
                .ok()
        });
        for entry in entries {
            if let Some(name) = entry.file_name().to_str()
                && !name.starts_with("gamesave_")
            {
                continue;
            }

            if let Some(info) = filename_utils::parse_path(&entry.path())
                && !info.is_bak
            {
                pending_games.insert(info.game_number);
            }
        }
        return perform_batch_backups(save_dir, pending_games, limit);
    }
    false
}

/// Runs the debounce loop to process file system events.
fn debounce_loop(
    rx: Receiver<notify::Result<notify::Event>>,
    save_dir: PathBuf,
    limit: Arc<AtomicUsize>,
    on_backup: Option<BackupCallback>,
) {
    let mut pending_games: HashSet<u32> = HashSet::new();

    // Initial Scan: Check for existing saves that need backup
    info!("Scanning {:?} at watcher start", save_dir);
    if scan_into(&save_dir, limit.load(Ordering::SeqCst), &mut pending_games)
        && let Some(cb) = &on_backup
    {
        cb();
    }

    let mut last_change_time = std::time::Instant::now();
    let mut pending_change = false;

    loop {
        // Calculate timeout
        let timeout = if pending_change {
            let elapsed = last_change_time.elapsed();
            if elapsed >= DEBOUNCE_DURATION {
                info!(
                    "Debounce timeout. Backing up {} games.",
                    pending_games.len()
                );
                if perform_batch_backups(
                    &save_dir,
                    &mut pending_games,
                    limit.load(Ordering::SeqCst),
                ) && let Some(cb) = &on_backup
                {
                    cb();
                }
                pending_change = false;
                Duration::from_secs(60)
            } else {
                DEBOUNCE_DURATION - elapsed
            }
        } else {
            Duration::from_secs(60)
        };

        match rx.recv_timeout(timeout) {
            Ok(Ok(event)) => {
                let mut relevant_event = false;
                for path in event.paths {
                    if let Some(info) = filename_utils::parse_path(&path)
                        && !info.is_bak
                    {
                        pending_games.insert(info.game_number);
                        relevant_event = true;
                    }
                }

                if relevant_event {
                    pending_change = true;
                    last_change_time = std::time::Instant::now();
                }
            }
            Ok(Err(e)) => error!("Watch error: {:?}", e),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic_file::failing_reads;
    use crate::config::{AppConfig, ConfigState};
    use crate::game_manager::back_up_before_exit;
    use tempfile::tempdir;

    /// Clears the failure seam on drop, so a panic cannot leak it to a later test on this thread.
    struct ClearFailingGames;
    impl Drop for ClearFailingGames {
        fn drop(&mut self) {
            crate::backup::listing::FAILING_GAMES.with(|games| games.borrow_mut().clear());
        }
    }

    /// Verifies that a listing error in one game's backup folder does not disable the retention
    /// limit for a healthy game in the same batch.
    /// Not redundant: no other test combines a failing folder with a multi-game batch.
    #[test]
    fn test_batch_listing_error_in_one_game_keeps_other_game_limit() {
        use crate::backup::listing::FAILING_GAMES;
        use jiff::{civil::date, tz::TimeZone};

        let dir = tempdir().unwrap();
        let save_dir = dir.path();
        std::fs::write(save_dir.join("gamesave_0.sav"), "new data 0").unwrap();
        std::fs::write(save_dir.join("gamesave_1.sav"), "new data 1").unwrap();

        let backup_root = ensure_backup_root(save_dir).unwrap();
        for (game, year) in [(0, 2020), (0, 2021), (1, 2020)] {
            let stamp = date(year, 1, 1)
                .at(10, 0, 0, 0)
                .to_zoned_datetime(TimeZone::system())
                .unwrap();
            let folder = backup_root.join(filename_utils::format_backup_folder_name(game, &stamp));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(format!("gamesave_{game}.sav")), "old").unwrap();
            std::fs::write(folder.join(".hash"), format!("old-{game}-{year}")).unwrap();
        }

        let _reset = ClearFailingGames;
        FAILING_GAMES.with(|games| games.borrow_mut().insert(1));
        let created = perform_batch_backups(save_dir, &mut HashSet::from([0, 1]), 2);

        assert!(created);
        let game_0 = crate::backup::get_backups(save_dir, true, Some(0)).unwrap();
        assert_eq!(game_0.len(), 2, "limit must still prune the healthy game");
    }

    /// Requirement: a batch removes staging folders that a crash left behind, and nothing else.
    /// Not redundant: no other test starts a batch with unrelated folders in `.backups`.
    #[test]
    fn test_batch_removes_only_leftover_staging_folders() {
        let dir = tempdir().unwrap();
        let save_dir = dir.path();
        std::fs::write(save_dir.join("gamesave_0.sav"), "data").unwrap();
        let backup_root = ensure_backup_root(save_dir).unwrap();

        let other_process = std::process::id() + 1;
        let leftover = backup_root.join(format!(".staging-{other_process}-7"));
        let kept = [
            "my folder",
            ".staging-notes",
            ".staging-1-",
            ".staging--1",
            ".staging-1-2 copy",
        ]
        .map(|name| backup_root.join(name));
        for folder in kept.iter().chain([&leftover]) {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("gamesave_0.sav"), "partial").unwrap();
        }
        let file = backup_root.join(".staging-1-1");
        std::fs::write(&file, "a file, not a folder").unwrap();

        assert!(perform_batch_backups(
            save_dir,
            &mut HashSet::from([0]),
            100
        ));

        assert!(
            !leftover.exists(),
            "leftover staging folder must be removed"
        );
        assert!(kept.iter().all(|folder| folder.exists()));
        assert!(file.exists());
    }

    /// Requirement: a leftover that cannot be removed does not stop the batch.
    /// Not redundant: only an open handle without sharing makes the removal fail.
    #[cfg(windows)]
    #[test]
    fn test_batch_continues_when_a_leftover_cannot_be_removed() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempdir().unwrap();
        let save_dir = dir.path();
        std::fs::write(save_dir.join("gamesave_0.sav"), "data").unwrap();
        let backup_root = ensure_backup_root(save_dir).unwrap();

        // A leftover of another process, held open.
        let leftover = backup_root.join(format!(".staging-{}-1", std::process::id() + 1));
        std::fs::create_dir_all(&leftover).unwrap();
        std::fs::write(leftover.join("stray"), "old").unwrap();
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(leftover.join("stray"))
            .unwrap();

        assert!(perform_batch_backups(
            save_dir,
            &mut HashSet::from([0]),
            100
        ));

        let backups = crate::backup::get_backups(save_dir, false, None).unwrap();
        assert_eq!(backups.len(), 1);
        assert!(!Path::new(&backups[0].path).join("stray").exists());
        assert!(leftover.join("stray").exists());
    }

    /// Requirement: a batch leaves the staging folders of its own process, which an overlapping
    /// batch can still be copying into, and never reuses one.
    /// Not redundant: the other leftover tests use folders of another process.
    #[test]
    fn test_batch_keeps_staging_folder_of_own_process() {
        let dir = tempdir().unwrap();
        let save_dir = dir.path();
        std::fs::write(save_dir.join("gamesave_0.sav"), "data").unwrap();
        let backup_root = ensure_backup_root(save_dir).unwrap();

        let live = backup_root.join(format!(".staging-{}-1", std::process::id()));
        let leftover = backup_root.join(format!(".staging-{}-1", std::process::id() + 1));
        for folder in [&live, &leftover] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("stray"), "partial").unwrap();
        }

        assert!(perform_batch_backups(
            save_dir,
            &mut HashSet::from([0]),
            100
        ));

        assert!(live.join("stray").exists(), "live folder must survive");
        assert!(!leftover.exists(), "leftover of another process must go");
        let backups = crate::backup::get_backups(save_dir, false, None).unwrap();
        assert_eq!(backups.len(), 1);
        assert!(!Path::new(&backups[0].path).join("stray").exists());
    }

    /// Requirement: a note edit that runs during a batch is not lost.
    /// Not redundant: no other test runs two index writers at the same time.
    #[test]
    fn test_note_edits_during_batches_are_kept() {
        const NOTES: usize = 20;

        let dir = tempdir().unwrap();
        let save_dir = dir.path();
        let games = HashSet::from([0, 1, 2, 3]);
        let write_saves = |round: usize| {
            for game in &games {
                let save = save_dir.join(format!("gamesave_{game}.sav"));
                std::fs::write(save, format!("round {round} game {game}")).unwrap();
            }
        };
        for n in 0..NOTES {
            std::fs::create_dir_all(save_dir.join(".backups").join(format!("folder {n}"))).unwrap();
        }
        write_saves(0);
        assert!(perform_batch_backups(save_dir, &mut games.clone(), 2));

        let start = std::sync::Barrier::new(2);
        thread::scope(|scope| {
            let notes = scope.spawn(|| {
                start.wait();
                for n in 0..NOTES {
                    crate::backup::set_backup_note(
                        save_dir,
                        &format!("folder {n}"),
                        Some("kept".to_string()),
                    )
                    .unwrap();
                }
            });
            start.wait();
            // Each round has new saves, so each batch copies files and changes the index.
            for round in 1.. {
                write_saves(round);
                perform_batch_backups(save_dir, &mut games.clone(), 2);
                if notes.is_finished() {
                    break;
                }
            }
        });

        let index = load_index(&ensure_backup_root(save_dir).unwrap()).unwrap();
        assert_eq!(index.notes.len(), NOTES);
    }

    /// Requirement: a scan that finds only duplicates does not rewrite the index file.
    /// Not redundant: no other test scans the same saves twice.
    #[test]
    fn test_duplicate_only_scan_does_not_rewrite_index() {
        let dir = tempdir().unwrap();
        let save_dir = dir.path();
        // Several games, so that an unstable key order changes the bytes.
        for game in 0..8 {
            std::fs::write(save_dir.join(format!("gamesave_{game}.sav")), "data").unwrap();
        }
        assert!(scan_and_backup_existing(save_dir, 100));
        let index_path = save_dir.join(".backups").join("index.json");
        let aged = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&index_path)
            .unwrap()
            .set_modified(aged)
            .unwrap();

        assert!(!scan_and_backup_existing(save_dir, 100));

        let modified = std::fs::metadata(&index_path).unwrap().modified().unwrap();
        assert_eq!(modified, aged);
    }

    /// Verifies that FileWatcher can start and stop without error, that a start without a callback
    /// backs up an existing save, and that it can start again after a stop.
    #[test]
    fn test_file_watcher_lifecycle() {
        let watcher = FileWatcher::new(100);
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("gamesave_1.sav"), "data1").unwrap();
        assert!(watcher.start(dir.path().to_path_buf()).is_ok());
        // Joins the debounce thread, which runs the initial scan before it reads the channel.
        watcher.stop();
        assert!(watcher.start(dir.path().to_path_buf()).is_ok());
        watcher.stop();

        let backups = crate::backup::get_backups(dir.path(), true, None).unwrap();
        assert_eq!(backups.len(), 1, "Initial scan should not need a callback");
    }

    /// Requirement: a start on a missing path fails and never falls back to the parent folder.
    /// Not redundant: `test_start_configured_watcher_rejects_missing_path` also gets this error,
    /// but this is the only test that checks that the parent folder gets no backup.
    #[test]
    fn test_start_on_missing_path_does_not_fall_back_to_parent() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("gamesave_1.sav"), "data").unwrap();
        let watcher = FileWatcher::new(100);

        let result = watcher.start(dir.path().join("saves.v2"));
        // Joins the debounce thread, so an initial scan of the parent has finished.
        watcher.stop();

        assert!(result.is_err(), "a missing path must be an error");
        assert!(!dir.path().join(".backups").exists());
    }

    /// Requirement: the temporary files of a restore are not saves, so the watcher ignores them.
    /// Not redundant: no other test feeds a name that `create_temp` makes to the save parser.
    #[test]
    fn test_restore_temporary_files_are_not_saves() {
        let dir = tempdir().unwrap();
        for name in ["gamesave_0.sav", "gamesave_0.sav.bak"] {
            let (_file, temp) = crate::atomic_file::create_temp(&dir.path().join(name)).unwrap();
            assert_eq!(filename_utils::parse_path(&temp), None);
        }

        assert!(!scan_and_backup_existing(dir.path(), 100));
        assert!(!dir.path().join(".backups").exists());
    }

    /// Checks that scan_and_backup_existing backs up multiple save files correctly.
    #[test]
    fn test_initial_scan_batch_processing() {
        let dir = tempdir().unwrap();
        let save_dir = dir.path().to_path_buf();

        let save1 = save_dir.join("gamesave_1.sav");
        let save2 = save_dir.join("gamesave_2.sav");
        std::fs::write(&save1, "data1").unwrap();
        std::fs::write(&save2, "data2").unwrap();

        scan_and_backup_existing(&save_dir, 100);

        let backups_dir = save_dir.join(".backups");
        assert!(backups_dir.exists());
        let index_path = backups_dir.join("index.json");
        assert!(index_path.exists());

        let backups = crate::backup::get_backups(&save_dir, true, None).unwrap();
        assert_eq!(backups.len(), 2);

        let games: std::collections::HashSet<u32> = backups.iter().map(|b| b.game_number).collect();
        assert!(games.contains(&1));
        assert!(games.contains(&2));
    }

    /// Requirement: the shutdown step uses the limit that is configured when the watcher has
    /// stopped, so a limit that is raised during that wait prunes no backup.
    /// Not redundant: no other test changes the config while the step waits for the watcher.
    #[test]
    fn test_shutdown_uses_limit_raised_while_watcher_stops() {
        let dir = tempdir().unwrap();
        let save = dir.path().join("gamesave_1.sav");
        std::fs::write(&save, "first").unwrap();
        let config = ConfigState(Mutex::new(AppConfig {
            save_path: Some(dir.path().to_string_lossy().into_owned()),
            max_backups_per_game: 1,
            ..Default::default()
        }));
        let watcher = FileWatcher::new(100);
        let (held_tx, held_rx) = channel();
        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Mutex::new(release_rx);
        // Holds the watcher thread, so that the stop of the shutdown step has to wait.
        watcher.set_on_backup(move || {
            let _ = held_tx.send(());
            let _ = release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10));
        });
        watcher.start(dir.path().to_path_buf()).unwrap();
        held_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        std::fs::write(&save, "second save").unwrap();

        thread::scope(|scope| {
            scope.spawn(|| back_up_before_exit(&config, &watcher));
            // The stop takes the running watcher, then waits for its thread.
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while watcher.lock_active().is_some() {
                assert!(std::time::Instant::now() < deadline, "no stop");
                thread::yield_now();
            }
            config.0.lock().unwrap().max_backups_per_game = 100;
            release_tx.send(()).unwrap();
        });

        let backups = crate::backup::get_backups(dir.path(), true, None).unwrap();
        assert_eq!(backups.len(), 2);
    }

    /// Ensures the initial scan runs promptly after starting the watcher.
    #[test]
    fn test_initial_scan_is_prompt() {
        let dir = tempdir().unwrap();
        let save_dir = dir.path().to_path_buf();
        let save1 = save_dir.join("gamesave_1.sav");
        std::fs::write(&save1, "data1").unwrap();

        let watcher = FileWatcher::new(100);
        let (scanned_tx, scanned_rx) = channel();
        watcher.set_on_backup(move || {
            let _ = scanned_tx.send(());
        });
        let start_time = std::time::Instant::now();

        watcher.start(save_dir.clone()).unwrap();
        let scanned = scanned_rx.recv_timeout(Duration::from_secs(2));

        let elapsed = start_time.elapsed();
        watcher.stop();

        assert!(scanned.is_ok(), "Initial scan should report a backup");
        let backups = crate::backup::get_backups(&save_dir, true, None).unwrap();
        assert_eq!(backups.len(), 1, "Initial scan should write the backup");
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "Initial scan should happen promptly, but took {:?}",
            elapsed
        );
    }

    /// Requirement: a failed creation of the backup folder gives one error entry and keeps the games
    /// pending.
    /// Not redundant: no other test makes `ensure_backup_root` fail in a batch.
    #[test]
    fn test_batch_logs_backup_root_failure() {
        let dir = tempdir().unwrap();
        let not_a_folder = dir.path().join("file");
        std::fs::write(&not_a_folder, "data").unwrap();

        let mut pending = HashSet::from([0]);
        let (created, entries) =
            crate::test_log::capture(|| perform_batch_backups(&not_a_folder, &mut pending, 100));

        assert!(!created);
        assert_eq!(pending, HashSet::from([0]));
        assert!(
            matches!(&entries[..], [(log::Level::Error, m)] if m.starts_with("Failed to create the backup folder")),
            "unexpected entries: {entries:#?}"
        );
    }

    /// Requirement: a failed read of the save folder gives one error entry.
    /// Not redundant: no other test scans a folder that cannot be read.
    #[test]
    fn test_scan_logs_read_dir_failure() {
        let dir = tempdir().unwrap();

        let (created, entries) =
            crate::test_log::capture(|| scan_and_backup_existing(&dir.path().join("missing"), 100));

        assert!(!created);
        assert!(
            entries
                .iter()
                .filter(|(level, m)| *level == log::Level::Error
                    && m.starts_with("Failed to read the save folder"))
                .count()
                == 1,
            "unexpected entries: {entries:#?}"
        );
    }

    /// Requirement: a batch logs a missing index once, also when each game lists on its own.
    /// Not redundant: no other test counts the missing-index log entries of a batch, here on the
    /// normal listing path and on the per-game fallback path.
    #[test]
    fn test_scan_logs_missing_index_once() {
        use crate::backup::listing::FAILING_GAMES;

        let _reset = ClearFailingGames;
        for failing_listing in [false, true] {
            let dir = tempdir().unwrap();
            std::fs::write(dir.path().join("gamesave_0.sav"), "data0").unwrap();
            std::fs::write(dir.path().join("gamesave_1.sav"), "data1").unwrap();
            if failing_listing {
                let folder = dir
                    .path()
                    .join(".backups")
                    .join("Game 2 - 01-Jan-2020 10-00-00 AM");
                std::fs::create_dir_all(&folder).unwrap();
                std::fs::write(folder.join("gamesave_1.sav"), "old").unwrap();
                FAILING_GAMES.with(|games| games.borrow_mut().insert(1));
            }

            let (created, entries) =
                crate::test_log::capture(|| scan_and_backup_existing(dir.path(), 100));

            assert!(created);
            let fallback = entries
                .iter()
                .any(|(_, m)| m.starts_with("Shared backup listing failed"));
            assert_eq!(fallback, failing_listing, "{entries:#?}");
            let missing = entries
                .iter()
                .filter(|(_, m)| m.starts_with("Backup index file not found"))
                .count();
            assert_eq!(missing, 1, "{entries:#?}");
        }
    }

    /// Requirement: the log names the scan at watcher start and the scan before auto-close by
    /// their cause, with the save folder.
    /// Not redundant: no other test reads the message that starts a scan.
    #[test]
    fn test_each_scan_logs_its_cause() {
        let dir = tempdir().unwrap();
        let at_start = format!("Scanning {:?} at watcher start", dir.path());
        let before_close = format!("Scanning {:?} before auto-close", dir.path());
        let scans = |entries: &[(log::Level, String)]| {
            entries
                .iter()
                .filter(|(_, m)| m.starts_with("Scanning "))
                .map(|(_, m)| m.clone())
                .collect::<Vec<_>>()
        };

        // A closed channel ends the loop after its first scan.
        let (_, rx) = channel();
        let ((), entries) = crate::test_log::capture(|| {
            debounce_loop(
                rx,
                dir.path().to_path_buf(),
                Arc::new(AtomicUsize::new(100)),
                None,
            )
        });
        assert_eq!(scans(&entries), [at_start], "{entries:#?}");

        let config = ConfigState(Mutex::new(AppConfig {
            save_path: Some(dir.path().to_string_lossy().into_owned()),
            ..Default::default()
        }));
        let ((), entries) =
            crate::test_log::capture(|| back_up_before_exit(&config, &FileWatcher::new(100)));
        assert_eq!(scans(&entries), [before_close], "{entries:#?}");
    }

    /// Requirement: a scan of a save folder without an active save removes the leftovers of another
    /// process, and writes no index.
    /// Not redundant: the other leftover tests run a batch that has a save to back up.
    #[test]
    fn test_scan_without_active_save_removes_leftovers() {
        let dir = tempdir().unwrap();
        let save_dir = dir.path();
        std::fs::write(save_dir.join("gamesave_0.sav.bak"), "data").unwrap();
        let backup_root = ensure_backup_root(save_dir).unwrap();
        let leftover = backup_root.join(format!(".staging-{}-1", std::process::id() + 1));
        std::fs::create_dir(&leftover).unwrap();
        std::fs::write(leftover.join("gamesave_0.sav"), "staged").unwrap();

        assert!(!scan_and_backup_existing(save_dir, 100));

        assert_eq!(std::fs::read_dir(&backup_root).unwrap().count(), 0);
    }

    /// Requirement: a scan without an active save and without `.backups` creates nothing and logs
    /// no warning.
    /// Not redundant: the other no-op tests do not scan a folder without a save.
    #[test]
    fn test_scan_without_active_save_or_backups_creates_nothing() {
        let dir = tempdir().unwrap();

        let (created, entries) =
            crate::test_log::capture(|| scan_and_backup_existing(dir.path(), 100));

        assert!(!created);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(
            entries.iter().all(|(level, _)| *level == log::Level::Info),
            "unexpected entries: {entries:#?}"
        );
    }

    /// Creates a save folder with a noted backup of game 0 and a newer, not yet backed up save.
    /// Returns the folder and its index path.
    fn folder_with_noted_backup_and_new_save() -> (tempfile::TempDir, PathBuf) {
        let dir = tempdir().unwrap();
        let save = dir.path().join("gamesave_0.sav");
        std::fs::write(&save, "old").unwrap();
        assert!(scan_and_backup_existing(dir.path(), 100));
        let backup = &crate::backup::get_backups(dir.path(), false, None).unwrap()[0];
        crate::backup::set_backup_note(dir.path(), &backup.filename, Some("keep".to_string()))
            .unwrap();
        std::fs::write(&save, "newer data").unwrap();
        let index_path = dir.path().join(".backups").join("index.json");
        (dir, index_path)
    }

    /// Requirement: a batch with an unreadable index logs an error, changes no file, and keeps
    /// its games pending.
    /// Not redundant: no other batch test fails the index read.
    #[test]
    fn test_batch_with_unreadable_index_changes_nothing() {
        let (dir, index_path) = folder_with_noted_backup_and_new_save();
        let save_dir = dir.path();
        let leftover = save_dir
            .join(".backups")
            .join(format!(".staging-{}-1", std::process::id() + 1));
        std::fs::create_dir(&leftover).unwrap();
        let before = std::fs::read(&index_path).unwrap();
        let mut pending = HashSet::from([0]);

        let (created, entries) = crate::test_log::capture(|| {
            let _fail = failing_reads::inject(&index_path, 0, 1);
            perform_batch_backups(save_dir, &mut pending, 100)
        });

        assert!(!created);
        assert_eq!(pending, HashSet::from([0]));
        assert!(leftover.exists(), "no file may change");
        assert_eq!(std::fs::read(&index_path).unwrap(), before);
        assert_eq!(
            std::fs::read_dir(save_dir.join(".backups"))
                .unwrap()
                .count(),
            3
        );
        assert!(
            entries.iter().any(|(level, _)| *level == log::Level::Error),
            "unexpected entries: {entries:#?}"
        );
    }

    /// Requirement: the next change of any game also covers the games of a batch that the
    /// unreadable index stopped, the initial scan included.
    /// Not redundant: the other test calls one batch and cannot see the pending set of the loop.
    #[test]
    fn test_next_change_covers_games_of_unreadable_index_batch() {
        let (dir, index_path) = folder_with_noted_backup_and_new_save();
        let save_dir = dir.path().to_path_buf();
        let (tx, rx) = channel();
        // A change of another game, which is read after the initial scan.
        tx.send(Ok(
            notify::Event::new(notify::EventKind::Any).add_path(save_dir.join("gamesave_1.sav"))
        ))
        .unwrap();
        let tx = Arc::new(Mutex::new(Some(tx)));
        let (done_tx, done_rx) = channel::<()>();
        // Ends the loop after the first backup, or after a bound.
        let stopper = thread::spawn(move || {
            let _ = done_rx.recv_timeout(Duration::from_secs(10));
            tx.lock().unwrap().take();
        });
        let on_backup: BackupCallback = Arc::new(move || {
            let _ = done_tx.send(());
        });

        {
            let _fail = failing_reads::inject(&index_path, 0, 1);
            debounce_loop(
                rx,
                save_dir.clone(),
                Arc::new(AtomicUsize::new(100)),
                Some(on_backup),
            );
        }
        stopper.join().unwrap();

        let backups = crate::backup::get_backups(&save_dir, false, None).unwrap();
        assert_eq!(backups.len(), 2, "game 0 must be backed up");
        assert!(backups.iter().any(|b| b.note.as_deref() == Some("keep")));
    }

    /// Requirement: an index that cannot be read after the batch loaded it causes no duplicate
    /// backup and no skipped limit.
    /// Not redundant: the other test fails the first read, which stops the batch.
    #[test]
    fn test_batch_reads_unreadable_index_only_once() {
        let (dir, index_path) = folder_with_noted_backup_and_new_save();
        let save_dir = dir.path();
        let _fail = failing_reads::inject(&index_path, 1, usize::MAX);

        assert!(perform_batch_backups(save_dir, &mut HashSet::from([0]), 1));

        drop(_fail);
        let backups = crate::backup::get_backups(save_dir, false, None).unwrap();
        assert_eq!(backups.len(), 1, "the limit must apply");
    }

    /// Requirement: a batch that cannot read `.backups` makes no backup, skips no limit, and keeps
    /// its games pending, also when the failure comes at the listing of one game.
    /// Not redundant: the other listing test fails one backup folder, not `.backups`.
    #[test]
    fn test_batch_with_unreadable_backup_folder_keeps_games() {
        use crate::backup::listing::FAILING_GAMES;

        let _reset = ClearFailingGames;

        // With a failing folder of game 1, the shared listing passes the root and each game then
        // lists alone, which fails the root.
        for (failing_folder, passing_reads) in [(false, 0), (true, 1)] {
            let (dir, index_path) = folder_with_noted_backup_and_new_save();
            let save_dir = dir.path();
            let backup_root = save_dir.join(".backups");
            let mut games = HashSet::from([0]);
            if failing_folder {
                std::fs::write(save_dir.join("gamesave_1.sav"), "one").unwrap();
                perform_batch_backups(save_dir, &mut HashSet::from([1]), 100);
                FAILING_GAMES.with(|failing| failing.borrow_mut().insert(1));
                games.insert(1);
            }
            let folders = || std::fs::read_dir(&backup_root).unwrap().count();
            let (before_folders, before_index) = (folders(), std::fs::read(&index_path).unwrap());
            let mut pending = games.clone();

            let created = {
                let _fail = failing_reads::inject(&backup_root, passing_reads, usize::MAX);
                perform_batch_backups(save_dir, &mut pending, 1)
            };

            assert!(!created, "failing folder: {failing_folder}");
            assert_eq!(pending, games);
            assert_eq!(folders(), before_folders);
            assert_eq!(std::fs::read(&index_path).unwrap(), before_index);
        }
    }
}
