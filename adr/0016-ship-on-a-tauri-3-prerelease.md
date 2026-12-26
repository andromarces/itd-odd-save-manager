# 0016: Ship on a Tauri 3 prerelease

## Status

accepted

## Context

When this was decided, Tauri 3 was in alpha, and the [migration guide](https://v3.tauri.app/start/migrate/from-tauri-2/) told users to keep production apps on 2.x. Issue 288 accepts a prerelease in the shipped app if every check of the trial passes.

Tauri 3 differs from Tauri 2 in points that apply to this app:

- The `tauri` crate has no webview runtime. The app depends on `tauri-runtime-wry` and selects it on the builder.
- A 2.x plugin cannot be registered on a 3.x app, so each plugin moves to its 3.0 prerelease.

## Decision

The app ships on Tauri 3.0 prereleases. Each Tauri package that the app declares has an exact version:

| Package                        | Version       |
| ------------------------------ | ------------- |
| `tauri`                        | 3.0.0-alpha.7 |
| `tauri-build`                  | 3.0.0-alpha.5 |
| `tauri-runtime-wry`            | 3.0.0-alpha.7 |
| `tauri-plugin-log`             | 3.0.0-alpha.3 |
| `tauri-plugin-notification`    | 3.0.0-alpha.3 |
| `tauri-plugin-opener`          | 3.0.0-alpha.3 |
| `tauri-plugin-single-instance` | 3.0.0-alpha.3 |
| `@tauri-apps/api`              | 3.0.0-alpha.4 |
| `@tauri-apps/cli`              | 3.0.0-alpha.7 |

An exact version is required because a caret range on a prerelease also accepts later prereleases, which can change an API. [`BUILDING.md`](../BUILDING.md), "Updating Tauri", gives the update steps.

The app moves to the stable 3.x release when the `tauri` crate, the four plugins, `@tauri-apps/api`, and `@tauri-apps/cli` all have one. The exact pins are then removed.

Rejected:

- Staying on Tauri 2.x until 3.x is stable.
- Caret ranges on the prereleases.

## Consequences

- An alpha can change an API or a behavior in any release, so each update needs the checks of issue 288 again.
- A prerelease plugin can lack a fix of its 2.x line. `tauri-plugin-single-instance` 3.0.0-alpha.3 does not have two Windows changes of 2.5.5:
  - A second instance that starts while the first one has no event window yet keeps running ([plugins-workspace#3704](https://github.com/tauri-apps/plugins-workspace/pull/3704)).
  - The instance lock is released on the exit event, not at the end of the exit cleanup ([plugins-workspace#3482](https://github.com/tauri-apps/plugins-workspace/pull/3482)).
- Settings stay beside the executable, as in [0002](0002-ship-nsis-and-portable-zip-only.md).

## Links

- Implementing issue: https://github.com/andromarces/itd-odd-save-manager/issues/288
- Code: [`Cargo.toml`](../src-tauri/Cargo.toml), [`package.json`](../package.json), [`lib.rs`](../src-tauri/src/lib.rs)
