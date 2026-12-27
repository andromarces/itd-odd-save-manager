use crate::atomic_file::failing_reads;
use crate::backup::cleanup::{delete_backup, delete_backups_batch, enforce_backup_limit};
use crate::backup::common::{BACKUP_DIR_NAME, INDEX_FILE_NAME};
#[cfg(windows)]
use crate::backup::create::remove_stale_staging_dirs;
use crate::backup::create::{perform_backup_for_game, perform_backup_for_game_internal};
use crate::backup::data::{BackupInfo, build_save_paths};
use crate::backup::hashing::calculate_hash;
use crate::backup::index::BackupStore;
use crate::backup::listing::{backup_info_from_folder, get_backups, get_backups_for_games};
use crate::backup::notes::{set_backup_lock, set_backup_note};
use crate::backup::restore::restore_backup;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tempfile::tempdir;

/// Writes a save file and sets its modified time to a fixed base time plus `offset_secs`.
/// Backup folder names come from this time at one-second resolution.
fn write_save(path: &Path, content: &str, offset_secs: u64) {
    let mut file = File::create(path).unwrap();
    writeln!(file, "{content}").unwrap();
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + offset_secs);
    file.set_modified(modified).unwrap();
}

/// Tests that save paths are constructed consistently for a game slot.
#[test]
fn test_build_save_paths() {
    let dir = tempdir().unwrap();
    let paths = build_save_paths(dir.path(), 2);

    assert_eq!(paths.main_filename, "gamesave_2.sav");
    assert_eq!(paths.bak_filename, "gamesave_2.sav.bak");
    assert_eq!(paths.main_path, dir.path().join("gamesave_2.sav"));
    assert_eq!(paths.bak_path, dir.path().join("gamesave_2.sav.bak"));
}

/// Tests that invalid backup folder names are ignored during listing.
#[test]
fn test_backup_info_from_folder_ignores_invalid_name() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let backup_root = save_dir.join(BACKUP_DIR_NAME);
    fs::create_dir_all(&backup_root).unwrap();

    let invalid_folder = backup_root.join("not-a-backup");
    fs::create_dir_all(&invalid_folder).unwrap();

    let result = backup_info_from_folder(&invalid_folder, "not-a-backup", true, None);
    assert!(result.is_none());
}

/// Tests that a set filter lists only the backups of the requested games in one call.
/// Not redundant: `get_backups` only covers a single game or all games, not a subset.
#[test]
fn test_get_backups_for_games_returns_only_requested_games() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();

    for game_number in 0..3 {
        fs::write(save_dir.join(format!("gamesave_{game_number}.sav")), "data").unwrap();
        perform_backup_for_game(save_dir, game_number, 100).unwrap();
    }

    let requested: HashSet<u32> = HashSet::from([0, 2]);
    let backups = get_backups_for_games(save_dir, true, &requested).unwrap();

    let listed: HashSet<u32> = backups.iter().map(|b| b.game_number).collect();
    assert_eq!(backups.len(), 2);
    assert_eq!(listed, requested);
    assert!(backups.iter().all(|b| !b.hash.is_empty()));
}

/// Tests that an empty game set lists nothing.
/// Not redundant: guards the boundary between "no filter" (`None`) and "empty filter".
#[test]
fn test_get_backups_for_games_empty_set_returns_nothing() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    fs::write(save_dir.join("gamesave_0.sav"), "data").unwrap();
    perform_backup_for_game(save_dir, 0, 100).unwrap();

    let backups = get_backups_for_games(save_dir, true, &HashSet::new()).unwrap();
    assert!(backups.is_empty());
}

/// Requirement: a folder whose main save metadata cannot be read, or whose main save is missing,
/// is skipped with one warning, and the other backups of its game and of other games are listed.
/// Not redundant: only this test checks the skip warnings and the list after a failed read.
#[test]
fn test_listing_skips_a_folder_whose_main_save_cannot_be_read() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let backup_root = save_dir.join(BACKUP_DIR_NAME);
    let [unreadable, missing, same_game, other_game] = [
        (0, "Game 1 - 01-Jan-2020 10-00-00 AM"),
        (0, "Game 1 - 01-Jan-2021 10-00-00 AM"),
        (0, "Game 1 - 01-Jan-2022 10-00-00 AM"),
        (1, "Game 2 - 01-Jan-2020 10-00-00 AM"),
    ]
    .map(|(game, name)| {
        let folder = backup_root.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(format!("gamesave_{game}.sav")), "data").unwrap();
        folder
    });
    fs::remove_file(missing.join("gamesave_0.sav")).unwrap();

    let (backups, entries) = crate::test_log::capture(|| {
        let _fail = failing_reads::inject(&unreadable.join("gamesave_0.sav"), 0, usize::MAX);
        get_backups(save_dir, false, None)
    });

    let listed: HashSet<String> = backups.unwrap().into_iter().map(|b| b.filename).collect();
    assert_eq!(
        listed,
        HashSet::from([folder_name(&same_game), folder_name(&other_game)])
    );
    for (folder, reason) in [
        (&unreadable, "injected read failure"),
        (&missing, "main save is missing: "),
    ] {
        let name = folder_name(folder);
        let named: Vec<_> = entries
            .iter()
            .filter(|(level, m)| *level == log::Level::Warn && m.contains(&name))
            .collect();
        assert_eq!(named.len(), 1, "{entries:#?}");
        assert!(named[0].1.contains(reason), "{entries:#?}");
        assert!(!named[0].1.ends_with(": "), "{entries:#?}");
    }
}

/// Tests the complete backup flow including folder creation, deduplication, and file copying.
#[test]
fn test_backup_flow() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 1; // Internal 1 -> Display "Game 2"

    let main_sav = save_dir.join("gamesave_1.sav");
    write_save(&main_sav, "save data", 0);

    // 1. Perform backup
    let result = perform_backup_for_game(save_dir, game_number, 100).unwrap();
    assert!(result.is_some());
    let backup_folder = result.unwrap();

    assert!(backup_folder.exists());
    // Verify naming: "Game 2 - ..."
    let folder_name = backup_folder.file_name().unwrap().to_string_lossy();
    assert!(folder_name.starts_with("Game 2 -"));

    assert!(backup_folder.join("gamesave_1.sav").exists());
    assert!(backup_folder.join(".hash").exists());

    // Verify index was created
    let index_path = save_dir.join(".backups").join("index.json");
    assert!(index_path.exists());

    // 2. Perform duplicate backup (should skip)
    let result_dup = perform_backup_for_game(save_dir, game_number, 100).unwrap();
    assert!(result_dup.is_none());

    // 3. Modify save and backup (should succeed)
    write_save(&main_sav, "new data", 1);
    let result_new = perform_backup_for_game(save_dir, game_number, 100).unwrap();
    assert!(result_new.is_some());
    assert_ne!(result_new.unwrap(), backup_folder); // Different timestamp folder

    // 4. List backups
    let backups = get_backups(save_dir, true, None).unwrap();
    assert_eq!(backups.len(), 2);
    assert_eq!(backups[0].game_number, 1);
    // Verify folder name logic in listing
    assert!(backups[0].filename.starts_with("Game 2 -"));
}

/// Tests that backup is skipped if only the .bak file exists.
#[test]
fn test_skip_if_only_bak() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 0;

    let bak_sav = save_dir.join("gamesave_0.sav.bak");
    File::create(&bak_sav).unwrap();

    let result = perform_backup_for_game(save_dir, game_number, 100).unwrap();
    assert!(result.is_none());
}

/// Tests the restore functionality.
#[test]
fn test_restore() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 2;

    let main_sav = save_dir.join("gamesave_2.sav");
    let bak_sav = save_dir.join("gamesave_2.sav.bak");

    {
        let mut f = File::create(&main_sav).unwrap();
        writeln!(f, "original").unwrap();
        let mut f2 = File::create(&bak_sav).unwrap();
        writeln!(f2, "original bak").unwrap();
    }

    // Backup
    let backup_folder = perform_backup_for_game(save_dir, game_number, 100)
        .unwrap()
        .unwrap();

    // Modify
    {
        let mut f = File::create(&main_sav).unwrap();
        writeln!(f, "corrupted").unwrap();
    }

    // Restore
    restore_backup(&backup_folder, save_dir).unwrap();

    let content = fs::read_to_string(&main_sav).unwrap();
    assert_eq!(content.trim(), "original");

    let content_bak = fs::read_to_string(&bak_sav).unwrap();
    assert_eq!(content_bak.trim(), "original bak");
}

