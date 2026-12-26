// ITD ODD Save Manager by andromarces

mod atomic_file;
mod backup;
mod commands;
mod config;
pub mod filename_utils;
mod game_manager;
mod logger;
mod save_paths;
mod startup_log;
#[cfg(test)]
mod test_log;
mod tray;
mod watcher;
mod window;
mod wrapper_launch;

use config::{AppConfig, ConfigState};
#[cfg(target_os = "windows")]
use startup_log::startup_log;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;
use tauri::{Emitter, Manager, async_runtime};
use tauri_plugin_notification::NotificationExt;
use watcher::FileWatcher;
use window::show_main_window;

/// Signals the process monitor to invalidate its game-running state, and wakes it.
///
/// The flag is written to `true` by `set_game_settings` when `auto_close` transitions from
/// enabled to disabled. Read and cleared atomically by the monitor loop before
/// each scan, ensuring `game_was_running` is never stale across a disable event.
/// The other fields hold a wake that no wait has used yet.
#[derive(Default)]
pub struct MonitorInvalidator(pub Arc<AtomicBool>, Mutex<bool>, Condvar);

impl MonitorInvalidator {
    /// Ends the current `wait`, or the next one if none runs.
    pub(crate) fn wake(&self) {
        let Self(_, woken, signal) = self;
        *woken.lock().unwrap_or_else(PoisonError::into_inner) = true;
        signal.notify_one();
    }

    /// Blocks until a `wake`, at most for `timeout`, and uses up that wake.
    pub(crate) fn wait(&self, timeout: Duration) {
        let Self(_, woken, signal) = self;
        let guard = woken.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut guard, _) = signal
            .wait_timeout_while(guard, timeout, |woken| !*woken)
            .unwrap_or_else(PoisonError::into_inner);
        *guard = false;
    }
}

/// Initializes the configuration, performing auto-detection if necessary.
///
/// Runs before the logger exists, so it returns its log messages for `startup_log::replay`.
fn bootstrap_config(config_path: &Path) -> (AppConfig, Vec<startup_log::Message>) {
    startup_log::capture(|| {
        #[cfg(target_os = "windows")]
        let mut config = config::load_config_from_path(config_path);
        #[cfg(not(target_os = "windows"))]
        let config = config::load_config_from_path(config_path);

        // Auto-detect save path if not set (Windows only)
        #[cfg(target_os = "windows")]
        if config.save_path.is_none()
            && !config.file_unreadable
            && let Some(path) = save_paths::detect_windows_local_save_path()
        {
            let path_str = path.to_string_lossy().to_string();
            startup_log!(Info, "Auto-detected save path: {}", path_str);
            config.save_path = Some(path_str);
            if let Err(e) = config::save_config_to_path(&config, config_path) {
                startup_log!(Error, "Failed to save auto-detected config: {}", e);
            }
        }

        config
    })
}

/// Keeps folder names on the Windows clock: `jiff` reads `TZ` before the zone of Windows. A process
/// that the app starts after this call does not inherit `TZ`.
#[cfg(windows)]
fn ignore_tz_variable() {
    // SAFETY: on Windows, the environment can be changed while other threads run.
    unsafe { std::env::remove_var("TZ") };
}

