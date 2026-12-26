// ITD ODD Save Manager by andromarces

use crate::atomic_file::{load_json, write_atomic};
use crate::commands::run_blocking;
use crate::watcher::FileWatcher;
use crate::MonitorInvalidator;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard};
use tauri::{AppHandle, Manager, State};

/// Configuration structure for the application.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AppConfig {
    /// The user-configured path to the game's save directory or file.
    pub save_path: Option<String>,
    /// Whether to automatically launch the game when the app starts.
    #[serde(default)]
    pub auto_launch_game: bool,
    /// Whether to automatically close the app when the game exits.
    #[serde(default)]
    pub auto_close: bool,
    /// Maximum number of backups to keep per game.
    #[serde(default = "default_max_backups")]
    pub max_backups_per_game: usize,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            save_path: None,
            auto_launch_game: false,
            auto_close: false,
            max_backups_per_game: default_max_backups(),
        }
    }
}

fn default_max_backups() -> usize {
    100
}

/// State wrapper for the application configuration.
pub struct ConfigState(pub Mutex<AppConfig>);

/// Resolves the path to the configuration file.
pub(crate) fn get_config_path() -> PathBuf {
    std::env::current_exe()
        .map(|p| config_path_for_exe(&p))
        .unwrap_or_else(|_| PathBuf::from("config.json"))
}

/// Derives the configuration file path from an executable path.
fn config_path_for_exe(exe_path: &Path) -> PathBuf {
    let config_name = exe_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| format!("{stem}.config.json"))
        .unwrap_or_else(|| "config.json".to_string());

    exe_path
        .parent()
        .unwrap_or(Path::new("."))
        .join(config_name)
}

/// Loads configuration from a specific file path.
pub fn load_config_from_path(path: &Path) -> AppConfig {
    log::info!("Loading configuration from: {:?}", path);
    match load_json(path, "Configuration") {
        Some(config) => {
            log::info!("Configuration loaded successfully");
            config
        }
        None => AppConfig::default(),
    }
}

/// Validates if the provided string is a valid path (file or directory).
///
/// If the path itself does not exist, it only accepts it if it looks like a file
/// (has an extension) and its parent directory exists.
fn is_valid_path(path: &str) -> bool {
    let p = Path::new(path);
    if p.exists() {
        return true;
    }
    // Only accept non-existent file paths if parent exists
    if let Some(parent) = p.parent() {
        if parent.exists() {
            // Heuristic: if it has an extension, treat as file path
            return p.extension().is_some();
        }
    }
    false
}

/// Retrieves the current application configuration.
///
/// # Returns
///
/// * `Result<AppConfig, String>` - The current configuration or an error message.
#[tauri::command(rename_all = "snake_case")]
pub async fn get_config(state: State<'_, ConfigState>) -> Result<AppConfig, String> {
    log::info!("Retrieving configuration");
    state.0.lock().map(|config| config.clone()).map_err(|e| {
        log::error!("Failed to access configuration state: {}", e);
        "Failed to access configuration state".to_string()
    })
}

fn lock_config(config_state: &ConfigState) -> Result<MutexGuard<'_, AppConfig>, String> {
    config_state.0.lock().map_err(|e| {
        log::error!("Failed to acquire lock on configuration state: {}", e);
        "Failed to acquire lock on configuration state".to_string()
    })
}

/// Locks, clones, mutates, saves to the given path, then updates in-memory state.
/// Memory is only updated after a successful disk write, so a write failure
/// leaves both disk and memory at the previous value.
pub(crate) fn update_config_with_path(
    config_state: &ConfigState,
    config_path: &Path,
    mutator: impl FnOnce(&mut AppConfig),
) -> Result<(), String> {
    let mut config_guard = lock_config(config_state)?;

    let mut new_config = config_guard.clone();
    mutator(&mut new_config);

    save_config_to_path(&new_config, config_path)?;

    *config_guard = new_config;
    Ok(())
}

/// Restores the previous watcher after a failed path swap. If the previous path cannot be
/// watched, no watcher runs. The configured path is never changed.
fn rollback_watcher(watcher: &FileWatcher, old_save_path: Option<&str>) {
    match old_save_path {
        // A failed start leaves no watcher running.
        Some(old_path) => {
            if let Err(e) = watcher.start(PathBuf::from(old_path)) {
                log::error!("Failed to restore previous watcher: {}", e);
            }
        }
        None => watcher.stop(),
    }
}

