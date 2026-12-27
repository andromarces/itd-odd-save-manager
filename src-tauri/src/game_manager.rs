// ITD ODD Save Manager by andromarces

use crate::config::ConfigState;
use crate::watcher::{FileWatcher, resolve_watch_target, scan_and_backup_existing};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_opener::OpenerExt;

const GAME_APP_ID: &str = "2239710";
// Matches "IntoTheDead" case-insensitively. This is a heuristic and relies on the
// executable name containing this substring. If the game executable is renamed
// or differs significantly, detection will fail.
const PROCESS_NAME_PART: &str = "intothedead";

/// Time allowed for a wrapper-launched game to appear by name before auto-close treats it as ended.
const WRAPPER_START_GRACE: Duration = Duration::from_secs(30);

/// Signals the process monitor to invalidate its game-running state, and ends its disabled wait.
///
/// The flag is written to `true` by `set_game_settings` on every transition of `auto_close`.
/// Read and cleared atomically by the monitor loop after each process scan, before the scan and
/// close result is applied. A change signal that this read observes clears `game_was_running`
/// and a pending wrapper launch before that result is applied.
/// The `Mutex` holds a wake that no wait has used yet, and the `Condvar` signals it.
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

/// Checks if the process name matches the game we are looking for.
///
/// This is a heuristic that checks if the process name contains the target string (case-insensitive).
fn is_game_process(name: &str) -> bool {
    name.as_bytes()
        .windows(PROCESS_NAME_PART.len())
        .any(|part| part.eq_ignore_ascii_case(PROCESS_NAME_PART.as_bytes()))
}

/// Initiates game launch via Steam protocol.
pub async fn launch_game<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    log::info!("Launching game via Steam...");
    match app
        .opener()
        .open_url(format!("steam://run/{}", GAME_APP_ID), None::<&str>)
    {
        Ok(_) => {
            log::info!("Game launch command sent successfully.");
            Ok(())
        }
        Err(e) => {
            log::error!("Failed to launch game: {}", e);
            Err(format!("Failed to launch game: {}", e))
        }
    }
}

/// Outcome of a single enabled monitor iteration.
pub(crate) enum MonitorAction {
    /// Game process newly observed for the first time.
    GameDetected,
    /// Game process was running and has now exited; application should exit.
    GameExited,
    /// No state change this iteration.
    NoChange,
}

/// Applies invalidation and game-state tracking for one enabled monitor iteration.
///
/// Clears `game_was_running` and any pending wrapper launch if the invalidator flag was set
/// (indicating `auto_close` changed since the previous scan). For a wrapper-started game, the
/// launch stays pending through the whole grace period, and an empty scan never closes the app
/// before the grace period ends. After the grace period, an empty scan closes. A start without a
/// pending wrapper launch follows the normal main state machine.
pub(crate) fn apply_monitor_tick(
    game_was_running: &mut bool,
    game_running: bool,
    invalidator: &Arc<AtomicBool>,
    wrapper_launch_pending: &mut bool,
    elapsed: Duration,
) -> MonitorAction {
    if invalidator.swap(false, Ordering::Relaxed) {
        *game_was_running = false;
        *wrapper_launch_pending = false;
    }

    if *wrapper_launch_pending && elapsed < WRAPPER_START_GRACE {
        if game_running {
            let first_detection = !*game_was_running;
            *game_was_running = true;
            if first_detection {
                MonitorAction::GameDetected
            } else {
                MonitorAction::NoChange
            }
        } else {
            MonitorAction::NoChange
        }
    } else if game_running {
        *wrapper_launch_pending = false;
        let first_detection = !*game_was_running;
        *game_was_running = true;
        if first_detection {
            MonitorAction::GameDetected
        } else {
            MonitorAction::NoChange
        }
    } else if *game_was_running {
        *game_was_running = false;
        *wrapper_launch_pending = false;
        MonitorAction::GameExited
    } else if *wrapper_launch_pending {
        // The grace period ended without a game name match; the launch counts as an observed run.
        *wrapper_launch_pending = false;
        MonitorAction::GameExited
    } else {
        MonitorAction::NoChange
    }
}

