import { readFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";

const escapeRegExp = (value) => value.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");

/** Reads `key: value` at the given indent, with or without YAML quotes. */
function readEntry(text, indent, key) {
  const pattern = `^ {${indent}}(['"]?)${escapeRegExp(key)}\\1:[ \\t]+(['"]?)([^'"\\s#]+)\\2`;
  return new RegExp(pattern, "m").exec(text)?.[3];
}

/** Returns the lines nested under a header line that matches `header`. */
function readBlocks(text, header, indent) {
  const pattern = `^ {${indent}}${header}:\\n((?:(?: {${indent + 1},}.*)?\\n)*)`;
  return [...text.matchAll(new RegExp(pattern, "gm"))].map((match) => match.at(-1));
}

/** Returns the locked version of a root dependency, without the peer suffix. */
function readImporterVersion(lockfile, name) {
  const header = `(['"]?)${escapeRegExp(name)}\\1`;
  const entry = readBlocks(lockfile, header, 6).find((block) => /^ {8}specifier:/m.test(block));
  return entry && readEntry(entry, 8, "version")?.split("(")[0];
}

/**
 * Compares the `vite` alias and the coupled versions with what the locked
 * `vite-plus` release requires. Reads only committed files, so no install is needed.
 *
 * The `vitest@*` override rewrites the `vitest` edge in the lockfile, so the required
 * vitest version comes from the `@vitest/browser` edge, which has the same exact version.
 *
 * @param {{ workspaceYaml: string, packageJson: string, lockfile: string }} files File contents.
 * @returns {string[]} One line per mismatch. An empty list means aligned.
 */
export function findDrift(files) {
  const workspace = files.workspaceYaml.replaceAll("\r\n", "\n");
  const lockfile = files.lockfile.replaceAll("\r\n", "\n");
  const { devDependencies = {} } = JSON.parse(files.packageJson);

  const vitePlus = readImporterVersion(lockfile, "vite-plus");
  const snapshot = vitePlus
    ? readBlocks(lockfile, `'?vite-plus@${escapeRegExp(vitePlus)}(?:\\(.*\\))?'?`, 2).find(
        (block) => /^ {4}dependencies:/m.test(block),
      )
    : undefined;
  const required = (name) => snapshot && readEntry(snapshot, 6, name)?.split("(")[0];
  const core = required("vite");
  const vitest = required("@vitest/browser");
  const oxlint = required("oxlint");
  const oxfmt = required("oxfmt");

  if (!core || !vitest || !oxlint || !oxfmt) {
    return [
      "pnpm-lock.yaml: cannot read the vite-plus dependency list. Update scripts/check-vite-plus-alignment.mjs for the new layout.",
    ];
  }

  const catalog = readBlocks(workspace, "catalog", 0)[0] ?? "";
  const checks = [
    ["pnpm-workspace.yaml catalog vite-plus", readEntry(catalog, 2, "vite-plus"), vitePlus],
    ["pnpm-workspace.yaml catalog vite", readEntry(catalog, 2, "vite"), `npm:${core}`],
    ["pnpm-workspace.yaml catalog vitest", readEntry(catalog, 2, "vitest"), vitest],
    [
      "pnpm-workspace.yaml catalog @vitest/coverage-v8",
      readEntry(catalog, 2, "@vitest/coverage-v8"),
      vitest,
    ],
    ["package.json oxlint", devDependencies.oxlint, oxlint],
    ["package.json oxfmt", devDependencies.oxfmt, oxfmt],
    ["pnpm-lock.yaml vite", readImporterVersion(lockfile, "vite"), core],
    ["pnpm-lock.yaml vitest", required("vitest"), vitest],
    [
      "pnpm-lock.yaml @vitest/coverage-v8",
      readImporterVersion(lockfile, "@vitest/coverage-v8"),
      vitest,
    ],
    ["pnpm-lock.yaml oxlint", readImporterVersion(lockfile, "oxlint"), oxlint],
    ["pnpm-lock.yaml oxfmt", readImporterVersion(lockfile, "oxfmt"), oxfmt],
  ];

  return checks
    .filter(([, actual, expected]) => actual !== expected)
    .map(([label, actual, expected]) => `${label}: found ${actual ?? "nothing"}, need ${expected}`);
}

// An older Node has no `import.meta.main`. The script then fails, and never exits 0 without a run.
if (import.meta.main === undefined) {
  throw new Error(
    "The Vite+ alignment check did not run: use a Node version that `engines` in package.json allows.",
  );
}
if (import.meta.main) {
  const root = path.resolve(process.argv[2] ?? ".");
  const read = (file) => readFileSync(path.join(root, file), "utf8");
  const problems = findDrift({
    workspaceYaml: read("pnpm-workspace.yaml"),
    packageJson: read("package.json"),
    lockfile: read("pnpm-lock.yaml"),
  });

  if (problems.length === 0) {
    console.log("Vite+ coupled versions are aligned.");
  } else {
    console.error(
      [
        "Vite+ coupled versions drifted from the locked vite-plus release:",
        ...problems.map((problem) => `  - ${problem}`),
        "Fix: set each value above in pnpm-workspace.yaml and package.json, run `pnpm install`,",
        "then run `node scripts/check-vite-plus-alignment.mjs` again. See BUILDING.md.",
      ].join("\n"),
    );
    process.exitCode = 1;
  }
}
