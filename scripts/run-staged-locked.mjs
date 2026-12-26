/**
 * Runs `vp staged` under a lock that all work trees of the repository share. `vp staged` keeps its
 * backup in the Git stash, which those work trees share too, so that two runs at the same time can
 * drop each other's entry.
 */
import { execFileSync, spawn } from "node:child_process";
import { createRequire } from "node:module";
import path from "node:path";
import process from "node:process";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";

/** A hook takes seconds, so this covers a long queue of commits and still ends a stuck wait. */
const WAIT_MS = 120_000;
const SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];
const SQLITE_BUSY = 5;
/** SQLite counts nominal sleep time, so one long busy timeout ends late. The clock bounds the wait. */
const SLICE_MS = 1000;

function isBusy(cause) {
  return (cause.errcode & 0xff) === SQLITE_BUSY;
}

/**
 * Returns the lock file in the Git directory that the linked work trees share.
 *
 * @param {import("node:child_process").ExecFileSyncOptions} [options] - Options of the Git call.
 * @returns {string} Absolute path.
 */
export function findLockPath(options) {
  const commonDir = execFileSync(
    "git",
    ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    {
      ...options,
      encoding: "utf8",
    },
  ).replace(/\r?\n$/, "");
  return path.resolve(commonDir, "staged-hook.lock.db");
}

/**
 * Runs a command while this process holds the lock. The lock is an exclusive SQLite transaction:
 * the operating system frees it when the process ends for any reason, so no stale lock remains. No
 * data is written, and the file stays in place, because its removal would let two runs lock two
 * different files.
 *
 * A signal does not end this process while the command runs, so the lock outlasts the command. The
 * signal is not passed on: a terminal sends it to the command too.
 *
 * known-limit: a hard kill of this process on macOS frees the lock while the command still runs.
 *
 * @param {string} lockPath - Lock file, which is created when missing.
 * @param {string} command - Executable.
 * @param {string[]} args - Arguments of the executable.
 * @param {{ waitMs?: number, error?: (msg: string) => void }} [options] - Wait bound and log.
 * @returns {Promise<number>} Exit code of the command, or 1 when it has none or did not run.
 */
export async function runLocked(
  lockPath,
  command,
  args,
  { waitMs = WAIT_MS, error = console.error } = {},
) {
  let lock;
  try {
    lock = new DatabaseSync(lockPath, { timeout: Math.min(SLICE_MS, waitMs) });
    const deadline = Date.now() + waitMs;
    for (;;) {
      try {
        lock.exec("BEGIN EXCLUSIVE");
        break;
      } catch (cause) {
        if (!isBusy(cause) || Date.now() >= deadline) throw cause;
      }
    }
  } catch (cause) {
    lock?.close();
    error(
      isBusy(cause)
        ? `Commit stopped: another pre-commit hook held the lock ${lockPath} for ${waitMs / 1000} s. Wait for that commit to end, or end its process, then commit again.`
        : `Commit stopped: cannot take the lock ${lockPath}. ${cause.message}`,
    );
    return 1;
  }

  const ignore = () => {};
  for (const signal of SIGNALS) process.on(signal, ignore);
  try {
    return await new Promise((resolve) => {
      spawn(command, args, { stdio: "inherit" })
        .on("error", (cause) => {
          error(`Commit stopped: cannot run ${command}. ${cause.message}`);
          resolve(1);
        })
        .on("exit", (code) => resolve(code ?? 1));
    });
  } finally {
    for (const signal of SIGNALS) process.off(signal, ignore);
    lock.close();
  }
}

if (
  process.argv[1] &&
  path.resolve(fileURLToPath(import.meta.url)) === path.resolve(process.argv[1])
) {
  // Node runs the `vp` entry file directly: the Windows shim is a `.cmd` file, which needs a shell.
  const manifest = createRequire(import.meta.url).resolve("vite-plus/package.json");
  const vp = path.join(path.dirname(manifest), "bin", "vp");
  process.exitCode = await runLocked(findLockPath(), process.execPath, [vp, "staged"]);
}
