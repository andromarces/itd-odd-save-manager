# 0003: Replace chrono with jiff

## Status

accepted

## Context

The application used `chrono` for backup timestamps. [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543) marks every `chrono` version unmaintained, with no patched version, and recommends `jiff` or `time`.

## Decision

`jiff` replaces the unmaintained `chrono` crate. Use `jiff` 1.x with its default features, which include the time zone data that Windows needs. Do not enable its `serde` feature.

Rejected:

- `time`, which uses another format syntax.
- Staying on `chrono`.

## Consequences

- Backup folder names from existing backups must still parse, and keep the same format.
- The `modified` value must stay a string that `new Date()` in the UI can parse.
- An ambiguous local time still resolves to the earlier instant.
- A local time that a clock change skips resolves to a later time. `chrono` returned nothing, so such a backup disappeared from the list.

## Links

- Implementing issue: https://github.com/andromarces/itd-odd-save-manager/issues/286
- Pull request: https://github.com/andromarces/itd-odd-save-manager/pull/305
- Advisory: https://rustsec.org/advisories/RUSTSEC-2026-0543
- Code: [`filename_utils.rs`](../src-tauri/src/filename_utils.rs), [`listing.rs`](../src-tauri/src/backup/listing.rs), [`Cargo.toml`](../src-tauri/Cargo.toml)
