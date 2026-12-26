# 0002: Ship the NSIS installer and portable ZIP only

## Status

accepted

## Context

When this was decided, the release workflow attached an NSIS installer, an MSI, and a portable ZIP to a draft release for a `v*` tag.

- The app writes its settings beside the executable. The Tauri MSI template installs per machine, in Program Files by default, so a standard user probably cannot save settings in an installation in that folder. This is derived from the code and the template, and is not tested.
- The MSI needs WiX 3, which is out of support, and VBScript, which Windows deprecates.
- The NSIS installer defaults to a per-user folder.

## Decision

Releases ship the NSIS installer and the portable ZIP. The MSI is dropped. Settings stay beside the executable.

Rejected: a fallback to the AppData folder, which adds code for an installer that nothing requires.

## Consequences

- MSI users uninstall it and run the NSIS installer.
- To keep their settings, they first copy `ITD ODD Save Manager.config.json` from the old folder to the new one.

## Links

- Implementing issue: https://github.com/andromarces/itd-odd-save-manager/issues/293
- Pull request: https://github.com/andromarces/itd-odd-save-manager/pull/305
- Code: [`config.rs`](../src-tauri/src/config.rs), [`tauri.conf.json`](../src-tauri/tauri.conf.json), [`release.yml`](../.github/workflows/release.yml)
