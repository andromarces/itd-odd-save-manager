use std::ffi::{OsStr, OsString};
use std::process::Command;

/// Writes a diagnostic outside the Tauri logger: before it exists, or when it cannot be created.
///
/// In debug builds, uses eprintln for console output.
/// In Windows release builds (windows_subsystem = "windows"), uses OutputDebugStringW
/// which can be viewed with tools like DebugView or Visual Studio debugger.
#[cfg(target_os = "windows")]
pub(crate) fn debug_output(msg: &str) {
    #[cfg(debug_assertions)]
    {
        eprintln!("{}", msg);
    }

    #[cfg(not(debug_assertions))]
    {
        use std::ffi::OsStr as WinOsStr;
        use std::os::windows::ffi::OsStrExt;
        unsafe extern "system" {
            fn OutputDebugStringW(lp_output_string: *const u16);
        }

        let wide: Vec<u16> = WinOsStr::new(msg)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            OutputDebugStringW(wide.as_ptr());
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn debug_output(msg: &str) {
    use std::io::Write;
    // Unlike `eprintln!`, a failed write does not panic.
    let _ = writeln!(std::io::stderr(), "{}", msg);
}

/// Prefix of the flag passed to the detached app instance so it skips `auto_launch_game`.
/// The wrapper appends `=<game_pid>` so the detached instance can observe the game process.
pub(crate) const DETACHED_LAUNCH_FLAG: &str = "--launched-from-wrapper";

/// Builds the detached-launch argument that carries the wrapper-launched game PID.
fn detached_launch_arg(game_pid: u32) -> String {
    format!("{DETACHED_LAUNCH_FLAG}={game_pid}")
}

/// Returns the wrapper-launched game PID for a detached launch argument.
fn parse_detached_launch_arg(arg: &OsStr) -> Option<Option<u32>> {
    let text = arg.to_str()?;
    if text == DETACHED_LAUNCH_FLAG {
        return Some(None);
    }
    let pid = text.strip_prefix(DETACHED_LAUNCH_FLAG)?.strip_prefix('=')?;
    Some(pid.parse::<u32>().ok().filter(|pid| *pid != 0))
}

/// A message to log after the Tauri logger is initialized.
#[derive(Debug, PartialEq, Eq)]
pub struct WrapperLog {
    pub level: WrapperLogLevel,
    pub message: String,
}

/// Severity for a deferred wrapper log message.
#[derive(Debug, PartialEq, Eq)]
pub enum WrapperLogLevel {
    Error,
    Warn,
}

/// Outcome of inspecting startup arguments for wrapper mode.
#[derive(Debug, PartialEq, Eq)]
pub enum WrapperLaunchAction {
    /// Continue starting the Tauri application in this process.
    RunApp {
        skip_auto_launch: bool,
        deferred_log: Option<WrapperLog>,
        /// Game process already launched by the wrapper, when known.
        wrapper_game_pid: Option<u32>,
    },
    /// The game and a detached app instance were started; exit this wrapper process.
    ExitWrapper,
}

/// Represents a plan to launch the actual game from wrapper mode.
#[derive(Debug, PartialEq)]
pub struct WrapperLaunchPlan {
    pub program: OsString,
    pub args: Vec<OsString>,
}

/// Validates if the given path looks like an executable.
///
/// On Windows, checks if the path ends with .exe (case-insensitive).
/// On other platforms, accepts any non-empty path.
fn is_executable_path(path: &OsStr) -> bool {
    #[cfg(target_os = "windows")]
    {
        let path_str = path.to_string_lossy().to_lowercase();
        path_str.ends_with(".exe")
    }

    #[cfg(not(target_os = "windows"))]
    {
        !path.is_empty()
    }
}

/// Parses the command-line arguments to determine if wrapper mode is active.
///
/// Wrapper mode is detected when Steam passes:
/// Index 0: Path to the manager executable
/// Index 1: Path to the actual game executable (must look like an executable)
/// Index 2+: Additional game arguments
///
/// Returns Some(WrapperLaunchPlan) if wrapper mode is detected, None otherwise.
pub fn parse_wrapper_args_os<I>(args: I) -> Option<WrapperLaunchPlan>
where
    I: IntoIterator<Item = OsString>,
{
    let args_vec: Vec<OsString> = args.into_iter().collect();

    // Need at least 2 args: [manager_path, game_path]
    if args_vec.len() < 2 {
        return None;
    }

    // Never treat the detached-launch flag as a game executable.
    if parse_detached_launch_arg(&args_vec[1]).is_some() {
        return None;
    }

    // Validate that arg[1] looks like an executable path
    if !is_executable_path(&args_vec[1]) {
        return None;
    }

    // Skip index 0 (manager path), take index 1 as program
    let program = args_vec[1].clone();

    // Index 2+ are forwarded args
    let forwarded_args = args_vec[2..].to_vec();

    Some(WrapperLaunchPlan {
        program,
        args: forwarded_args,
    })
}

/// Executes the wrapper launch plan by spawning the game process and returns its PID.
///
/// This function spawns the game process and returns immediately without waiting.
/// Uses debug_output for logging since the Tauri logger plugin is not yet initialized.
pub fn launch_wrapper_plan(plan: &WrapperLaunchPlan) -> Result<u32, String> {
    debug_output(&format!(
        "Wrapper mode: Launching game: {:?} with {} args",
        plan.program,
        plan.args.len()
    ));

    let mut cmd = Command::new(&plan.program);
    cmd.args(&plan.args);

    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn game process: {}", e))?;
    let game_pid = child.id();

    debug_output(&format!(
        "Game process spawned successfully (pid {game_pid})"
    ));
    Ok(game_pid)
}

/// Returns the wrapper-launched game PID when `args` indicate a detached app instance.
fn detached_launch_game_pid(args: &[OsString]) -> Option<Option<u32>> {
    args.get(1).and_then(|arg| parse_detached_launch_arg(arg))
}

/// Starts a fresh instance of this executable through `explorer.exe` via Shell COM so that the
/// process has `explorer.exe` as its parent, inherits a clean user environment without Steam
/// variables, and stays outside Steam's game process tracking. `flag` carries the detached-launch
/// flag with the wrapper-launched game PID.
#[cfg(target_os = "windows")]
fn spawn_detached_app(flag: &str) -> Result<(), String> {
    use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IDispatch, IServiceProvider,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{
        CSIDL_DESKTOP, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows,
        SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{BSTR, Interface};

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: balances the successful CoInitializeEx on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    let exe = std::env::current_exe()
        .map_err(|e| format!("Failed to resolve current executable path: {e}"))?;
    let exe_str = exe.to_string_lossy();
    let exe_path = exe_str.strip_prefix(r"\\?\").unwrap_or(&exe_str);
    let work_dir = exe.parent().map(|dir| {
        let dir_str = dir.to_string_lossy();
        dir_str.strip_prefix(r"\\?\").unwrap_or(&dir_str).to_owned()
    });

    // SAFETY: COM calls run on the main thread before Tauri initializes; `_com` is declared first
    // so Rust drops every COM interface pointer before `CoUninitialize` executes.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = if hr == S_OK || hr == S_FALSE {
            true
        } else if hr == RPC_E_CHANGED_MODE {
            false
        } else {
            return Err(format!("CoInitializeEx failed: {hr:?}"));
        };
        let _com = ComGuard(should_uninit);

        let shell_windows: IShellWindows =
            CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)
                .map_err(|e| format!("Failed to create IShellWindows: {e}"))?;

        let mut hwnd = 0i32;
        let loc = VARIANT::from(CSIDL_DESKTOP as i32);
        let empty = VARIANT::default();
        let desktop: IDispatch = shell_windows
            .FindWindowSW(&loc, &empty, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)
            .map_err(|e| format!("Failed to locate desktop shell window: {e}"))?;

        let service_provider: IServiceProvider = desktop
            .cast()
            .map_err(|e| format!("Failed to cast desktop to IServiceProvider: {e}"))?;
        let shell_browser: IShellBrowser = service_provider
            .QueryService(&SID_STopLevelBrowser)
            .map_err(|e| format!("Failed to query IShellBrowser: {e}"))?;
        let shell_view = shell_browser
            .QueryActiveShellView()
            .map_err(|e| format!("Failed to query active IShellView: {e}"))?;
        let background: IDispatch = shell_view
            .GetItemObject(SVGIO_BACKGROUND)
            .map_err(|e| format!("Failed to get desktop background object: {e}"))?;
        let folder_view: IShellFolderViewDual = background
            .cast()
            .map_err(|e| format!("Failed to cast background to IShellFolderViewDual: {e}"))?;
        let shell_app = folder_view
            .Application()
            .map_err(|e| format!("Failed to get Shell Application object: {e}"))?;
        let shell_dispatch: IShellDispatch2 = shell_app
            .cast()
            .map_err(|e| format!("Failed to cast Shell Application to IShellDispatch2: {e}"))?;

        let file = BSTR::from(exe_path);
        let vargs = VARIANT::from(BSTR::from(flag));
        let vdir = match work_dir {
            Some(dir) => VARIANT::from(BSTR::from(dir.as_str())),
            None => VARIANT::default(),
        };
        let vop = VARIANT::from(BSTR::from("open"));
        let vshow = VARIANT::from(SW_SHOWNORMAL.0);

        shell_dispatch
            .ShellExecute(&file, &vargs, &vdir, &vop, &vshow)
            .map_err(|e| format!("IShellDispatch2::ShellExecute failed: {e}"))?;
    }

    debug_output("Detached app process started via desktop shell");
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn spawn_detached_app(_flag: &str) -> Result<(), String> {
    Err("Detached desktop shell launch is only supported on Windows".to_string())
}

/// Returns whether the current process runs with an elevated token.
#[cfg(target_os = "windows")]
fn is_process_elevated() -> Result<bool, String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default(); // noscan: Windows API handle name
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| format!("OpenProcessToken failed: {e}"))?;

        let mut elevation = TOKEN_ELEVATION::default(); // noscan: Windows API constant name
        let mut size = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
        let result = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            size,
            &mut size,
        );
        let _ = CloseHandle(token);
        result.map_err(|e| format!("GetTokenInformation failed: {e}"))?;
        Ok(elevation.TokenIsElevated != 0)
    }
}

