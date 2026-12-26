// @vitest-environment node
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { DatabaseSync } from "node:sqlite";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { findLockPath, runLocked } from "./run-staged-locked.mjs";

const SCRIPT_URL = new URL("./run-staged-locked.mjs", import.meta.url).href;

let dir;
let lockPath;
beforeEach(() => {
  // The space covers a repository path that holds one.
  dir = mkdtempSync(path.join(os.tmpdir(), "staged lock-"));
  lockPath = path.join(dir, "staged.lock.db");
});
afterEach(() => {
  rmSync(dir, { recursive: true, force: true, maxRetries: 10 });
});

/** Starts a second process that runs `node -e <code>` under the lock. */
function startLocked(code) {
  const runner = `
    import { runLocked } from ${JSON.stringify(SCRIPT_URL)};
    const [lockPath, code] = process.argv.slice(1);
    process.exitCode = await runLocked(lockPath, process.execPath, ["-e", code]);
  `;
  return spawn(process.execPath, ["--input-type=module", "-e", runner, lockPath, code], {
    env: cleanEnv(),
    stdio: ["pipe", "inherit", "inherit"],
  });
}

/** Starts a lock holder that runs until its stdin ends, and waits until its command runs. */
async function startHolder() {
  const ready = path.join(dir, "ready");
  const holder = startLocked(
    `require("fs").writeFileSync(${JSON.stringify(ready)}, "");
     process.stdin.on("end", () => process.exit()).resume();`,
  );
  await vi.waitFor(() => expect(existsSync(ready)).toBe(true), { timeout: 20_000 });
  return holder;
}

/**
 * The environment of a child that starts Git or the script. It drops the variables that point Git at
 * the repository of an outer commit, and `NODE_PATH`, which adds package folders. Windows ignores the
 * case of a name.
 */
function cleanEnv() {
  return Object.fromEntries(
    Object.entries(process.env).filter(([name]) => !/^(GIT_|NODE_PATH$)/i.test(name)),
  );
}

/**
 * Runs an empty command under the lock. The default wait suits an expected success on a slow
 * machine. An expected failure passes a short one.
 */
function tryLock(waitMs = 10_000) {
  return runLocked(lockPath, process.execPath, ["-e", ""], { waitMs, error: () => {} });
}

describe("runLocked", () => {
  // Requirement: the exit code of the command is kept, and a failure frees the lock.
  it("returns the exit code of the command and releases the lock", async () => {
    await expect(runLocked(lockPath, process.execPath, ["-e", "process.exit(3)"])).resolves.toBe(3);
    await expect(tryLock()).resolves.toBe(0);
  });

  // Requirement: a command that cannot start fails the run; the exit code test cannot reach this.
  it("returns a failure when the command cannot start", async () => {
    const error = vi.fn();
    await expect(runLocked(lockPath, path.join(dir, "missing"), [], { error })).resolves.toBe(1);
    expect(error).toHaveBeenCalled();
    await expect(tryLock()).resolves.toBe(0);
  });

  // Requirement: an expired wait fails with a message and never runs the command.
  it("fails without running the command when the wait expires", async () => {
    const holder = new DatabaseSync(lockPath);
    holder.exec("BEGIN EXCLUSIVE");
    const marker = path.join(dir, "ran");
    const error = vi.fn();
    try {
      const code = await runLocked(
        lockPath,
        process.execPath,
        ["-e", `require("fs").writeFileSync(${JSON.stringify(marker)}, "")`],
        { waitMs: 50, error },
      );
      expect(code).toBe(1);
      expect(existsSync(marker)).toBe(false);
      expect(error).toHaveBeenCalledWith(expect.stringContaining("Commit stopped"));
    } finally {
      holder.close();
    }
  });

  // Requirement: a lock that comes free after the wait bound does not start the command. The expired
  // wait test holds the lock throughout, so it cannot reach this.
  it("fails without running the command when the lock arrives after the deadline", async () => {
    const marker = path.join(dir, "ran");
    const error = vi.fn();
    // The first reading sets the deadline, and each later one is past it.
    const now = vi.spyOn(performance, "now").mockReturnValue(1e9).mockReturnValueOnce(0);
    let code;
    try {
      code = await runLocked(
        lockPath,
        process.execPath,
        ["-e", `require("fs").writeFileSync(${JSON.stringify(marker)}, "")`],
        { waitMs: 1000, error },
      );
    } finally {
      now.mockRestore();
    }
    expect(code).toBe(1);
    expect(existsSync(marker)).toBe(false);
    expect(error).toHaveBeenCalledWith(expect.stringContaining("Commit stopped"));
    await expect(tryLock()).resolves.toBe(0);
  });

  // Requirement: a lock that cannot be taken for another reason also fails without a run.
  it("fails without running the command when the lock cannot be opened", async () => {
    const marker = path.join(dir, "ran");
    const code = await runLocked(
      path.join(dir, "no such folder", "staged.lock.db"),
      process.execPath,
      ["-e", `require("fs").writeFileSync(${JSON.stringify(marker)}, "")`],
      { error: () => {} },
    );
    expect(code).toBe(1);
    expect(existsSync(marker)).toBe(false);
  });

  // Requirement: runs in separate processes do not overlap.
  it("runs the commands of two processes one after the other", async () => {
    // mkdir fails when the other command still holds the folder.
    const busy = JSON.stringify(path.join(dir, "busy"));
    const code = `const fs = require("fs");
      fs.mkdirSync(${busy});
      setTimeout(() => fs.rmdirSync(${busy}), 1000);`;
    const runs = [startLocked(code), startLocked(code)];
    const exits = await Promise.all(runs.map((run) => once(run, "exit")));
    expect(exits.map(([exit]) => exit)).toEqual([0, 0]);
  }, 30_000);

  // Requirement: a holder that died never blocks a later run.
  it("takes the lock after its holder is killed", async () => {
    const holder = await startHolder();
    try {
      await expect(tryLock(50)).resolves.toBe(1);
      const exit = once(holder, "exit");
      holder.kill("SIGKILL");
      await exit;
      await expect(tryLock()).resolves.toBe(0);
    } finally {
      holder.stdin.end();
    }
  }, 30_000);

  // Requirement: a signal does not release the lock while the command runs. The process API
  // of Windows cannot send one.
  it.skipIf(process.platform === "win32")(
    "keeps the lock on a signal until the command ends",
    async () => {
      const holder = await startHolder();
      const exit = once(holder, "exit");
      try {
        for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) holder.kill(signal);
        // Time for the signals to arrive.
        await new Promise((resolve) => setTimeout(resolve, 500));
        await expect(tryLock(50)).resolves.toBe(1);
      } finally {
        holder.stdin.end();
      }
      await expect(exit).resolves.toEqual([0, null]);
    },
    30_000,
  );
});