/// Runs the Tauri application entry point.
pub fn run() {
    // Check for wrapper mode (Steam Launch Options: "Manager.exe" %command%). First, so that the
    // wrapped game inherits the environment unchanged.
    let launched_via_wrapper = wrapper_launch::maybe_launch_from_wrapper_args();

    // Before a thread starts and before the first use of `jiff`.
    #[cfg(windows)]
    ignore_tz_variable();

    let (startup_tx, startup_rx) = std::sync::mpsc::channel();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .manage(MonitorInvalidator::default())
        .setup(move |app| {
            // Logger setup. A log that cannot be created must not stop the app.
            if let Err(e) = logger::register(app.handle()) {
                wrapper_launch::debug_output(&format!("Failed to set up the log: {e}"));
            }
            let (startup_messages, auto_launch_game) = startup_rx.try_recv()?;
            startup_log::replay(startup_messages);

            // Set before the frontend can start the watcher.
            let app_handle = app.handle().clone();
            app.state::<FileWatcher>().set_on_backup(move || {
                if let Err(e) = app_handle.emit("backups-updated", ()) {
                    log::error!("Failed to emit backups-updated event: {}", e);
                }
            });

            // Tray setup
            tray::create_tray(app.handle())?;

            // Start Game Monitor
            game_manager::start_monitor(app.handle().clone());

            // Auto Launch Game if enabled (skip if already launched via wrapper)
            if auto_launch_game && !launched_via_wrapper {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(1));
                    if let Err(e) = async_runtime::block_on(game_manager::launch_game(handle)) {
                        log::warn!("Failed to auto-launch the game: {}", e);
                    }
                });
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();

                match window.hide() {
                    Ok(_) => {
                        if let Err(e) = window
                            .app_handle()
                            .notification()
                            .builder()
                            .title("ITD ODD Save Manager")
                            .body("App minimized into the tray")
                            .show()
                        {
                            log::warn!("Failed to show the tray notification: {}", e);
                        }
                    }
                    Err(e) => {
                        log::error!("Failed to hide window: {}", e);
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            save_paths::detect_steam_save_paths,
            save_paths::is_auto_detection_supported,
            config::get_config,
            config::set_save_path,
            config::set_game_settings,
            commands::get_backups_command,
            commands::restore_backup_command,
            commands::toggle_backup_lock_command,
            commands::set_backup_note_command,
            commands::delete_backup_command,
            commands::batch_delete_backups_command,
            commands::init_watcher,
            game_manager::launch_game
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application");

    // The settings are read after `build`, where the single-instance plugin ends a second instance,
    // and their state is managed before `run`, which creates the windows that can call a command.
    let (config, startup_messages) = bootstrap_config(&config::get_config_path());
    let auto_launch_game = config.auto_launch_game;
    app.manage(FileWatcher::new(config.max_backups_per_game));
    app.manage(ConfigState(std::sync::Mutex::new(config)));
    // The setup hook holds the receiver, and fails if nothing was sent.
    let _ = startup_tx.send((startup_messages, auto_launch_game));
    app.run(|_, _| {});
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use save_paths::tests::with_userprofile;

    /// Requirement: on Windows, `TZ` does not change the zone of folder names.
    /// Not redundant: no other test starts with a `TZ` value that differs from the Windows zone.
    ///
    /// A new process is necessary: the environment is global state, and `jiff` caches the zone.
    #[test]
    fn time_zone_variable_does_not_change_the_zone() {
        const CHILD: &str = "ITD_EXPECTED_TIMESTAMP";
        const NAME: &str = "Game 1 - 15-Jan-2026 12-00-00 PM";

        let noon_in = |zone| {
            jiff::civil::date(2026, 1, 15)
                .at(12, 0, 0, 0)
                .to_zoned_datetime(zone)
                .unwrap()
                .timestamp()
        };

        if let Ok(expected) = std::env::var(CHILD) {
            ignore_tz_variable();
            // The system zone shows `TZ` also when folder names use a fixed offset.
            let system = noon_in(jiff::tz::TimeZone::system());
            assert_eq!(system.to_string(), expected);
            let parsed = filename_utils::parse_backup_folder_name(NAME).unwrap();
            let zone = filename_utils::folder_name_zone();
            assert_eq!(parsed.timestamp.timestamp(), noon_in(zone));
            return;
        }

        // The zone of Windows, read without any environment variable.
        let zone = jiff::tz::TimeZone::try_system_with_tz_env(None).unwrap();
        let expected = noon_in(zone).to_string();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::time_zone_variable_does_not_change_the_zone",
            ])
            .env(CHILD, expected)
            // No zone has the offset +11:15, so this differs on every machine.
            .env("TZ", "<+1115>-11:15")
            .status()
            .unwrap();
        assert!(status.success(), "the child read another zone");
    }

    #[test]
    fn bootstrap_config_detects_and_saves_path() {
        use std::fs;

        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let mock_profile = temp_dir.path().join("UserProfile");
        let config_path = temp_dir.path().join("config.json");

        let expected_save_path = mock_profile
            .join("AppData")
            .join("LocalLow")
            .join("PikPok")
            .join("IntoTheDeadOurDarkestDays");
        fs::create_dir_all(&expected_save_path).expect("failed to create mock save dir");

        let (config, _) = with_userprofile(&mock_profile, || bootstrap_config(&config_path));

        assert_eq!(
            config.save_path,
            Some(expected_save_path.to_string_lossy().to_string())
        );

        let saved_config = config::load_config_from_path(&config_path);
        assert_eq!(
            saved_config.save_path,
            Some(expected_save_path.to_string_lossy().to_string())
        );
    }

    #[test]
    fn bootstrap_config_does_not_override_existing_path() {
        use std::fs;

        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let config_path = temp_dir.path().join("config.json");

        let existing_config = AppConfig {
            save_path: Some("C:\\Custom\\Path".to_string()),
            ..Default::default()
        };
        config::save_config_to_path(&existing_config, &config_path)
            .expect("failed to save setup config");

        let mock_profile = temp_dir.path().join("UserProfile");
        let detected_path = mock_profile.join("AppData/LocalLow/PikPok/IntoTheDeadOurDarkestDays");
        fs::create_dir_all(&detected_path).expect("failed to create mock save dir");

        let (config, _) = with_userprofile(&mock_profile, || bootstrap_config(&config_path));

        assert_eq!(config.save_path, Some("C:\\Custom\\Path".to_string()));
    }

    /// Returns whether `entries` holds exactly the expected levels and message prefixes, in order.
    fn assert_entries(entries: &[(log::Level, String)], expected: &[(log::Level, &str)]) {
        assert!(
            entries.len() == expected.len()
                && entries
                    .iter()
                    .zip(expected)
                    .all(|((level, message), (want, prefix))| {
                        level == want && message.starts_with(prefix)
                    }),
            "unexpected entries: {entries:#?}"
        );
    }

    /// Requirement: a damaged settings file gives an error entry after the logger exists, also when
    /// auto-detection then rewrites the file, and each startup message reaches the log once.
    /// Not redundant: the other bootstrap tests do not observe the messages.
    #[test]
    fn bootstrap_config_returns_each_message_of_a_damaged_file_once() {
        use log::Level::{Error, Info};

        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let mock_profile = temp_dir.path().join("UserProfile");
        let config_path = temp_dir.path().join("config.json");
        std::fs::create_dir_all(
            mock_profile.join("AppData/LocalLow/PikPok/IntoTheDeadOurDarkestDays"),
        )
        .expect("failed to create mock save dir");
        std::fs::write(&config_path, "{trunc").expect("failed to write damaged config");

        let ((_, messages), early) = test_log::capture(|| {
            with_userprofile(&mock_profile, || bootstrap_config(&config_path))
        });
        assert!(
            early.is_empty(),
            "nothing can be logged before the logger: {early:#?}"
        );

        let ((), entries) = test_log::capture(|| startup_log::replay(messages));
        assert_entries(
            &entries,
            &[
                (Info, "Loading configuration from:"),
                (Error, "Failed to parse Configuration file"),
                (Info, "Auto-detected save path:"),
                (Error, "Damaged file"),
                (Info, "Configuration is up to date"),
            ],
        );
        assert!(entries[3].1.contains("preserved at"));
    }

    /// Requirement: a settings file that cannot be read gives default settings that are marked
    /// unreadable, without path detection or a write, and a failed save of the detected path for a
    /// missing file is returned as an error.
    /// Not redundant: the other bootstrap tests use a file that is readable or damaged.
    #[test]
    fn bootstrap_config_returns_read_and_save_errors() {
        use log::Level::{Error, Info, Warn};

        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let mock_profile = temp_dir.path().join("UserProfile");
        // A folder at the settings path can be neither read nor replaced.
        let config_path = temp_dir.path().join("config.json");
        std::fs::create_dir(&config_path).expect("failed to create folder");
        std::fs::create_dir_all(
            mock_profile.join("AppData/LocalLow/PikPok/IntoTheDeadOurDarkestDays"),
        )
        .expect("failed to create mock save dir");

        let (config, messages) = with_userprofile(&mock_profile, || bootstrap_config(&config_path));

        assert!(config.file_unreadable);
        assert_eq!(config.save_path, None, "no detection");
        assert!(config_path.is_dir());
        let ((), entries) = test_log::capture(|| startup_log::replay(messages));
        assert_entries(
            &entries,
            &[
                (Info, "Loading configuration from:"),
                (Warn, "Failed to read Configuration file, trying again"),
                (Error, "Failed to read Configuration file"),
            ],
        );

        // A failed save of the detected path: the folder of the settings file is missing.
        let config_path = temp_dir.path().join("missing").join("config.json");
        let (_, messages) = with_userprofile(&mock_profile, || bootstrap_config(&config_path));

        let ((), entries) = test_log::capture(|| startup_log::replay(messages));
        assert_entries(
            &entries,
            &[
                (Info, "Loading configuration from:"),
                (Info, "Configuration file not found"),
                (Info, "Auto-detected save path:"),
                (Error, "Failed to write config file:"),
                (Error, "Failed to save auto-detected config:"),
            ],
        );
    }
}
