import { readFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";

/**
 * Compares the locked `tauri` crate with the locked `@tauri-apps/api` package.
 * `tauri build` rejects a different major or minor release.
 * Reads only committed files, so no install is needed.
 *
 * @param {{ cargoLock: string, lockfile: string }} files Contents of Cargo.lock and pnpm-lock.yaml.
 * @returns {string[]} One line per problem. An empty list means aligned.
 */
export function findDrift(files) {
  const crate = /^name = "tauri"\r?\nversion = "([^"]+)"/m.exec(files.cargoLock)?.[1];
  const api = /^ {6}'@tauri-apps\/api':\r?\n {8}specifier: .*\r?\n {8}version: ([^\s(]+)/m.exec(
    files.lockfile,
  )?.[1];

  if (!crate || !api) {
    return [
      `cannot read the locked version of ${crate ? "@tauri-apps/api in pnpm-lock.yaml" : "tauri in src-tauri/Cargo.lock"}. Update scripts/check-tauri-alignment.mjs for the new layout.`,
    ];
  }

  const release = (version) => version.split(".", 2).join(".");

  return release(crate) === release(api)
    ? []
    : [`tauri crate ${crate} and @tauri-apps/api ${api} differ in major or minor release.`];
}

// An older Node has no `import.meta.main`. The script then fails, and never exits 0 without a run.
if (import.meta.main === undefined) {
  throw new Error(
    "The Tauri alignment check did not run: use a Node version that `engines` in package.json allows.",
  );
}
if (import.meta.main) {
  const root = path.resolve(process.argv[2] ?? ".");
  const read = (file) => readFileSync(path.join(root, file), "utf8");
  const problems = findDrift({
    cargoLock: read("src-tauri/Cargo.lock"),
    lockfile: read("pnpm-lock.yaml"),
  });

  if (problems.length === 0) {
    console.log("Tauri crate and @tauri-apps/api are aligned.");
  } else {
    console.error(
      [
        ...problems,
        'Fix: align the versions on the pull request branch. See BUILDING.md, "Updating Tauri".',
      ].join("\n"),
    );
    process.exitCode = 1;
  }
}