/// Tests that the hash of a file is its lowercase SHA-256 hex digest.
#[test]
fn test_calculate_hash_matches_expected_sha256_hex() {
    let dir = tempdir().unwrap();
    let save_file = dir.path().join("gamesave_5.sav");

    {
        let mut file = File::create(&save_file).unwrap();
        writeln!(file, "hash test").unwrap();
    }

    // Usefulness: verifies exact lowercase SHA-256 encoding, which the .hash smoke test does not cover.
    let hash = calculate_hash(&save_file).unwrap();

    assert_eq!(
        hash,
        "fd639c4f698a01e97e017cf701b32785c779872121290dd61836b302b2eb618b"
    );
}

/// Tests that the hash file contains only the hex digest.
#[test]
fn test_hash_content() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 5;
    let main_sav = save_dir.join("gamesave_5.sav");

    {
        let mut f = File::create(&main_sav).unwrap();
        writeln!(f, "hash test").unwrap();
    }

    let backup_folder = perform_backup_for_game(save_dir, game_number, 100)
        .unwrap()
        .unwrap();
    let hash_file = backup_folder.join(".hash");

    let content = fs::read_to_string(hash_file).unwrap();
    assert!(content.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(!content.contains("Sha256"));
}

/// Tests robustness against missing backup folders when index exists.
#[test]
fn test_missing_backup_folder_recovery() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 1;

    let main_sav = save_dir.join("gamesave_1.sav");
    {
        let mut f = File::create(&main_sav).unwrap();
        writeln!(f, "important data").unwrap();
    }

    // 1. Create initial backup
    let result = perform_backup_for_game(save_dir, game_number, 100).unwrap();
    let backup_folder = result.unwrap();

    // 2. Simulate user deleting the backup folder manually, but index remains
    fs::remove_dir_all(&backup_folder).unwrap();

    // 3. Perform backup again - should detect missing folder and recreate
    let result_retry = perform_backup_for_game(save_dir, game_number, 100).unwrap();
    assert!(result_retry.is_some());
    let new_backup_folder = result_retry.unwrap();

    assert!(new_backup_folder.exists());
    let restored_sav = new_backup_folder.join("gamesave_1.sav");
    assert!(restored_sav.exists());
    assert!(new_backup_folder.join(".hash").exists());

    // Verify content matches original
    let content = fs::read_to_string(restored_sav).unwrap();
    assert_eq!(content.trim(), "important data");
}

/// Tests that the backup limit is enforced.
#[test]
fn test_backup_limit_enforcement() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 3;
    let main_sav = save_dir.join("gamesave_3.sav");

    // Limit to 2 backups
    let limit = 2;

    for i in 0..4 {
        write_save(&main_sav, &format!("data {i}"), i);
        perform_backup_for_game(save_dir, game_number, limit).unwrap();
    }

    let backups = get_backups(save_dir, true, None).unwrap();
    assert_eq!(backups.len(), 2);

    // Helper to check content of a backup
    let check_content = |backup: &BackupInfo, expected: &str| {
        let path = PathBuf::from(&backup.path).join("gamesave_3.sav");
        let content = fs::read_to_string(path).unwrap();
        assert_eq!(content.trim(), expected);
    };

    // backups[0] is newest
    check_content(&backups[0], "data 3");
    check_content(&backups[1], "data 2");
}

/// Tests that locked backups are excluded from the limit count and not deleted.
#[test]
fn test_backup_lock_enforcement() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 4;
    let main_sav = save_dir.join("gamesave_4.sav");
    let limit = 2;

    // 1. Create first backup
    write_save(&main_sav, "data 1", 0);
    let backup1_path = perform_backup_for_game(save_dir, game_number, limit)
        .unwrap()
        .unwrap();

    // 2. Lock the first backup
    set_backup_lock(&backup1_path, true).unwrap();

    // 3. Create second backup
    write_save(&main_sav, "data 2", 1);
    let _backup2_path = perform_backup_for_game(save_dir, game_number, limit)
        .unwrap()
        .unwrap();

    // 4. Create third backup
    write_save(&main_sav, "data 3", 2);
    let _backup3_path = perform_backup_for_game(save_dir, game_number, limit)
        .unwrap()
        .unwrap();

    // Check backups
    let backups = get_backups(save_dir, true, None).unwrap();
    assert_eq!(backups.len(), 3);

    // Verify content
    let check_content = |backup: &BackupInfo, expected: &str| {
        let path = PathBuf::from(&backup.path).join("gamesave_4.sav");
        let content = fs::read_to_string(path).unwrap();
        assert_eq!(content.trim(), expected);
    };

    // Sorted by modified desc: data 3, data 2, data 1
    check_content(&backups[0], "data 3");
    check_content(&backups[1], "data 2");
    check_content(&backups[2], "data 1");
    assert!(backups[2].locked);

    // 5. Create fourth backup -> limit 2 exceeded for unlocked?
    write_save(&main_sav, "data 4", 3);
    perform_backup_for_game(save_dir, game_number, limit).unwrap();

    let backups_final = get_backups(save_dir, true, None).unwrap();
    assert_eq!(backups_final.len(), 3);

    check_content(&backups_final[0], "data 4");
    check_content(&backups_final[1], "data 3");
    check_content(&backups_final[2], "data 1");
}

/// Tests that restoring an older backup does not result in a new duplicate backup.
#[test]
fn test_no_duplicate_after_restore() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 0;
    let main_sav = save_dir.join("gamesave_0.sav");

    // 1. Create first backup
    write_save(&main_sav, "version 1", 0);
    let backup1_path = perform_backup_for_game(save_dir, game_number, 100)
        .unwrap()
        .unwrap();

    // 2. Modify and create second backup
    write_save(&main_sav, "version 2", 1);
    let _backup2_path = perform_backup_for_game(save_dir, game_number, 100)
        .unwrap()
        .unwrap();

    // 3. Restore first backup
    restore_backup(&backup1_path, save_dir).unwrap();

    // 4. Try to backup again - it should be skipped because it matches backup 1
    let result = perform_backup_for_game(save_dir, game_number, 100).unwrap();
    assert!(
        result.is_none(),
        "Backup should have been skipped as it matches an existing backup (v1)"
    );

    // 5. Verify index was updated to point to backup 1
    let store = BackupStore::new(save_dir).unwrap();
    let entry = store.index.games.get(&game_number).unwrap();
    assert_eq!(
        entry.last_backup_path,
        backup1_path.file_name().unwrap().to_string_lossy()
    );
}

/// Tests note persistence and management.
#[test]
fn test_note_persistence() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 1;

    // 1. Create a backup
    let main_sav = save_dir.join("gamesave_1.sav");
    {
        let mut f = File::create(&main_sav).unwrap();
        writeln!(f, "data").unwrap();
    }
    let backup_path = perform_backup_for_game(save_dir, game_number, 100)
        .unwrap()
        .unwrap();
    let folder_name = backup_path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();

    // 2. Set a note
    set_backup_note(save_dir, &folder_name, Some("My Note".to_string())).unwrap();

    // 3. Verify in index
    let store = BackupStore::new(save_dir).unwrap();
    assert_eq!(store.index.notes.get(&folder_name).unwrap(), "My Note");

    // 4. Update note
    set_backup_note(save_dir, &folder_name, Some("Updated Note".to_string())).unwrap();
    let store2 = BackupStore::new(save_dir).unwrap();
    assert_eq!(
        store2.index.notes.get(&folder_name).unwrap(),
        "Updated Note"
    );

    // 5. Verify get_backups retrieves it
    let backups = get_backups(save_dir, true, None).unwrap();
    assert_eq!(backups[0].note.as_deref(), Some("Updated Note"));

    // 6. Remove note
    set_backup_note(save_dir, &folder_name, None).unwrap();
    let store3 = BackupStore::new(save_dir).unwrap();
    assert!(!store3.index.notes.contains_key(&folder_name));
}