/// Reads the current auto-close setting from the configuration state.
fn auto_close_enabled<R: Runtime>(app: &AppHandle<R>) -> bool {
    let state = app.state::<ConfigState>();
    state.0.lock().map(|c| c.auto_close).unwrap_or(false)
}

/// Applies a monitor tick and confirms a close decision by reading the current auto-close setting
/// immediately before the exit path can start. A close is refused when that setting is off.
fn apply_monitor_tick_and_confirm(
    game_was_running: &mut bool,
    game_running: bool,
    invalidator: &Arc<AtomicBool>,
    wrapper_launch_pending: &mut bool,
    elapsed: Duration,
    read_auto_close: impl FnOnce() -> bool,
) -> MonitorAction {
    let action = apply_monitor_tick(
        game_was_running,
        game_running,
        invalidator,
        wrapper_launch_pending,
        elapsed,
    );
    if matches!(action, MonitorAction::GameExited) && !read_auto_close() {
        MonitorAction::NoChange
    } else {
        action
    }
}

/// Clears monitor state while auto-close is disabled, so a stale wrapper launch cannot close the
/// app when auto-close is enabled again.
fn reset_monitor_when_disabled(game_was_running: &mut bool, wrapper_launch_pending: &mut bool) {
    *game_was_running = false;
    *wrapper_launch_pending = false;
}

/// Stops the watcher and backs up the saves of the configured save path once, so that a save
/// still in the debounce wait is not lost at exit. A failure is logged and never returned.
///
/// Holds the watcher path-change lock throughout, so no other caller can restart the watcher.
pub(crate) fn back_up_before_exit(config_state: &ConfigState, watcher: &FileWatcher) {
    log::info!("Starting the backup before exit...");
    let _path_change = watcher.lock_path_changes();
    // The config is read after the stop, which can wait for a batch while a setting changes.
    watcher.stop();
    // A poisoned config still holds the last saved values. The guard drops with this statement.
    let (save_path, limit) = {
        let config = config_state
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (config.save_path.clone(), config.max_backups_per_game)
    };

    let Some(save_path) = save_path else {
        log::info!("No save path is configured. Skipping the backup before exit.");
        return;
    };
    match resolve_watch_target(Path::new(&save_path)) {
        Ok(save_dir) => {
            log::info!("Scanning {:?} before auto-close", save_dir);
            let created = scan_and_backup_existing(&save_dir, limit);
            log::info!(
                "Backup before exit finished. New backup created: {}",
                created
            );
        }
        Err(e) => log::error!("Backup before exit failed: {}", e),
    }
}

