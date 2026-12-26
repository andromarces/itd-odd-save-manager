// @vitest-environment node
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { afterAll, beforeAll, describe, expect, it, vi } from "vite-plus/test";

import { getChangedFiles, runEnforce } from "./pre-push-enforce.mjs";

const ICONS_DIR = path.join(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
  "src-tauri",
  "icons",
);

// Assembled at run time, so that no source line matches the secret scan.
const KEY = ["tok", "en"].join("");
// No part of the value occurs in this source, so a search of the test output for a part is exact.
const VALUE = Array.from("ABCDEF", (letter) => `q${letter}z`).join("");
const ASSIGN = `${KEY}=${VALUE}`;

const text = (...lines) => `${lines.join("\n")}\n`;
const SOURCE = Array.from({ length: 12 }, (_, i) => `shared line ${i}`);
/** An unchanged secret line in a file that a branch renames and edits. */
const kept = (name) => [...Array.from({ length: 8 }, (_, i) => `${name} line ${i}`), ASSIGN];
const SUBMODULE_LINES = ["one", "two", "three", "four", "five", "six", "seven", "eight"];

/** Files of the base commit. */
const BASE_FILES = {
  "source.txt": text(...SOURCE, ASSIGN),
  "app.txt": `a\n\nc\nd\ne\nf\n\nh`,
  "kept1.txt": text(...kept("first")),
  "kept2.txt": text(...kept("second")),
  // Inputs on which the diff algorithms, or the indent heuristic, pick different added lines.
  "algorithm.txt": text("c", ASSIGN, "a", "a", "b"),
  "driver.txt": text("c", ASSIGN, "a", "a", "b"),
  "indent.txt": text("", ASSIGN, "}"),
};

/** Files that each branch adds or changes on top of the base commit. */
const BRANCHES = {
  hidden: {
    "attribute.dat": text("x", ASSIGN),
    "binary.bin": text("x\0", `\0${ASSIGN}`),
    "copy.txt": text(...SOURCE, ASSIGN),
    "source.txt": text("changed", ...SOURCE, ASSIGN),
    "textconv.txt": text(ASSIGN),
  },
  locations: {
    // Two hunks, a blank context line, and no newline at the end on both sides.
    "app.txt": `a\n\n++${ASSIGN}\nd\ne\nf\n\n${ASSIGN}`,
    "headers.txt": text(
      "++ b/other",
      "-- a/other",
      "@@ -1 +1 @@",
      "diff --git a/x b/x",
      `++ ${ASSIGN}`,
      `one\r${ASSIGN}`,
    ),
  },
  names: {
    " lead.txt": text(ASSIGN),
    'quo"te.txt': text(ASSIGN),
    "sp ace.txt": text(ASSIGN),
    "tab\there.txt": text(ASSIGN),
    "é.txt": text(ASSIGN),
  },
  algorithm: {
    "algorithm.txt": text("a", ASSIGN, "a", "c"),
    "driver.txt": text("a", ASSIGN, "a", "c"),
    "indent.txt": text(ASSIGN, "", ASSIGN, "  x", ASSIGN, ASSIGN, "}"),
  },
  renamed: {
    "kept1.txt": null,
    "kept2.txt": null,
    "moved1.txt": text(...kept("first"), "added"),
    "moved2.txt": text(...kept("second"), "added"),
  },
  submodule: { "a.txt": text(ASSIGN), "z.txt": text(ASSIGN) },
  ignored: {},
  noscan: { "fixture.txt": text(`${ASSIGN} # noscan`) },
  icons: Object.fromEntries(
    readdirSync(ICONS_DIR).map((name) => [
      `src-tauri/icons/${name}`,
      readFileSync(path.join(ICONS_DIR, name)),
    ]),
  ),
  dotenv: { "dé/.env": text("A=1") },
  sources: {
    " lead.txt": text("x"),
    "é.rs": text("#![allow(dead_code)]"),
    "é.ts": text("/* eslint-disable */"),
  },
};

const SECRET_HEADING = "Potential secrets detected in added lines:";
/** The file names that the hook can report, in the form that it prints. */
const FIXTURE_PATHS = new Set([
  ...Object.values(BRANCHES).flatMap(Object.keys),
  '"quo\\"te.txt"',
  '"tab\\there.txt"',
  "vendor/lib.rs",
  "vendor/lib/inner.txt",
]);

let root;
let repo;
let env;

// Git has no in-process API. One repository is built once, and each case only reads diffs from it,
// because each case needs its own branch or settings.

