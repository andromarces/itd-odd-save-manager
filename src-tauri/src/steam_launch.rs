// ITD ODD Save Manager by andromarces

//! Reads and changes the launch option of the game in `localconfig.vdf` of Steam, so that Steam
//! starts this app with the game (see `wrapper_launch`).

use crate::atomic_file::replace_file;
use crate::game_manager::GAME_APP_ID;
use serde::Serialize;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// The part of a launch option that Steam replaces with the command of the game.
const COMMAND: &str = "%command%";

/// The blocks that lead to the settings of the game.
const GAME_BLOCK: [&str; 6] = [
    "UserLocalConfigStore",
    "Software",
    "Valve",
    "Steam",
    "apps",
    GAME_APP_ID,
];

/// Whether the launch option of the game starts this app.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SteamLaunch {
    On,
    Off,
    /// It starts an app with the same file name at another path.
    OtherCopy,
}

/// Reads the state from the Steam account that was used last.
pub fn get() -> Result<SteamLaunch, String> {
    read_state(&find_local_config(&steam_dir()?)?, &current_exe()?)
}

/// Sets or clears the launch option for the Steam account that was used last.
pub fn set(enabled: bool) -> Result<SteamLaunch, String> {
    log::info!("Changing the Steam launch option: enabled={enabled}");
    let result = (|| {
        let config = find_local_config(&steam_dir()?)?;
        change(&config, &current_exe()?, enabled, steam_is_running)
    })();
    match &result {
        Ok(state) => log::info!("Steam launch option state: {state:?}"),
        Err(e) => log::error!("Failed to change the Steam launch option: {e}"),
    }
    result
}

fn current_exe() -> Result<String, String> {
    std::env::current_exe()
        .map_err(|e| format!("The path of this app is unknown: {e}"))?
        .into_os_string()
        .into_string()
        .map_err(|_| "The path of this app is not valid Unicode".to_string())
}

#[cfg(windows)]
fn steam_dir() -> Result<PathBuf, String> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows_sys::w;

    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    // SAFETY: the names are NUL-terminated, and `size` is the size of `buffer` in bytes.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if code != ERROR_SUCCESS {
        return Err("Steam was not found".to_string());
    }
    let path = buffer.split(|unit| *unit == 0).next().unwrap_or_default();
    Ok(std::ffi::OsString::from_wide(path).into())
}

#[cfg(not(windows))]
fn steam_dir() -> Result<PathBuf, String> {
    Err("This setting is available only on Windows".to_string())
}

fn steam_is_running() -> Result<bool, String> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

    let mut system = System::new().map_err(|e| format!("The process list is unavailable: {e}"))?;
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    Ok(system
        .processes()
        .values()
        .any(|process| process.name().eq_ignore_ascii_case("steam.exe")))
}

/// Finds the settings file that Steam wrote last, which belongs to the account that was used last.
fn find_local_config(steam: &Path) -> Result<PathBuf, String> {
    fs::read_dir(steam.join("userdata"))
        .map_err(|e| format!("The Steam accounts cannot be read: {e}"))?
        .flatten()
        .map(|account| account.path().join("config").join("localconfig.vdf"))
        .filter_map(|path| Some((fs::metadata(&path).ok()?.modified().ok()?, path)))
        .max()
        .map(|(_, path)| path)
        .ok_or_else(|| "Steam has no account settings on this computer".to_string())
}

fn read_config(config: &Path) -> Result<Vec<u8>, String> {
    fs::read(config).map_err(|e| format!("The Steam settings file cannot be read: {e}"))
}

fn read_state(config: &Path, exe: &str) -> Result<SteamLaunch, String> {
    let options = LaunchOption::find(&read_config(config)?)?.text;
    Ok(match split_wrapper(&options, exe) {
        Some((path, _)) if path.eq_ignore_ascii_case(exe) => SteamLaunch::On,
        Some(_) => SteamLaunch::OtherCopy,
        None => SteamLaunch::Off,
    })
}