/// Atomically replaces the watched path and persists the new value to `config_path`.
///
/// Step 1: starts the new watcher. Step 2: persists the config. If either step fails, the
/// configured path keeps its previous value, the new path is not watched, and
/// `rollback_watcher` restores the previous watcher when that path can be watched.
pub(crate) fn replace_watcher_path(
    config_state: &ConfigState,
    watcher: &FileWatcher,
    new_path: PathBuf,
    new_path_str: String,
    config_path: &Path,
) -> Result<(), String> {
    let _path_change = watcher.lock_path_changes();
    let old_save_path = lock_config(config_state)?.save_path.clone();

    if let Err(e) = watcher.start(new_path) {
        log::error!("Failed to start watcher for new path: {}", e);
        rollback_watcher(watcher, old_save_path.as_deref());
        return Err(format!(
            "Configuration path accepted, but failed to start monitoring. Error: {}",
            e
        ));
    }

    if let Err(e) = update_config_with_path(config_state, config_path, |config| {
        config.save_path = Some(new_path_str);
    }) {
        log::error!("Failed to persist new save path: {}", e);
        rollback_watcher(watcher, old_save_path.as_deref());
        return Err(e);
    }

    Ok(())
}

/// Starts the watcher on the configured save path. No configured path is not an error.
///
/// A configured path that does not exist is an error, and the path stays configured.
pub(crate) fn start_configured_watcher(
    config_state: &ConfigState,
    watcher: &FileWatcher,
) -> Result<(), String> {
    let _path_change = watcher.lock_path_changes();
    let save_path = lock_config(config_state)?.save_path.clone();
    let Some(path) = save_path.map(PathBuf::from) else {
        return Ok(());
    };
    watcher
        .start(path)
        .inspect_err(|e| log::warn!("Failed to start the watcher: {}", e))
}

/// Persists the game settings and publishes the backup limit to the watcher, without starting,
/// stopping, or restarting it.
///
/// Returns whether `auto_close` was enabled before the change.
pub(crate) fn apply_game_settings(
    config_state: &ConfigState,
    watcher: &FileWatcher,
    config_path: &Path,
    auto_launch_game: bool,
    auto_close: bool,
    max_backups_per_game: usize,
) -> Result<bool, String> {
    let mut auto_close_was_enabled = false;
    update_config_with_path(config_state, config_path, |config| {
        auto_close_was_enabled = config.auto_close;
        config.auto_launch_game = auto_launch_game;
        config.auto_close = auto_close;
        config.max_backups_per_game = max_backups_per_game;
    })?;

    // Published under the config lock, so the last publish always matches the config.
    let config = lock_config(config_state)?;
    watcher.set_limit(config.max_backups_per_game);

    Ok(auto_close_was_enabled)
}

/// Sets the save path in the configuration, persists it, and updates the watcher.
///
/// Normalizes the input path to a directory. If a file path is provided,
/// its parent directory is used.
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
        // Validate using the refined rule (path exists OR non-existent file with existing parent)
        if !is_valid_path(&path) {
            log::warn!("Validation failed: Path (or its parent) does not exist or is an invalid directory entry");
            return Err(
                "The provided path must exist, or be a new file path within an existing directory."
                    .to_string(),
            );
        }

        let path_buf = PathBuf::from(&path);

        // Normalize to directory using shared helper
        let final_path = crate::filename_utils::normalize_to_directory(&path_buf)
            .map_err(|e| format!("Invalid path: {}", e))?;

        let final_path_str = final_path.to_string_lossy().to_string();
        log::info!("Normalized save path to: {}", final_path_str);

        replace_watcher_path(
            &app.state::<ConfigState>(),
            &app.state::<FileWatcher>(),
            final_path,
            final_path_str.clone(),
            &get_config_path(),
        )?;

        Ok(final_path_str)
    })
    .await
}

