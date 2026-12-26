# 0004: Release builds write a local log file

## Status

accepted

## Context

When this was decided, the log plugin was registered only in debug builds. A release build kept no persistent backend log of a failed backup, a damaged settings file, or a failed index save.

## Decision

Release builds write one capped local log file. Nothing is transmitted.

- The log level is `info`.
- The file is in the default log folder of the app.
- The size cap is about 1 MB, with the `KeepOne` rotation.

Rejected:

- Warnings and errors only, which gives too little context.
- No log.

## Consequences

- The log contains the save path, which can include the Windows user name, as the auto-detected path under the user profile normally does. The README must state this and where the log is.
- Note text is not logged.

## Links

- Implementing issue: https://github.com/andromarces/itd-odd-save-manager/issues/283
- Pull request: https://github.com/andromarces/itd-odd-save-manager/pull/305
- Code: [`lib.rs`](../src-tauri/src/lib.rs), [`config.rs`](../src-tauri/src/config.rs)
