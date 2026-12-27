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

/// A Steam account that has settings on this computer.
#[derive(Debug, PartialEq, Serialize)]
pub struct SteamAccount {
    /// The name of the account folder in `userdata`.
    id: String,
    /// The profile name, which is not unique.
    name: String,
}

/// Lists the accounts, the last used one first.
pub fn accounts() -> Result<Vec<SteamAccount>, String> {
    list_accounts(&steam_dir()?)
}

/// Reads the state of the account `id`.
pub fn get(id: &str) -> Result<SteamLaunch, String> {
    read_state(&config_path(&steam_dir()?, id)?, &current_exe()?)
}

/// Sets or clears the launch option of the account `id`.
pub fn set(id: &str, enabled: bool) -> Result<SteamLaunch, String> {
    log::info!("Changing the Steam launch option: enabled={enabled}");
    let result = (|| {
        let config = config_path(&steam_dir()?, id)?;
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

/// Returns the settings file of the account `id`, which must be a number, so that it names no other
/// folder.
fn config_path(steam: &Path, id: &str) -> Result<PathBuf, String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err("The Steam account is not valid".to_string());
    }
    Ok(steam
        .join("userdata")
        .join(id)
        .join("config")
        .join("localconfig.vdf"))
}

/// Lists the accounts with a settings file. Steam writes the file of the account in use, so the
/// newest file belongs to the last used account.
fn list_accounts(steam: &Path) -> Result<Vec<SteamAccount>, String> {
    let mut accounts: Vec<_> = fs::read_dir(steam.join("userdata"))
        .map_err(|e| format!("The Steam accounts cannot be read: {e}"))?
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().into_string().ok()?;
            let path = config_path(steam, &id).ok()?;
            let modified = fs::metadata(&path).ok()?.modified().ok()?;
            let name = read_profile_name(&path).unwrap_or_else(|| "Unknown name".to_string());
            Some((modified, SteamAccount { id, name }))
        })
        .collect();
    if accounts.is_empty() {
        return Err("Steam has no account settings on this computer".to_string());
    }
    accounts.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    Ok(accounts.into_iter().map(|(_, account)| account).collect())
}

