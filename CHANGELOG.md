# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Pre-push enforcement script with fail-fast checks (forbidden paths, gitignore sanity, secret heuristic, format, lint, clippy).
- Pre-push check that rejects file-wide lint suppressions.
- `noscan` marker to suppress false-positive secret detection in the pre-push script.
- Vite+ Git hooks, replacing manual git hooks.
- `oxfmt` formatting for non-Rust files.
- `ci-success` gate job as a stable required CI check.
- CI runs the Rust checks on macOS as well as Windows, and checks that the macOS icon file holds ICNS data.
- Dependabot configuration with package groups and Cargo support.
- Handling of stale game-running state when the auto-close setting is disabled.
- Clamping of the maximum backups setting to 0 or greater, with the normalized value shown in the input.
- SHA-256 hex validation test for backup file hashing.
- `.gitattributes` file.
- Arrow, Home, and End keys move between the tabs.
- "Start this app when the game starts from Steam" checkbox, which sets and clears the Steam launch option of the game while Steam is closed. The uninstaller shows a reminder to clear it for a normal uninstall.
- Release builds write a local log at level `info`, capped at about 1 MB. It holds times, file and folder paths (which can include the Windows user name), and game settings values. It records what the app does, such as backups made, restored, or deleted, game launch, start, and exit, and errors. It does not hold note text, and it is not transmitted.
- Weekly and manual `cargo audit` workflow that fails on a vulnerable Rust dependency.
- CI runs Clippy on the release configuration of the Rust crate, so an error in release-only code fails `ci-success`.

### Changed

- Save path validation is consolidated into the backend `set_save_path` command, and the `validate_path` command is removed.
- Backup index persistence prunes entries for deleted backups.
- Batch backup logic in the watcher fetches backups per game number.
- Backup list loading deduplicates requests and limits concurrency.
- `jiff` replaces the unmaintained `chrono` crate for backup timestamps. A backup folder named with a local time that a clock change skips is now listed. A backup is listed with the time of its saved file when that time matches the folder name, also in whole seconds. A whole, even second that is 1 or 2 seconds after a match also counts, because a copy through FAT32 or a Windows Explorer ZIP file rounds file times up in this way; the backup is then listed at the matching second. A time matches in the system time zone or in the time zone of folder names, which can differ only when "Adjust for daylight saving time automatically" is off. When neither rule applies, a folder named under another time zone offset takes the file time only if it is finer than 10 ms, as an NTFS drive stores it; otherwise the folder name applies.
- Watcher reliability and state consistency are improved.
- Backup file hashing is improved.
- Linux support is removed. The application targets Windows only.
- The backup index and the settings file are not written again when their content is unchanged.
- Turning on Auto-Close ends the wait of up to 30 seconds that the app makes while Auto-Close is off, so it starts to look for the game sooner.
- Set Path rejects a file name without a folder, with the message that the path must exist. Before, an existing file of that name gave a monitoring error.
- A backup folder named with the game number 0, which the app never creates, is no longer listed.
- The content security policy is tighter: it no longer allows asset URLs or inline styles.
- Dependencies are updated through Dependabot.
- The CI workflow pins its third-party actions to commit SHAs.

### Fixed