/// Signals the monitor invalidator when `auto_close` transitions from enabled to disabled.
///
/// No-op for all other transition combinations (`false→false`, `false→true`, `true→true`).
pub(crate) fn signal_invalidator_if_disabled(
    was_enabled: bool,
    now_enabled: bool,
    invalidator: &MonitorInvalidator,
) {
    if was_enabled && !now_enabled {
        invalidator.0.store(true, Ordering::Relaxed);
    }
}

/// Sets the game launch and auto-close settings.
///
/// When `auto_close` transitions from enabled to disabled, signals the process
/// monitor via `MonitorInvalidator` to clear any stale game-running state.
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
        let auto_close_was_enabled = apply_game_settings(
            &app.state::<ConfigState>(),
            &app.state::<FileWatcher>(),
            &get_config_path(),
            auto_launch_game,
            auto_close,
            max_backups_per_game,
        )?;
        signal_invalidator_if_disabled(
            auto_close_was_enabled,
            auto_close,
            &app.state::<MonitorInvalidator>(),
        );
        Ok(())
    })
    .await
}

/// Serializes and writes the configuration to a specific path. A file that already holds the
/// serialized bytes is not written again.
pub(crate) fn save_config_to_path(config: &AppConfig, path: &Path) -> Result<(), String> {
    let json = serde_json::to_string_pretty(config).map_err(|e| {
        log::error!("Failed to serialize config: {}", e);
        format!("Failed to serialize config: {}", e)
    })?;

    // Compared with the file, not with memory: the file can be absent, damaged, or stale.
    if std::fs::read(path).is_ok_and(|existing| existing == json.as_bytes()) {
        return Ok(());
    }

    write_atomic::<AppConfig>(path, json.as_bytes()).map_err(|e| {
        log::error!("Failed to write config file: {}", e);
        format!("Failed to write config file: {}", e)
    })?;

    log::info!("Configuration saved successfully to {:?}", path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::fs::File;
    use std::io::Write;
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::Mutex;
    use std::time::{Duration, UNIX_EPOCH};
    use tempfile::tempdir;

    fn make_config_state(save_path: Option<&str>) -> ConfigState {
        ConfigState(Mutex::new(AppConfig {
            save_path: save_path.map(|s| s.to_string()),
            ..AppConfig::default()
        }))
    }

    /// Tests that the AppConfig struct serializes to the expected JSON format.
    #[test]
    fn test_app_config_serialization() {
        let config = AppConfig {
            save_path: Some("C:\\Test".to_string()),
            auto_launch_game: true,
            auto_close: true,
            max_backups_per_game: 50,
        };
        let json = serde_json::to_string(&config).unwrap();
        // Field order depends on struct definition or serde implementation.
        // Check if it contains the fields.
        assert!(json.contains(r#""save_path":"C:\\Test""#));
        assert!(json.contains(r#""auto_launch_game":true"#));
        assert!(json.contains(r#""auto_close":true"#));
        assert!(json.contains(r#""max_backups_per_game":50"#));
    }

    /// Tests that the default configuration has expected values.
    #[test]
    fn test_app_config_default() {
        let config = AppConfig::default();
        assert!(config.save_path.is_none());
        assert!(!config.auto_launch_game);
        assert!(!config.auto_close);
        assert_eq!(config.max_backups_per_game, 100);
    }

    /// Tests that an invalid path string returns false.
    #[test]
    fn test_validate_path_invalid() {
        assert!(!is_valid_path("::invalid::path::??"));
    }

    /// Tests that a valid directory path returns true.
    #[test]
    fn test_validate_path_valid_dir() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let path_str = temp_dir.path().to_string_lossy().to_string();
        assert!(is_valid_path(&path_str));
    }

    /// Tests that a non-existent file path with an existing parent returns true.
    #[test]
    fn test_validate_path_non_existent_file_with_parent() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let future_file = temp_dir.path().join("future.sav");
        let path_str = future_file.to_string_lossy().to_string();
        assert!(is_valid_path(&path_str));
    }

    /// Tests that a non-existent directory path returns false.
    #[test]
    fn test_validate_path_non_existent_dir_with_parent() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let future_dir = temp_dir.path().join("future_dir");
        // No extension, should be treated as directory
        let path_str = future_dir.to_string_lossy().to_string();
        assert!(!is_valid_path(&path_str));
    }

    /// Tests that a valid file path returns true.
    #[test]
    fn test_validate_path_valid_file() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let file_path = temp_dir.path().join("test.sav");
        File::create(&file_path).unwrap();
        let path_str = file_path.to_string_lossy().to_string();
        assert!(is_valid_path(&path_str));
    }

    /// Tests loading configuration from an existing file.
    #[test]
    fn test_load_config_from_path_existing() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let config_path = temp_dir.path().join("config.json");
        let config = AppConfig {
            save_path: Some("TestPath".to_string()),
            auto_launch_game: true,
            auto_close: false,
            max_backups_per_game: 200,
        };
        let json = serde_json::to_string(&config).unwrap();
        fs::write(&config_path, json).expect("failed to write config");

        let loaded = load_config_from_path(&config_path);
        assert_eq!(loaded.save_path, Some("TestPath".to_string()));
        assert!(loaded.auto_launch_game);
        assert!(!loaded.auto_close);
        assert_eq!(loaded.max_backups_per_game, 200);
    }

    /// Tests loading configuration from a missing file returns default.
    #[test]
    fn test_load_config_from_path_missing() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let config_path = temp_dir.path().join("missing.json");

        let loaded = load_config_from_path(&config_path);
        assert!(loaded.save_path.is_none());
        assert!(!loaded.auto_launch_game);
        assert!(!loaded.auto_close);
        assert_eq!(loaded.max_backups_per_game, 100);
    }

    /// Tests that a corrupt config loads defaults, and a later save preserves the damaged bytes.
    #[test]
    fn test_corrupt_config_is_preserved_on_save() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let config_path = temp_dir.path().join("config.json");
        fs::write(&config_path, "{\"save_path\": ").unwrap();

        let loaded = load_config_from_path(&config_path);
        assert!(loaded.save_path.is_none());
        assert_eq!(
            fs::read_to_string(&config_path).unwrap(),
            "{\"save_path\": "
        );

        save_config_to_path(&loaded, &config_path).unwrap();
        let preserved: Vec<_> = fs::read_dir(temp_dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p != &config_path)
            .collect();
        assert_eq!(preserved.len(), 1);
        assert_eq!(
            fs::read_to_string(&preserved[0]).unwrap(),
            "{\"save_path\": "
        );
    }

    /// Tests that a saved config round-trips through the atomic writer.
    #[test]
    fn test_save_config_round_trip() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let config_path = temp_dir.path().join("config.json");
        let config = AppConfig {
            save_path: Some("RoundTrip".to_string()),
            ..AppConfig::default()
        };
        save_config_to_path(&config, &config_path).unwrap();
        assert_eq!(
            load_config_from_path(&config_path).save_path,
            Some("RoundTrip".to_string())
        );
        assert!(!temp_dir.path().join("config.json.tmp").exists());
    }

    /// Tests that the config path mirrors the executable name.
    #[test]
    fn test_config_path_for_exe_mirrors_name() {
        let exe_path = PathBuf::from("C:/Apps/ITD ODD Save Manager.exe");
        let expected = exe_path
            .parent()
            .expect("missing parent")
            .join("ITD ODD Save Manager.config.json");

        let resolved = config_path_for_exe(&exe_path);

        assert_eq!(resolved, expected);
    }

    /// Verifies a successful replace_watcher_path call updates config and starts the watcher.
    #[test]
    fn test_replace_watcher_path_success() {
        let temp = tempdir().unwrap();
        let save_dir = temp.path().join("saves");
        fs::create_dir_all(&save_dir).unwrap();
        let config_path = temp.path().join("config.json");

        let cs = make_config_state(None);
        let watcher = FileWatcher::new(100);

        let result = replace_watcher_path(
            &cs,
            &watcher,
            save_dir.clone(),
            save_dir.to_string_lossy().to_string(),
            &config_path,
        );

        assert!(result.is_ok());
        let persisted = load_config_from_path(&config_path);
        assert_eq!(
            persisted.save_path,
            Some(save_dir.to_string_lossy().to_string())
        );

        watcher.stop();
    }

    /// Verifies that replace_watcher_path returns an error and leaves config unchanged
    /// when the new path does not exist and there was no previous watcher.
    #[test]
    fn test_replace_watcher_path_fails_no_prior_path() {
        let temp = tempdir().unwrap();
        let config_path = temp.path().join("config.json");
        let nonexistent = temp.path().join("does_not_exist");

        let cs = make_config_state(None);
        let watcher = FileWatcher::new(100);

        let result = replace_watcher_path(
            &cs,
            &watcher,
            nonexistent,
            "does_not_exist".to_string(),
            &config_path,
        );

        assert!(result.is_err());
        // Config file should not have been written
        assert!(!config_path.exists());
        // In-memory save_path should remain None
        assert!(cs.0.lock().unwrap().save_path.is_none());
    }

    /// Verifies that replace_watcher_path restores the previous watcher when the new
    /// path does not exist, leaving config on-disk and in-memory at the old value.
    #[test]
    fn test_replace_watcher_path_rolls_back_to_previous_watcher() {
        let temp = tempdir().unwrap();
        let old_save_dir = temp.path().join("old_saves");
        let nonexistent = temp.path().join("new_saves_missing");
        fs::create_dir_all(&old_save_dir).unwrap();
        let config_path = temp.path().join("config.json");

        // Seed the config file with the old path
        let initial_config = AppConfig {
            save_path: Some(old_save_dir.to_string_lossy().to_string()),
            ..AppConfig::default()
        };
        save_config_to_path(&initial_config, &config_path).unwrap();

        let cs = make_config_state(Some(&old_save_dir.to_string_lossy()));
        let watcher = FileWatcher::new(100);
        // Start the watcher on the old path so there is a prior active watcher
        watcher
            .start(old_save_dir.clone())
            .expect("initial watcher start failed");

        let result = replace_watcher_path(
            &cs,
            &watcher,
            nonexistent,
            "new_saves_missing".to_string(),
            &config_path,
        );

        assert!(result.is_err());
        // On-disk config should still hold the old path
        let persisted = load_config_from_path(&config_path);
        assert_eq!(
            persisted.save_path,
            Some(old_save_dir.to_string_lossy().to_string())
        );
        // In-memory config should still hold the old path
        assert_eq!(
            cs.0.lock().unwrap().save_path,
            Some(old_save_dir.to_string_lossy().to_string())
        );

        watcher.stop();
    }

    /// Counts the callbacks of a watcher on a channel.
    fn watcher_with_callback(limit: usize) -> (FileWatcher, Receiver<()>) {
        let watcher = FileWatcher::new(limit);
        let (tx, rx) = channel();
        watcher.set_on_backup(move || {
            let _ = tx.send(());
        });
        (watcher, rx)
    }

    /// Writes a save file with a fixed modified time, so two writes never share one.
    fn write_save(dir: &Path, content: &str, secs: u64) {
        let file = File::create(dir.join("gamesave_0.sav")).unwrap();
        (&file).write_all(content.as_bytes()).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(secs))
            .unwrap();
    }

    const CALLBACK_BOUND: Duration = Duration::from_secs(20);

    /// Requirement: the backup callback set once at setup fires for a backup made after
    /// `replace_watcher_path`, also on a first run with no configured path.
    /// Not redundant: no other test observes the callback.
    #[test]
    fn test_callback_fires_after_replace_watcher_path_on_first_run() {
        let temp = tempdir().unwrap();
        let save_dir = temp.path().join("saves");
        fs::create_dir_all(&save_dir).unwrap();
        write_save(&save_dir, "one", 1_700_000_000);
        let cs = make_config_state(None);
        let (watcher, backups) = watcher_with_callback(100);

        replace_watcher_path(
            &cs,
            &watcher,
            save_dir.clone(),
            save_dir.to_string_lossy().to_string(),
            &temp.path().join("config.json"),
        )
        .unwrap();

        backups
            .recv_timeout(CALLBACK_BOUND)
            .expect("no callback after the path change");
        watcher.stop();
    }

    /// Requirement: a new backup limit applies to the next batch of the running watcher, and
    /// setting it neither starts nor restarts a watcher.
    /// Not redundant: no other test changes the limit of a running watcher.
    #[test]
    fn test_new_limit_applies_to_next_batch_without_restart() {
        let temp = tempdir().unwrap();
        let watched = temp.path().join("watched");
        let configured = temp.path().join("configured");
        fs::create_dir_all(&watched).unwrap();
        fs::create_dir_all(&configured).unwrap();
        write_save(&watched, "one", 1_700_000_000);
        let config_path = temp.path().join("config.json");
        let cs = make_config_state(None);
        let (watcher, backups) = watcher_with_callback(100);
        replace_watcher_path(
            &cs,
            &watcher,
            watched.clone(),
            watched.to_string_lossy().to_string(),
            &config_path,
        )
        .unwrap();
        backups
            .recv_timeout(CALLBACK_BOUND)
            .expect("no callback for the initial scan");

        // A restart would move the watcher to this path.
        cs.0.lock().unwrap().save_path = Some(configured.to_string_lossy().to_string());
        apply_game_settings(&cs, &watcher, &config_path, false, false, 1).unwrap();
        write_save(&watched, "second", 1_700_000_100);

        backups
            .recv_timeout(CALLBACK_BOUND)
            .expect("the running watcher made no backup");
        watcher.stop();
        let kept = crate::backup::get_backups(&watched, true, Some(0)).unwrap();
        assert_eq!(kept.len(), 1, "the new limit did not apply");
    }

    /// Requirement: changing the limit while the save folder is missing keeps `save_path`.
    /// Not redundant: no other test changes settings with a missing folder.
    #[test]
    fn test_limit_change_with_missing_folder_keeps_save_path() {
        let temp = tempdir().unwrap();
        let config_path = temp.path().join("config.json");
        let missing = temp.path().join("missing").to_string_lossy().to_string();
        let cs = make_config_state(Some(&missing));
        let watcher = FileWatcher::new(100);

        let result = apply_game_settings(&cs, &watcher, &config_path, false, false, 5);

        assert_eq!(result, Ok(false));
        let in_memory = cs.0.lock().unwrap().clone();
        for config in [in_memory, load_config_from_path(&config_path)] {
            assert_eq!(config.save_path.as_ref(), Some(&missing));
            assert_eq!(config.max_backups_per_game, 5);
        }
    }

    /// Requirement: saving settings that equal memory persists them when the file is absent.
    /// Not redundant: no other test has memory and disk differ before a save.
    #[test]
    fn test_unchanged_settings_persist_when_file_is_absent() {
        let temp = tempdir().unwrap();
        let config_path = temp.path().join("config.json");
        let cs = make_config_state(Some("kept"));
        let watcher = FileWatcher::new(100);

        apply_game_settings(&cs, &watcher, &config_path, false, false, 100).unwrap();

        assert_eq!(
            load_config_from_path(&config_path).save_path,
            Some("kept".to_string())
        );
    }

    /// Requirement: saving settings that the file already holds writes nothing.
    /// Not redundant: no other test covers a no-op config write.
    #[test]
    fn test_unchanged_settings_write_nothing() {
        let temp = tempdir().unwrap();
        let config_path = temp.path().join("config.json");
        let cs = make_config_state(None);
        let watcher = FileWatcher::new(100);
        save_config_to_path(&AppConfig::default(), &config_path).unwrap();
        let seeded = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        File::options()
            .write(true)
            .open(&config_path)
            .unwrap()
            .set_modified(seeded)
            .unwrap();

        apply_game_settings(&cs, &watcher, &config_path, false, false, 100).unwrap();

        assert_eq!(
            fs::metadata(&config_path).unwrap().modified().unwrap(),
            seeded
        );
    }

    /// Requirement: initialization fails for a configured path that does not exist, a file
    /// path in an existing folder included, and succeeds with no configured path.
    /// Not redundant: no other test covers initialization.
    #[test]
    fn test_start_configured_watcher_rejects_missing_path() {
        let temp = tempdir().unwrap();
        let watcher = FileWatcher::new(100);

        assert_eq!(
            start_configured_watcher(&make_config_state(None), &watcher),
            Ok(())
        );
        for name in ["missing", "missing.sav"] {
            let path = temp.path().join(name).to_string_lossy().to_string();
            let cs = make_config_state(Some(&path));
            let error = start_configured_watcher(&cs, &watcher)
                .expect_err("a missing path must be an error");
            assert!(!error.contains("window not yet visible"));
            assert_eq!(cs.0.lock().unwrap().save_path, Some(path));
        }
    }

    /// Requirement: a Set Path that fails on the new folder keeps the previous save path, also
    /// when the previous folder is missing.
    /// Not redundant: the other rollback test has a previous folder that exists.
    #[test]
    fn test_failed_set_path_keeps_missing_previous_path_when_new_folder_is_missing() {
        for old_name in ["saves.v2", "saves"] {
            let temp = tempdir().unwrap();
            let config_path = temp.path().join("config.json");
            let old = temp.path().join(old_name).to_string_lossy().to_string();
            let cs = make_config_state(Some(&old));
            save_config_to_path(&cs.0.lock().unwrap(), &config_path).unwrap();
            let new_dir = temp.path().join("new_missing");

            let result = replace_watcher_path(
                &cs,
                &FileWatcher::new(100),
                new_dir,
                "new_missing".to_string(),
                &config_path,
            );

            assert!(result.is_err());
            assert_eq!(cs.0.lock().unwrap().save_path.as_ref(), Some(&old));
            assert_eq!(
                load_config_from_path(&config_path).save_path.as_ref(),
                Some(&old)
            );
        }
    }

    /// Requirement: a Set Path that fails on the config write keeps the previous save path, also
    /// when the previous folder is missing.
    /// Not redundant: no other test fails the config write of a path change.
    #[test]
    fn test_failed_set_path_keeps_missing_previous_path_when_config_write_fails() {
        let temp = tempdir().unwrap();
        let new_dir = temp.path().join("new_saves");
        fs::create_dir_all(&new_dir).unwrap();
        let old = temp.path().join("saves.v2").to_string_lossy().to_string();
        let cs = make_config_state(Some(&old));
        let watcher = FileWatcher::new(100);

        let result = replace_watcher_path(
            &cs,
            &watcher,
            new_dir.clone(),
            new_dir.to_string_lossy().to_string(),
            // The folder of the config file does not exist, so the write fails.
            &temp.path().join("no_such_dir").join("config.json"),
        );
        watcher.stop();

        assert!(result.is_err());
        assert_eq!(cs.0.lock().unwrap().save_path, Some(old));
    }

    /// Verifies the invalidator is signaled when auto_close transitions true to false.
    #[test]
    fn test_signal_invalidator_set_on_disable() {
        use crate::MonitorInvalidator;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let inv = MonitorInvalidator(Arc::new(AtomicBool::new(false)));
        signal_invalidator_if_disabled(true, false, &inv);
        assert!(inv.0.load(Ordering::Relaxed));
    }

    /// Verifies the monitor-side swap clears the signal and returns the prior value.
    #[test]
    fn test_signal_invalidator_swap_clears_and_returns_true() {
        use crate::MonitorInvalidator;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let inv = MonitorInvalidator(Arc::new(AtomicBool::new(false)));
        signal_invalidator_if_disabled(true, false, &inv);
        // Simulate the monitor's swap call
        assert!(inv.0.swap(false, Ordering::Relaxed));
        assert!(!inv.0.load(Ordering::Relaxed));
    }

    /// Verifies the invalidator is not signaled when auto_close was already disabled.
    #[test]
    fn test_signal_invalidator_no_op_false_to_false() {
        use crate::MonitorInvalidator;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let inv = MonitorInvalidator(Arc::new(AtomicBool::new(false)));
        signal_invalidator_if_disabled(false, false, &inv);
        assert!(!inv.0.load(Ordering::Relaxed));
    }

    /// Verifies the invalidator is not signaled when auto_close is being enabled.
    #[test]
    fn test_signal_invalidator_no_op_false_to_true() {
        use crate::MonitorInvalidator;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let inv = MonitorInvalidator(Arc::new(AtomicBool::new(false)));
        signal_invalidator_if_disabled(false, true, &inv);
        assert!(!inv.0.load(Ordering::Relaxed));
    }

    /// Verifies the invalidator is not signaled when auto_close remains enabled.
    #[test]
    fn test_signal_invalidator_no_op_true_to_true() {
        use crate::MonitorInvalidator;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let inv = MonitorInvalidator(Arc::new(AtomicBool::new(false)));
        signal_invalidator_if_disabled(true, true, &inv);
        assert!(!inv.0.load(Ordering::Relaxed));
    }
}