#[cfg(not(target_os = "windows"))]
fn is_process_elevated() -> Result<bool, String> {
    Ok(false)
}

/// Resolves wrapper-mode startup using injectable launchers for testing.
fn handle_wrapper_args<G, D>(
    args: &[OsString],
    launch_game: G,
    launch_detached: D,
    elevation: Result<bool, String>,
) -> WrapperLaunchAction
where
    G: FnOnce(&WrapperLaunchPlan) -> Result<u32, String>,
    D: FnOnce(&str) -> Result<(), String>,
{
    if let Some(wrapper_game_pid) = detached_launch_game_pid(args) {
        debug_output("Detached wrapper launch flag detected; skipping auto-launch");
        return WrapperLaunchAction::RunApp {
            skip_auto_launch: true,
            deferred_log: None,
            wrapper_game_pid,
        };
    }

    if let Some(plan) = parse_wrapper_args_os(args.iter().cloned()) {
        debug_output("Wrapper mode detected");

        match launch_game(&plan) {
            Ok(game_pid) => {
                debug_output("Wrapper launch completed successfully");
                let skip_message = match elevation {
                    Ok(true) => Some((
                        WrapperLogLevel::Warn,
                        "Wrapper mode: process is elevated; skipping detached handoff and continuing in-process so the app keeps the caller elevation. Steam may track the app until it exits.".to_string(),
                    )),
                    Err(e) => Some((
                        WrapperLogLevel::Error,
                        format!(
                            "Wrapper mode: could not determine process elevation; skipping detached handoff and continuing in-process so the app keeps the caller access (Steam may track the app until it exits): {e}"
                        ),
                    )),
                    Ok(false) => None,
                };
                if let Some((level, msg)) = skip_message {
                    debug_output(&msg);
                    return WrapperLaunchAction::RunApp {
                        skip_auto_launch: true,
                        deferred_log: Some(WrapperLog {
                            level,
                            message: msg,
                        }),
                        wrapper_game_pid: Some(game_pid),
                    };
                }
                match launch_detached(&detached_launch_arg(game_pid)) {
                    Ok(()) => return WrapperLaunchAction::ExitWrapper,
                    Err(e) => {
                        let msg = format!(
                            "Detached app launch failed; continuing in-process (Steam may track the app until it exits): {e}"
                        );
                        debug_output(&msg);
                        return WrapperLaunchAction::RunApp {
                            skip_auto_launch: true,
                            deferred_log: Some(WrapperLog {
                                level: WrapperLogLevel::Error,
                                message: msg,
                            }),
                            wrapper_game_pid: Some(game_pid),
                        };
                    }
                }
            }
            Err(e) => {
                let msg = format!("Wrapper launch failed: {e}");
                debug_output(&msg);
                return WrapperLaunchAction::RunApp {
                    skip_auto_launch: false,
                    deferred_log: Some(WrapperLog {
                        level: WrapperLogLevel::Error,
                        message: msg,
                    }),
                    wrapper_game_pid: None,
                };
            }
        }
    }

    WrapperLaunchAction::RunApp {
        skip_auto_launch: false,
        deferred_log: None,
        wrapper_game_pid: None,
    }
}