describe("findLockPath", () => {
  // Requirement: linked work trees share one lock, so that their hooks exclude each other.
  it("gives the same path in a repository and its linked work tree", () => {
    const env = cleanEnv();
    const main = path.join(dir, "main");
    const linked = path.join(dir, "linked");
    const git = (...args) => execFileSync("git", args, { cwd: dir, env, stdio: "ignore" });
    git("init", "main");
    git(
      "-C",
      main,
      "-c",
      "user.name=t",
      "-c",
      "user.email=t@example.invalid",
      "commit",
      "--allow-empty",
      "-m",
      "base",
    );
    git("-C", main, "worktree", "add", linked);

    expect(findLockPath({ cwd: linked, env })).toBe(findLockPath({ cwd: main, env }));
    expect(existsSync(path.dirname(findLockPath({ cwd: linked, env })))).toBe(true);
  });
});

describe("run-staged-locked.mjs", () => {
  // Requirement: a direct run through a link to a folder outside the checkout runs `vp staged` of the
  // checkout, and never exits 0 without a run. The tests above import the module only.
  it("runs the vite-plus of the checkout through a link to a folder outside it", () => {
    const outside = path.join(dir, "outside");
    const checkout = path.join(dir, "checkout");
    const vitePlus = path.join(checkout, "node_modules", "vite-plus");
    const link = path.join(checkout, "scripts");
    mkdirSync(outside);
    mkdirSync(path.join(vitePlus, "bin"), { recursive: true });
    copyFileSync(fileURLToPath(SCRIPT_URL), path.join(outside, "run-staged-locked.mjs"));
    writeFileSync(path.join(vitePlus, "package.json"), "{}");
    // A stand-in for `vp`, whose exit code shows that it ran with `staged`.
    writeFileSync(
      path.join(vitePlus, "bin", "vp"),
      `process.exit(process.argv[2] === "staged" ? 7 : 1);`,
    );
    const env = cleanEnv();
    execFileSync("git", ["init", "-q"], { cwd: checkout, env });
    // A junction on Windows, which needs no special right, and a symbolic link elsewhere.
    symlinkSync(outside, link, "junction");
    try {
      const run = spawnSync(process.execPath, ["scripts/run-staged-locked.mjs"], {
        cwd: checkout,
        env,
        encoding: "utf8",
      });
      expect(run.status).toBe(7);
    } finally {
      unlinkSync(link);
    }
  });
});
