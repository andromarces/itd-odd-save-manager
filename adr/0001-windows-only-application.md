# 0001: Windows-only application

## Status

accepted

## Context

The changelog and the README state that the application supports Windows only. When this was decided, the code still held Linux and mobile leftovers: a Linux branch in the window code, a mobile entry point, and static and dynamic library types for mobile builds.

## Decision

The application targets Windows only. macOS stays a development platform: the code must build, lint, and pass tests there. Linux and mobile code is removed.

## Consequences

- Linux and mobile are not supported targets.
- The `cfg(not(windows))` code that macOS needs to compile stays, as does `is_auto_detection_supported`.
- A change must keep the build, lint, and tests passing on macOS.

## Links

- Implementing issue: https://github.com/andromarces/itd-odd-save-manager/issues/301
- Pull request: https://github.com/andromarces/itd-odd-save-manager/pull/305
- Pull request: https://github.com/andromarces/itd-odd-save-manager/pull/329
- Code: [`window.rs`](../src-tauri/src/window.rs), [`lib.rs`](../src-tauri/src/lib.rs), [`Cargo.toml`](../src-tauri/Cargo.toml), [`save_paths.rs`](../src-tauri/src/save_paths.rs)
