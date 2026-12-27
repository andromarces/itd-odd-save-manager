use crate::backup::{self, BackupInfo, verify_backup_path};
use crate::config::{self, AppConfig, ConfigState, read_config, start_configured_watcher};
use crate::game_manager::{self, MonitorInvalidator};
use crate::save_paths;
use crate::steam_launch::{self, SteamAccount, SteamLaunch};
use crate::watcher::FileWatcher;
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager, Runtime, State, async_runtime};

/// Extracts the configured save path without holding the mutex across blocking work.
fn extract_save_path(state: &ConfigState) -> Result<Option<PathBuf>, String> {
    Ok(read_config(state)?.save_path.map(PathBuf::from))
}

/// Runs blocking work on the blocking thread pool and surfaces join errors.
pub(crate) async fn run_blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| format!("Blocking task join error: {}", e))?
}

/// The backups of the configured save folder, with the path they were listed from.
#[derive(Serialize)]
pub struct BackupList {
    save_path: Option<PathBuf>,
    backups: Vec<BackupInfo>,
}

/// Tauri command to list available backups for the configured save path.
#[tauri::command(rename_all = "snake_case")]
pub async fn get_backups_command(state: State<'_, ConfigState>) -> Result<BackupList, String> {
    let save_path = extract_save_path(&state)?;

    run_blocking(move || {
        let backups = match &save_path {
            Some(path) => backup::get_backups(path, false, None)?,
            None => Vec::new(),
        };
        Ok(BackupList { save_path, backups })
    })
    .await
}

/// Tauri command to restore a specific backup to the configured save directory.
#[tauri::command(rename_all = "snake_case")]
pub async fn restore_backup_command(
    state: State<'_, ConfigState>,
    backup_path: String,
) -> Result<(), String> {
    let save_path =
        extract_save_path(&state)?.ok_or_else(|| "Save path not configured".to_string())?;

    run_blocking(move || backup::restore_backup(Path::new(&backup_path), &save_path)).await
}

/// Tauri command to toggle the lock status of a backup.
#[tauri::command(rename_all = "snake_case")]
pub async fn toggle_backup_lock_command(
    state: State<'_, ConfigState>,
    backup_path: String,
    locked: bool,
) -> Result<(), String> {
    let save_path =
        extract_save_path(&state)?.ok_or_else(|| "Save path not configured".to_string())?;

    run_blocking(move || {
        let verified_path = verify_backup_path(&save_path, Path::new(&backup_path))?;
        backup::set_backup_lock(&verified_path, locked)
    })
    .await
}

/// Tauri command to set or update a note for a backup.
#[tauri::command(rename_all = "snake_case")]
pub async fn set_backup_note_command(
    state: State<'_, ConfigState>,
    backup_path: String,
    note: Option<String>,
) -> Result<(), String> {
    let save_path =
        extract_save_path(&state)?.ok_or_else(|| "Save path not configured".to_string())?;

    run_blocking(move || set_note_for_backup(&save_path, Path::new(&backup_path), note)).await
}

/// Stores a note for a backup folder of the configured save path.
fn set_note_for_backup(
    save_path: &Path,
    backup_path: &Path,
    note: Option<String>,
) -> Result<(), String> {
    let verified_path = verify_backup_path(save_path, backup_path)?;
    let folder_name = verified_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    backup::set_backup_note(save_path, &folder_name, note)
}

/// Tauri command to delete a specific backup.
#[tauri::command(rename_all = "snake_case")]
pub async fn delete_backup_command(
    state: State<'_, ConfigState>,
    backup_path: String,
) -> Result<(), String> {
    let save_path =
        extract_save_path(&state)?.ok_or_else(|| "Save path not configured".to_string())?;

    run_blocking(move || backup::delete_verified_backup(&save_path, Path::new(&backup_path))).await
}

/// Tauri command to batch delete backups.
#[tauri::command(rename_all = "snake_case")]
pub async fn batch_delete_backups_command(
    state: State<'_, ConfigState>,
    save_path: String,
    game_numbers: Vec<u32>,
    keep_latest: bool,
    delete_locked: bool,
) -> Result<usize, String> {
    let configured = extract_save_path(&state)?;

    run_blocking(move || {
        delete_batch_for_listed_path(
            configured,
            &save_path,
            &game_numbers,
            keep_latest,
            delete_locked,
        )
    })
    .await
}

/// Batch deletes backups, only when `listed_save_path` is exactly the configured save path.
fn delete_batch_for_listed_path(
    configured: Option<PathBuf>,
    listed_save_path: &str,
    game_numbers: &[u32],
    keep_latest: bool,
    delete_locked: bool,
) -> Result<usize, String> {
    let save_path = configured.ok_or_else(|| "Save path not configured".to_string())?;
    if save_path.as_os_str() != listed_save_path {
        return Err(
            "The save path changed after the backups were listed. Nothing was deleted.".to_string(),
        );
    }

    backup::delete_backups_batch(&save_path, game_numbers, keep_latest, delete_locked)
}

