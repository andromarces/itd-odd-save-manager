# ITD ODD Save Manager

Auto-save backup app for _Into the Dead: Our Darkest Days_.

## Features

- **Auto-Detection**: Automatically finds the local save folder on Windows at `%USERPROFILE%\AppData\LocalLow\PikPok\IntoTheDeadOurDarkestDays`.
- **Manual Folder Selection**: Allows selecting a custom folder to watch.
- **Automated Backups**: Watches for changes and creates timestamped backups automatically.
- **Smart Restore**: browse and restore backups with easy confirmation.
- **Backup Retention**: Limits the number of backups kept per game slot. The default is 100, and 0 means unlimited. The limit is set in the Settings tab. When the limit is reached, the oldest unlocked backups of that slot are deleted automatically.
- **Locked Backups**: A locked backup is exempt from automatic limit enforcement and is skipped by batch deletion unless locked backups are explicitly included.
- **Backup Notes**: A free-text note can be attached to each backup.
- **Master Delete**: Batch deletion of backups by game slot. Options delete all backups or all except the latest, and include or exclude locked backups.
- **Game Integration**:
  - Launch the game directly from the app.
  - **Auto-Launch**: Optional setting to launch the game when the app starts.
  - **Auto-Close**: Optional setting to close the app automatically when the game exits.
- **System Tray**:
  - Minimizes to system tray when closed.
  - Quick actions (Open, Launch Game, Quit) from the tray icon.

## Usage

### Configuration

1. **Save Path**: The application attempts to auto-detect the save path on Windows. If not detected, the path is set manually in the "Active Configuration" section.
2. **Game Settings**:
   - The **Auto-launch game** option starts the game immediately upon application launch.
   - The **Close app when game exits** option shuts down the manager automatically after game termination.

### Steam Launch Options

Steam can start the save manager when the game starts:

1. Exit Steam.
2. In the Dashboard tab, if a **Steam account** list shows, select the account.
3. Select **Start this app when the game starts from Steam**.

The app then adds itself to the Launch Options of the game for that account and keeps the existing options. If the game has no Launch Options value yet, the app adds it. Before each change, it copies the Steam settings file to `localconfig.vdf.itd-odd-save-manager.bak` in the same folder. A change refused at the final Steam or file check can still leave that copy.

_Warning_: Clear the checkbox, for each account that uses it, before you move, delete, or uninstall the app. Otherwise, the game does not start from Steam until you clear its Launch Options.

To set the option by hand instead, open the game's Properties in Steam and set this in the Launch Options field, with the actual location of the executable:

`"C:\Path\To\ITD ODD Save Manager\ITD ODD Save Manager.exe" %command%`

In a normal wrapper start, the app hands its window to a detached process through `explorer.exe` and exits the wrapper process, so Steam tracks only the game: the cloud save exit sync runs when the game exits, and **Stop** in Steam does not close the save manager. When the app runs elevated, its elevation cannot be determined, or the detached handoff fails after the game starts, it stays in the Steam wrapper process. Then Steam treats the save manager as part of the game: until it closes, Steam shows the game as running and does not start its exit sync of the cloud saves, and **Stop** in Steam ends the save manager by force. To prevent this in that case, also select **Close app when game exits**.

### Steam Cloud Saves

If no existing save is detected in the local folder, disable Steam Cloud for this game and copy the Steam Cloud save files to the local folder before launching the game.

1. Close the game and the save manager.
2. Check the local save folder at `C:\Users\<YourUserName>\AppData\LocalLow\PikPok\IntoTheDeadOurDarkestDays` (example pattern: `%USERPROFILE%\AppData\LocalLow\PikPok\IntoTheDeadOurDarkestDays`). If the folder has no save files, turn off Steam Cloud for this game in Steam.
3. Copy the Steam Cloud save files from `C:\Program Files (x86)\Steam\userdata\<SteamID>\2239710\remote` to `C:\Users\<YourUserName>\AppData\LocalLow\PikPok\IntoTheDeadOurDarkestDays`.
   - Expected file names to copy: `gamesave_0.sav`, `gamesave_0.sav.bak`, `gamesave_1.sav`, `gamesave_1.sav.bak`, `gamesave_2.sav`, `gamesave_2.sav.bak`.
4. Launch the game once to confirm the save loads locally.

### Backups & Restore

- **Backups** are created automatically whenever the game saves.
- **Restoration** is performed by selecting the "Restore" button next to a backup entry.
  - _Warning_: Restoring overwrites the current save.

### System Tray

- Closing the window minimizes the app to the System Tray.
- The tray icon menu provides access to actions.
- The "Quit" action fully exits the application.

## Supported Platforms

Windows only.

## Development

### Prerequisites

See [Prerequisites in BUILDING.md](BUILDING.md#prerequisites).

### Setup

1. Clone the repository.
2. Run `pnpm install --frozen-lockfile` to install dependencies from `pnpm-lock.yaml` and configure git hooks (check the result as [Git Hooks](BUILDING.md#git-hooks) describes). The `virtualStoreType: global` setting in `pnpm-workspace.yaml` keeps one shared copy of each dependency in the pnpm store.
   - This project uses a `pre-commit` hook (format-only) and a `pre-push` hook (fail-fast format, lint, and policy checks). See [BUILDING.md](BUILDING.md) for details.

### Build

For detailed build instructions and reproducibility steps, please refer to [BUILDING.md](BUILDING.md).

- `pnpm run tauri dev` runs the app in development mode.
- `pnpm run test:run` runs the frontend and `scripts/` tests.
- `pnpm run lint` lints the repository with `oxlint`.
- `pnpm run format` formats the repository files with `oxfmt` and `rustfmt`.
- `pnpm run tauri build` creates the production executable and the NSIS installer.

## Verification

Integrity verification steps:

1. The `SHA256SUMS.txt` file is available on the [GitHub Release](https://github.com/andromarces/itd-odd-save-manager/releases).
2. The SHA256 hash of the downloaded installer or zip file is calculated.
3. The calculated hash is compared with the one in the text file.

## Privacy & Security

- **Local-First**: The app does not upload save data or backups. Backups are in `.backups` inside the save folder. Settings are beside the executable, in a `.config.json` file named after it, such as `ITD ODD Save Manager.config.json`.
- **No Telemetry**: This application does not collect or transmit user data.
- **Network**: The application is offline-capable.
- **Local Log**: The app writes a log to `%LOCALAPPDATA%\com.itd.odd.savemanager\logs\ITD ODD Save Manager.log`. When the file reaches about 1 MB, the app deletes it and starts a new one. The app does not transmit the log. The log holds times, the save path and other file and folder paths (which can include the Windows user name), and game settings values. It also records what the app does, such as backups made, restored, or deleted, game launch, start, and exit, and errors. It does not hold note text. Review the log before sharing it.

## License & Attribution

This project is licensed under the MIT License with an additional attribution requirement.

**Attribution**:
"ITD ODD Save Manager by andromarces"