/// Writes the launch option if it differs, after a copy of the old file to
/// `localconfig.vdf.itd-odd-save-manager.bak`, and returns the state read from the file.
// known-limit: Steam can start between the process check and the write, and then drop the change
fn change(
    config: &Path,
    exe: &str,
    enabled: bool,
    steam_is_running: impl Fn() -> Result<bool, String>,
) -> Result<SteamLaunch, String> {
    // Before the read: Steam writes the file when it exits.
    let running = steam_is_running()?;
    let old = read_config(config)?;
    let option = LaunchOption::find(&old)?;
    let text = changed_options(&option.text, exe, enabled)?;
    if text != option.text {
        if running {
            return Err("Steam is running. Exit Steam, then try again.".to_string());
        }
        replace_file(&config.with_extension("vdf.itd-odd-save-manager.bak"), &old)
            .map_err(|e| format!("The Steam settings file cannot be copied: {e}"))?;
        replace_file(config, &option.replaced(&old, &text))
            .map_err(|e| format!("The Steam settings file cannot be written: {e}"))?;
    }
    read_state(config, exe)
}

/// Returns the text after a leading `%command%`.
fn after_command(options: &str) -> Option<&str> {
    let options = options.trim();
    let (command, rest) = options.split_at_checked(COMMAND.len())?;
    command.eq_ignore_ascii_case(COMMAND).then(|| rest.trim())
}

/// Splits `"<path>" %command% <flags>` into the path and the flags, if the path has the file name of
/// `exe`.
fn split_wrapper<'a>(options: &'a str, exe: &str) -> Option<(&'a str, &'a str)> {
    // `Path` does not split at a backslash on macOS.
    fn file_name(path: &str) -> Option<&str> {
        path.rsplit(['\\', '/']).next()
    }
    let (path, rest) = options.trim_start().strip_prefix('"')?.split_once('"')?;
    if !file_name(path)?.eq_ignore_ascii_case(file_name(exe)?) {
        return None;
    }
    Some((path, after_command(rest)?))
}

fn changed_options(options: &str, exe: &str, enabled: bool) -> Result<String, String> {
    let wrapper = split_wrapper(options, exe);
    if !enabled {
        return Ok(wrapper.map_or(options, |(_, flags)| flags).to_string());
    }
    let flags = match wrapper {
        Some((path, _)) if path.eq_ignore_ascii_case(exe) => return Ok(options.to_string()),
        Some((_, flags)) => flags,
        None => after_command(options).unwrap_or(options.trim()),
    };
    if flags.to_ascii_lowercase().contains(COMMAND) {
        return Err(
            "The Steam launch options of the game already start another program. Change them in Steam."
                .to_string(),
        );
    }
    Ok(format!("\"{exe}\" {COMMAND} {flags}")
        .trim_end()
        .to_string())
}

/// The launch option of the game in the bytes of a `localconfig.vdf`.
struct LaunchOption {
    /// The unescaped value, empty if the file has none.
    text: String,
    /// The escaped value without its quotes, if the file has one.
    value: Option<Range<usize>>,
    /// The position after the opening brace of the game block.
    block_start: usize,
}

impl LaunchOption {
    /// Fails for a file that is not made only of quoted strings and balanced blocks.
    fn find(vdf: &[u8]) -> Result<Self, String> {
        let damaged = || "The Steam settings file has an unexpected format".to_string();
        let in_game_block = |blocks: &[&[u8]]| {
            blocks.len() == GAME_BLOCK.len()
                && blocks
                    .iter()
                    .zip(GAME_BLOCK)
                    .all(|(block, name)| block.eq_ignore_ascii_case(name.as_bytes()))
        };

        let mut blocks: Vec<&[u8]> = Vec::new();
        let mut key: Option<&[u8]> = None;
        let mut value = None;
        let mut block_start = None;
        let mut i = 0;
        while let Some(byte) = vdf.get(i) {
            i += 1;
            match byte {
                b'"' => {
                    let start = i;
                    loop {
                        match vdf.get(i).ok_or_else(damaged)? {
                            b'"' => break,
                            b'\\' => i += 2,
                            _ => i += 1,
                        }
                    }
                    let text = &vdf[start..i];
                    match key.take() {
                        None => key = Some(text),
                        Some(name) => {
                            if value.is_none()
                                && name.eq_ignore_ascii_case(b"LaunchOptions")
                                && in_game_block(&blocks)
                            {
                                value = Some(start..i);
                            }
                        }
                    }
                    i += 1;
                }
                b'{' => {
                    blocks.push(key.take().ok_or_else(damaged)?);
                    if block_start.is_none() && in_game_block(&blocks) {
                        block_start = Some(i);
                    }
                }
                b'}' if key.is_none() && blocks.pop().is_some() => {}
                byte if byte.is_ascii_whitespace() => {}
                _ => return Err(damaged()),
            }
        }
        if key.is_some() || !blocks.is_empty() {
            return Err(damaged());
        }

        let block_start = block_start.ok_or(
            "Steam has no settings for the game yet. Start the game once from Steam, then try again.",
        )?;
        let text = match &value {
            Some(range) => {
                unescape(std::str::from_utf8(&vdf[range.clone()]).map_err(|_| damaged())?)
            }
            None => String::new(),
        };
        Ok(Self {
            text,
            value,
            block_start,
        })
    }