/// Checks command-line arguments and launches the game (and a detached app instance on Windows)
/// if in wrapper mode.
///
/// Note: Uses debug_output for logging since the Tauri logger plugin is not yet initialized.
/// In Windows release builds, output is sent to OutputDebugString (viewable via DebugView).
pub fn maybe_launch_from_wrapper_args() -> WrapperLaunchAction {
    let args: Vec<OsString> = std::env::args_os().collect();
    handle_wrapper_args(
        &args,
        launch_wrapper_plan,
        spawn_detached_app,
        is_process_elevated(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_wrapper_args_os_returns_none_when_only_manager_path() {
        let args = vec![OsString::from("C:\\Manager.exe")];
        let result = parse_wrapper_args_os(args);
        assert_eq!(result, None);
    }

    #[test]
    fn parse_wrapper_args_os_returns_program_when_no_additional_args() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from("C:\\Game.exe"),
        ];
        let result = parse_wrapper_args_os(args);
        assert_eq!(
            result,
            Some(WrapperLaunchPlan {
                program: OsString::from("C:\\Game.exe"),
                args: vec![],
            })
        );
    }

    #[test]
    fn parse_wrapper_args_os_forwards_all_game_args() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from("C:\\Game.exe"),
            OsString::from("-windowed"),
            OsString::from("-width"),
            OsString::from("1920"),
        ];
        let result = parse_wrapper_args_os(args);
        assert_eq!(
            result,
            Some(WrapperLaunchPlan {
                program: OsString::from("C:\\Game.exe"),
                args: vec![
                    OsString::from("-windowed"),
                    OsString::from("-width"),
                    OsString::from("1920"),
                ],
            })
        );
    }

    #[test]
    fn parse_wrapper_args_os_handles_empty_args() {
        let args: Vec<OsString> = vec![];
        let result = parse_wrapper_args_os(args);
        assert_eq!(result, None);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn parse_wrapper_args_os_rejects_non_executable_flag() {
        let args = vec![OsString::from("C:\\Manager.exe"), OsString::from("--debug")];
        let result = parse_wrapper_args_os(args);
        assert_eq!(result, None);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn parse_wrapper_args_os_accepts_uppercase_exe() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from("C:\\Game.EXE"),
        ];
        let result = parse_wrapper_args_os(args);
        assert_eq!(
            result,
            Some(WrapperLaunchPlan {
                program: OsString::from("C:\\Game.EXE"),
                args: vec![],
            })
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn parse_wrapper_args_os_rejects_non_exe_extension() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from("C:\\Game.txt"),
        ];
        let result = parse_wrapper_args_os(args);
        assert_eq!(result, None);
    }

    /// Requirement: the detached-launch flag is never treated as a game executable on any platform,
    /// and instructs the detached app instance to skip auto-launching the game.
    /// Not redundant: no other test checks the detached-launch flag.
    #[test]
    fn detached_launch_flag_skips_auto_launch_without_spawning() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from(DETACHED_LAUNCH_FLAG),
        ];
        assert_eq!(parse_wrapper_args_os(args.clone()), None);

        let mut game_called = false;
        let mut detached_called = false;
        let action = handle_wrapper_args(
            &args,
            |_| {
                game_called = true;
                Ok(1)
            },
            |_| {
                detached_called = true;
                Ok(())
            },
            Ok(false),
        );

        assert_eq!(
            action,
            WrapperLaunchAction::RunApp {
                skip_auto_launch: true,
                deferred_log: None,
                wrapper_game_pid: None,
            }
        );
        assert!(!game_called);
        assert!(!detached_called);
    }

    /// Requirement: a detached instance started with the wrapper's game PID reports that PID to
    /// the monitor while skipping auto-launch; other launchers do not run.
    /// Not redundant: no other test checks the PID carried by the detached-launch flag.
    #[test]
    fn detached_launch_flag_carries_wrapper_game_pid() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from(detached_launch_arg(4321)),
        ];
        assert_eq!(parse_wrapper_args_os(args.clone()), None);

        let mut game_called = false;
        let mut detached_called = false;
        let action = handle_wrapper_args(
            &args,
            |_| {
                game_called = true;
                Ok(1)
            },
            |_| {
                detached_called = true;
                Ok(())
            },
            Ok(false),
        );

        assert_eq!(
            action,
            WrapperLaunchAction::RunApp {
                skip_auto_launch: true,
                deferred_log: None,
                wrapper_game_pid: Some(4321),
            }
        );
        assert!(!game_called);
        assert!(!detached_called);
    }

    /// Requirement: in wrapper mode, launching the game and then the detached app exits the
    /// wrapper process so Steam does not track the app.
    /// Not redundant: no other test verifies wrapper handoff order and exit outcome.
    #[test]
    fn wrapper_mode_launches_game_then_detached_app_and_exits() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from("C:\\Game.exe"),
            OsString::from("-windowed"),
        ];
        let events = std::cell::RefCell::new(Vec::new());
        let action = handle_wrapper_args(
            &args,
            |plan| {
                events.borrow_mut().push(format!(
                    "game:{}:{:?}",
                    plan.program.to_string_lossy(),
                    plan.args
                ));
                Ok(42)
            },
            |flag| {
                events.borrow_mut().push(format!("detached:{flag}"));
                Ok(())
            },
            Ok(false),
        );

        assert_eq!(action, WrapperLaunchAction::ExitWrapper);
        assert_eq!(
            events.into_inner(),
            vec![
                "game:C:\\Game.exe:[\"-windowed\"]".to_string(),
                format!("detached:{}", detached_launch_arg(42)),
            ]
        );
    }

    /// Requirement: when launching the detached app fails after the game starts, the wrapper falls
    /// back to running the app in-process while skipping auto-launch.
    /// Not redundant: covers the shell-unavailable fallback path.
    #[test]
    fn wrapper_mode_falls_back_in_process_when_detached_launch_fails() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from("C:\\Game.exe"),
        ];
        let action = handle_wrapper_args(
            &args,
            |_| Ok(42),
            |_| Err("desktop shell unavailable".to_string()),
            Ok(false),
        );

        assert_eq!(
            action,
            WrapperLaunchAction::RunApp {
                skip_auto_launch: true,
                deferred_log: Some(WrapperLog {
                    level: WrapperLogLevel::Error,
                    message: "Detached app launch failed; continuing in-process (Steam may track the app until it exits): desktop shell unavailable".to_string(),
                }),
                wrapper_game_pid: Some(42),
            }
        );
    }

    /// Requirement: when launching the game fails in wrapper mode, no detached app is spawned and
    /// normal startup continues.
    /// Not redundant: covers game-launch failure without spurious detached spawn.
    #[test]
    fn wrapper_mode_does_not_spawn_detached_app_when_game_launch_fails() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from("C:\\MissingGame.exe"),
        ];
        let mut detached_called = false;
        let action = handle_wrapper_args(
            &args,
            |_| Err("not found".to_string()),
            |_| {
                detached_called = true;
                Ok(())
            },
            Ok(false),
        );

        assert_eq!(
            action,
            WrapperLaunchAction::RunApp {
                skip_auto_launch: false,
                deferred_log: Some(WrapperLog {
                    level: WrapperLogLevel::Error,
                    message: "Wrapper launch failed: not found".to_string(),
                }),
                wrapper_game_pid: None,
            }
        );
        assert!(!detached_called);
    }

    /// Requirement: normal startup without wrapper args runs the app without skipping auto-launch
    /// and invokes neither launcher.
    /// Not redundant: verifies the non-wrapper path of `handle_wrapper_args`.
    #[test]
    fn normal_startup_runs_app_with_auto_launch_enabled() {
        let args = vec![OsString::from("C:\\Manager.exe")];
        let mut game_called = false;
        let mut detached_called = false;
        let action = handle_wrapper_args(
            &args,
            |_| {
                game_called = true;
                Ok(7)
            },
            |_| {
                detached_called = true;
                Ok(())
            },
            Ok(false),
        );

        assert_eq!(
            action,
            WrapperLaunchAction::RunApp {
                skip_auto_launch: false,
                deferred_log: None,
                wrapper_game_pid: None,
            }
        );
        assert!(!game_called);
        assert!(!detached_called);
    }

    /// Requirement: when the wrapper runs elevated, the game still launches but the detached
    /// unelevated handoff is skipped and the wrapper stays in-process so the app keeps elevation.
    /// Not redundant: covers the elevation guard that no other test exercises.
    #[test]
    fn wrapper_mode_skips_handoff_when_elevated() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from("C:\\Game.exe"),
            OsString::from("-windowed"),
        ];
        let events = std::cell::RefCell::new(Vec::new());
        let action = handle_wrapper_args(
            &args,
            |plan| {
                events
                    .borrow_mut()
                    .push(format!("game:{}", plan.program.to_string_lossy()));
                Ok(42)
            },
            |_| {
                events.borrow_mut().push("detached".to_string());
                Ok(())
            },
            Ok(true),
        );

        assert_eq!(
            action,
            WrapperLaunchAction::RunApp {
                skip_auto_launch: true,
                deferred_log: Some(WrapperLog {
                    level: WrapperLogLevel::Warn,
                    message: "Wrapper mode: process is elevated; skipping detached handoff and continuing in-process so the app keeps the caller elevation. Steam may track the app until it exits.".to_string(),
                }),
                wrapper_game_pid: Some(42),
            }
        );
        assert_eq!(events.into_inner(), vec!["game:C:\\Game.exe".to_string()]);
    }

    /// Requirement: when the process elevation cannot be determined, the wrapper keeps the
    /// caller access by skipping the detached handoff and logs the failure as an error.
    /// Not redundant: covers the elevation-query failure path that no other test exercises.
    #[test]
    fn wrapper_mode_skips_handoff_when_elevation_check_fails() {
        let args = vec![
            OsString::from("C:\\Manager.exe"),
            OsString::from("C:\\Game.exe"),
        ];
        let mut detached_called = false;
        let action = handle_wrapper_args(
            &args,
            |_| Ok(42),
            |_| {
                detached_called = true;
                Ok(())
            },
            Err("OpenProcessToken failed".to_string()),
        );

        assert_eq!(
            action,
            WrapperLaunchAction::RunApp {
                skip_auto_launch: true,
                deferred_log: Some(WrapperLog {
                    level: WrapperLogLevel::Error,
                    message: "Wrapper mode: could not determine process elevation; skipping detached handoff and continuing in-process so the app keeps the caller access (Steam may track the app until it exits): OpenProcessToken failed".to_string(),
                }),
                wrapper_game_pid: Some(42),
            }
        );
        assert!(!detached_called);
    }
}
