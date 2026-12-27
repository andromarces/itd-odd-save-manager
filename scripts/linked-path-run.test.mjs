// @vitest-environment node
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, unlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { expect, it } from "vite-plus/test";

// Requirement: each script runs its check when it starts through a linked path. Not redundant: the
// other tests of these four scripts import them, so none reaches the entry point.
it("runs the check of each script through a link to the scripts folder", () => {
  // The space covers a repository path that holds one.
  const dir = mkdtempSync(path.join(os.tmpdir(), "linked scripts-"));
  const link = path.join(dir, "scripts");
  // A junction on Windows, which needs no special right, and a symbolic link elsewhere.
  symlinkSync(fileURLToPath(new URL(".", import.meta.url)), link, "junction");
  try {
    // Empty manifests make each version check report a known problem.
    mkdirSync(path.join(dir, "src-tauri"));
    for (const file of ["package.json", "src-tauri/tauri.conf.json"]) {
      writeFileSync(path.join(dir, file), "{}");
    }
    for (const file of ["src-tauri/Cargo.toml", "src-tauri/Cargo.lock"]) {
      writeFileSync(path.join(dir, file), "");
    }
    for (const file of ["pnpm-lock.yaml", "pnpm-workspace.yaml"]) {
      writeFileSync(path.join(dir, file), "");
    }
    // A PATH without tools keeps the push check from Git and pnpm, so it never checks a checkout.
    const env = Object.fromEntries(
      Object.entries(process.env).filter(([name]) => !/^(PATH$|NODE_PATH$|GIT_)/i.test(name)),
    );
    env.PATH = dir;
    const run = (script) => {
      const args = [path.join(link, script), dir];
      const result = spawnSync(process.execPath, args, { cwd: dir, env, encoding: "utf8" });
      return { status: result.status, output: result.stdout + result.stderr };
    };
    const failure = (text) => ({ status: 1, output: expect.stringContaining(text) });

    expect({
      push: run("pre-push-enforce.mjs"),
      release: run("check-release-version.mjs"),
      tauri: run("check-tauri-alignment.mjs"),
      vitePlus: run("check-vite-plus-alignment.mjs"),
    }).toEqual({
      push: failure("No upstream and no remote default branch found."),
      release: failure("The versions differ or cannot be read"),
      tauri: failure("cannot read the locked version of tauri"),
      vitePlus: failure("cannot read the vite-plus dependency list"),
    });
  } finally {
    unlinkSync(link);
    rmSync(dir, { recursive: true, force: true, maxRetries: 10 });
  }
}, 30_000);