/// Tests that prune_deleted removes notes and game entries for the given folder.
#[test]
fn test_prune_deleted_removes_index_entries() {
    use crate::backup::index::{BackupIndex, IndexEntry};

    let folder = "Game 1 - 2024-01-01 12-00-00";
    let other_folder = "Game 2 - 2024-01-01 12-00-00";

    let mut index = BackupIndex::default();
    index.notes.insert(folder.to_string(), "a note".to_string());
    index.games.insert(
        1,
        IndexEntry {
            last_hash: "abc".to_string(),
            last_source_size: 100,
            last_source_modified: 1000,
            last_backup_path: folder.to_string(),
        },
    );
    index
        .notes
        .insert(other_folder.to_string(), "other note".to_string());
    index.games.insert(
        2,
        IndexEntry {
            last_hash: "def".to_string(),
            last_source_size: 200,
            last_source_modified: 2000,
            last_backup_path: other_folder.to_string(),
        },
    );

    index.prune_deleted(folder);

    assert!(
        !index.notes.contains_key(folder),
        "note for deleted folder should be removed"
    );
    assert!(
        !index.games.contains_key(&1),
        "game entry pointing to deleted folder should be removed"
    );
    assert!(
        index.notes.contains_key(other_folder),
        "note for unrelated folder should remain"
    );
    assert!(
        index.games.contains_key(&2),
        "game entry for unrelated folder should remain"
    );
}

/// Tests that batch deletion prunes notes and game entries from the index.
#[test]
fn test_batch_delete_prunes_index() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 1;
    let main_sav = save_dir.join("gamesave_1.sav");

    let create_backup = |content: &str, offset_secs: u64| -> String {
        write_save(&main_sav, content, offset_secs);
        let path = perform_backup_for_game(save_dir, game_number, 100)
            .unwrap()
            .unwrap();
        path.file_name().unwrap().to_string_lossy().to_string()
    };

    let folder_v1 = create_backup("v1", 0); // oldest — will be deleted
    let folder_v2 = create_backup("v2", 1); // newest — will be kept

    set_backup_note(save_dir, &folder_v1, Some("note v1".to_string())).unwrap();
    set_backup_note(save_dir, &folder_v2, Some("note v2".to_string())).unwrap();

    // Delete all but the latest (removes v1)
    delete_backups_batch(save_dir, &[game_number], true, false).unwrap();

    let store = BackupStore::new(save_dir).unwrap();
    assert!(
        !store.index.notes.contains_key(&folder_v1),
        "note for deleted backup should be pruned from index"
    );
    assert!(
        store.index.notes.contains_key(&folder_v2),
        "note for retained backup should remain in index"
    );
}

/// Tests that enforce_backup_limit prunes the index entry for the evicted backup.
#[test]
fn test_backup_limit_prunes_index() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 1;
    let main_sav = save_dir.join("gamesave_1.sav");
    let limit = 2;

    // Create first backup and annotate it
    write_save(&main_sav, "v1", 0);
    let backup1 = perform_backup_for_game(save_dir, game_number, limit)
        .unwrap()
        .unwrap();
    let folder1 = backup1.file_name().unwrap().to_string_lossy().to_string();
    set_backup_note(save_dir, &folder1, Some("old note".to_string())).unwrap();

    // Create second backup (within limit, no eviction)
    write_save(&main_sav, "v2", 1);
    perform_backup_for_game(save_dir, game_number, limit).unwrap();

    // Create third backup — limit=2 evicts v1 to make room
    write_save(&main_sav, "v3", 2);
    perform_backup_for_game(save_dir, game_number, limit).unwrap();

    assert!(!backup1.exists(), "evicted backup folder should be deleted");

    let store = BackupStore::new(save_dir).unwrap();
    assert!(
        !store.index.notes.contains_key(&folder1),
        "note for limit-evicted backup should be pruned from index"
    );
    assert!(
        !store
            .index
            .games
            .values()
            .any(|e| e.last_backup_path == folder1),
        "no game entry should reference the evicted backup folder"
    );
}

/// Tests batch deletion logic.
#[test]
fn test_batch_delete() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 1;
    let main_sav = save_dir.join("gamesave_1.sav");

    // Helper to create a backup
    let create_backup = |content: &str, offset_secs: u64, locked: bool| -> String {
        write_save(&main_sav, content, offset_secs);
        let path = perform_backup_for_game(save_dir, game_number, 100)
            .unwrap()
            .unwrap();
        if locked {
            set_backup_lock(&path, true).unwrap();
        }
        path.file_name().unwrap().to_string_lossy().to_string()
    };

    create_backup("v1", 0, false); // Oldest
    create_backup("v2", 1, true); // Locked
    create_backup("v3", 2, false);
    create_backup("v4", 3, false); // Newest

    let backups = get_backups(save_dir, true, None).unwrap();
    assert_eq!(backups.len(), 4);

    // Scenario 1: Delete all but latest, EXCLUDE locked.
    let deleted = delete_backups_batch(save_dir, &[game_number], true, false).unwrap();
    assert_eq!(deleted, 2, "Should delete v1 and v3");

    let remaining = get_backups(save_dir, true, None).unwrap();
    assert_eq!(remaining.len(), 2);

    // Scenario 2: Delete ALL, INCLUDE locked.
    let deleted_2 = delete_backups_batch(save_dir, &[game_number], false, true).unwrap();
    assert_eq!(deleted_2, 2);

    let final_backups = get_backups(save_dir, true, None).unwrap();
    assert!(final_backups.is_empty());
}

/// Tests that a backup creation returns an error when the index file cannot be written.
///
/// Uses OS-level read-only enforcement. On Unix this is ineffective when the process
/// runs as root, so the test is skipped on that platform to avoid a false green.
#[test]
#[cfg_attr(
    unix,
    ignore = "set_readonly is not enforced for root processes on Unix"
)]
#[expect(
    clippy::permissions_set_readonly_false,
    reason = "test cleanup restores write access before assertions; Windows-only path"
)]
fn test_persist_failure_propagates_from_backup() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 1;
    let main_sav = save_dir.join("gamesave_1.sav");
    let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);

    // Establish the index file with an initial backup.
    write_save(&main_sav, "v1", 0);
    perform_backup_for_game(save_dir, game_number, 100).unwrap();
    assert!(index_path.exists());

    // Make the index unwritable.
    let mut perms = fs::metadata(&index_path).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&index_path, perms.clone()).unwrap();

    // Produce a non-duplicate save to force a new backup attempt.
    write_save(&main_sav, "v2", 1);
    let result = perform_backup_for_game(save_dir, game_number, 100);

    // Restore write permission before asserting so the temp dir cleans up.
    perms.set_readonly(false);
    fs::set_permissions(&index_path, perms).unwrap();

    assert!(
        result.is_err(),
        "backup should return Err when index cannot be written"
    );
}

/// Tests that batch deletion returns an error with both counts and the save error when the index
/// file cannot be written.
///
/// Uses OS-level read-only enforcement. On Unix this is ineffective when the process
/// runs as root, so the test is skipped on that platform to avoid a false green.
#[test]
#[cfg_attr(
    unix,
    ignore = "set_readonly is not enforced for root processes on Unix"
)]
#[expect(
    clippy::permissions_set_readonly_false,
    reason = "test cleanup restores write access before assertions; Windows-only path"
)]
fn test_persist_failure_propagates_from_batch_delete() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 1;
    let main_sav = save_dir.join("gamesave_1.sav");
    let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);

    {
        let mut f = File::create(&main_sav).unwrap();
        writeln!(f, "v1").unwrap();
    }
    perform_backup_for_game(save_dir, game_number, 100).unwrap();
    assert!(index_path.exists());

    let mut perms = fs::metadata(&index_path).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&index_path, perms.clone()).unwrap();

    let result = delete_backups_batch(save_dir, &[game_number], false, true);

    perms.set_readonly(false);
    fs::set_permissions(&index_path, perms).unwrap();

    assert!(
        result.is_err(),
        "batch delete should return Err when index cannot be written"
    );
    let error = result.unwrap_err();
    let save_error = error
        .strip_prefix(
            "Deleted 1 backup. 0 backups could not be deleted. \
             The backup index could not be saved: ",
        )
        .unwrap_or_else(|| panic!("unexpected error: {error}"));
    assert!(!save_error.is_empty());
}

/// Creates one backup of game 1 for each offset, each with a note, and returns the folders oldest
/// first.
fn noted_backups(save_dir: &Path, offsets: std::ops::Range<u64>) -> Vec<PathBuf> {
    offsets
        .map(|offset| {
            write_save(
                &save_dir.join("gamesave_1.sav"),
                &format!("v{offset}"),
                offset,
            );
            let folder = perform_backup_for_game(save_dir, 1, 100).unwrap().unwrap();
            set_backup_note(
                save_dir,
                &folder.file_name().unwrap().to_string_lossy(),
                Some(format!("note {offset}")),
            )
            .unwrap();
            folder
        })
        .collect()
}

