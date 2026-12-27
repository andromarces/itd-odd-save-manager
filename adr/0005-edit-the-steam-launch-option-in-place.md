# 0005: Edit the Steam launch option in place

## Status

accepted

## Context

Steam starts the app with the game only through the launch option `"<app>" %command%` of the game. No supported Steam interface for another program to set it is known. Steam keeps it in `userdata\<account>\config\localconfig.vdf`, in an undocumented format, and can overwrite the file while it runs.

## Decision

A checkbox sets and clears the launch option in `localconfig.vdf`.

- The Steam file is the only stored state. The app settings do not hold it.
- The app refuses a change while `steam.exe` runs. After the backup and the replacement file are written and flushed, it checks again that Steam is not running and that the file still equals the snapshot it read. A refusal at that point removes the temporary file and does not change `localconfig.vdf`; the backup copy may already have been written. Steam can still start or write the file in the interval between these final checks and the rename; the app cannot close that interval without a lock that Steam honors. It does not close Steam.
- Only the launch option value changes. If the game block has no `LaunchOptions` key, the app adds that key (using the file's line ending). A later clear leaves an empty key, which has the same effect in Steam as no key. The app parses the whole file first and refuses a file with an unexpected format, including a duplicate or block-valued item on the path to the value.
- Before each change, the app copies the file to `localconfig.vdf.itd-odd-save-manager.bak`, which replaces the earlier copy.
- Existing flags of the game stay. A command of another program is refused.
- With several accounts, the user selects one. A change goes to the account whose state shows. The account whose file changed last is selected first. In a checked file of a current Steam version, `loginusers.vdf` had no `MostRecent` entry.

Rejected:

- A button that copies the launch option: it leaves a manual step in Steam.
- A start with Windows: the app then always runs in the background.
- A guided exit of Steam: it can interrupt a game or a download.

## Consequences

- A change of the Steam file format can disable the checkbox. The launch option can still be set by hand.
- After the app is moved, deleted, or uninstalled, the game does not start from Steam until the launch option is cleared or updated. The app shows a hint. The uninstaller shows a reminder for an interactive normal uninstall; silent mode skips it. The NSIS installer runs the old uninstaller in place from `$INSTDIR` (including an interactive upgrade that uses "Uninstall before installing" and a same-version "Uninstall" inside the installer), so no reminder is shown when `$EXEDIR == $INSTDIR`. `/UPDATE` and `/P` also skip the reminder.
- Steam tracks the app as a process of the game when the app stays in the Steam wrapper process: when it runs elevated, its elevation cannot be determined, or the detached handoff fails after the game starts. Then, until the app closes, Steam shows the game as running and does not start its exit sync of the cloud saves, and **Stop** in Steam ends the app by force. The hint and the README recommend **Close app when game exits** for that case. PR #373 keeps the app outside Steam process tracking in the normal detached wrapper start.

## Links

- Implementing issue: https://github.com/andromarces/itd-odd-save-manager/issues/370
- Pull request: https://github.com/andromarces/itd-odd-save-manager/pull/372
- Follow-up issue (resolved by PR #373): https://github.com/andromarces/itd-odd-save-manager/issues/371
- Code: [`steam_launch.rs`](../src-tauri/src/steam_launch.rs), [`steamLaunch.ts`](../src/ui/steamLaunch.ts), [`hooks.nsh`](../src-tauri/windows/hooks.nsh)