/** Returns the fast-import command that sets a path to a submodule commit. */
const gitlink = (name, commit) => `M 160000 ${commit} ${name}\n`;

/**
 * Builds a `git fast-import` input, which needs no working tree for any file name. Each branch
 * starts at the base commit. A `null` content deletes the file.
 */
function fastImportStream(base, branches, links = {}) {
  const chunks = [];
  const data = (content) => {
    const bytes = Buffer.from(content);
    chunks.push(Buffer.from(`data ${bytes.length}\n`), bytes, Buffer.from("\n"));
  };
  const commit = (ref, files, extra) => {
    chunks.push(Buffer.from(`commit refs/heads/${ref}\n`));
    if (ref === "base") chunks.push(Buffer.from("mark :1\n"));
    chunks.push(Buffer.from("committer t <t@example.invalid> 0 +0000\n"));
    data(ref);
    chunks.push(Buffer.from(extra));
    for (const [name, content] of Object.entries(files)) {
      if (content === null) {
        chunks.push(Buffer.from(`D ${name}\n`));
        continue;
      }
      chunks.push(Buffer.from(`M 100644 inline ${JSON.stringify(name)}\n`));
      data(content);
    }
    chunks.push(Buffer.from(links[ref] ?? ""));
  };

  commit("base", base, "");
  for (const [branch, files] of Object.entries(branches)) {
    commit(branch, files, "from :1\n");
  }
  return Buffer.concat(chunks);
}