/// Opens the save copy of a backup folder without sharing, so that the folder cannot be removed.
#[cfg(windows)]
fn hold_backup(folder: &Path) -> File {
    use std::os::windows::fs::OpenOptionsExt;

    fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(folder.join("gamesave_1.sav"))
        .unwrap()
}

/// Requirement: a batch delete continues after a failed folder, prunes only the deleted backups,
/// and returns both counts.
/// Not redundant: proves that the deletion continues past a failed folder and that the resulting
/// index is saved.
#[cfg(windows)]
#[test]
fn test_batch_delete_reports_a_folder_that_cannot_be_deleted() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let folders = noted_backups(save_dir, 0..3);
    // Newest first: one folder is deleted before the held one and one after it.
    let held = hold_backup(&folders[1]);

    let result = delete_backups_batch(save_dir, &[1], false, false);
    drop(held);

    assert_eq!(
        result,
        Err("Deleted 2 backups. 1 backup could not be deleted.".to_string())
    );
    assert!(!folders[0].exists() && !folders[2].exists());
    assert!(folders[1].exists());
    let index = BackupStore::new(save_dir).unwrap().index;
    let kept = folders[1]
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    assert_eq!(index.notes.keys().collect::<Vec<_>>(), [&kept]);
    assert!(index.games.is_empty(), "the newest backup was deleted");
}

/// Requirement: a failed index save does not hide the counts of a partly failed batch delete.
/// Not redundant: combines a failed folder with a failed index save.
#[cfg(windows)]
#[test]
#[expect(
    clippy::permissions_set_readonly_false,
    reason = "test cleanup restores write access before assertions; Windows-only test"
)]
fn test_batch_delete_reports_counts_and_index_save_error() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let folders = noted_backups(save_dir, 0..2);
    let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);
    let mut perms = fs::metadata(&index_path).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&index_path, perms.clone()).unwrap();
    let held = hold_backup(&folders[0]);

    let result = delete_backups_batch(save_dir, &[1], false, false);
    drop(held);
    perms.set_readonly(false);
    fs::set_permissions(&index_path, perms).unwrap();

    let error = result.unwrap_err();
    let save_error = error
        .strip_prefix(
            "Deleted 1 backup. 1 backup could not be deleted. \
             The backup index could not be saved: ",
        )
        .unwrap_or_else(|| panic!("unexpected error: {error}"));
    assert!(!save_error.is_empty());
}

/// Requirement: a batch delete that deletes no backup does not write the index.
/// Not redundant: covers a batch in which every candidate fails.
#[cfg(windows)]
#[test]
fn test_batch_delete_with_no_deleted_backup_writes_no_index() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let folders = noted_backups(save_dir, 0..1);
    let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);
    fs::remove_file(&index_path).unwrap();
    let held = hold_backup(&folders[0]);

    let result = delete_backups_batch(save_dir, &[1], false, false);
    drop(held);

    assert_eq!(
        result,
        Err("Deleted 0 backups. 1 backup could not be deleted.".to_string())
    );
    assert!(!index_path.exists());
}

/// Requirement: a batch delete that matches no backup does not write the index.
/// Not redundant: needs no held file, so it runs on every platform.
#[test]
fn test_batch_delete_that_matches_nothing_writes_no_index() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    noted_backups(save_dir, 0..1);
    let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);
    fs::remove_file(&index_path).unwrap();

    assert_eq!(delete_backups_batch(save_dir, &[2], false, false), Ok(0));
    assert!(!index_path.exists());
}

/// Tests that restore returns an error when the index file cannot be written.
///
/// Uses OS-level read-only enforcement. On Unix this is ineffective when the process
/// runs as root, so the test is skipped on that platform to avoid a false green.
#[test]
#[cfg_attr(
    unix,
    ignore = "set_readonly is not enforced for root processes on Unix"
)]
#[expect(
    clippy::permissions_set_readonly_false,
    reason = "test cleanup restores write access before assertions; Windows-only path"
)]
fn test_persist_failure_propagates_from_restore() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let game_number = 2;
    let main_sav = save_dir.join("gamesave_2.sav");
    let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);

    {
        let mut f = File::create(&main_sav).unwrap();
        writeln!(f, "original").unwrap();
    }
    let older_backup = perform_backup_for_game(save_dir, game_number, 100)
        .unwrap()
        .unwrap();
    assert!(index_path.exists());

    // A newer backup, so that the restore of the older one must change the index.
    write_save(&main_sav, "newer", 1);
    perform_backup_for_game(save_dir, game_number, 100).unwrap();

    let mut perms = fs::metadata(&index_path).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&index_path, perms.clone()).unwrap();

    let result = restore_backup(&older_backup, save_dir);

    perms.set_readonly(false);
    fs::set_permissions(&index_path, perms).unwrap();

    assert!(
        result.is_err(),
        "restore should return Err when index cannot be written"
    );
}

/// Writes a file and gives it a fixed modified time.
fn write_at(path: &std::path::Path, content: &str, modified: std::time::SystemTime) {
    fs::write(path, content).unwrap();
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
}

/// Builds a modified time from seconds after the Unix epoch.
fn epoch(seconds: u64) -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)
}

/// Returns the names of the entries in `.backups`, the index file excluded.
fn backup_root_entries(save_dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(save_dir.join(BACKUP_DIR_NAME))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name != INDEX_FILE_NAME)
        .collect();
    names.sort();
    names
}

/// Requirement: a backup never overwrites another one with the same modified second.
/// Not redundant: the other tests give each save its own second.
#[test]
fn test_same_second_saves_give_two_folders() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let main_sav = save_dir.join("gamesave_0.sav");

    // Equal sizes: only the fraction of the second and the content differ.
    let at_millis = |millis| epoch(1_700_000_000) + std::time::Duration::from_millis(millis);
    write_at(&main_sav, "first", at_millis(100));
    let first = perform_backup_for_game(save_dir, 0, 100).unwrap().unwrap();
    set_backup_lock(&first, true).unwrap();

    write_at(&main_sav, "other", at_millis(200));
    let second = perform_backup_for_game(save_dir, 0, 100).unwrap().unwrap();
    write_at(&main_sav, "third", at_millis(300));
    let third = perform_backup_for_game(save_dir, 0, 100).unwrap().unwrap();

    let base = first.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(second, first.with_file_name(format!("{base} (2)")));
    assert_eq!(third, first.with_file_name(format!("{base} (3)")));
    assert_eq!(
        fs::read_to_string(first.join("gamesave_0.sav")).unwrap(),
        "first"
    );
    assert!(first.join(".locked").exists());
    assert!(!second.join(".locked").exists());

    let store = BackupStore::new(save_dir).unwrap();
    assert_eq!(
        store.index.games[&0].last_backup_path,
        format!("{base} (3)")
    );

    let listed: Vec<String> = get_backups(save_dir, false, None)
        .unwrap()
        .into_iter()
        .map(|b| b.filename)
        .collect();
    assert_eq!(listed, [format!("{base} (3)"), format!("{base} (2)"), base]);
}

/// Requirement: a failed copy loses no old backup and leaves nothing behind.
/// Not redundant: no other test makes a backup fail part way.
#[test]
fn test_failed_copy_keeps_old_backup_and_leaves_no_folder() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let main_sav = save_dir.join("gamesave_0.sav");
    let bak_sav = save_dir.join("gamesave_0.sav.bak");

    write_at(&main_sav, "first", epoch(1_700_000_000));
    let first = perform_backup_for_game(save_dir, 0, 1).unwrap().unwrap();
    let before = backup_root_entries(save_dir);

    // A directory in place of the .bak file fails the second copy after the main copy.
    write_at(&main_sav, "second save", epoch(1_700_000_100));
    fs::create_dir(&bak_sav).unwrap();
    assert!(perform_backup_for_game(save_dir, 0, 1).is_err());

    assert_eq!(
        fs::read_to_string(first.join("gamesave_0.sav")).unwrap(),
        "first"
    );
    assert_eq!(backup_root_entries(save_dir), before);

    fs::remove_dir(&bak_sav).unwrap();
    let second = perform_backup_for_game(save_dir, 0, 1).unwrap().unwrap();
    assert_eq!(
        backup_root_entries(save_dir),
        [second.file_name().unwrap().to_string_lossy().into_owned()]
    );
}

