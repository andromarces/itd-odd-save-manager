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

/** Long enough for a queue of commits, and ends a wait on a stuck hook. */
const WAIT_MS = 120_000;
const SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];
const SQLITE_BUSY = 5;
/**
 * SQLite counts nominal sleep time, so a long busy timeout can end late. A monotonic clock bounds the
 * wait.
 */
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
 * A lock that arrives after the wait bound counts as not taken, so the command does not start.
 *
 * A SIGINT, SIGTERM, or SIGHUP that this process can catch does not end it while the command runs,
 * so the lock outlasts the command. The signal is not passed on. A terminal sends its own signals to
 * the command too.
 *
 * known-limit: a forced end of this process is not covered. It can leave the backup entry of the run
 * in the stash. On macOS, a hard kill frees the lock while the command still runs.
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
  const expired = `Commit stopped: the pre-commit lock ${lockPath} was not free within ${waitMs / 1000} s. Wait for the other commits to end, or end a stuck \`vp staged\` process, then commit again.`;
  try {
    lock = new DatabaseSync(lockPath, { timeout: Math.min(SLICE_MS, waitMs) });
    const deadline = performance.now() + waitMs;
    let taken = false;
    let late = false;
    while (!taken && !late) {
      try {
        lock.exec("BEGIN EXCLUSIVE");
        taken = true;
      } catch (cause) {
        if (!isBusy(cause)) throw cause;
      }
      late = performance.now() >= deadline;
    }
    if (late) {
      // Closing frees a lock that arrived late.
      lock.close();
      error(expired);
      return 1;
    }
  } catch (cause) {
    lock?.close();
    error(`Commit stopped: cannot take the lock ${lockPath}. ${cause.message}`);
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

// An older Node has no `import.meta.main`. The hook then fails, and never exits 0 without a run.
if (import.meta.main === undefined) {
  throw new Error("Commit stopped: use a Node version that `engines` in package.json allows.");
}
if (import.meta.main) {
  // `vite-plus` comes from the current folder, which is the top of the work tree in a Git hook. The
  // folder of this script can be a link that leads outside the checkout.
  const checkout = createRequire(path.join(process.cwd(), "package.json"));
  const manifest = checkout.resolve("vite-plus/package.json");
  // Node runs the `vp` entry file directly: the Windows shim is a `.cmd` file, which needs a shell.
  const vp = path.join(path.dirname(manifest), "bin", "vp");
  process.exitCode = await runLocked(findLockPath(), process.execPath, [vp, "staged"]);
}
