# 0005: Edit the Steam launch option in place

## Status

accepted

## Context

Steam starts the app with the game only through the launch option `"<app>" %command%` of the game. No supported Steam interface for another program to set it is known. Steam keeps it in `userdata\<account>\config\localconfig.vdf`, in an undocumented format, and can overwrite the file while it runs.

## Decision

A checkbox sets and clears the launch option in `localconfig.vdf`.

- The Steam file is the only stored state. The app settings do not hold it.
- The app refuses a change while `steam.exe` runs. It does not close Steam.
- Only the bytes of the value change. The app parses the whole file first and refuses a file with an unexpected format.
- Before each change, the app copies the file to `localconfig.vdf.itd-odd-save-manager.bak`, which replaces the earlier copy.
- Existing flags of the game stay. A command of another program is refused.
- With several accounts, the user selects one. A change goes to the account whose state shows. The account whose file changed last is selected first. In a checked file of a current Steam version, `loginusers.vdf` had no `MostRecent` entry.

Rejected:

- A button that copies the launch option: it leaves a manual step in Steam.
- A start with Windows: the app then always runs in the background.
- A guided exit of Steam: it can interrupt a game or a download.

## Consequences

- A change of the Steam file format can disable the checkbox. The launch option can still be set by hand.
- After the app is moved, deleted, or uninstalled, the game does not start from Steam until the launch option is cleared or updated. The app shows a hint, and the uninstaller shows a reminder.
- Steam tracks the app as a process of the game. Until the app closes, Steam shows the game as running and does not start its exit sync of the cloud saves, and **Stop** in Steam ends the app by force. The hint and the README recommend **Close app when game exits**. Issue #371 examines if the app can run outside this tracking.

## Links

- Implementing issue: https://github.com/andromarces/itd-odd-save-manager/issues/370
- Pull request: https://github.com/andromarces/itd-odd-save-manager/pull/372
- Follow-up issue: https://github.com/andromarces/itd-odd-save-manager/issues/371
- Code: [`steam_launch.rs`](../src-tauri/src/steam_launch.rs), [`steamLaunch.ts`](../src/ui/steamLaunch.ts), [`hooks.nsh`](../src-tauri/windows/hooks.nsh)
