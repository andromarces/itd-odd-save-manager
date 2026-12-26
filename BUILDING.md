# Building from Source

This document outlines how to build the ITD ODD Save Manager from source.

## Prerequisites

### General

- **Git**: For version control.
- **Node.js**: Version 26 for CI and release builds (the version is set in `.nvmrc`). Local development also works on Node.js 24.15.0 or a later 24.x release. Node.js 25 is not supported.
  - `nvm-windows` users (checked on 2.0.1-hotfix.1): plain `nvm use` does not read `.nvmrc`. Run `nvm install 26` and `nvm use 26`. The [nvm-windows documentation](https://docs.nvm-windows.com/features/modes) states that shim mode (`nvm use shim`) selects the version from `.nvmrc` automatically. That behavior is not tested, and `nvm use shim` changes the global operating mode of the machine.
- **pnpm**: The exact version in the `packageManager` field of `package.json`. Install it with the [standalone installer](https://pnpm.io/installation). Corepack is not used.
- **Rust**: The minimum supported version is the toolchain version pinned in `rust-toolchain.toml`, and `rustup` installs it automatically on the first build.

### Windows

- **Microsoft Visual Studio C++ Build Tools** or Visual Studio, with the "Desktop development with C++" workload: Required for compiling Rust artifacts on Windows.
- **Microsoft Edge WebView2 Runtime**: Required.

## Build Steps

1. **Clone the Repository**

   ```bash
   git clone https://github.com/andromarces/itd-odd-save-manager.git
   cd itd-odd-save-manager
   ```

2. **Install Frontend Dependencies**

   ```bash
   pnpm install --frozen-lockfile
   ```

   _Note: `--frozen-lockfile` gives reproducible environments because it fails if `pnpm-lock.yaml` does not match `package.json`. The install also runs the `prepare` lifecycle script, which runs `vp config --no-agent` to install the Vite+ git hooks (see [Git Hooks](#git-hooks) to check the result). `pnpm-workspace.yaml` sets `virtualStoreType: global`, so `node_modules` entries link into the shared pnpm store (run `pnpm store path` to locate it)._

3. **Build Application**
   To build the release artifacts (installers and executable):

   ```bash
   pnpm run tauri build
   ```

   - The installers are in `src-tauri/target/release/bundle/`.
   - The raw executable is at `src-tauri/target/release/ITD ODD Save Manager.exe`.

## Git Hooks

Git hooks are managed by the [Vite+](https://viteplus.dev/guide/commit-hooks) hook dispatcher and run automatically once installed. The `prepare` script runs `vp config --no-agent` to install the dispatcher and set `core.hooksPath` to `.vite-hooks/_`. Project-owned hook scripts live in `.vite-hooks/`.

`vp config` can skip the installation when `core.hooksPath` already holds another value. After the install, `git config core.hooksPath` must print `.vite-hooks/_`. If it prints another value, the Vite+ hooks are inactive: remove that value, then run `pnpm exec vp hooks enable`.

### pre-commit

Runs `vp staged` (the `staged` block in `vite.config.ts`) on the staged files:

- **All files** (`*`): formatted with `oxfmt --no-error-on-unmatched-pattern`. `oxfmt` selects the file types that it supports and skips the other files.
- **Rust files** (`**/*.rs`): formatted with `rustfmt --edition 2021`. `rustfmt` also formats the modules that those files declare.

The hook does not lint.

### pre-push

Runs `scripts/pre-push-enforce.mjs`. That script holds the exact patterns of each check.

The diff base is `@{upstream}` when configured, otherwise the merge-base against `origin/main` or
`origin/master`. The diff compares that base with the checked-out `HEAD`, not with the refs that
are pushed. A changed file is a file in that diff that is not deleted. When no diff base resolves,
only steps 5 and 7 run. When `git diff` fails or its output cannot be read in full,
the hook stops with an error that names the failure.

Steps run in this order, and the first failed step stops the hook:

1. **Forbidden paths**: rejects `.env` and `.env.*` files among the changed files.
2. **Gitignore sanity**: requires the `.env` entries in the working-tree `.gitignore`, also when the
   diff is empty.
3. **Secret heuristic**: flags likely credentials in the added lines of the diff. It prints the file
   and line of each match, not the matched text. To suppress a false positive, put the word `noscan`
   on the line. It reads a binary file as text. It overrides the Git diff
   settings and attributes that can hide an added line, such as `color.diff` or `diff.external`. It uses
   the default rename detection of Git under every configuration, so an unchanged line of a file that
   Git detects as renamed does not count as added. See the accepted limits.
4. **Broad suppression scan**: rejects wide lint suppressions in the changed JS/TS/framework and Rust
   files, read from the working tree. It prints the file and line of each violation, not the source
   line. In JS/TS, use a `//` comment with `eslint-disable-next-line`,
   `eslint-disable-line`, or the `oxlint` form, and name the rule. A block comment is rejected. In
   Rust, use `#[expect(<lint>, reason = "...")]` on the item.
5. **oxfmt format check**: runs `pnpm run format:oxfmt:check` on the whole checkout.
6. **Rust format check**: when a changed file is a `.rs` file, runs `pnpm run format:rust:check`,
   which checks the format of the whole `src-tauri/` crate with `cargo fmt`.
7. **oxlint**: runs `pnpm run lint` on the whole checkout. A warning fails the step. To suppress a
   false positive, use the JS/TS form in step 4.
8. **Cargo clippy**: when a changed file is a `.rs` file, runs `cargo clippy` on the `src-tauri/`
   crate with warnings as errors. To suppress a false positive, use the Rust form in step 4.

Accepted limits:

- An `oxfmt` or `oxlint` error in an unchanged, uncommitted, or untracked non-ignored file blocks
  the push.
- When a `.rs` file changed, a Rust format error in an unchanged or uncommitted file of the crate
  also blocks the push.
- A changed `.rs` file outside the module tree of the crate is not format-checked.
- The Git submodule settings still apply, such as `diff.submodule`, `diff.ignoreSubmodules`, and
  `ignore` in `.gitmodules`. With `diff.submodule=diff`, the other diff settings also apply to the
  files of a submodule.
- A `git replace` ref changes what the diff reads, but not what the push sends.
- The secret heuristic does not match the content of a UTF-16 file.
- A false positive of the secret heuristic in a binary file can be suppressed only when the file can
  hold `noscan` on the same line as the match.
- The hook also runs on a branch deletion.
- An error that exists only on a branch that is not checked out passes the hook.

## Frontend Scripts

The frontend toolchain runs through [Vite+](https://viteplus.dev/guide/) (`vp`), installed as the `vite-plus` devDependency. No global `vp` install is needed.

| Script                   | Command                                                                                            |
| ------------------------ | -------------------------------------------------------------------------------------------------- |
| `pnpm run dev`           | `vp dev`, serves `http://localhost:5173`                                                           |
| `pnpm run build`         | `tsc && vp build`, type-checks `src` before the bundle                                             |
| `pnpm run preview`       | `vp preview`, serves `dist/`                                                                       |
| `pnpm run test`          | `vp test watch`                                                                                    |
| `pnpm run test:run`      | `vp test`, a single run of all frontend and `scripts/` tests                                       |
| `pnpm run test:coverage` | `vp test run --coverage`, writes `coverage/`                                                       |
| `pnpm run lint`          | `oxlint --config .oxlintrc.json --report-unused-disable-directives-severity=error --deny-warnings` |
| `pnpm run format:oxfmt`  | `oxfmt`                                                                                            |

## Rust Checks

Run these commands in `src-tauri`:

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```

## Updating Vite+

`vite-plus` requires exact versions of `vitest`, `oxlint`, `oxfmt`, and its `vite` core package. `scripts/check-vite-plus-alignment.mjs` compares the committed files with the locked `vite-plus` release. CI runs it on every pull request, Dependabot included.

Scheduled Dependabot version updates skip the coupled packages, so a `vite-plus` pull request fails the check until they are aligned by hand on its branch. A security update can still open a standalone pull request for a coupled package, and the check rejects a drifted one until the versions are aligned. To align after a `vite-plus` update:

1. Set the new version in `pnpm-workspace.yaml` for the `vite-plus` catalog entry.
2. Run `pnpm install`.
3. Run `node scripts/check-vite-plus-alignment.mjs`. It prints each version to set.
4. Set those versions in `pnpm-workspace.yaml` (`vite`, `vitest`, `@vitest/coverage-v8`) and in `package.json` (`oxlint`, `oxfmt`). Use exact versions.
5. Run `pnpm install`, then the check again, until it passes.
6. Verify: `pnpm peers check`, `pnpm run format:oxfmt:check`, `pnpm run lint`, `pnpm run test:run`, `pnpm run build`.

A security alert on one of the coupled packages is fixed the same way, through a `vite-plus` release that requires the patched version.

## Updating Tauri

The app is on Tauri 3.0 prereleases, pinned to exact versions. [ADR 0016](adr/0016-ship-on-a-tauri-3-prerelease.md) states why, and when to move to the stable release.

`tauri build` requires the `tauri` crate and `@tauri-apps/api` on the same major and minor release. `scripts/check-tauri-alignment.mjs` compares the two lockfiles, and CI runs it on every pull request, Dependabot included.

The Tauri crates depend on each other, so update them together. An exact pin does not move with `cargo update` alone.

1. Find the newest version of each crate. `cargo search <crate> --limit 1` prints it, prereleases included:

   - `tauri`
   - `tauri-build`
   - `tauri-runtime-wry`
   - `tauri-plugin-log`
   - `tauri-plugin-notification`
   - `tauri-plugin-opener`
   - `tauri-plugin-single-instance`

2. Find the newest npm prereleases:

   ```bash
   npm view @tauri-apps/api dist-tags.next
   npm view @tauri-apps/cli dist-tags.next
   ```

3. Set the crate versions in `src-tauri/Cargo.toml` with a leading `=`, for example `"=3.0.0-alpha.7"`. Set the two npm versions in `package.json` with no range operator.
4. Update the Rust lock. Run this in `src-tauri`:

   ```bash
   cargo --config "resolver.incompatible-rust-versions='fallback'" update -p tauri -p tauri-build -p tauri-plugin -p tauri-runtime-wry -p tauri-plugin-log -p tauri-plugin-notification -p tauri-plugin-opener -p tauri-plugin-single-instance
   ```

5. From the repository root, run `pnpm install`, then `node scripts/check-tauri-alignment.mjs`.
6. Verify with the [Rust checks](#rust-checks), the frontend scripts, and `pnpm run tauri build`.

The `fallback` setting makes Cargo prefer crate versions that support the version of the active toolchain, which `rust-toolchain.toml` selects. Cargo uses that version because `src-tauri/Cargo.toml` sets no `rust-version`. Without it, the update can lock a crate that needs a newer Rust. Cargo still picks a newer one when no other version matches. In its output, `(requires Rust ...)` without `available` marks a selected version that needs a newer Rust: look for this case. `(available: ..., requires Rust ...)` names a newer version that Cargo did not select, which is a safe result.

## Releasing

1. Set the version in `package.json`, `src-tauri/Cargo.toml`, and `src-tauri/tauri.conf.json`.
2. Update `src-tauri/Cargo.lock`. Run this in `src-tauri`:

   ```bash
   cargo update --workspace
   ```

3. Update `CHANGELOG.md`. The release notes are the whole file.
4. Merge these changes through a pull request.
5. Create the tag `v<version>` on the merged commit and push it. The pushed tag starts the [Release workflow](.github/workflows/release.yml).
6. The workflow creates a draft release with the installers, the portable ZIP, and `SHA256SUMS.txt`.
7. After the workflow succeeds, publish the draft release for that tag.

## Verifying Reproducibility

To compare a local build with an official release, run these steps in order, in one PowerShell session on Windows, from a directory that has no `itd-verify` folder. The commands use `v1.0.0`. For another release, replace the version.

1. Clone the tag into a new folder:

   ```powershell
   git clone --branch v1.0.0 https://github.com/andromarces/itd-odd-save-manager.git itd-verify
   cd itd-verify
   ```

2. Follow the Build Steps in the `BUILDING.md` of this new clone, but skip "Clone the Repository". The prerequisites and commands of the tag can differ from those above.
3. Download the release files into the clone:

   ```powershell
   $release = "https://github.com/andromarces/itd-odd-save-manager/releases/download/v1.0.0"
   Invoke-WebRequest "$release/ITD-ODD-Save-Manager_1.0.0_portable_x64.zip" -OutFile portable.zip -UseBasicParsing
   Invoke-WebRequest "$release/SHA256SUMS.txt" -OutFile SHA256SUMS.txt -UseBasicParsing
   ```

4. Check the ZIP. The two commands must show the same hash:

   ```powershell
   (Get-FileHash portable.zip -Algorithm SHA256).Hash
   Select-String portable_x64.zip SHA256SUMS.txt
   ```

5. Extract the executable from the ZIP:

   ```powershell
   Expand-Archive -LiteralPath "$PWD\portable.zip" -DestinationPath "$PWD\release"
   ```

6. Compare the hash of the release executable with the hash of the local build:

   ```powershell
   Get-FileHash "release\ITD ODD Save Manager.exe", "src-tauri\target\release\ITD ODD Save Manager.exe" | Format-List
   ```

Afterwards, the `itd-verify` folder can be deleted.

_Note: A different hash does not prove a different source, because the build is not set up to be reproducible._