- A backup folder whose save file details (metadata, such as the modified time) cannot be read is skipped with a log warning, and no longer fails the whole backup list or a batch delete.
- When "Adjust for daylight saving time automatically" is off in Windows, the names of new backup folders follow the Windows clock.
- After "Adjust for daylight saving time automatically" changes while the app runs, backup times in the list and in the restore and delete confirmations use the same clock as new backup folder names, from the next load of the list, with no restart of the app.
- The backup list keeps refreshing after the save path or the backup limit changes.
- A backup limit change or a failed path change while the save folder is missing no longer clears the save path.
- Set Path rejects a missing path with an extension directly under an existing file, such as `gamesave_0.sav\other.sav`, and keeps the saved path. Before, it saved the path of `gamesave_0.sav` as the save folder.
- Starting the app with a missing save folder reports a watcher error instead of success.
- A backup no longer overwrites an existing backup, a locked one included. A second backup of the same second gets the suffix ` (2)`, then ` (3)`.
- The backup limit deletes old backups only after the new backup is complete. A failed backup keeps the old backups and never appears as a backup. Its staging folder is removed; one that cannot be removed is logged, and a batch of a later app start tries to remove it again.
- Backups made around the end of daylight saving time are listed and pruned in the correct order.
- Row integrity regression after a failed backup list load.
- False-positive suppression detection for regex literals and prose comments in the pre-push script.
- A left click on the tray icon opens only the window, not also the menu.
- Auto-close backs up the current saves before the app exits, a save made just before the game closed included.
- A second start of the running app no longer reads or writes the settings file. The log names a missing backup index once for a backup run, and names the scan before auto-close apart from the scan at watcher start.
- A save or `.bak` file that cannot be checked fails the backup of its game with a log entry, and is not treated as missing.
- `rand` is updated to 0.9.3 and 0.8.6 in `Cargo.lock`.
- Deleting a backup also removes its note row from the backup list.
- Settings and the backup index are saved through a temporary file that then replaces the target, so an interrupted save does not leave a partly written settings file or index. A damaged settings file or index is copied to a `<name>.corrupt-*` file before a save replaces it.
- Restore, lock, and single-backup delete accept only a backup folder that resolves to a direct child of `.backups` and has a valid backup folder name. Restore checks the backup folder before it copies saves into the configured save folder.
- Detected save paths can be selected with the keyboard.
- Keyboard focus shows a visible outline.
- Text colors have a contrast of at least 4.5:1 on their backgrounds.
- Restore replaces only the saves of the selected slot, and needs the main save in the backup. A restore that fails while it copies leaves the live saves unchanged.
- Screen readers get a name for the save path input and the delete dialog, and announce the configuration status.
- A backup limit in exponent notation, such as `1e3`, is saved as its full value.
- A lock, note, delete, batch delete, or settings save that returns an error shows an alert and one log entry. After a failed settings save, the controls show the settings in use, and a limit that is being typed stays.
- Backup rows show the current list after a lock, note, or delete, and repeated clicks on a backup send one request. A list that was requested before a batch delete is not shown after it.
- The backup list updates while the path field is empty.
- Backups that have the same name before the suffix and are listed at the same second are ordered by their suffix, in the backup list, for the backup limit, and for "Delete all except latest", when a copy rounded the file time of one of them to a whole second, or changed it so that the app reads the time from the folder name.
- Keyboard focus stays on the row button when the backup list is rebuilt.
- Batch delete runs only in the save folder that the list showed when the dialog opened. It deletes nothing when another save path is configured at the start of the delete.
- A note edit is rejected when the backup is not in the configured save folder.
- A backup that runs at the same time as a note edit, lock change, restore, or delete no longer overwrites that change, and a lock change no longer falls inside a delete.
- A note edit no longer creates the `.backups` folder.
- A note edit checks that the backup folder exists. When the check does not find it, for example after a delete, the edit returns an error and stores nothing.
- The batch delete dialog always opens with "Delete all except latest" and "Exclude locked backups" selected.
- A batch delete that cannot delete every backup shows an error with the number deleted and the number failed, and reloads the list.
- Launch Game, Set Path, and Auto Detect Save Path keep the keyboard focus after their action, unless the focus moved to another control during the action. Launch Game shows "Launching..." and is disabled while the launch request runs.
- Refresh Backups keeps the keyboard focus after a refresh, one started by a backup update included, unless the focus moved to another control during the refresh.
- The Log tab opens at the newest entry.
- A failure to watch for backup updates is written to the activity log.
- An error in the configuration status keeps the normal status layout and changes only its color.
- A backup folder that cannot be deleted, for example because one of its files is open, stays whole. A deleted backup whose files cannot all be removed leaves the list, and a later app start tries to remove the rest.
- The backup limit continues with the other old backups when one of them cannot be deleted.
- A backup index that exists but cannot be read is no longer replaced by an empty one, which lost all backup notes. Listing, note edits, lock changes, restores, and deletes show an error and change nothing. If the index becomes unreadable during a restore or a delete, the error says that the index was not updated. Automatic backups wait for the next save change.
- A backup folder that cannot be read is no longer treated as empty.
- A settings file that exists but cannot be read at startup is no longer replaced by default settings. The app says so at startup and in each refused settings save, shows no default value as saved, shows an error in place of the backup list, and makes no automatic backup until it is quit from the tray and started again.
- For a settings file that cannot be read, the app puts the error on the page before it opens the startup alert, and Auto Detect or a detected path no longer replaces that error in the status line.
- The pre-push script and the version check scripts run their checks also when a junction or a symbolic link is in the path to the script. Before, they did nothing and reported success.
- A commit no longer includes unstaged changes of Rust modules that a staged file declares.
- Starting the app through the Steam launch option `"<app>" %command%` now hands off the app window to a detached process started through `explorer.exe` and exits the wrapper process, so Steam tracks only the game, runs cloud exit sync as soon as the game exits, and does not terminate the app when **Stop** is clicked in Steam. When the process runs elevated (or its elevation cannot be determined), or when the detached handoff fails after the game starts, the app stays in the wrapper process to keep the game running and the access of the current process; Steam then tracks the app as part of the game until it exits. Failures go to the early debug output, and to the app log only when that process starts the app window; an already running app ends a second start before the logger exists. In the detached and in-process fallback starts, an empty scan never closes the app before the 30-second grace period ends, including after a temporary process with the game name was seen; at or after the grace ends, an empty scan closes the app only if one locked read at the close decision finds Auto-Close on and unchanged since the wrapper launch. Any real Auto-Close change in either direction invalidates the pending launch through an in-memory change count that is not written to the settings file, and the game-running reset and auto-close behavior of main apply; a start without the wrapper flag behaves as before.

### Removed

- Unused `save_config` function and the Vite icon reference.
- Unused webview permissions for opening URLs and sending notifications.
- The MSI installer is no longer published. To move from the MSI to the NSIS installer, do these steps in this order. To keep the settings, first copy `ITD ODD Save Manager.config.json` out of the old installation folder. Then uninstall the MSI version, run the NSIS installer, and, with the app closed, copy the file into the new installation folder.

## [1.0.0] - 2026-01-31

### Added

- Initial project structure.
- Basic save file monitoring and backup functionality.
- UI for listing and restoring backups.
- CI/CD pipeline for automated testing and releases.
- Documentation for building and security.
