# Building from Source

This document outlines how to build the ITD ODD Save Manager from source. The project strives for reproducible builds to ensure trust and security.

## Prerequisites

### General

- **Git**: For version control.
- **Node.js**: Version 26 for CI and release builds (the version is set in `.nvmrc`). Local development also works on Node.js 24.15.0 or a later 24.x release. Node.js 25 is not supported.
  - `nvm-windows` users (checked on 2.0.1-hotfix.1): plain `nvm use` does not read `.nvmrc`. Run `nvm install 26` and `nvm use 26`. The [nvm-windows documentation](https://docs.nvm-windows.com/features/modes) states that shim mode (`nvm use shim`) selects the version from `.nvmrc` automatically. That behavior is not tested, and `nvm use shim` changes the global operating mode of the machine.
- **pnpm**: The exact version in the `packageManager` field of `package.json` (12.10.1). Install it with the [standalone installer](https://pnpm.io/installation). Corepack is not used.
- **Rust**: Minimum supported version 1.95.0. The build toolchain is pinned to 1.99.0 in `rust-toolchain.toml`, and `rustup` installs it automatically on the first build.

### Windows

- **Microsoft Visual Studio C++ Build Tools**: Required for compiling Rust artifacts on Windows.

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

   _Note: `--frozen-lockfile` gives reproducible environments because it fails if `pnpm-lock.yaml` does not match `package.json`. The install also runs the `prepare` lifecycle script, which installs the Vite+ git hooks automatically. `pnpm-workspace.yaml` sets `virtualStoreType: global`, so `node_modules` entries link into the shared pnpm store (run `pnpm store path` to locate it)._

## Git Hooks

Git hooks are managed by the [Vite+](https://viteplus.dev/guide/commit-hooks) hook dispatcher and run automatically after `pnpm install`. The `prepare` script runs `scripts/install-hooks.mjs`, which clears a local `core.hooksPath` of exactly `.husky/_` and then runs `vp config --no-agent`. Project-owned hook scripts live in `.vite-hooks/`.

### pre-commit

Runs `vp staged` (the `staged` block in `vite.config.ts`) against staged files only:

- **All files** (`*`): formatted with `oxfmt --no-error-on-unmatched-pattern`. `oxfmt` selects the file types that it supports and skips the other files.
- **Rust files** (`**/*.rs`): formatted with `rustfmt --edition 2021`.

The hook does not lint.

### pre-push

Runs `scripts/pre-push-enforce.mjs`. The diff base is `@{upstream}` when configured, otherwise
the merge-base against `origin/main` or `origin/master`. The diff covers the commits from that
base to the checked-out `HEAD`. The hook does not read the refs that are pushed.

The scope of each step is:

- **Whole checkout** (steps 5 and 7): the `oxfmt` and `oxlint` checks.
- **Changed files** (steps 1, 4, 6, and 8): the files that the diff adds or modifies. Deleted files
  do not count. Steps 4, 6, and 8 read the working-tree copy of each file.
- **Added lines** (step 3): the lines that the diff adds.
- **Other** (steps 2 and 9): step 2 reads `.gitignore` on every run with a diff base. Step 9 checks
  the `src-tauri/` crate when a `.rs` file changed.

When no diff base resolves, only steps 5 and 7 run.

Because the hook reads the checkout and not the pushed commits:

- An `oxfmt` or `oxlint` error in an unchanged, uncommitted, or untracked non-ignored file blocks
  the push.
- The checks also run on a branch deletion.
- An error that exists only on a branch that is not checked out passes the hook. CI runs the
  format and lint checks for a pull request against `main`, but not the policy checks.

Checks execute in fail-fast order. The first failure stops all subsequent checks:

1. **Forbidden paths**: rejects `.env` and `.env.*` files.
2. **Gitignore sanity**: verifies `.gitignore` contains both `.env` and `.env.*` (or `.env*`) entries.
3. **Secret heuristic**: scans added diff lines for credential assignment patterns
   (`password=`, `api_key=`, `private_key=`, `token=` / `secret=`, PEM private key headers). <!-- noscan -->
   For the token and secret assignments, a value that is a function call or property access is
   excluded. A line that contains the word `noscan` is excluded.
4. **Broad suppression scan**: rejects `eslint-disable` and `oxlint-disable` comments in JS/TS/framework
   files, except `-next-line` and `-line` comments that name a rule. In Rust files, rejects
   `#![allow(...)]`, `#[allow(clippy::all)]`, and `#[allow(clippy::restriction)]`.
5. **oxfmt format check**: runs `pnpm run format:oxfmt:check`, the script that CI runs.
6. **Rust format check**: checks changed `.rs` files with `rustfmt --check --edition 2021`.
   `rustfmt` also checks the modules that those files declare.
7. **oxlint**: runs `pnpm run lint`, the script that CI runs, with `.oxlintrc.json`
   (`no-debugger` enforced; jsdoc plugin loaded for future rule expansion). A warning fails the check (`--deny-warnings`). An unused disable directive is an error (`--report-unused-disable-directives-severity=error`).
8. **Doc comment heuristic**: flags named JS/TS function declarations, exported const
   arrow functions with a parenthesized parameter list, and Rust `pub fn` and `pub async fn`
   declarations that lack a preceding comment (`//` or a block comment for JS/TS, `///` or `//!`
   for Rust). Class methods and private Rust functions are out of scope (high false-positive risk
   without an AST parser) and remain manual-review only.
9. **Cargo clippy**: runs `cargo clippy --all-targets -- -D warnings -W clippy::allow_attributes -W clippy::allow_attributes_without_reason` in `src-tauri/` when
   the diff adds or modifies at least one `.rs` file.

**Automated enforcement coverage:**

| Check                                                                | Automated                                                   |
| -------------------------------------------------------------------- | ----------------------------------------------------------- |
| Formatting (JS/TS/markup/config/Rust)                                | Yes                                                         |
| Lint correctness (JS/TS/framework)                                   | Yes                                                         |
| Rust lint (when Rust changed)                                        | Yes                                                         |
| .env committed                                                       | Yes                                                         |
| .gitignore protection                                                | Yes                                                         |
| Obvious secret leakage                                               | Yes (heuristic; excludes function calls and property reads) |
| Doc comment presence (named functions, exported arrows, Rust pub fn) | Yes (heuristic)                                             |
| Doc comment presence (class methods, private Rust fn)                | Manual review only                                          |
| KISS / YAGNI / DRY / SOLID                                           | Manual review only                                          |
| TDD discipline / test organization                                   | Manual review only                                          |
| Logging completeness                                                 | Manual review only                                          |

3. **Build Frontend**

   ```bash
   pnpm run build
   ```

   To format the non-Rust files that `oxfmt` supports, run:

   ```bash
   pnpm run format:oxfmt
   ```

4. **Build Application**
   To build the release artifacts (installer and executable):

   ```bash
   pnpm run tauri build
   ```

   - The artifacts will be located in `src-tauri/target/release/bundle/`.
   - The raw executable is at `src-tauri/target/release/ITD ODD Save Manager.exe`.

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

## Migrating an Existing Clone

Run these steps in a clone that used the previous Husky hooks:

1. Pull the change: `git pull`.
2. Remove the old installed tooling and the old Husky dispatcher.
   - Windows (PowerShell): `Remove-Item -Recurse -Force node_modules, .husky`
   - macOS: `rm -rf node_modules .husky`
3. Reinstall: `pnpm install --frozen-lockfile`. The `prepare` script clears a local `core.hooksPath` of exactly `.husky/_`, then runs `vp config --no-agent`.
4. Check the hooks: `git config core.hooksPath` must print `.vite-hooks/_`. A clone with another custom `core.hooksPath` keeps that value, and the Vite+ hooks stay inactive. To use them, remove the custom value, then run `pnpm exec vp hooks enable`.
5. Verify the tools: `pnpm exec vp --version`, `pnpm run test:run`, `pnpm run lint`, `pnpm run build`.

## Verifying Reproducibility

To verify that the build matches the official release:

1. Check out the specific tag (e.g., `git checkout v1.0.0`).
2. Build using the steps above.
3. Compare the SHA256 hash of `src-tauri/target/release/ITD ODD Save Manager.exe` with the `SHA256SUMS.txt` provided in the GitHub Release.

_Note: Minor binary differences may occur due to timestamps or path variations, but are minimized via deterministic build flags in the CI._