/// Requirement: pruning never removes the backup that was just created, or its index entry.
/// Not redundant: only a stale listing can name the new folder as a pruning candidate.
#[test]
fn test_prune_keeps_new_backup_named_by_stale_listing() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let main_sav = save_dir.join("gamesave_0.sav");

    write_at(&main_sav, "first", epoch(1_700_000_000));
    let first = perform_backup_for_game(save_dir, 0, 1).unwrap().unwrap();
    let stale = get_backups(save_dir, true, Some(0)).unwrap();
    fs::remove_dir_all(&first).unwrap();

    write_at(&main_sav, "second save", epoch(1_700_000_000));
    let mut store = BackupStore::new(save_dir).unwrap();
    let second =
        perform_backup_for_game_internal(save_dir, &store.root, 0, &mut store.index, 1, &stale)
            .unwrap()
            .unwrap();

    assert_eq!(second, first, "the free name is reused");
    assert!(second.join("gamesave_0.sav").exists());
    assert_eq!(
        store.index.games[&0].last_backup_path,
        second.file_name().unwrap().to_string_lossy()
    );
}

/// Requirement: within one second, the later modified time is the newer backup.
/// Not redundant: the other order tests use equal instants or different seconds.
#[test]
fn test_same_second_orders_by_modified_fraction() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let at_millis = |millis| epoch(1_700_000_000) + std::time::Duration::from_millis(millis);
    let base = crate::filename_utils::format_backup_folder_name(
        0,
        &jiff::Timestamp::try_from(epoch(1_700_000_000))
            .unwrap()
            .to_zoned_datetime(crate::filename_utils::folder_name_zone()),
    );
    let reused = base.clone();
    let suffixed = format!("{base} (2)");
    for (name, millis) in [(&reused, 800), (&suffixed, 200)] {
        let folder = save_dir.join(BACKUP_DIR_NAME).join(name);
        fs::create_dir_all(&folder).unwrap();
        write_at(&folder.join("gamesave_0.sav"), "data", at_millis(millis));
    }

    let listed: Vec<String> = get_backups(save_dir, false, None)
        .unwrap()
        .into_iter()
        .map(|b| b.filename)
        .collect();
    assert_eq!(listed, [reused, suffixed]);
}

/// Requirement: a lock set after the backups were listed still protects the backup.
/// Not redundant: the other lock tests lock before the listing.
#[test]
fn test_prune_keeps_backup_locked_after_listing() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let main_sav = save_dir.join("gamesave_0.sav");

    write_at(&main_sav, "first", epoch(1_700_000_000));
    let first = perform_backup_for_game(save_dir, 0, 1).unwrap().unwrap();
    let stale = get_backups(save_dir, true, Some(0)).unwrap();
    set_backup_lock(&first, true).unwrap();

    write_at(&main_sav, "second save", epoch(1_700_000_100));
    let mut store = BackupStore::new(save_dir).unwrap();
    perform_backup_for_game_internal(save_dir, &store.root, 0, &mut store.index, 1, &stale)
        .unwrap()
        .unwrap();

    assert!(first.join("gamesave_0.sav").exists());
}

/// Requirement: a folder with a suffix works like any other backup.
/// Not redundant: covers the suffixed name through list, note, lock, restore, and delete.
#[test]
fn test_suffixed_backup_lists_locks_notes_restores_and_deletes() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let name = "Game 1 - 01-Jan-2024 10-00-00 AM (2)";
    let folder = save_dir.join(BACKUP_DIR_NAME).join(name);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("gamesave_0.sav"), "suffixed").unwrap();

    set_backup_note(save_dir, name, Some("kept".to_string())).unwrap();
    set_backup_lock(&folder, true).unwrap();
    let listed = get_backups(save_dir, false, None).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].filename, name);
    assert_eq!(listed[0].note.as_deref(), Some("kept"));
    assert!(listed[0].locked);

    restore_backup(&folder, save_dir).unwrap();
    assert_eq!(
        fs::read_to_string(save_dir.join("gamesave_0.sav")).unwrap(),
        "suffixed"
    );

    assert_eq!(
        delete_backups_batch(save_dir, &[0], false, true).unwrap(),
        1
    );
    assert!(!folder.exists());
    assert!(BackupStore::new(save_dir).unwrap().index.notes.is_empty());
}

/// Requirement: backups with an equal instant are ordered by suffix as a number.
/// Not redundant: a text order puts ` (9)` above ` (10)`.
#[test]
fn test_equal_instants_order_by_numeric_suffix() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let base = "Game 1 - 01-Jan-2024 10-00-00 AM";
    for suffix in ["", " (9)", " (10)", " (2)"] {
        let folder = save_dir
            .join(BACKUP_DIR_NAME)
            .join(format!("{base}{suffix}"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("gamesave_0.sav"), "data").unwrap();
    }

    let listed: Vec<String> = get_backups(save_dir, false, None)
        .unwrap()
        .into_iter()
        .map(|b| b.filename)
        .collect();
    let expected = [" (10)", " (9)", " (2)", ""].map(|s| format!("{base}{s}"));
    assert_eq!(listed, expected);
}

/// Gives the index file an old modified time and returns it. A later write replaces the time.
fn age_index(save_dir: &Path) -> SystemTime {
    let aged = epoch(1_600_000_000);
    File::options()
        .write(true)
        .open(save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME))
        .unwrap()
        .set_modified(aged)
        .unwrap();
    aged
}

fn index_modified(save_dir: &Path) -> SystemTime {
    fs::metadata(save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME))
        .unwrap()
        .modified()
        .unwrap()
}

/// Creates an empty folder in `.backups` and returns its path.
fn add_backup_dir(save_dir: &Path, name: &str) -> PathBuf {
    let folder = save_dir.join(BACKUP_DIR_NAME).join(name);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// Requirement: a note edit that changes nothing does not rewrite the index file.
/// Not redundant: the other note tests change the stored note.
#[test]
fn test_unchanged_note_edits_do_not_rewrite_index() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    add_backup_dir(save_dir, "kept");
    add_backup_dir(save_dir, "other");
    set_backup_note(save_dir, "kept", Some("note".to_string())).unwrap();
    let aged = age_index(save_dir);

    for (case, folder, note) in [
        ("clear a missing note", "other", None),
        ("blank a missing note", "other", Some("  ")),
        ("save the same note", "kept", Some(" note ")),
    ] {
        set_backup_note(save_dir, folder, note.map(str::to_string)).unwrap();
        assert_eq!(index_modified(save_dir), aged, "{case}");
    }
}

/// Requirement: a delete that removes no index entry does not rewrite the index file.
/// Not redundant: the other delete tests remove entries.
#[test]
fn test_deletes_without_index_entries_do_not_rewrite_index() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let folder = save_dir
        .join(BACKUP_DIR_NAME)
        .join("Game 1 - 01-Jan-2024 10-00-00 AM");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("gamesave_0.sav"), "data").unwrap();
    add_backup_dir(save_dir, "kept");
    set_backup_note(save_dir, "kept", Some("note".to_string())).unwrap();
    let aged = age_index(save_dir);

    assert_eq!(
        delete_backups_batch(save_dir, &[5], false, true).unwrap(),
        0
    );
    assert_eq!(index_modified(save_dir), aged, "batch delete");

    delete_backup(save_dir, &folder).unwrap();
    assert!(!folder.exists());
    assert_eq!(index_modified(save_dir), aged, "single delete");
}

/// Requirement: an operation that changes nothing does not create an absent index file.
/// Not redundant: the other no-op tests start with an index file.
#[test]
fn test_no_op_operations_create_no_index_file() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let folder = save_dir
        .join(BACKUP_DIR_NAME)
        .join("Game 1 - 01-Jan-2024 10-00-00 AM");
    fs::create_dir_all(&folder).unwrap();
    add_backup_dir(save_dir, "other");
    let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);

    set_backup_note(save_dir, "other", None).unwrap();
    assert!(!index_path.exists(), "clear note");

    delete_backups_batch(save_dir, &[5], false, true).unwrap();
    assert!(!index_path.exists(), "batch delete");

    delete_backup(save_dir, &folder).unwrap();
    assert!(!index_path.exists(), "single delete");
}