fn read_profile_name(config: &Path) -> Option<String> {
    let vdf = fs::read(config).ok()?;
    let range = find_value(&vdf, &["UserLocalConfigStore", "friends"], "PersonaName")
        .ok()?
        .value?;
    Some(unescape(&String::from_utf8_lossy(&vdf[range])))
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
/// `localconfig.vdf.itd-odd-save-manager.bak`, and returns the state read from the file. The backup
/// copy may be written before a late refusal; localconfig.vdf is not changed by that refusal.
// known-limit: Steam can start or write the file in the interval between the final checks and the
// rename. The app cannot close that interval without a lock that Steam honors.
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
        let prepared = crate::atomic_file::prepare_replace(config, &option.replaced(&old, &text))
            .map_err(|e| format!("The Steam settings file cannot be written: {e}"))?;
        if steam_is_running()? {
            return Err("Steam is running. Exit Steam, then try again.".to_string());
        }
        let current = read_config(config)?;
        if current != old {
            return Err(
                "The Steam settings file changed while this app was reading it. Try again."
                    .to_string(),
            );
        }
        prepared
            .commit(config)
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

fn damaged() -> String {
    "The Steam settings file has an unexpected format".to_string()
}

/// The position of a value in the bytes of a VDF file.
struct Found {
    /// The escaped value without its quotes, if the block has the key.
    value: Option<Range<usize>>,
    /// The position after the opening brace of the block, if the file has the block.
    block_start: Option<usize>,
}

/// Finds `key` in the block at `path`. Names match without case. Fails for a file that is not
/// made only of quoted strings and balanced blocks, or that has a duplicate or block-valued item on
/// the path to the value.
fn find_value(vdf: &[u8], path: &[&str], key: &str) -> Result<Found, String> {
    let in_block = |blocks: &[&[u8]]| {
        blocks.len() == path.len()
            && blocks
                .iter()
                .zip(path)
                .all(|(block, name)| block.eq_ignore_ascii_case(name.as_bytes()))
    };
    let on_path = |blocks: &[&[u8]]| {
        blocks.len() < path.len()
            && blocks
                .iter()
                .zip(path)
                .all(|(block, name)| block.eq_ignore_ascii_case(name.as_bytes()))
    };

    let mut blocks: Vec<&[u8]> = Vec::new();
    let mut name: Option<&[u8]> = None;
    let mut found = Found {
        value: None,
        block_start: None,
    };
    let mut seen_path = vec![false; path.len()];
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
                match name.take() {
                    None => name = Some(&vdf[start..i]),
                    Some(name) => {
                        if on_path(&blocks)
                            && name.eq_ignore_ascii_case(path[blocks.len()].as_bytes())
                        {
                            return Err(damaged());
                        }
                        if name.eq_ignore_ascii_case(key.as_bytes()) && in_block(&blocks) {
                            if found.value.is_some() {
                                return Err(damaged());
                            }
                            found.value = Some(start..i);
                        }
                    }
                }
                i += 1;
            }
            b'{' => {
                let block_name = name.take().ok_or_else(damaged)?;
                if block_name.eq_ignore_ascii_case(key.as_bytes()) && in_block(&blocks) {
                    return Err(damaged());
                }
                if on_path(&blocks)
                    && block_name.eq_ignore_ascii_case(path[blocks.len()].as_bytes())
                {
                    let level = blocks.len();
                    if seen_path[level] {
                        return Err(damaged());
                    }
                    seen_path[level] = true;
                }
                blocks.push(block_name);
                if in_block(&blocks) {
                    found.block_start = Some(i);
                }
            }
            b'}' if name.is_none() && blocks.pop().is_some() => {}
            byte if byte.is_ascii_whitespace() => {}
            _ => return Err(damaged()),
        }
    }
    if name.is_some() || !blocks.is_empty() {
        return Err(damaged());
    }
    Ok(found)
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
    fn find(vdf: &[u8]) -> Result<Self, String> {
        let Found { value, block_start } = find_value(vdf, &GAME_BLOCK, "LaunchOptions")?;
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

    /// Returns `vdf` with the launch option `text`. Each other byte stays the same. A new key uses
    /// the line end of the file. Clearing an added key leaves an empty value.
    fn replaced(&self, vdf: &[u8], text: &str) -> Vec<u8> {
        let text = escape(text);
        let (range, text) = match &self.value {
            Some(range) => (range.clone(), text),
            None => {
                let line_end = if vdf.windows(2).any(|w| w == b"\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                (
                    self.block_start..self.block_start,
                    format!("{line_end}\t\t\t\t\t\t\"LaunchOptions\"\t\t\"{text}\""),
                )
            }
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
    /// copy of the old file.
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

    /// Requirement: a new line uses the line end of the file, and a clear leaves the same effect
    /// as the original value. No-key and command-only forms keep their Steam effect after a round trip.
    #[test]
    fn added_line_keeps_file_line_end_and_clear_keeps_effect() {
        let crlf = |bytes: Vec<u8>| -> Vec<u8> {
            let mut out = Vec::with_capacity(bytes.len());
            for b in bytes {
                if b == b'\n' {
                    out.extend_from_slice(b"\r\n");
                } else {
                    out.push(b);
                }
            }
            out
        };
        let before = crlf(vdf(""));
        let (dir, path) = write_config(&before);
        let state = change(&path, EXE, true, || Ok(false)).unwrap();
        assert_eq!(state, SteamLaunch::On);
        let enabled = fs::read(&path).unwrap();
        let enabled_text = String::from_utf8_lossy(&enabled).into_owned();
        assert!(
            enabled_text.contains("\r\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\""),
            "added line must use CRLF: {enabled_text:?}"
        );
        let bare = "\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"";
        let cr = "\r\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"";
        assert!(
            enabled_text.matches(bare).count() == enabled_text.matches(cr).count(),
            "added line must not use a bare LF: {enabled_text:?}"
        );

        let state = change(&path, EXE, false, || Ok(false)).unwrap();
        assert_eq!(state, SteamLaunch::Off);
        let cleared = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
        // Clearing leaves an empty LaunchOptions key (same effect as no key).
        assert!(
            cleared.contains("\"LaunchOptions\"\t\t\"\""),
            "clear should leave an empty key: {cleared:?}"
        );
        assert!(!cleared.contains("\r\r\n"), "no doubled CR: {cleared:?}");
        let copy = dir.path().join("localconfig.vdf.itd-odd-save-manager.bak");
        assert_eq!(fs::read(copy).unwrap(), enabled);

        // %command% -windowed round trip: effect stays Off, exact command form is not restored.
        let (_dir2, path2) = write_config(&with_options("%command% -windowed"));
        let on = change(&path2, EXE, true, || Ok(false)).unwrap();
        assert_eq!(on, SteamLaunch::On);
        let off = change(&path2, EXE, false, || Ok(false)).unwrap();
        assert_eq!(off, SteamLaunch::Off);
        let text = LaunchOption::find(&fs::read(&path2).unwrap()).unwrap().text;
        assert_eq!(text, "-windowed");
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
            let calls = std::cell::Cell::new(0u32);
            let error = change(&path, EXE, true, || {
                let n = calls.get() + 1;
                calls.set(n);
                Ok(running && n == 1)
            })
            .unwrap_err();
            assert!(error.contains(message), "{error}");
            assert_eq!(fs::read(&path).unwrap(), contents);
            assert_eq!(file_count(&dir), 1);
        }
    }

    /// Requirement: the final Steam and snapshot checks run after the backup and replacement temp file
    /// are written and flushed. A refusal removes the temp file and leaves localconfig.vdf unchanged;
    /// the backup copy may already have been written with the snapshot.
    #[test]
    fn late_refusal_happens_after_writes_and_removes_temp() {
        // Steam starts at the final check.
        let before = with_options("-dx12");
        let (dir, path) = write_config(&before);
        let calls = std::cell::Cell::new(0u32);
        let path_for_check = path.clone();
        let before_for_check = before.clone();
        let error = change(&path, EXE, true, || {
            let n = calls.get() + 1;
            calls.set(n);
            if n > 1 {
                let bak = path_for_check.with_extension("vdf.itd-odd-save-manager.bak");
                assert_eq!(fs::read(&bak).unwrap(), before_for_check);
                let tmp_count = fs::read_dir(path_for_check.parent().unwrap())
                    .unwrap()
                    .flatten()
                    .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("tmp"))
                    .count();
                assert!(tmp_count > 0, "temp file should exist before final check");
                assert_eq!(fs::read(&path_for_check).unwrap(), before_for_check);
                return Ok(true);
            }
            Ok(false)
        })
        .unwrap_err();
        assert!(error.contains("Exit Steam"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), before);
        let tmp_count = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("tmp"))
            .count();
        assert_eq!(tmp_count, 0, "temp file must be removed on refusal");
        let bak = dir.path().join("localconfig.vdf.itd-odd-save-manager.bak");
        assert_eq!(fs::read(&bak).unwrap(), before);

        // The file changes at the final check.
        let before = with_options("-dx12");
        let (dir, path) = write_config(&before);
        let changed_by_steam = with_options("-dx12 -new");
        let calls = std::cell::Cell::new(0u32);
        let path_for_check = path.clone();
        let before_for_check = before.clone();
        let changed_for_closure = changed_by_steam.clone();
        let error = change(&path, EXE, true, || {
            let n = calls.get() + 1;
            calls.set(n);
            if n > 1 {
                let bak = path_for_check.with_extension("vdf.itd-odd-save-manager.bak");
                assert_eq!(fs::read(&bak).unwrap(), before_for_check);
                let tmp_count = fs::read_dir(path_for_check.parent().unwrap())
                    .unwrap()
                    .flatten()
                    .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("tmp"))
                    .count();
                assert!(tmp_count > 0, "temp file should exist before final check");
                fs::write(&path_for_check, &changed_for_closure).unwrap();
            }
            Ok(false)
        })
        .unwrap_err();
        assert!(error.contains("changed"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), changed_by_steam);
        let tmp_count = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("tmp"))
            .count();
        assert_eq!(tmp_count, 0, "temp file must be removed on refusal");
        let bak = dir.path().join("localconfig.vdf.itd-odd-save-manager.bak");
        assert_eq!(fs::read(&bak).unwrap(), before);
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

    /// Requirement: the accounts are listed by last use, with their profile names, and an ID names no
    /// other folder. The other tests get the path of the file.
    #[test]
    fn accounts_are_listed_by_last_use() {
        let steam = tempdir().unwrap();
        assert!(list_accounts(steam.path()).is_err());
        let named = br#""UserLocalConfigStore" { "friends" { "7" { "PersonaName" "x" } "PersonaName" "A \"b\"" } }"#;
        for (id, age, contents) in [
            ("2", 60, named.as_slice()),
            ("3", 0, b"damaged"),
            ("4", 120, b""),
            ("ac", 0, named),
        ] {
            let dir = steam.path().join("userdata").join(id).join("config");
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("localconfig.vdf");
            fs::write(&path, contents).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
        }
        fs::create_dir_all(steam.path().join("userdata").join("5")).unwrap();

        let accounts = list_accounts(steam.path()).unwrap();
        let shown: Vec<_> = accounts
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("3", "Unknown name"),
                ("2", "A \"b\""),
                ("4", "Unknown name")
            ]
        );
        for id in ["", "..", "../2", "2/../3"] {
            assert!(config_path(steam.path(), id).is_err(), "{id}");
        }
    }

    /// Requirement: a duplicate or block-valued item on the path to the launch option is refused,
    /// so the app never edits the wrong copy or adds a second one.
    #[test]
    fn unexpected_structure_on_the_path_is_refused() {
        let game = format!(
            "\t\t\t\t\t\"2239710\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"{WRAPPED}\"\n\t\t\t\t\t}}\n"
        );
        let game_block = |body: &str| {
            format!(
                "\"UserLocalConfigStore\"\n{{\n\t\"Software\"\n\t{{\n\t\t\"Valve\"\n\t\t{{\n\t\t\t\"Steam\"\n\t\t\t{{\n\t\t\t\t\"apps\"\n\t\t\t\t{{\n{body}\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n"
            )
            .into_bytes()
        };
        let cases: Vec<(&str, Vec<u8>)> = vec![
            (
                "duplicate LaunchOptions key",
                game_block(
                    "\t\t\t\t\t\"2239710\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-dx12\"\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-other\"\n\t\t\t\t\t}\n",
                ),
            ),
            (
                "block-valued LaunchOptions",
                game_block(
                    "\t\t\t\t\t\"2239710\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\n\t\t\t\t\t\t{\n\t\t\t\t\t\t\t\"inner\"\t\t\"x\"\n\t\t\t\t\t\t}\n\t\t\t\t\t}\n",
                ),
            ),
            (
                "duplicate game block",
                game_block(&format!(
                    "{game}\t\t\t\t\t\"2239710\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"Playtime\"\t\t\"1\"\n\t\t\t\t\t}}\n"
                )),
            ),
            (
                "duplicate apps block",
                format!(
                    "\"UserLocalConfigStore\"\n{{\n\t\"Software\"\n\t{{\n\t\t\"Valve\"\n\t\t{{\n\t\t\t\"Steam\"\n\t\t\t{{\n\t\t\t\t\"apps\"\n\t\t\t\t{{\n{game}\t\t\t\t}}\n\t\t\t\t\"apps\"\n\t\t\t\t{{\n\t\t\t\t\t\"2239710\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"Playtime\"\t\t\"1\"\n\t\t\t\t\t}}\n\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n"
                )
                .into_bytes(),
            ),
            (
                "duplicate Steam block",
                format!(
                    "\"UserLocalConfigStore\"\n{{\n\t\"Software\"\n\t{{\n\t\t\"Valve\"\n\t\t{{\n\t\t\t\"Steam\"\n\t\t\t{{\n\t\t\t\t\"apps\"\n\t\t\t\t{{\n{game}\t\t\t\t}}\n\t\t\t}}\n\t\t\t\"Steam\"\n\t\t\t{{\n\t\t\t\t\"apps\"\n\t\t\t\t{{\n\t\t\t\t\t\"2239710\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"Playtime\"\t\t\"1\"\n\t\t\t\t\t}}\n\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n"
                )
                .into_bytes(),
            ),
        ];
        for (name, contents) in &cases {
            let (dir, path) = write_config(contents);
            let error = change(&path, EXE, false, || Ok(false)).unwrap_err();
            assert!(error.contains("unexpected format"), "{name}: {error}");
            assert_eq!(&fs::read(&path).unwrap(), contents, "{name}");
            assert_eq!(file_count(&dir), 1, "{name}");
        }
    }
}