/// Command to initialize the watcher from the frontend.
#[tauri::command(rename_all = "snake_case")]
pub async fn init_watcher(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main")
        && !window.is_visible().unwrap_or(false)
    {
        return Err("Watcher initialization deferred: window not yet visible".to_string());
    }

    run_blocking(move || {
        start_configured_watcher(&app.state::<ConfigState>(), &app.state::<FileWatcher>())
    })
    .await
}

/// Returns the detected save directory of the game, as a list of zero or one path.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn detect_steam_save_paths() -> Vec<String> {
    save_paths::detect_steam_save_paths().await
}

/// Reports whether auto-detection is supported on this platform.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn is_auto_detection_supported() -> bool {
    save_paths::is_auto_detection_supported()
}

/// Retrieves the current application configuration. An error if the settings file was not read
/// at startup.
///
/// # Returns
///
/// * `Result<AppConfig, String>` - The current configuration or an error message.
#[tauri::command(rename_all = "snake_case")]
pub async fn get_config(state: State<'_, ConfigState>) -> Result<AppConfig, String> {
    log::info!("Retrieving configuration");
    config::read_config(&state)
}

/// Sets the save path in the configuration, persists it, and updates the watcher.
///
/// An existing file, or a missing path with an extension, stands for its parent. A bare file name,
/// or a result that is not an existing folder, is an error, and the saved path does not change.
///
/// # Arguments
///
/// * `path` - The user-provided path string.
///
/// # Returns
///
/// * `Result<String, String>` - The normalized path string on success, or an error message.
#[tauri::command(rename_all = "snake_case")]
pub async fn set_save_path(app: AppHandle, path: String) -> Result<String, String> {
    log::info!("Attempting to set save path to: {}", path);

    run_blocking(move || {
        config::apply_save_path(
            &app.state::<ConfigState>(),
            &app.state::<FileWatcher>(),
            &config::get_config_path(),
            &path,
        )
    })
    .await
}

/// Sets the game launch and auto-close settings.
///
/// A change of `auto_close` signals the process monitor (see `config::signal_monitor`).
///
/// # Arguments
///
/// * `auto_launch_game` - Enable/disable auto-launch.
/// * `auto_close` - Enable/disable auto-close.
/// * `max_backups_per_game` - The limit for backups per game.
#[tauri::command(rename_all = "snake_case")]
pub async fn set_game_settings(
    app: AppHandle,
    auto_launch_game: bool,
    auto_close: bool,
    max_backups_per_game: usize,
) -> Result<(), String> {
    log::info!(
        "Setting game settings: auto_launch={}, auto_close={}, max_backups={}",
        auto_launch_game,
        auto_close,
        max_backups_per_game
    );

    run_blocking(move || {
        let auto_close_was_enabled = config::apply_game_settings(
            &app.state::<ConfigState>(),
            &app.state::<FileWatcher>(),
            &config::get_config_path(),
            auto_launch_game,
            auto_close,
            max_backups_per_game,
        )?;
        config::signal_monitor(
            auto_close_was_enabled,
            auto_close,
            &app.state::<MonitorInvalidator>(),
        );
        Ok(())
    })
    .await
}

/// Initiates game launch via Steam protocol.
#[tauri::command(rename_all = "snake_case")]
pub async fn launch_game<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    game_manager::launch_game(app).await
}

/// Lists the Steam accounts of this computer, the last used one first.
#[tauri::command(rename_all = "snake_case")]
pub async fn get_steam_accounts() -> Result<Vec<SteamAccount>, String> {
    run_blocking(steam_launch::accounts).await
}

/// Reads whether Steam starts this app with the game for `account`.
#[tauri::command(rename_all = "snake_case")]
pub async fn get_steam_launch(account: String) -> Result<SteamLaunch, String> {
    run_blocking(move || steam_launch::get(&account)).await
}