/// Requirement: a note edit without a backup folder is an error and does not create `.backups`.
/// Not redundant: the other note tests start with a backup folder.
#[test]
fn test_note_edit_without_backup_root_creates_nothing() {
    let dir = tempdir().unwrap();

    for note in [None, Some(" "), Some("note")] {
        let result = set_backup_note(dir.path(), "folder", note.map(str::to_string));
        assert_eq!(result, Err("Backup folder does not exist".to_string()));
    }

    assert!(!dir.path().join(BACKUP_DIR_NAME).exists());
}

/// Requirement: a note edit for a deleted backup, also one deleted after the path check of the
/// command, is an error and leaves the index file unchanged.
/// Not redundant: the other note edit errors have no index file.
#[test]
fn test_note_edit_for_deleted_backup_fails() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    add_backup_dir(save_dir, "kept");
    set_backup_note(save_dir, "kept", Some("note".to_string())).unwrap();
    let gone = add_backup_dir(save_dir, "gone");
    delete_backup(save_dir, &gone).unwrap();
    let aged = age_index(save_dir);

    for note in [Some("late"), None] {
        let result = set_backup_note(save_dir, "gone", note.map(str::to_string));
        assert_eq!(result, Err("Backup folder does not exist".to_string()));
        assert_eq!(index_modified(save_dir), aged);
    }
}

/// Returns the number of info entries that name `folder`, and fails if any entry holds `note`.
fn info_entries_naming(entries: &[(log::Level, String)], folder: &str, note: &str) -> usize {
    assert!(
        entries.iter().all(|(_, message)| !message.contains(note)),
        "note text was logged: {entries:#?}"
    );
    entries
        .iter()
        .filter(|(level, message)| *level == log::Level::Info && message.contains(folder))
        .count()
}

/// Returns the folder name of a backup path.
fn folder_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

/// Requirement: each created backup, and each backup that the limit deletes, gives one info entry
/// without note text.
/// Not redundant: no other test observes the log of a creation or of a limit deletion.
#[test]
fn test_creation_and_limit_deletion_log_each_backup_once() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let save = save_dir.join("gamesave_0.sav");
    let create =
        || crate::test_log::capture(|| perform_backup_for_game(save_dir, 0, 1).unwrap().unwrap());

    write_save(&save, "one", 0);
    let (first, entries) = create();
    let first = folder_name(&first);
    assert_eq!(info_entries_naming(&entries, &first, "private note"), 1);

    set_backup_note(save_dir, &first, Some("private note".to_string())).unwrap();
    write_save(&save, "two", 10);
    let (second, entries) = create();
    assert_eq!(
        info_entries_naming(&entries, &folder_name(&second), "private note"),
        1
    );
    assert_eq!(info_entries_naming(&entries, &first, "private note"), 1);
}

/// Requirement: a restore and a single deletion each give one info entry without note text.
/// Not redundant: the restore and delete tests do not observe the log.
#[test]
fn test_restore_and_deletion_log_the_backup_once() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    write_save(&save_dir.join("gamesave_0.sav"), "one", 0);
    let backup = perform_backup_for_game(save_dir, 0, 100).unwrap().unwrap();
    let name = folder_name(&backup);
    set_backup_note(save_dir, &name, Some("private note".to_string())).unwrap();

    let (result, entries) = crate::test_log::capture(|| restore_backup(&backup, save_dir));
    result.unwrap();
    assert_eq!(info_entries_naming(&entries, &name, "private note"), 1);

    let (result, entries) = crate::test_log::capture(|| delete_backup(save_dir, &backup));
    result.unwrap();
    assert_eq!(info_entries_naming(&entries, &name, "private note"), 1);
}

/// Requirement: a single delete of a backup with an open file fails and leaves every file, the
/// listing, and the note.
/// Not redundant: the batch tests with a held file do not check the files of the failed folder.
#[cfg(windows)]
#[test]
fn test_held_file_keeps_the_whole_backup() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let folder = noted_backups(save_dir, 0..1).remove(0);
    set_backup_lock(&folder, true).unwrap();
    let files =
        || ["gamesave_1.sav", ".hash", ".locked"].map(|name| fs::read(folder.join(name)).ok());
    let before = files();
    assert!(before.iter().all(Option::is_some));
    let aged = age_index(save_dir);
    // The save sorts after `.hash` and `.locked`, so a delete file by file removes both first.
    let held = hold_backup(&folder);

    let result = delete_backup(save_dir, &folder);
    drop(held);

    assert!(result.is_err());
    assert_eq!(files(), before);
    assert_eq!(backup_root_entries(save_dir), [folder_name(&folder)]);
    let listed = get_backups(save_dir, false, None).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].note.as_deref(), Some("note 0"));
    assert_eq!(index_modified(save_dir), aged);
}

/// Requirement: the limit deletes the other old backups when one cannot be deleted, logs that one,
/// and keeps only its index entries.
/// Not redundant: the other limit tests delete every candidate.
#[test]
fn test_backup_limit_continues_after_a_failed_folder() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let folders = noted_backups(save_dir, 0..3);
    let listed = get_backups(save_dir, true, None).unwrap();
    // A file at the listed path fails on every platform. The newest backup is deleted first.
    fs::remove_dir_all(&folders[2]).unwrap();
    fs::write(&folders[2], "not a folder").unwrap();
    let mut index = BackupStore::new(save_dir).unwrap().index;

    let (_, entries) = crate::test_log::capture(|| enforce_backup_limit(1, 1, &listed, &mut index));

    assert!(!folders[0].exists() && !folders[1].exists());
    assert!(folders[2].exists());
    let failed = folder_name(&folders[2]);
    assert_eq!(index.notes.keys().collect::<Vec<_>>(), [&failed]);
    assert_eq!(index.games[&1].last_backup_path, failed);
    assert!(
        entries
            .iter()
            .any(|(level, message)| *level == log::Level::Error && message.contains(&failed))
    );
}