/** Runs one Git command of the setup and returns its output. */
function setupGit(cwd, args, input) {
  const result = spawnSync("git", args, { cwd, env, input, encoding: "utf8" });
  // Git can quote its input in an error, so the message does not hold it.
  if (result.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${result.status}`);
  return result.stdout;
}

/**
 * Creates a checked-out submodule at `vendor/lib` and returns its two commits. The second commit
 * adds a secret line.
 */
function createSubmodule() {
  const dir = path.join(repo, "vendor", "lib");
  mkdirSync(dir, { recursive: true });
  setupGit(dir, ["init", "--quiet"]);
  const commit = (mark, lines) => {
    const content = text(...lines);
    return (
      `commit refs/heads/main\nmark :${mark}\ncommitter t <t@example.invalid> 0 +0000\ndata 0\n` +
      `M 100644 inline inner.txt\ndata ${Buffer.byteLength(content)}\n${content}\nget-mark :${mark}\n`
    );
  };
  return setupGit(
    dir,
    ["fast-import", "--quiet"],
    commit(1, SUBMODULE_LINES) + commit(2, SUBMODULE_LINES.toSpliced(5, 0, ASSIGN)),
  )
    .trim()
    .split("\n");
}

/**
 * Sends git calls to the temporary repository, with `branch` in place of HEAD, and stubs the other
 * tools. `config` entries act like settings of the user.
 */
function gitRun(branch, { config = {}, extraEnv = {}, cwd = "" } = {}) {
  const settings = Object.entries(config);
  const configEnv = Object.fromEntries(
    settings.flatMap(([key, value], i) => [
      [`GIT_CONFIG_KEY_${i}`, key],
      [`GIT_CONFIG_VALUE_${i}`, value],
    ]),
  );

  return vi.fn((command, args, options) => {
    if (!/^git(\.exe)?$/.test(command)) return { status: 0 };
    if (args[0] === "rev-parse") return { status: 0 };
    return spawnSync(
      command,
      args.map((arg) => arg.replace("@{upstream}...HEAD", `base...${branch}`)),
      {
        ...options,
        cwd: path.join(repo, cwd),
        env: { ...env, ...configEnv, GIT_CONFIG_COUNT: String(settings.length), ...extraEnv },
      },
    );
  });
}

/**
 * Runs the hook on one branch and captures its output channels. No raw output leaves this function,
 * so that a failed assertion cannot show a secret value or a part of one. `printed` states whether
 * the whole output is the given messages on `error`. `exact` states the same for the heading and
 * the lines of `locations`, and `readFailed` for the message of a failed Git read. `rustChecked`
 * states whether the Rust format step ran.
 */
function enforce(branch, options) {
  const output = [];
  const capture =
    (channel) =>
    (...parts) => {
      output.push(`${channel} ${parts.join(" ")}`);
      return true;
    };
  const run = gitRun(branch, options);
  const spies = [
    ...Object.keys(console)
      .filter((name) => typeof console[name] === "function")
      .map((name) => vi.spyOn(console, name).mockImplementation(capture("console"))),
    ...[process.stdout, process.stderr].map((stream) =>
      vi.spyOn(stream, "write").mockImplementation((chunk) => capture("stream")(chunk)),
    ),
  ];
  let code;
  try {
    code = runEnforce({
      run,
      log: capture("log"),
      error: capture("error"),
      readFile: (file) =>
        file === ".gitignore" ? ".env\n.env.*\n" : String(BRANCHES[branch]?.[file] ?? ""),
    });
  } catch {
    // The cause can quote the diff, so it is not passed on.
    throw new Error("runEnforce threw");
  } finally {
    for (const spy of spies) spy.mockRestore();
  }

  const locations = output.flatMap((entry) => {
    const [, file, line] = /^error {3}(.*?):(\d+)/.exec(entry) ?? [];
    return FIXTURE_PATHS.has(file) ? [`${file}:${line}`] : [];
  });
  const printed = (...messages) =>
    output.join("\n") === messages.map((message) => `error ${message}`).join("\n");
  const heading = locations.length ? [SECRET_HEADING] : [];
  const gitError = run.mock.results.find(({ value }) => value.status !== 0)?.value.stderr.trim();
  const rustChecked = run.mock.calls.some(([, args]) => args.includes("format:rust:check"));

  return {
    code,
    locations,
    exact: printed(...heading, ...locations.map((at) => `  ${at}`)),
    printed,
    readFailed: printed(`Push blocked, cannot read the diff. git diff failed: ${gitError}`),
    rustChecked,
  };
}

beforeAll(() => {
  root = mkdtempSync(path.join(os.tmpdir(), "pre-push-diff-"));
  repo = path.join(root, "repo");
  mkdirSync(repo);
  const emptyConfig = path.join(root, "gitconfig");
  writeFileSync(emptyConfig, "");
  env = {
    ...Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^GIT_/i.test(name))),
    HOME: root,
    XDG_CONFIG_HOME: root,
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: emptyConfig,
  };

  setupGit(repo, ["init", "--quiet"]);
  const [before, after] = createSubmodule();
  // Windows rejects some of the names by default. No working tree holds them here.
  setupGit(
    repo,
    ["-c", "core.protectNTFS=false", "fast-import", "--quiet"],
    fastImportStream({ ...BASE_FILES }, BRANCHES, {
      base: gitlink("vendor/lib", before),
      submodule: gitlink("vendor/lib", after),
      ignored: gitlink("vendor/lib.rs", after),
    }),
  );
  writeFileSync(
    path.join(repo, ".gitmodules"),
    `[submodule "lib"]\n\tpath = vendor/lib\n\turl = ./lib\n` +
      `[submodule "ignored"]\n\tpath = vendor/lib.rs\n\turl = ./ignored\n\tignore = all\n`,
  );
  mkdirSync(path.join(repo, "sub"));
});

afterAll(() => {
  rmSync(root, { recursive: true, force: true });
});

describe("secret scan on a real Git diff", () => {
  it("finds a secret that user settings, attributes, or binary content would hide", () => {
    // Req: these diff settings and attributes must not hide an added line; no other test runs them
    // together with binary content.
    const attributes = path.join(root, "attributes");
    writeFileSync(attributes, "textconv.txt diff=hostile\nattribute.dat -diff\n");

    const { code, locations, exact } = enforce("hidden", {
      cwd: "sub",
      config: {
        "color.diff": "always",
        "color.ui": "always",
        "core.attributesFile": attributes,
        "diff.external": "true",
        "diff.hostile.textconv": "true",
        "diff.renames": "copies",
        "diff.relative": "true",
      },
      extraEnv: { GIT_EXTERNAL_DIFF: "true" },
    });

    expect(exact).toBe(true);
    expect(code).toBe(1);
    expect(locations).toEqual(["attribute.dat:2", "binary.bin:2", "copy.txt:13", "textconv.txt:1"]);
  });

  it("names the file and line of each match, read by hunk structure, and prints nothing else", () => {
    // Req: a match is located without its value, and added content that looks like a diff header
    // is still scanned; covers line numbers across hunks, context lines, and missing newlines.
    const { code, locations, exact } = enforce("locations", {
      config: { "diff.suppressBlankEmpty": "true", "diff.interHunkContext": "9" },
      extraEnv: { GIT_DIFF_OPTS: "--unified=3" },
    });

    expect(exact).toBe(true);
    expect(code).toBe(1);
    expect(locations).toEqual(["app.txt:3", "app.txt:8", "headers.txt:5", "headers.txt:6"]);
  });

  it("names a file correctly under prefix and path quoting settings", () => {
    // Req: the reported file name does not depend on the user configuration and stays unambiguous.
    const { locations, exact } = enforce("names", {
      config: {
        "core.quotePath": "true",
        "diff.noprefix": "true",
        "diff.mnemonicPrefix": "true",
        "diff.srcPrefix": "b/",
        "diff.dstPrefix": "w/",
      },
    });

    expect(exact).toBe(true);
    expect(locations).toEqual([
      " lead.txt:1",
      '"quo\\"te.txt":1',
      "sp ace.txt:1",
      '"tab\\there.txt":1',
      "é.txt:1",
    ]);
  });

  it("picks the added lines of the default diff algorithm and indent heuristic", () => {
    // Req: diff.algorithm, diff.<driver>.algorithm, and diff.indentHeuristic must not change which
    // lines count as added; these inputs give another result under each setting.
    const attributes = path.join(root, "driver-attributes");
    writeFileSync(attributes, "driver.txt diff=slow\n");

    const { locations, exact } = enforce("algorithm", {
      config: {
        "core.attributesFile": attributes,
        "diff.algorithm": "histogram",
        "diff.slow.algorithm": "patience",
        "diff.indentHeuristic": "false",
      },
    });

    expect(exact).toBe(true);
    expect(locations).toEqual([
      "algorithm.txt:2",
      "driver.txt:2",
      "indent.txt:1",
      "indent.txt:3",
      "indent.txt:5",
    ]);
  });

  it("passes unchanged secret lines of renamed files under a low rename limit", () => {
    // Req: diff.renameLimit must not turn an edited rename into a file of added lines.
    const { locations, exact } = enforce("renamed", { config: { "diff.renameLimit": "1" } });

    expect(exact).toBe(true);
    expect(locations).toEqual([]);
  });

  it("reads the files of a submodule when the user asks for an inline or a log diff", () => {
    // Req: a secret in a checked-out submodule blocks under diff.submodule=diff, and the
    // `Submodule` lines of both formats do not disturb the files around them.
    const read = (format) => enforce("submodule", { config: { "diff.submodule": format } });

    const inline = read("diff");
    const log = read("log");

    expect([inline.exact, log.exact]).toEqual([true, true]);
    expect(inline.locations).toEqual(["a.txt:1", "vendor/lib/inner.txt:6", "z.txt:1"]);
    expect(log.locations).toEqual(["a.txt:1", "z.txt:1"]);
  });

  it("passes a line that carries the noscan marker", () => {
    // Req: the noscan marker still works on the parsed content of a real patch, and a suppressed
    // line is not printed.
    const { code, locations, exact } = enforce("noscan");

    expect(exact).toBe(true);
    expect(locations).toEqual([]);
    expect(code).toBe(0);
  });

  it("passes a push that adds the current icon files", () => {
    // Req: scanning binary files as text gives no false positive on the committed binaries.
    const { locations, exact } = enforce("icons");

    expect(exact).toBe(true);
    expect(locations).toEqual([]);
  });
});

describe("changed files of a real Git diff", () => {
  it("blocks a .env file in a directory with a non-ASCII name", () => {
    // Req: Git path quoting must not hide a forbidden path.
    const { code, printed } = enforce("dotenv");

    expect(code).toBe(1);
    expect(printed("Forbidden paths in the pushed changes: dé/.env")).toBe(true);
  });

  it("passes non-ASCII Rust and JS/TS files to their checks", () => {
    // Req: the changed-file checks match a file with a non-ASCII name.
    const { printed } = enforce("sources");

    expect(
      printed(
        "Broad lint suppression comments are prohibited (use line-scoped forms with explicit rule names):",
        "  é.ts:1",
        "  é.rs:1",
      ),
    ).toBe(true);
  });

  it("returns every path unchanged, also from a subdirectory with diff.relative", () => {
    // Req: each path reaches the checks exactly as Git stores it.
    const run = gitRun("sources", { cwd: "sub", config: { "diff.relative": "true" } });

    expect(getChangedFiles("@{upstream}", run)).toEqual([" lead.txt", "é.rs", "é.ts"]);
  });

  it("skips a submodule that .gitmodules tells Git to ignore", () => {
    // Req: an ignored submodule with a source extension must not reach the file checks.
    const { code, rustChecked, printed } = enforce("ignored");

    expect(printed()).toBe(true);
    expect(rustChecked).toBe(false);
    expect(code).toBe(0);
  });

  it("blocks the push when real Git cannot read the diff", () => {
    // Req: a diff that Git rejects fails closed; the fake-run cases do not exercise real arguments.
    const { code, readFailed } = enforce("missing-branch");

    expect(code).toBe(1);
    expect(readFailed).toBe(true);
  });
});