    /// Returns `vdf` with the launch option `text`. Each other byte stays the same.
    fn replaced(&self, vdf: &[u8], text: &str) -> Vec<u8> {
        let text = escape(text);
        let (range, text) = match &self.value {
            Some(range) => (range.clone(), text),
            None => (
                self.block_start..self.block_start,
                format!("\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"{text}\""),
            ),
        };
        [&vdf[..range.start], text.as_bytes(), &vdf[range.end..]].concat()
    }
}

/// The characters that a VDF string escapes, with the letter after the backslash.
const ESCAPES: [(char, char); 4] = [('\\', '\\'), ('"', '"'), ('\n', 'n'), ('\t', 't')];

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match ESCAPES.iter().find(|(plain, _)| *plain == c) {
            Some((_, letter)) => escaped.extend(['\\', *letter]),
            None => escaped.push(c),
        }
    }
    escaped
}

fn unescape(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            plain.push(c);
            continue;
        }
        let Some(letter) = chars.next() else { break };
        match ESCAPES.iter().find(|(_, l)| *l == letter) {
            Some((c, _)) => plain.push(*c),
            None => plain.extend(['\\', letter]),
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};
    use tempfile::{TempDir, tempdir};

    const EXE: &str = r"C:\Apps\ITD ODD Save Manager.exe";
    const WRAPPED: &str = r#"\"C:\\Apps\\ITD ODD Save Manager.exe\" %command%"#;
    const OTHER_COPY: &str = r#"\"D:\\Old\\itd odd save manager.exe\" %command%"#;

    /// A settings file with decoys: the same app ID under another `apps` block, another game with a
    /// launch option, escaped quotes, a brace in a string, and bytes that are not valid UTF-8.
    fn vdf(launch_line: &str) -> Vec<u8> {
        let mut text =
            b"\"UserLocalConfigStore\"\n{\n\t\"name\"\t\t\"\xff } \\\"x\\\" \\\\\"\n".to_vec();
        text.extend_from_slice(
            format!(
                "\t\"apps\"\n\t{{\n\t\t\"2239710\"\n\t\t{{\n\t\t\t\"LaunchOptions\"\t\t\"decoy\"\n\t\t}}\n\t}}\n\
                 \t\"Software\"\n\t{{\n\t\t\"valve\"\n\t\t{{\n\t\t\t\"Steam\"\n\t\t\t{{\n\t\t\t\t\"apps\"\n\t\t\t\t{{\n\
                 \t\t\t\t\t\"10\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-other\"\n\t\t\t\t\t}}\n\
                 \t\t\t\t\t\"2239710\"\n\t\t\t\t\t{{{launch_line}\n\t\t\t\t\t\t\"Playtime\"\t\t\"5\"\n\t\t\t\t\t}}\n\
                 \t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n"
            )
            .as_bytes(),
        );
        text
    }

    /// A settings file whose launch option has the escaped text `options`.
    fn with_options(options: &str) -> Vec<u8> {
        vdf(&format!("\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"{options}\""))
    }

    fn write_config(contents: &[u8]) -> (TempDir, PathBuf) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("localconfig.vdf");
        fs::write(&path, contents).unwrap();
        (dir, path)
    }

    fn file_count(dir: &TempDir) -> usize {
        fs::read_dir(dir.path()).unwrap().count()
    }

    /// Requirement: a change edits only the launch option of the game, keeps its flags, and keeps a
    /// copy of the old file. The only check of the bytes that a change writes.
    #[test]
    fn change_edits_only_the_launch_option() {
        let wrapped_flags = format!("{WRAPPED} -dx12 -name \\\"a b\\\"");
        for (before, enabled, after) in [
            (vdf(""), true, with_options(WRAPPED)),
            (with_options(""), true, with_options(WRAPPED)),
            (
                with_options("-dx12 -name \\\"a b\\\""),
                true,
                with_options(&wrapped_flags),
            ),
            (
                with_options("%command% -dx12"),
                true,
                with_options(&format!("{WRAPPED} -dx12")),
            ),
            (
                with_options(&format!("{OTHER_COPY} -dx12")),
                true,
                with_options(&format!("{WRAPPED} -dx12")),
            ),
            (with_options(WRAPPED), false, with_options("")),
            (
                with_options(&wrapped_flags),
                false,
                with_options("-dx12 -name \\\"a b\\\""),
            ),
            (with_options(OTHER_COPY), false, with_options("")),
        ] {
            let (dir, path) = write_config(&before);
            let state = change(&path, EXE, enabled, || Ok(false)).unwrap();
            let expected = if enabled {
                SteamLaunch::On
            } else {
                SteamLaunch::Off
            };
            assert_eq!(state, expected);
            assert_eq!(
                String::from_utf8_lossy(&fs::read(&path).unwrap()),
                String::from_utf8_lossy(&after)
            );
            let copy = dir.path().join("localconfig.vdf.itd-odd-save-manager.bak");
            assert_eq!(fs::read(copy).unwrap(), before);
            assert_eq!(file_count(&dir), 2);
        }
    }

    /// Requirement: a request that changes nothing writes nothing, also while Steam runs. The only
    /// check of the write guard.
    #[test]
    fn matching_state_writes_nothing() {
        for (contents, enabled) in [
            (with_options(WRAPPED), true),
            (with_options("-dx12"), false),
            (with_options("other.exe %command%"), false),
            (vdf(""), false),
        ] {
            let (dir, path) = write_config(&contents);
            let old = SystemTime::now() - Duration::from_secs(3600);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(old)
                .unwrap();
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            change(&path, EXE, enabled, || Ok(true)).unwrap();
            assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
            assert_eq!(file_count(&dir), 1);
        }
    }

    /// Requirement: the app refuses a change that Steam can overwrite, that would break the command
    /// of another program, or that needs a file it cannot parse. The only check of the refusals.
    #[test]
    fn unsafe_changes_are_refused() {
        let mut truncated = with_options("");
        truncated.truncate(truncated.len() - 3);
        for (contents, running, message) in [
            (with_options(""), true, "Exit Steam"),
            (
                with_options("other.exe %COMMAND% -x"),
                false,
                "another program",
            ),
            (truncated, false, "unexpected format"),
            (
                b"\"UserLocalConfigStore\"\n{\n}\n".to_vec(),
                false,
                "Start the game once",
            ),
        ] {
            let (dir, path) = write_config(&contents);
            let error = change(&path, EXE, true, || Ok(running)).unwrap_err();
            assert!(error.contains(message), "{error}");
            assert_eq!(fs::read(&path).unwrap(), contents);
            assert_eq!(file_count(&dir), 1);
        }
    }

    /// Requirement: the state tells this app, another copy, and no copy apart. The change test reads
    /// only the states that follow a change.
    #[test]
    fn state_follows_the_launch_option() {
        for (contents, expected) in [
            (vdf(""), SteamLaunch::Off),
            (with_options("other.exe %command%"), SteamLaunch::Off),
            (with_options(&format!("{WRAPPED} -dx12")), SteamLaunch::On),
            (with_options(OTHER_COPY), SteamLaunch::OtherCopy),
        ] {
            let (_dir, path) = write_config(&contents);
            assert_eq!(read_state(&path, EXE).unwrap(), expected);
        }
    }

    /// Requirement: with several accounts, the one used last applies. The other tests get the file.
    #[test]
    fn last_used_account_is_selected() {
        let steam = tempdir().unwrap();
        assert!(find_local_config(steam.path()).is_err());
        let config = |account: &str| {
            let dir = steam.path().join("userdata").join(account).join("config");
            fs::create_dir_all(&dir).unwrap();
            dir.join("localconfig.vdf")
        };
        config("1");
        for (account, age) in [("2", 60), ("3", 0), ("4", 120)] {
            let file = fs::File::create(config(account)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
        }
        assert_eq!(find_local_config(steam.path()).unwrap(), config("3"));
    }
}
