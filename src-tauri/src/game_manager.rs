// ITD ODD Save Manager by andromarces

use crate::config::{AutoCloseState, ConfigState};
use crate::watcher::{FileWatcher, resolve_watch_target, scan_and_backup_existing};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_opener::OpenerExt;

pub(crate) const GAME_APP_ID: &str = "2239710";
// Matches "IntoTheDead" case-insensitively. This is a heuristic and relies on the
// executable name containing this substring. If the game executable is renamed
// or differs significantly, detection will fail.
const PROCESS_NAME_PART: &str = "intothedead";

/// Time allowed for a wrapper-launched game to appear by name before auto-close treats it as ended.
const WRAPPER_START_GRACE: Duration = Duration::from_secs(30);

/// Signals the process monitor to invalidate its game-running state, and ends its disabled wait.
///
/// The flag is written to `true` by `set_game_settings` when `auto_close` transitions from
/// enabled to disabled. Read and cleared atomically by the monitor loop after each process scan,
/// before the scan result is applied. A disable signal that this read observes clears
/// `game_was_running` before that result is applied, as on main.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MonitorAction {
    /// Game process newly observed for the first time.
    GameDetected,
    /// Game process was running and has now exited; application should exit.
    GameExited,
    /// No state change this iteration.
    NoChange,
}

/// Applies invalidation and game-state tracking for one enabled monitor iteration, exactly as
/// on main.
pub(crate) fn apply_monitor_tick(
    game_was_running: &mut bool,
    game_running: bool,
    invalidator: &Arc<AtomicBool>,
) -> MonitorAction {
    if invalidator.swap(false, Ordering::Relaxed) {
        *game_was_running = false;
    }

    if game_running {
        let first_detection = !*game_was_running;
        *game_was_running = true;
        if first_detection {
            MonitorAction::GameDetected
        } else {
            MonitorAction::NoChange
        }
    } else if *game_was_running {
        *game_was_running = false;
        MonitorAction::GameExited
    } else {
        MonitorAction::NoChange
    }
}

/// Result of one enabled scan before the final locked Auto-Close read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MonitorTick {
    action: MonitorAction,
    main_action: MonitorAction,
    wrapper_launch_start: Option<u64>,
}

/// Applies one enabled scan for the monitor loop using the loop-top Auto-Close snapshot.
///
/// The game-running state follows `apply_monitor_tick` exactly as on main. A wrapper launch is
/// pending only while its start change count equals the loop-top counter. Before the grace ends
/// no empty scan returns `GameExited`; at or after the grace end an empty scan returns
/// `GameExited`.
fn apply_monitor_iteration(
    game_was_running: &mut bool,
    game_running: bool,
    invalidator: &Arc<AtomicBool>,
    wrapper_launch_start: &mut Option<u64>,
    elapsed: Duration,
    loop_state: AutoCloseState,
) -> MonitorTick {
    let pending_for_tick = match *wrapper_launch_start {
        Some(start) if loop_state.changes == start => Some(start),
        Some(_) => {
            *wrapper_launch_start = None;
            None
        }
        None => None,
    };
    let main_action = apply_monitor_tick(game_was_running, game_running, invalidator);
    let action = if pending_for_tick.is_some() {
        if elapsed < WRAPPER_START_GRACE {
            if matches!(main_action, MonitorAction::GameExited) {
                MonitorAction::NoChange
            } else {
                main_action
            }
        } else {
            *wrapper_launch_start = None;
            if game_running {
                main_action
            } else {
                MonitorAction::GameExited
            }
        }
    } else {
        main_action
    };
    MonitorTick {
        action,
        main_action,
        wrapper_launch_start: pending_for_tick,
    }
}

/// Confirms a tick decision with the final locked Auto-Close snapshot read immediately before
/// the exit path. An off setting never closes. A changed counter invalidates any pending wrapper
/// launch and falls back to the rule of main alone.
fn confirm_monitor_tick(
    tick: MonitorTick,
    final_state: AutoCloseState,
    wrapper_launch_start: &mut Option<u64>,
) -> MonitorAction {
    if !final_state.enabled {
        *wrapper_launch_start = None;
        return MonitorAction::NoChange;
    }
    if let Some(start) = tick.wrapper_launch_start
        && final_state.changes != start
    {
        *wrapper_launch_start = None;
        return tick.main_action;
    }
    tick.action
}

