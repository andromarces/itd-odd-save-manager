// ITD ODD Save Manager by andromarces

mod atomic_file;
mod backup;
mod commands;
mod config;
pub mod filename_utils;
mod game_manager;
mod save_paths;
mod tray;
mod watcher;
mod window;
mod wrapper_launch;

use config::{AppConfig, ConfigState};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::{async_runtime, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;
use watcher::FileWatcher;
use window::show_main_window;

/// Signals the process monitor to invalidate its game-running state.
///
/// Written to `true` by `set_game_settings` when `auto_close` transitions from
/// enabled to disabled. Read and cleared atomically by the monitor loop before
/// each scan, ensuring `game_was_running` is never stale across a disable event.
pub struct MonitorInvalidator(pub Arc<AtomicBool>);

/// Initializes the configuration, performing auto-detection if necessary.
fn bootstrap_config(config_path: &Path) -> AppConfig {
    #[cfg(target_os = "windows")]
    let mut config = config::load_config_from_path(config_path);
    #[cfg(not(target_os = "windows"))]
    let config = config::load_config_from_path(config_path);

    // Auto-detect save path if not set (Windows only)
    #[cfg(target_os = "windows")]
    if config.save_path.is_none() {
        if let Some(path) = save_paths::detect_windows_local_save_path() {
            let path_str = path.to_string_lossy().to_string();
            log::info!("Auto-detected save path: {}", path_str);
            config.save_path = Some(path_str);
            if let Err(e) = config::save_config_to_path(&config, config_path) {
                log::error!("Failed to save auto-detected config: {}", e);
            }
        }
    }

    config
}

/// Makes `jiff` use the zone of Windows and its bundled zone rules, whatever the environment says.
/// A process that the app starts after this call inherits the changed variables.
#[cfg(windows)]
fn ignore_time_zone_variables() {
    // `TZ` names a zone, and `TZDIR` a folder of zone rules.
    std::env::remove_var("TZ");
    std::env::remove_var("TZDIR");
    // `jiff` also reads Android zone files below these folders, or below `\system` and
    // `\data\misc` when they are not set. No Windows path can hold `?`.
    for name in ["ANDROID_ROOT", "ANDROID_DATA"] {
        std::env::set_var(name, "?");
    }
}

/// Runs the Tauri application entry point.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Check for wrapper mode (Steam Launch Options: "Manager.exe" %command%). First, so that the
    // wrapped game inherits the environment unchanged.
    let launched_via_wrapper = wrapper_launch::maybe_launch_from_wrapper_args();

    // Before a thread starts and before the first use of `jiff`.
    #[cfg(windows)]
    ignore_time_zone_variables();

    let config_path = config::get_config_path();
    let initial_config = bootstrap_config(&config_path);
    let watcher = FileWatcher::new(initial_config.max_backups_per_game);

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app, true);
        }))
        .manage(ConfigState(std::sync::Mutex::new(initial_config.clone())))
        .manage(watcher)
        .manage(MonitorInvalidator(Arc::new(AtomicBool::new(false))))
        .setup(move |app| {
            // Logger setup
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }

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
            if initial_config.auto_launch_game && !launched_via_wrapper {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    let _ = async_runtime::block_on(game_manager::launch_game(handle));
                });
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();

                match window.hide() {
                    Ok(_) => {
                        let _ = window
                            .app_handle()
                            .notification()
                            .builder()
                            .title("ITD ODD Save Manager")
                            .body("App minimized into the tray")
                            .show();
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
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use save_paths::tests::with_userprofile;

    /// Requirement: on Windows, `TZ` does not change the zone that folder names are read in.
    /// Not redundant: no other test starts with a `TZ` value that differs from the Windows zone.
    ///
    /// A new process is necessary: the environment is global state, and `jiff` caches the zone.
    #[test]
    fn time_zone_variable_does_not_change_the_zone() {
        const CHILD: &str = "ITD_EXPECTED_TIMESTAMP";
        const NAME: &str = "Game 1 - 15-Jan-2026 12-00-00 PM";

        if let Ok(expected) = std::env::var(CHILD) {
            ignore_time_zone_variables();
            let parsed = filename_utils::parse_backup_folder_name(NAME).unwrap();
            assert_eq!(parsed.timestamp.timestamp().to_string(), expected);
            return;
        }

        // The zone of Windows, read without any environment variable.
        let zone = jiff::tz::TimeZone::try_system_with_tz_env(None).unwrap();
        let expected = jiff::civil::date(2026, 1, 15)
            .at(12, 0, 0, 0)
            .to_zoned_datetime(zone)
            .unwrap()
            .timestamp()
            .to_string();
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

        let config = with_userprofile(&mock_profile, || bootstrap_config(&config_path));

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

        let config = with_userprofile(&mock_profile, || bootstrap_config(&config_path));

        assert_eq!(config.save_path, Some("C:\\Custom\\Path".to_string()));
    }
}