/// Sets or clears the Steam launch option of `account`, and returns the state that Steam then has.
#[tauri::command(rename_all = "snake_case")]
pub async fn set_steam_launch(account: String, enabled: bool) -> Result<SteamLaunch, String> {
    run_blocking(move || steam_launch::set(&account, enabled)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::BACKUP_DIR_NAME;
    use std::thread;

    /// Verifies that blocking work is dispatched to a different thread than the caller.
    #[test]
    fn run_blocking_executes_on_different_thread() {
        let caller_thread = thread::current().id();
        let worker_thread = tauri::async_runtime::block_on(async {
            run_blocking(|| Ok(thread::current().id())).await
        })
        .expect("Blocking task should complete successfully");

        assert_ne!(
            caller_thread, worker_thread,
            "Blocking work should not execute on the caller thread"
        );
    }

    /// Requirement: backup commands of a session with an unread settings file return that cause, not
    /// an empty list or "Save path not configured".
    /// Not redundant: the settings tests do not cover the save path of the backup commands.
    #[test]
    fn save_path_of_unread_settings_is_an_error() {
        let state = ConfigState(std::sync::Mutex::new(crate::config::AppConfig {
            file_unreadable: true,
            ..Default::default()
        }));

        let error = extract_save_path(&state).unwrap_err();

        assert!(error.contains("settings file could not be read"), "{error}");
    }

    const VALID_FOLDER: &str = "Game 1 - 01-Jan-2024 10-00-00 AM";

    /// Builds a save folder that holds one game 1 backup.
    fn save_folder_with_backup(root: &Path, name: &str) -> PathBuf {
        use std::fs;
        let save_path = root.join(name);
        let backup = save_path.join(BACKUP_DIR_NAME).join(VALID_FOLDER);
        fs::create_dir_all(&backup).expect("failed to create backup dir");
        fs::write(backup.join("gamesave_0.sav"), name).expect("failed to write save file");
        save_path
    }

    /// Reads every file below a directory, keyed by path.
    fn snapshot(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let mut files = std::collections::BTreeMap::new();
        for entry in std::fs::read_dir(dir).expect("failed to read dir") {
            let path = entry.expect("failed to read entry").path();
            if path.is_dir() {
                files.extend(snapshot(&path));
            } else {
                let bytes = std::fs::read(&path).expect("failed to read file");
                files.insert(path, bytes);
            }
        }
        files
    }

    /// Requirement: a batch delete bound to a save path other than the configured one deletes
    /// nothing. Not redundant: the batch delete tests in `backup` use a single save folder.
    #[test]
    fn batch_delete_with_another_save_path_deletes_nothing() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let listed = save_folder_with_backup(temp_dir.path(), "a");
        let configured = save_folder_with_backup(temp_dir.path(), "b");
        set_note_for_backup(
            &configured,
            &configured.join(BACKUP_DIR_NAME).join(VALID_FOLDER),
            Some("keep".to_string()),
        )
        .expect("failed to write index");
        let before = snapshot(temp_dir.path());
        let listed = listed.to_str().expect("temp path must be UTF-8");

        for configured in [Some(configured.clone()), None] {
            delete_batch_for_listed_path(configured, listed, &[0], false, true)
                .expect_err("delete must be rejected");
            assert_eq!(snapshot(temp_dir.path()), before);
        }
    }

    /// Requirement: a batch delete bound to the configured save path deletes there only.
    /// Not redundant: guards the rejection above against refusing every delete.
    #[test]
    fn batch_delete_with_the_configured_save_path_deletes() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let configured = save_folder_with_backup(temp_dir.path(), "a");
        let other = save_folder_with_backup(temp_dir.path(), "b");
        let other_before = snapshot(&other);
        let listed = configured
            .to_str()
            .expect("temp path must be UTF-8")
            .to_string();

        let deleted =
            delete_batch_for_listed_path(Some(configured.clone()), &listed, &[0], false, true)
                .expect("delete must succeed");

        assert_eq!(deleted, 1);
        assert!(!configured.join(BACKUP_DIR_NAME).join(VALID_FOLDER).exists());
        assert_eq!(snapshot(&other), other_before);
    }

    /// Requirement: a note for a backup outside the configured folder is rejected, also when the
    /// configured folder holds the same folder name. Not redundant: `verify_backup_path` tests
    /// do not show that the note command runs the check.
    #[test]
    fn note_for_backup_outside_configured_folder_is_rejected() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let listed = save_folder_with_backup(temp_dir.path(), "a");
        let configured = save_folder_with_backup(temp_dir.path(), "b");
        let before = snapshot(temp_dir.path());

        set_note_for_backup(
            &configured,
            &listed.join(BACKUP_DIR_NAME).join(VALID_FOLDER),
            Some("wrong folder".to_string()),
        )
        .expect_err("note must be rejected");

        assert_eq!(snapshot(temp_dir.path()), before);
    }

    /// Requirement: a note for a listed backup path is stored under the folder name that the list
    /// reads. Not redundant: the note tests in `backup` pass a folder name, not a path.
    #[test]
    fn note_for_listed_backup_path_appears_in_the_list() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let save_path = save_folder_with_backup(temp_dir.path(), "a");
        let listed = backup::get_backups(&save_path, false, None).expect("failed to list");

        set_note_for_backup(
            &save_path,
            Path::new(&listed[0].path),
            Some("kept".to_string()),
        )
        .expect("note must be stored");

        let relisted = backup::get_backups(&save_path, false, None).expect("failed to list");
        assert_eq!(relisted[0].note.as_deref(), Some("kept"));
    }
}