/// Reads the current Auto-Close setting and change counter together under one config lock.
fn auto_close_state<R: Runtime>(app: &AppHandle<R>) -> AutoCloseState {
    app.state::<ConfigState>().auto_close_state()
}

/// Clears monitor state while auto-close is disabled, as on main for game-running state and
/// also dropping any pending wrapper launch.
fn reset_monitor_when_disabled(
    game_was_running: &mut bool,
    wrapper_launch_start: &mut Option<u64>,
) {
    *game_was_running = false;
    *wrapper_launch_start = None;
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
/// `wrapper_launch_pending` is true when the wrapper already launched the game in this startup
/// sequence. The pending launch is valid only while the Auto-Close change counter still equals
/// its start value; after any change, the main behavior applies.
pub fn start_monitor<R: Runtime>(app: AppHandle<R>, wrapper_launch_pending: bool) {
    log::info!("Starting game process monitor...");
    let invalidator: Arc<_> = {
        let state = app.state::<MonitorInvalidator>();
        Arc::clone(&state.0)
    };
    let initial_wrapper_launch_start = if wrapper_launch_pending {
        Some(auto_close_state(&app).changes)
    } else {
        None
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
        let mut wrapper_launch_start = initial_wrapper_launch_start;
        let monitor_started = Instant::now();

        loop {
            let loop_state = auto_close_state(&app);

            if loop_state.enabled {
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::All,
                    true,
                    ProcessRefreshKind::nothing(),
                );
                let game_running = sys
                    .processes()
                    .values()
                    .any(|p| p.name().to_str().map(is_game_process).unwrap_or(false));

                let tick = apply_monitor_iteration(
                    &mut game_was_running,
                    game_running,
                    &invalidator,
                    &mut wrapper_launch_start,
                    monitor_started.elapsed(),
                    loop_state,
                );
                let final_state = auto_close_state(&app);
                match confirm_monitor_tick(tick, final_state, &mut wrapper_launch_start) {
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
                reset_monitor_when_disabled(&mut game_was_running, &mut wrapper_launch_start);
                app.state::<MonitorInvalidator>()
                    .wait(Duration::from_secs(30));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        MonitorAction, MonitorInvalidator, apply_monitor_iteration, apply_monitor_tick,
        back_up_before_exit, confirm_monitor_tick, is_game_process, reset_monitor_when_disabled,
    };
    use crate::config::{AppConfig, AutoCloseState, ConfigState, signal_monitor};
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

    fn state(enabled: bool, changes: u64) -> AutoCloseState {
        AutoCloseState { enabled, changes }
    }

    fn tick_once(
        gwr: &mut bool,
        pending: &mut Option<u64>,
        inv: &MonitorInvalidator,
        running: bool,
        secs: u64,
        loop_state: AutoCloseState,
        final_state: AutoCloseState,
    ) -> MonitorAction {
        let tick = apply_monitor_iteration(
            gwr,
            running,
            &inv.0,
            pending,
            Duration::from_secs(secs),
            loop_state,
        );
        confirm_monitor_tick(tick, final_state, pending)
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
        let action = apply_monitor_tick(&mut gwr, true, &inv.0);
        assert!(gwr);
        assert!(matches!(action, MonitorAction::GameDetected));
    }

    /// Game already running returns NoChange.
    #[test]
    fn test_apply_tick_game_already_running() {
        let inv = make_inv();
        let mut gwr = true;
        let action = apply_monitor_tick(&mut gwr, true, &inv.0);
        assert!(gwr);
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Game exits after being detected returns GameExited and clears game_was_running.
    #[test]
    fn test_apply_tick_game_exited() {
        let inv = make_inv();
        let mut gwr = true;
        let action = apply_monitor_tick(&mut gwr, false, &inv.0);
        assert!(!gwr);
        assert!(matches!(action, MonitorAction::GameExited));
    }

    /// Game not running and was not running returns NoChange.
    #[test]
    fn test_apply_tick_no_game_no_change() {
        let inv = make_inv();
        let mut gwr = false;
        let action = apply_monitor_tick(&mut gwr, false, &inv.0);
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
        let mut pending = Some(0);
        let s = state(true, 0);
        assert!(matches!(
            tick_once(&mut gwr, &mut pending, &inv, true, 5, s, s),
            MonitorAction::GameDetected
        ));
        assert!(matches!(
            tick_once(&mut gwr, &mut pending, &inv, false, 10, s, s),
            MonitorAction::NoChange
        ));
        assert!(matches!(
            tick_once(&mut gwr, &mut pending, &inv, true, 15, s, s),
            MonitorAction::GameDetected
        ));
        assert!(matches!(
            tick_once(&mut gwr, &mut pending, &inv, false, 20, s, s),
            MonitorAction::NoChange
        ));
        assert!(matches!(
            tick_once(&mut gwr, &mut pending, &inv, false, 35, s, s),
            MonitorAction::GameExited
        ));
    }

    /// Requirement: enabling auto-close before the first disabled iteration changes the counter,
    /// so an empty scan after grace follows main and does not close as though pending stayed valid.
    /// Not redundant: no other test changes the counter before the monitor's first iteration.
    #[test]
    fn test_wrapper_pending_invalid_when_enabled_before_first_iteration() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = Some(0);
        let changed = state(true, 1);
        let action = tick_once(&mut gwr, &mut pending, &inv, false, 31, changed, changed);
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Requirement: an enable signal after a scan observed the running game keeps that
    /// observation, so a game that exits before the next scan still auto-closes.
    /// Not redundant: covers race 1 where an enable signal cleared game_was_running.
    #[test]
    fn test_enable_signal_keeps_game_running_observation() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = None;
        let s = state(true, 1);
        assert!(matches!(
            tick_once(&mut gwr, &mut pending, &inv, true, 0, s, s),
            MonitorAction::GameDetected
        ));
        signal_monitor(false, true, &inv);
        assert!(matches!(
            tick_once(&mut gwr, &mut pending, &inv, false, 5, s, s),
            MonitorAction::GameExited
        ));
    }

    /// Requirement: an off and on change between the tick decision and the final read
    /// invalidates a pending wrapper launch, so an empty grace scan does not close the app.
    /// Not redundant: covers race 2 where only the final on/off value was confirmed.
    #[test]
    fn test_off_on_change_at_grace_end_does_not_close_pending_launch() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = Some(0);
        let loop_state = state(true, 0);
        let tick = apply_monitor_iteration(
            &mut gwr,
            false,
            &inv.0,
            &mut pending,
            Duration::from_secs(31),
            loop_state,
        );
        let action = confirm_monitor_tick(tick, state(true, 2), &mut pending);
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Requirement: at the grace end an off and on change falls back to main from the state main
    /// would hold, so an observed run that exits still closes the app.
    /// Not redundant: covers the main-rule fallback after a counter change at grace end.
    #[test]
    fn test_off_on_change_at_grace_end_uses_main_exit_for_observed_run() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = Some(0);
        let loop_state = state(true, 0);
        assert!(matches!(
            tick_once(
                &mut gwr,
                &mut pending,
                &inv,
                true,
                5,
                loop_state,
                loop_state
            ),
            MonitorAction::GameDetected
        ));
        let tick = apply_monitor_iteration(
            &mut gwr,
            false,
            &inv.0,
            &mut pending,
            Duration::from_secs(31),
            loop_state,
        );
        let action = confirm_monitor_tick(tick, state(true, 2), &mut pending);
        assert!(matches!(action, MonitorAction::GameExited));
    }

    /// Requirement: an off and on change before the loop-top read invalidates the pending launch
    /// and uses main alone, which does not close for an unobserved game.
    /// Not redundant: covers a counter change seen by the loop-top read, not only the final read.
    #[test]
    fn test_off_on_change_before_loop_read_uses_main_only() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = Some(0);
        let changed = state(true, 2);
        let action = tick_once(&mut gwr, &mut pending, &inv, false, 31, changed, changed);
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Requirement: a close decision reads Auto-Close off immediately before the exit path, so a
    /// disable published during a scan before its signal does not close the app.
    /// Not redundant: no other test changes Auto-Close between the scan read and the close check.
    #[test]
    fn test_disable_published_during_scan_prevents_close() {
        let inv = make_inv();
        let old = state(true, 0);
        let off = state(false, 1);
        let mut gwr = true;
        let mut pending = None;
        let normal_exit = tick_once(&mut gwr, &mut pending, &inv, false, 0, old, off);
        assert!(matches!(normal_exit, MonitorAction::NoChange));

        let mut gwr = false;
        let mut pending = Some(0);
        let wrapper_expiry = tick_once(&mut gwr, &mut pending, &inv, false, 31, old, off);
        assert!(matches!(wrapper_expiry, MonitorAction::NoChange));
    }

    /// Requirement: a pending wrapper launch waits for the fixed grace period without a name match.
    /// Not redundant: covers the slow-start/handover wait that main scans do not have.
    #[test]
    fn test_wrapper_pending_waits_during_grace() {
        let inv = make_inv();
        let s = state(true, 0);
        for elapsed in [0, 5, 29] {
            let mut gwr = false;
            let mut pending = Some(0);
            let action = tick_once(&mut gwr, &mut pending, &inv, false, elapsed, s, s);
            assert!(
                matches!(action, MonitorAction::NoChange),
                "closed at {elapsed}s"
            );
        }
    }

    /// Requirement: an expired pending wrapper launch with no game name match auto-closes.
    /// Not redundant: covers the wrapper game that ended before the first scan.
    #[test]
    fn test_wrapper_pending_closes_after_grace() {
        let inv = make_inv();
        let s = state(true, 0);
        let mut gwr = false;
        let mut pending = Some(0);
        let action = tick_once(&mut gwr, &mut pending, &inv, false, 30, s, s);
        assert!(matches!(action, MonitorAction::GameExited));
    }

    /// Requirement: a scan at or after grace that finds the game by name detects it instead of
    /// closing the app.
    /// Not redundant: covers a slow game seen in a scan after the grace deadline.
    #[test]
    fn test_wrapper_pending_game_seen_after_grace_is_detected() {
        let inv = make_inv();
        let s = state(true, 0);
        let mut gwr = false;
        let mut pending = Some(0);
        let action = tick_once(&mut gwr, &mut pending, &inv, true, 31, s, s);
        assert!(matches!(action, MonitorAction::GameDetected));
    }

    /// Requirement: a normal start without the wrapper flag does not auto-close when no game is
    /// found, however long the monitor runs.
    /// Not redundant: guards the main-start behavior against the grace path.
    #[test]
    fn test_normal_start_empty_scans_never_auto_close() {
        let inv = make_inv();
        let s = state(true, 0);
        for elapsed in [0, 30, 300] {
            let mut gwr = false;
            let mut pending = None;
            let action = tick_once(&mut gwr, &mut pending, &inv, false, elapsed, s, s);
            assert!(matches!(action, MonitorAction::NoChange));
        }
    }

    /// Requirement: after a counter change clears pending, further empty scans are main behavior
    /// and do not close even past grace.
    /// Not redundant: covers stale pending state across an off and on setting change.
    #[test]
    fn test_wrapper_pending_cleared_by_setting_change_stays_cleared() {
        let inv = make_inv();
        let mut gwr = false;
        let mut pending = Some(0);
        let changed = state(true, 2);
        let action = tick_once(&mut gwr, &mut pending, &inv, false, 31, changed, changed);
        assert!(matches!(action, MonitorAction::NoChange));
        let action = tick_once(&mut gwr, &mut pending, &inv, false, 40, changed, changed);
        assert!(matches!(action, MonitorAction::NoChange));
    }

    /// Requirement: while auto-close is off, the monitor clears pending wrapper state, so
    /// enabling it later with no game runs main behavior and does not auto-close.
    /// Not redundant: covers the disabled branch clearing state before re-enable.
    #[test]
    fn test_reset_monitor_when_disabled_clears_pending_wrapper_launch() {
        let inv = make_inv();
        let s = state(true, 0);
        let mut gwr = true;
        let mut pending = Some(0);
        reset_monitor_when_disabled(&mut gwr, &mut pending);
        let action = tick_once(&mut gwr, &mut pending, &inv, false, 60, s, s);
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
        let action = apply_monitor_tick(&mut gwr, false, &inv.0);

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
        apply_monitor_tick(&mut gwr, true, &inv.0);
        // gwr is now true (game detected)
        assert!(gwr);
        assert!(
            !inv.0.load(Ordering::Relaxed),
            "signal consumed after first tick"
        );

        // Second tick: game exits with no outstanding signal
        let action = apply_monitor_tick(&mut gwr, false, &inv.0);
        assert!(!gwr);
        assert!(matches!(action, MonitorAction::GameExited));
    }
}