/// Initiates the background process monitor.
///
/// The process scan only executes when `auto_close` is enabled. When disabled,
/// the thread waits up to 30 seconds at a time without incurring scan cost. Enabling
/// `auto_close` ends that wait, but not the 5-second sleep between scans.
///
/// For a change of `auto_close`, both directions set the invalidation flag (see
/// `MonitorInvalidator`); a disabled iteration also clears `game_was_running` and a pending wrapper
/// launch, and the next enabled iteration applies the change before its scan result. The signal
/// covers a change and re-enable within one 5-second sleep.
///
/// `wrapper_launch_pending` is true when the wrapper already launched the game in this startup
/// sequence, so an empty scan cannot close before the grace period, and a later close uses the
/// current setting read immediately before the exit path.
pub fn start_monitor<R: Runtime>(app: AppHandle<R>, wrapper_launch_pending: bool) {
    log::info!("Starting game process monitor...");
    let invalidator: Arc<_> = {
        let state = app.state::<MonitorInvalidator>();
        Arc::clone(&state.0)
    };

    thread::spawn(move || {
        let mut sys = match System::new() {
            Ok(sys) => sys,
            Err(e) => {
                log::error!("Failed to initialize game process monitor: {}", e);
                return;
            }
        };
        let mut game_was_running = false;
        let mut wrapper_launch_pending = wrapper_launch_pending;
        let monitor_started = Instant::now();

        loop {
            let should_auto_close = auto_close_enabled(&app);

            if should_auto_close {
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::All,
                    true,
                    ProcessRefreshKind::nothing(),
                );
                let game_running = sys
                    .processes()
                    .values()
                    .any(|p| p.name().to_str().map(is_game_process).unwrap_or(false));

                match apply_monitor_tick_and_confirm(
                    &mut game_was_running,
                    game_running,
                    &invalidator,
                    &mut wrapper_launch_pending,
                    monitor_started.elapsed(),
                    || auto_close_enabled(&app),
                ) {
                    MonitorAction::GameDetected => {
                        log::info!("Game process detected: {}", PROCESS_NAME_PART);
                    }
                    MonitorAction::GameExited => {
                        log::info!("Game process exited.");
                        log::info!("Auto-close enabled. Exiting application.");
                        back_up_before_exit(
                            &app.state::<ConfigState>(),
                            &app.state::<FileWatcher>(),
                        );
                        app.exit(0);
                        break;
                    }
                    MonitorAction::NoChange => {}
                }

                thread::sleep(Duration::from_secs(5));
            } else {
                reset_monitor_when_disabled(&mut game_was_running, &mut wrapper_launch_pending);
                app.state::<MonitorInvalidator>()
                    .wait(Duration::from_secs(30));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        MonitorAction, MonitorInvalidator, apply_monitor_tick, apply_monitor_tick_and_confirm,
        back_up_before_exit, is_game_process, reset_monitor_when_disabled,
    };
    use crate::config::{AppConfig, ConfigState, signal_monitor};
    use crate::watcher::FileWatcher;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::channel;
    use std::time::{Duration, SystemTime};
    use tempfile::tempdir;

    fn config_for(save_path: Option<&Path>) -> ConfigState {
        ConfigState(Mutex::new(AppConfig {
            save_path: save_path.map(|p| p.to_string_lossy().into_owned()),
            ..Default::default()
        }))
    }

    /// Returns the content of the game 1 save in each backup of `save_dir`.
    fn backed_up_saves(save_dir: &Path) -> Vec<String> {
        crate::backup::get_backups(save_dir, true, None)
            .unwrap()
            .iter()
            .map(|b| std::fs::read_to_string(Path::new(&b.path).join("gamesave_1.sav")).unwrap())
            .collect()
    }

    /// Requirement: a save made inside the debounce wait is backed up by the shutdown step.
    /// Not redundant: no other test ends a running watcher with a change still pending.
    #[test]
    fn test_shutdown_backs_up_save_inside_debounce_wait() {
        let dir = tempdir().unwrap();
        let save = dir.path().join("gamesave_1.sav");
        std::fs::write(&save, "old").unwrap();
        let watcher = FileWatcher::new(100);
        let (scanned_tx, scanned_rx) = channel();
        watcher.set_on_backup(move || {
            let _ = scanned_tx.send(());
        });
        watcher.start(dir.path().to_path_buf()).unwrap();
        scanned_rx.recv_timeout(Duration::from_secs(10)).unwrap();

        std::fs::write(&save, "newer data").unwrap();
        back_up_before_exit(&config_for(Some(dir.path())), &watcher);

        // The step joined the watcher thread, and only that thread calls the callback.
        assert!(
            scanned_rx.try_recv().is_err(),
            "the watcher made the backup before the shutdown step"
        );
        assert!(backed_up_saves(dir.path()).contains(&"newer data".to_string()));
    }

    /// Requirement: a shutdown step with unchanged saves makes no backup and does not write the
    /// index.
    /// Not redundant: no other test runs a second scan and checks the index file.
    #[test]
    fn test_shutdown_with_unchanged_saves_writes_nothing() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("gamesave_1.sav"), "data").unwrap();
        let config = config_for(Some(dir.path()));
        let watcher = FileWatcher::new(100);
        back_up_before_exit(&config, &watcher);

        let index = dir.path().join(".backups").join("index.json");
        let marker = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(&index)
            .unwrap()
            .set_modified(marker)
            .unwrap();
        back_up_before_exit(&config, &watcher);

        assert_eq!(backed_up_saves(dir.path()), ["data"]);
        assert_eq!(
            std::fs::metadata(&index).unwrap().modified().unwrap(),
            marker
        );
    }

    /// Requirement: a configured file path, as the watcher accepts it, is backed up at exit.
    /// Not redundant: the other shutdown tests configure a folder.
    #[test]
    fn test_shutdown_backs_up_configured_file_path() {
        let dir = tempdir().unwrap();
        let save = dir.path().join("gamesave_1.sav");
        std::fs::write(&save, "data").unwrap();

        back_up_before_exit(&config_for(Some(&save)), &FileWatcher::new(100));

        assert_eq!(backed_up_saves(dir.path()), ["data"]);
    }

    /// Requirement: a poisoned config lock or a missing save folder does not stop the exit, and no
    /// folder is created.
    /// Not redundant: no other test runs the shutdown step on a failure.
    #[test]
    fn test_shutdown_survives_poisoned_config_and_missing_folder() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("missing");
        let config = config_for(Some(&missing));
        std::thread::scope(|scope| {
            let poisoner = scope.spawn(|| {
                let _guard = config.0.lock().unwrap();
                panic!("poison the config lock");
            });
            assert!(poisoner.join().is_err());
        });

        back_up_before_exit(&config, &FileWatcher::new(100));
        back_up_before_exit(&config_for(None), &FileWatcher::new(100));

        assert!(!missing.exists());
    }

    fn make_inv() -> MonitorInvalidator {
        MonitorInvalidator::default()
    }

    /// Requirement: turning auto-close on ends one monitor wait, also one that starts later.
    /// Saving settings that do not turn it on ends no wait.
    /// Not redundant: no other test waits on the monitor signal.
    /// Limit: the last signal can come before the waiter thread waits, so a run does not always
    /// cover the wake of a running wait.
    #[test]
    fn test_enabling_auto_close_wakes_the_monitor_once() {
        const SHORT: Duration = Duration::from_millis(50);
        const LONG: Duration = Duration::from_secs(5);
        let inv = make_inv();
        let waited = |timeout| {
            let start = std::time::Instant::now();
            inv.wait(timeout);
            start.elapsed()
        };

        for (was, now) in [(false, false), (true, true), (true, false)] {
            signal_monitor(was, now, &inv);
            assert!(waited(SHORT) >= SHORT, "{was} to {now} must not wake");
        }

        signal_monitor(false, true, &inv);
        assert!(waited(LONG) < LONG, "a wake before the wait was lost");
        assert!(waited(SHORT) >= SHORT, "a wake must be used once");

        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| waited(LONG));
            signal_monitor(false, true, &inv);
            assert!(waiter.join().unwrap() < LONG, "no wake during the wait");
        });
    }

    /// Tests that process matching is case-insensitive.
    #[test]
    fn test_is_game_process_case_insensitive() {
        assert!(is_game_process("IntoTheDead.exe"));
        assert!(is_game_process("intothedead"));
    }

    /// Tests that unrelated processes are rejected.
    #[test]
    fn test_is_game_process_rejects_unrelated() {
        assert!(!is_game_process("notepad.exe"));
    }

    /// Game first detected returns GameDetected and sets game_was_running.
    #[test]
    fn test_apply_tick_game_detected() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = false;
        let action = apply_monitor_tick(&mut gwr, true, &inv.0, &mut pending, Duration::ZERO);
        assert!(gwr);
        assert!(matches!(action, MonitorAction::GameDetected));
    }

    /// Game already running returns NoChange.
    #[test]
    fn test_apply_tick_game_already_running() {
        let inv = make_inv();
        let mut gwr = true;
        let mut pending = false;
        let action = apply_monitor_tick(&mut gwr, true, &inv.0, &mut pending, Duration::ZERO);
        assert!(gwr);
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Game exits after being detected returns GameExited and clears game_was_running.
    #[test]
    fn test_apply_tick_game_exited() {
        let inv = make_inv();
        let mut gwr = true;
        let mut pending = false;
        let action = apply_monitor_tick(&mut gwr, false, &inv.0, &mut pending, Duration::ZERO);
        assert!(!gwr);
        assert!(matches!(action, MonitorAction::GameExited));
    }

    /// Game not running and was not running returns NoChange.
    #[test]
    fn test_apply_tick_no_game_no_change() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = false;
        let action = apply_monitor_tick(&mut gwr, false, &inv.0, &mut pending, Duration::ZERO);
        assert!(!gwr);
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Requirement: a launcher that matches during grace and exits before the final game appears
    /// must not close the app, and the later game exit closes only after the grace period.
    /// Not redundant: covers the match-empty-match-later-exit handover sequence within grace.
    #[test]
    fn test_wrapper_handover_through_launcher_never_closes_before_grace() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = true;
        let tick = |gwr: &mut bool, pending: &mut bool, running: bool, secs: u64| {
            apply_monitor_tick(gwr, running, &inv.0, pending, Duration::from_secs(secs))
        };
        assert!(matches!(
            tick(&mut gwr, &mut pending, true, 5),
            MonitorAction::GameDetected
        ));
        assert!(matches!(
            tick(&mut gwr, &mut pending, false, 10),
            MonitorAction::NoChange
        ));
        assert!(matches!(
            tick(&mut gwr, &mut pending, true, 15),
            MonitorAction::NoChange
        ));
        assert!(matches!(
            tick(&mut gwr, &mut pending, false, 20),
            MonitorAction::NoChange
        ));
        assert!(matches!(
            tick(&mut gwr, &mut pending, false, 35),
            MonitorAction::GameExited
        ));
    }

    /// Requirement: enabling auto-close before the first disabled iteration clears a pending
    /// wrapper launch, so an empty scan after grace does not close as though it stayed armed.
    /// Not redundant: no other test changes auto_close on before the monitor's first iteration.
    #[test]
    fn test_wrapper_pending_cleared_by_enable_before_first_iteration() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = true;
        signal_monitor(false, true, &inv);
        let action = apply_monitor_tick(
            &mut gwr,
            false,
            &inv.0,
            &mut pending,
            Duration::from_secs(31),
        );
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Requirement: a close decision re-reads auto-close immediately before the exit path, so a
    /// disable published during a scan before its signal does not close the app.
    /// Not redundant: no other test changes auto-close between the scan read and the close check.
    #[test]
    fn test_disable_published_during_scan_prevents_close() {
        let inv = make_inv();
        let mut gwr = true;
        let mut pending = false;
        let normal_exit = apply_monitor_tick_and_confirm(
            &mut gwr,
            false,
            &inv.0,
            &mut pending,
            Duration::ZERO,
            || false,
        );
        assert!(matches!(normal_exit, MonitorAction::NoChange));

        let mut gwr = false;
        let mut pending = true;
        let wrapper_expiry = apply_monitor_tick_and_confirm(
            &mut gwr,
            false,
            &inv.0,
            &mut pending,
            Duration::from_secs(31),
            || false,
        );
        assert!(matches!(wrapper_expiry, MonitorAction::NoChange));
    }

    /// Requirement: a pending wrapper launch waits for the fixed grace period without a name match.
    /// Not redundant: covers the slow-start/handover wait that main scans do not have.
    #[test]
    fn test_wrapper_pending_waits_during_grace() {
        let inv = make_inv();
        for elapsed in [
            Duration::ZERO,
            Duration::from_secs(5),
            Duration::from_secs(29),
        ] {
            let mut gwr = false;
            let mut pending = true;
            let action = apply_monitor_tick(&mut gwr, false, &inv.0, &mut pending, elapsed);
            assert!(
                matches!(action, MonitorAction::NoChange),
                "closed at {elapsed:?}"
            );
        }
    }

    /// Requirement: an expired pending wrapper launch with no game name match auto-closes.
    /// Not redundant: covers the wrapper game that ended before the first scan.
    #[test]
    fn test_wrapper_pending_closes_after_grace() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = true;
        let action = apply_monitor_tick(
            &mut gwr,
            false,
            &inv.0,
            &mut pending,
            Duration::from_secs(30),
        );
        assert!(matches!(action, MonitorAction::GameExited));
    }

    /// Requirement: a scan at or after grace that finds the game by name detects it instead of
    /// closing the app.
    /// Not redundant: covers a slow game seen in a scan after the grace deadline.
    #[test]
    fn test_wrapper_pending_game_seen_after_grace_is_detected() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = true;
        let action = apply_monitor_tick(
            &mut gwr,
            true,
            &inv.0,
            &mut pending,
            Duration::from_secs(31),
        );
        assert!(matches!(action, MonitorAction::GameDetected));
    }

    /// Requirement: a normal start without the wrapper flag does not auto-close when no game is
    /// found, however long the monitor runs.
    /// Not redundant: guards the main-start behavior against the grace path.
    #[test]
    fn test_normal_start_empty_scans_never_auto_close() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = false;
        for elapsed in [
            Duration::ZERO,
            Duration::from_secs(30),
            Duration::from_secs(300),
        ] {
            let action = apply_monitor_tick(&mut gwr, false, &inv.0, &mut pending, elapsed);
            assert!(matches!(action, MonitorAction::NoChange));
        }
    }

    /// Requirement: after a setting change clears pending, further empty scans are main behavior
    /// and do not close even past grace.
    /// Not redundant: covers stale pending state across off and on.
    #[test]
    fn test_wrapper_pending_cleared_by_setting_change_stays_cleared() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = true;
        signal_monitor(true, false, &inv);
        let action = apply_monitor_tick(
            &mut gwr,
            false,
            &inv.0,
            &mut pending,
            Duration::from_secs(31),
        );
        assert!(matches!(action, MonitorAction::NoChange));
        signal_monitor(false, true, &inv);
        let action = apply_monitor_tick(
            &mut gwr,
            false,
            &inv.0,
            &mut pending,
            Duration::from_secs(40),
        );
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Requirement: an auto-close disable signaled before the close decision clears a pending
    /// wrapper launch, so an expired grace does not close the app.
    /// Not redundant: no other test applies the disable signal to an expired pending launch.
    #[test]
    fn test_wrapper_pending_disable_during_first_scan_prevents_close() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = true;
        signal_monitor(true, false, &inv);
        let action = apply_monitor_tick(
            &mut gwr,
            false,
            &inv.0,
            &mut pending,
            Duration::from_secs(31),
        );
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Requirement: while auto-close is off, the monitor clears pending wrapper state, so
    /// enabling it later with no game runs main behavior and does not auto-close.
    /// Not redundant: covers the disabled branch clearing state before re-enable.
    #[test]
    fn test_reset_monitor_when_disabled_clears_pending_wrapper_launch() {
        let inv = make_inv();
        let mut gwr = true;
        let mut pending = true;
        reset_monitor_when_disabled(&mut gwr, &mut pending);

        let action = apply_monitor_tick(
            &mut gwr,
            false,
            &inv.0,
            &mut pending,
            Duration::from_secs(60),
        );
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Integration: disabling auto_close clears stale game_was_running before the next scan,
    /// preventing a false GameExited action.
    #[test]
    fn test_disable_auto_close_clears_stale_game_was_running() {
        let inv = make_inv();
        let mut gwr = true;

        // Config setter disables auto_close (true -> false transition)
        signal_monitor(true, false, &inv);

        // Monitor tick: game is no longer running, but invalidation signal must clear
        // gwr before the exit check, so the result must be NoChange not GameExited.
        let mut pending = false;
        let action = apply_monitor_tick(&mut gwr, false, &inv.0, &mut pending, Duration::ZERO);

        assert!(
            !gwr,
            "game_was_running must be cleared by the invalidation signal"
        );
        assert!(
            matches!(action, MonitorAction::NoChange),
            "stale game_was_running must not produce a GameExited action"
        );
        // Confirm the signal was consumed
        assert!(
            !inv.0.load(Ordering::Relaxed),
            "invalidator must be cleared after tick"
        );
    }

    /// Integration: re-enabling auto_close after a disable does not suppress a genuine exit
    /// that occurs after the signal was consumed.
    #[test]
    fn test_reenable_then_game_exit_produces_game_exited() {
        let inv = make_inv();
        let mut gwr = false;

        // Disable signal fired, then auto_close re-enabled
        signal_monitor(true, false, &inv);

        // First tick: game still running, signal consumed and clears gwr (was already false)
        let mut pending = false;
        apply_monitor_tick(&mut gwr, true, &inv.0, &mut pending, Duration::ZERO);
        // gwr is now true (game detected)
        assert!(gwr);
        assert!(
            !inv.0.load(Ordering::Relaxed),
            "signal consumed after first tick"
        );

        // Second tick: game exits with no outstanding signal
        let action = apply_monitor_tick(&mut gwr, false, &inv.0, &mut pending, Duration::ZERO);
        assert!(!gwr);
        assert!(matches!(action, MonitorAction::GameExited));
    }
}
