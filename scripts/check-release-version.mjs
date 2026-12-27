import { readFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";

/**
 * Compares the app versions of the three manifests, and the tag of a tag build with them.
 * Release file names take the app version, so a release needs all of them equal.
 * Uses Node built-ins only, because the release job runs it before the dependency install.
 *
 * @param {object} input
 * @param {string} input.packageJson Contents of package.json.
 * @param {string} input.cargoToml Contents of src-tauri/Cargo.toml.
 * @param {string} input.tauriConfig Contents of src-tauri/tauri.conf.json.
 * @param {string} [input.refType] `GITHUB_REF_TYPE`. The tag is checked only when it is `tag`.
 * @param {string} [input.refName] `GITHUB_REF_NAME`.
 * @returns {string[]} One line per problem. An empty list means the release can proceed.
 */
export function findVersionProblems({ packageJson, cargoToml, tauriConfig, refType, refName }) {
  const jsonVersion = (content) => {
    try {
      const { version } = JSON.parse(content);
      return typeof version === "string" ? version : undefined;
    } catch {
      return undefined;
    }
  };

  // Only the `[package]` table: another table can hold a `version` line too.
  // known-limit: single-line spellings only. Multi-line strings, escapes, dotted keys, inline
  // tables, and workspace inheritance are not read.
  const packageTable = cargoToml
    .split(/^(?=[ \t]*\[)/m)
    .find((table) =>
      /^[ \t]*\[[ \t]*(?:package|"package"|'package')[ \t]*\][ \t]*(?:#.*)?\r?$/m.test(table),
    );
  const crate =
    /^[ \t]*(?:version|"version"|'version')[ \t]*=[ \t]*(?:"([^"\r\n]*)"|'([^'\r\n]*)')[ \t]*(?:#.*)?\r?$/m.exec(
      packageTable ?? "",
    );
  const version = jsonVersion(packageJson);
  const versions = [
    ["package.json", version],
    ["src-tauri/Cargo.toml", crate?.[1] ?? crate?.[2]],
    ["src-tauri/tauri.conf.json", jsonVersion(tauriConfig)],
  ];
  const problems = [];

  if (!version || versions.some(([, other]) => other !== version)) {
    const list = versions.map(([file, other]) => `${file} ${other || "(unreadable)"}`).join(", ");
    problems.push(`The versions differ or cannot be read: ${list}.`);
  }

  if (refType === "tag" && version && refName !== `v${version}`) {
    problems.push(`The tag ${refName} does not match the expected tag v${version}.`);
  }

  return problems;
}

// An older Node has no `import.meta.main`. The script then fails, and never exits 0 without a run.
if (import.meta.main === undefined) {
  throw new Error(
    "The release version check did not run: use a Node version that `engines` in package.json allows.",
  );
}
if (import.meta.main) {
  const root = path.resolve(process.argv[2] ?? ".");
  const read = (file) => readFileSync(path.join(root, file), "utf8");
  const problems = findVersionProblems({
    packageJson: read("package.json"),
    cargoToml: read("src-tauri/Cargo.toml"),
    tauriConfig: read("src-tauri/tauri.conf.json"),
    refType: process.env.GITHUB_REF_TYPE,
    refName: process.env.GITHUB_REF_NAME,
  });

  if (problems.length === 0) {
    console.log("The release versions are consistent.");
  } else {
    console.error(problems.join("\n"));
    process.exitCode = 1;
  }
}