/// Maps a copy of a system DLL from `folder` as an image. No handle stays open, so `folder` can be
/// renamed, but the file cannot be deleted until the returned module is freed.
#[cfg(windows)]
fn map_undeletable_file(folder: &Path) -> MappedImage {
    use std::os::windows::ffi::OsStrExt;

    const LOAD_LIBRARY_AS_IMAGE_RESOURCE: u32 = 0x20;
    let system_root = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    // `!` sorts before the backup files, so a delete fails before it removes one of them.
    let copy = folder.join("!mapped.dll");
    fs::copy(system_root.join("System32").join("version.dll"), &copy).unwrap();
    let wide: Vec<u16> = copy.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` is nul-terminated, and the image is mapped as data, so no code of it runs.
    let module = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        )
    };
    assert!(!module.is_null(), "{}", std::io::Error::last_os_error());
    MappedImage(module)
}

#[cfg(windows)]
struct MappedImage(*mut std::ffi::c_void);

#[cfg(windows)]
impl Drop for MappedImage {
    fn drop(&mut self) {
        // SAFETY: the module comes from `LoadLibraryExW` and is freed once.
        unsafe { FreeLibrary(self.0) };
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(
        name: *const u16,
        file: *mut std::ffi::c_void,
        flags: u32,
    ) -> *mut std::ffi::c_void;
    fn FreeLibrary(module: *mut std::ffi::c_void) -> i32;
}

/// Requirement: a delete that stops after the rename reports success and prunes the index, and its
/// leftover is not listed and is removed at a later app start.
/// Not redundant: the other leftover tests make their folders by hand and do not delete a backup.
#[cfg(windows)]
#[test]
fn test_delete_interrupted_after_rename_leaves_a_removable_leftover() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let folder = noted_backups(save_dir, 0..1).remove(0);
    let mapped = map_undeletable_file(&folder);

    let (result, entries) = crate::test_log::capture(|| delete_backup(save_dir, &folder));

    assert_eq!(result, Ok(()));
    let levels: Vec<_> = entries.iter().map(|(level, _)| *level).collect();
    assert!(levels.contains(&log::Level::Warn) && !levels.contains(&log::Level::Error));
    let index = BackupStore::new(save_dir).unwrap().index;
    assert!(index.notes.is_empty() && index.games.is_empty());
    assert!(get_backups(save_dir, false, None).unwrap().is_empty());
    let leftover = backup_root_entries(save_dir).remove(0);
    let own_prefix = format!(".staging-{}-", std::process::id());
    let counter = leftover.strip_prefix(&own_prefix).unwrap();
    drop(mapped);

    // A later app start runs under another process id.
    let backup_root = save_dir.join(BACKUP_DIR_NAME);
    let later = format!(".staging-{}-{counter}", std::process::id() + 1);
    fs::rename(backup_root.join(&leftover), backup_root.join(later)).unwrap();
    remove_stale_staging_dirs(&backup_root);

    assert!(backup_root_entries(save_dir).is_empty());
}

const SLOT_BACKUP: &str = "Game 1 - 01-Jan-2024 10-00-00 AM";

/// Builds a save folder with one slot 1 backup that holds `files`.
fn save_dir_with_slot_backup(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempdir().unwrap();
    let folder = dir.path().join(BACKUP_DIR_NAME).join(SLOT_BACKUP);
    fs::create_dir_all(&folder).unwrap();
    for (name, content) in files {
        fs::write(folder.join(name), content).unwrap();
    }
    (dir, folder)
}

/// Returns the name and content of each file in the save folder, `.backups` excluded.
fn live_files(save_dir: &Path) -> std::collections::BTreeMap<String, String> {
    fs::read_dir(save_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read_to_string(path).unwrap())
        })
        .collect()
}

fn files(entries: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
    entries
        .iter()
        .map(|(name, content)| (name.to_string(), content.to_string()))
        .collect()
}

/// Requirement: a restore replaces only the files of the selected slot that the backup holds.
/// Not redundant: the other restore tests use backups without stray files and with a live `.bak`
/// that the backup replaces.
#[test]
fn test_restore_replaces_only_the_selected_slot() {
    let (dir, folder) = save_dir_with_slot_backup(&[
        ("gamesave_0.sav", "backup"),
        ("gamesave_2.sav", "stray"),
        ("gamesave_2.sav.bak", "stray bak"),
    ]);
    let save_dir = dir.path();
    for (name, content) in [
        ("gamesave_0.sav", "live"),
        ("gamesave_0.sav.bak", "live bak"),
        ("gamesave_2.sav", "other"),
        ("gamesave_2.sav.bak", "other bak"),
    ] {
        fs::write(save_dir.join(name), content).unwrap();
    }

    restore_backup(&folder, save_dir).unwrap();

    assert_eq!(
        live_files(save_dir),
        files(&[
            ("gamesave_0.sav", "backup"),
            ("gamesave_0.sav.bak", "live bak"),
            ("gamesave_2.sav", "other"),
            ("gamesave_2.sav.bak", "other bak"),
        ])
    );
}

/// Requirement: a restore of a backup without a main save fails and changes no live file.
/// Not redundant: no other test restores a backup that lacks the main save.
#[test]
fn test_restore_without_main_save_changes_nothing() {
    let (dir, folder) = save_dir_with_slot_backup(&[("gamesave_0.sav.bak", "backup bak")]);
    let save_dir = dir.path();
    let live = [
        ("gamesave_0.sav", "live"),
        ("gamesave_0.sav.bak", "live bak"),
    ];
    for (name, content) in live {
        fs::write(save_dir.join(name), content).unwrap();
    }

    assert!(restore_backup(&folder, save_dir).is_err());

    assert_eq!(live_files(save_dir), files(&live));
}

/// Requirement: a failed copy changes no live file and leaves no temporary file.
/// Not redundant: no other test makes a copy of a restore fail.
#[test]
fn test_restore_failed_copy_changes_nothing() {
    let (dir, folder) = save_dir_with_slot_backup(&[
        ("gamesave_0.sav", "backup"),
        ("gamesave_0.sav.bak", "backup bak"),
    ]);
    let save_dir = dir.path();
    let live = [
        ("gamesave_0.sav", "live"),
        ("gamesave_0.sav.bak", "live bak"),
    ];
    for (name, content) in live {
        fs::write(save_dir.join(name), content).unwrap();
    }
    let second = folder.join("gamesave_0.sav.bak");

    // Windows: a locked file opens but cannot be read, so the temporary file of this copy exists.
    #[cfg(windows)]
    let _held = {
        let file = File::open(&second).unwrap();
        file.lock().unwrap();
        file
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&second, fs::Permissions::from_mode(0o000)).unwrap();
    }

    assert!(restore_backup(&folder, save_dir).is_err());

    assert_eq!(live_files(save_dir), files(&live));
}

/// Requirement: a failed rename of the main save is tried again, then returns an error and leaves no
/// temporary file. The `.bak` is renamed first, so it already holds the backup content.
/// Not redundant: the failed copy test stops before any rename.
#[test]
fn test_restore_failed_main_rename_leaves_no_temp_file() {
    let (dir, folder) = save_dir_with_slot_backup(&[
        ("gamesave_0.sav", "backup"),
        ("gamesave_0.sav.bak", "backup bak"),
    ]);
    let save_dir = dir.path();
    fs::write(save_dir.join("gamesave_0.sav.bak"), "live bak").unwrap();
    let main = save_dir.join("gamesave_0.sav");
    // Windows: a file that is held without delete sharing cannot be replaced.
    #[cfg(windows)]
    let _held = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ_AND_WRITE: u32 = 0x1 | 0x2;
        fs::write(&main, "live").unwrap();
        File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ_AND_WRITE)
            .open(&main)
            .unwrap()
    };
    // Elsewhere: a directory at the main path cannot be replaced by a file.
    #[cfg(not(windows))]
    fs::create_dir(&main).unwrap();

    #[cfg(windows)]
    let start = std::time::Instant::now();
    assert!(restore_backup(&folder, save_dir).is_err());

    // The rename is tried 10 times, 50 ms apart. A slow runner only adds time.
    #[cfg(windows)]
    assert!(start.elapsed() >= Duration::from_millis(400));
    #[cfg(not(windows))]
    assert!(main.is_dir());
    let expected = if cfg!(windows) {
        files(&[
            ("gamesave_0.sav", "live"),
            ("gamesave_0.sav.bak", "backup bak"),
        ])
    } else {
        files(&[("gamesave_0.sav.bak", "backup bak")])
    };
    assert_eq!(live_files(save_dir), expected);
}

/// Requirement: a restored save keeps the modified time of the backup file and is writable, also
/// when the backup file is read-only.
/// Not redundant: the other restore tests read file content only.
#[test]
fn test_restore_keeps_modified_time_and_writable_save() {
    let (dir, folder) = save_dir_with_slot_backup(&[]);
    let save_dir = dir.path();
    let source = folder.join("gamesave_0.sav");
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    write_at(&source, "backup", modified);
    let original = fs::metadata(&source).unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&source, read_only).unwrap();

    let result = restore_backup(&folder, save_dir);

    fs::set_permissions(&source, original).unwrap();
    result.unwrap();
    let restored = fs::metadata(save_dir.join("gamesave_0.sav")).unwrap();
    assert_eq!(restored.modified().unwrap(), modified);
    assert!(!restored.permissions().readonly());
}

/// Requirement: a `.bak` entry that is not a file is skipped, and the main save is restored.
/// Not redundant: the other restore tests hold a `.bak` file or no `.bak` entry.
#[test]
fn test_restore_skips_a_bak_folder() {
    let (dir, folder) = save_dir_with_slot_backup(&[("gamesave_0.sav", "backup")]);
    let save_dir = dir.path();
    fs::create_dir(folder.join("gamesave_0.sav.bak")).unwrap();
    fs::write(save_dir.join("gamesave_0.sav.bak"), "live bak").unwrap();

    restore_backup(&folder, save_dir).unwrap();

    assert_eq!(
        live_files(save_dir),
        files(&[
            ("gamesave_0.sav", "backup"),
            ("gamesave_0.sav.bak", "live bak"),
        ])
    );
}

/// Creates a file symlink. Returns false when the platform denies it. CI always sets `CI`, and a
/// denied link there fails the test instead of skipping it.
fn try_link_file(original: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let created = std::os::unix::fs::symlink(original, link).is_ok();
    #[cfg(windows)]
    let created = std::os::windows::fs::symlink_file(original, link).is_ok();
    if !created {
        assert!(
            std::env::var_os("CI").is_none(),
            "file link creation must work on CI"
        );
        eprintln!("SKIPPED: file link creation denied on this machine; CI runs this test");
    }
    created
}

/// Requirement: a live save that links to an existing file stays a link, through a chain too, and
/// the target file gets the restored content. A dangling link reads as the restored content.
/// Not redundant: the other restore tests replace regular files.
#[test]
fn test_restore_writes_through_linked_live_saves() {
    let (dir, folder) = save_dir_with_slot_backup(&[
        ("gamesave_0.sav", "backup"),
        ("gamesave_0.sav.bak", "backup bak"),
    ]);
    let save_dir = dir.path();
    let elsewhere = tempdir().unwrap();
    let main_target = elsewhere.path().join("main");
    let bak_target = elsewhere.path().join("bak");
    let middle = elsewhere.path().join("middle");
    fs::write(&main_target, "live").unwrap();
    fs::write(&bak_target, "live bak").unwrap();
    let main_link = save_dir.join("gamesave_0.sav");
    let bak_link = save_dir.join("gamesave_0.sav.bak");
    if !try_link_file(&main_target, &main_link)
        || !try_link_file(&bak_target, &middle)
        || !try_link_file(&middle, &bak_link)
    {
        return;
    }

    restore_backup(&folder, save_dir).unwrap();

    for link in [&main_link, &bak_link, &middle] {
        assert!(fs::symlink_metadata(link).unwrap().is_symlink());
    }
    assert_eq!(fs::read_to_string(&main_target).unwrap(), "backup");
    assert_eq!(fs::read_to_string(&bak_target).unwrap(), "backup bak");
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 3);

    fs::remove_file(&bak_target).unwrap();
    restore_backup(&folder, save_dir).unwrap();
    assert_eq!(fs::read_to_string(&bak_link).unwrap(), "backup bak");
}

/// Requirement: a restore into a save folder that cannot be resolved fails as an invalid path.
/// Not redundant: the other rejection tests use an existing save folder.
#[test]
fn test_restore_rejects_a_missing_save_folder() {
    let (dir, folder) = save_dir_with_slot_backup(&[("gamesave_0.sav", "backup")]);

    let result = restore_backup(&folder, &dir.path().join("missing"));

    assert_eq!(result, Err("Invalid save path".to_string()));
}

/// Requirement: a restore of the backup that the index already records does not write the index,
/// also when the file has no `notes` key.
/// Not redundant: the other restore tests change the recorded entry or do not observe the file.
#[test]
fn test_restore_of_the_recorded_backup_does_not_write_the_index() {
    let (dir, folder) = save_dir_with_slot_backup(&[(".hash", "recorded")]);
    let save_dir = dir.path();
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    write_at(&folder.join("gamesave_0.sav"), "backup", modified);
    let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);
    let earlier_format = format!(
        r#"{{"games":{{"0":{{"last_hash":"recorded","last_source_size":6,"last_source_modified":1600000000000000000,"last_backup_path":"{SLOT_BACKUP}"}}}}}}"#
    );
    write_at(&index_path, &earlier_format, modified);

    restore_backup(&folder, save_dir).unwrap();

    assert_eq!(fs::read_to_string(&index_path).unwrap(), earlier_format);
    assert_eq!(
        fs::metadata(&index_path).unwrap().modified().unwrap(),
        modified
    );
}

/// Reads every file below `dir`, keyed by path.
fn file_snapshot(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(file_snapshot(&path));
        } else {
            files.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
    files
}

/// Requirement: a note edit with an index that one read cannot get returns an error and keeps the
/// old notes.
/// Not redundant: the other note tests read the index without a failure.
#[test]
fn test_note_edit_with_unreadable_index_keeps_old_notes() {
    let dir = tempdir().unwrap();
    let save_dir = dir.path();
    let folders = noted_backups(save_dir, 0..2);
    let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);
    let before = fs::read(&index_path).unwrap();

    let result = {
        let _fail = failing_reads::inject(&index_path, 0, 1);
        set_backup_note(save_dir, &folder_name(&folders[0]), Some("new".to_string()))
    };

    let error = result.expect_err("the edit must fail");
    assert!(
        error.contains("backup index could not be read"),
        "unexpected error: {error}"
    );
    assert_eq!(fs::read(&index_path).unwrap(), before);
}

/// Requirement: restore, delete, batch delete, lock change, and listing with an unreadable index
/// return the error before they change a file.
/// Not redundant: the note test covers only the operation that already loads before its change.
#[test]
fn test_operations_with_unreadable_index_change_no_file() {
    type Operation = fn(&Path, &[PathBuf]) -> Result<(), String>;
    let operations: [(&str, Operation); 6] = [
        ("restore", |save_dir, folders| {
            restore_backup(&folders[0], save_dir)
        }),
        ("delete", |save_dir, folders| {
            delete_backup(save_dir, &folders[0])
        }),
        ("batch delete", |save_dir, _| {
            delete_backups_batch(save_dir, &[1], false, true).map(|_| ())
        }),
        ("lock", |_, folders| set_backup_lock(&folders[0], true)),
        ("unlock", |_, folders| set_backup_lock(&folders[1], false)),
        ("list", |save_dir, _| {
            get_backups(save_dir, false, None).map(|_| ())
        }),
    ];

    for (name, operation) in operations {
        let dir = tempdir().unwrap();
        let save_dir = dir.path();
        let folders = noted_backups(save_dir, 0..2);
        set_backup_lock(&folders[1], true).unwrap();
        let before = file_snapshot(save_dir);
        let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);

        let result = {
            let _fail = failing_reads::inject(&index_path, 0, 1);
            operation(save_dir, &folders)
        };

        let error = result.expect_err(name);
        assert!(
            error.contains("backup index could not be read"),
            "{name}: {error}"
        );
        assert_eq!(file_snapshot(save_dir), before, "{name}");
    }
}

/// Requirement: a failed check of `.backups` is an error, not an empty list or an empty batch
/// delete.
/// Not redundant: the other unreadable tests fail the index, not the folder.
#[test]
fn test_unreadable_backup_folder_is_not_empty() {
    let dir = tempdir().unwrap();
    // A NUL byte makes the check fail on every platform.
    let save_dir = dir.path().join("bad\0name");

    assert!(get_backups(&save_dir, false, None).is_err());
    assert!(get_backups_for_games(&save_dir, false, &HashSet::from([0])).is_err());
    assert!(delete_backups_batch(&save_dir, &[0], false, true).is_err());
}

/// Requirement: a `.backups` that is gone when it is listed is an error, not an empty list. The full
/// list stays empty for a save folder that never had one.
/// Not redundant: the unreadable folder test fails the check of a folder, not a missing folder.
#[test]
fn test_listing_a_missing_backup_folder_is_an_error() {
    let dir = tempdir().unwrap();

    assert!(get_backups_for_games(dir.path(), false, &HashSet::from([0])).is_err());
    assert!(get_backups(dir.path(), false, None).unwrap().is_empty());
}

/// Requirement: restore and delete save only an index that they read after the file work. When that
/// read fails, the error says that the work was done and the index was not updated.
/// Not redundant: the other unreadable tests fail the read before the file work.
#[test]
fn test_unreadable_index_after_file_work_is_not_saved() {
    type Operation = fn(&Path, &Path) -> Result<(), String>;
    type Done = fn(&Path, &Path) -> bool;
    let operations: [(&str, Operation, Done); 2] = [
        (
            "restored",
            |save_dir, folder| restore_backup(folder, save_dir),
            |save_dir, _| fs::read_to_string(save_dir.join("gamesave_1.sav")).unwrap() == "v0\n",
        ),
        (
            "deleted",
            |save_dir, folder| delete_backup(save_dir, folder),
            |_, folder| !folder.exists(),
        ),
    ];

    for (done_word, operation, is_done) in operations {
        let dir = tempdir().unwrap();
        let save_dir = dir.path();
        let folders = noted_backups(save_dir, 0..2);
        let index_path = save_dir.join(BACKUP_DIR_NAME).join(INDEX_FILE_NAME);
        let before = fs::read(&index_path).unwrap();

        let result = {
            let _fail = failing_reads::inject(&index_path, 1, 1);
            operation(save_dir, &folders[0])
        };

        let error = result.expect_err(done_word);
        assert!(
            error.contains(&format!(
                "was {done_word}, but the backup index was not updated"
            )) && !error.contains("again"),
            "{error}"
        );
        assert!(is_done(save_dir, &folders[0]), "{done_word}");
        assert_eq!(fs::read(&index_path).unwrap(), before, "{done_word}");
    }
}
