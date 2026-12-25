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
const VALUE = ["synthetic", "value"].join("-");
const ASSIGN = `${KEY}=${VALUE}`;

const text = (...lines) => `${lines.join("\n")}\n`;
const SOURCE = Array.from({ length: 12 }, (_, i) => `shared line ${i}`);

/** Files of the base commit. */
const BASE_FILES = {
  "source.txt": text(...SOURCE, ASSIGN),
  "app.txt": `a\n\nc\nd\ne\nf\n\nh`,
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
    "é.rs": text("fn main() {}"),
    "é.ts": text("function undocumented() {}"),
  },
};

let root;
let repo;
let env;

// Git has no in-process API. One repository is built once, and each case only reads diffs from it,
// because each case needs its own branch or settings.

/** Builds the `git fast-import` input, which needs no working tree for any file name. */
function fastImportStream() {
  const chunks = [];
  const data = (content) => {
    const bytes = Buffer.from(content);
    chunks.push(Buffer.from(`data ${bytes.length}\n`), bytes, Buffer.from("\n"));
  };
  const commit = (ref, files, extra) => {
    chunks.push(Buffer.from(`commit refs/heads/${ref}\n`));
    chunks.push(Buffer.from("committer t <t@example.invalid> 0 +0000\n"));
    data(ref);
    chunks.push(Buffer.from(extra));
    for (const [name, content] of Object.entries(files)) {
      chunks.push(Buffer.from(`M 100644 inline ${JSON.stringify(name)}\n`));
      data(content);
    }
  };

  commit("base", BASE_FILES, "");
  for (const [branch, files] of Object.entries(BRANCHES)) {
    commit(branch, files, "from refs/heads/base\n");
  }
  chunks.push(Buffer.from("commit refs/heads/gitlink\ncommitter t <t@example.invalid> 0 +0000\n"));
  data("gitlink");
  chunks.push(Buffer.from(`from refs/heads/base\nM 160000 ${"1".repeat(40)} vendor/.env\n`));
  return Buffer.concat(chunks);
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

/** Runs the hook on one branch and returns its exit code, printed errors, and tool calls. */
function enforce(branch, options) {
  const errors = [];
  const run = gitRun(branch, options);
  const code = runEnforce({
    run,
    log: vi.fn(),
    error: (message) => errors.push(message),
    readFile: (file) =>
      file === ".gitignore" ? ".env\n.env.*\n" : String(BRANCHES[branch]?.[file] ?? ""),
  });
  return { code, errors, output: errors.join("\n"), run };
}

const SECRET_HEADING = "Potential secrets detected in added lines:";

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

  for (const [args, input] of [
    [["init", "--quiet"]],
    // Windows rejects some of the names by default. No working tree holds them here.
    [["-c", "core.protectNTFS=false", "fast-import", "--quiet"], fastImportStream()],
  ]) {
    const result = spawnSync("git", args, { cwd: repo, env, input, encoding: "utf8" });
    if (result.status !== 0) throw new Error(result.stderr || String(result.error));
  }
  mkdirSync(path.join(repo, "sub"));
});

afterAll(() => {
  rmSync(root, { recursive: true, force: true });
});

describe("secret scan on a real Git diff", () => {
  it("finds a secret that user settings, attributes, or binary content would hide", () => {
    // Req: the scan is independent of the diff configuration; no other test runs hostile settings,
    // and each setting here hides at least one of these files from a plain `git diff`.
    const attributes = path.join(root, "attributes");
    writeFileSync(attributes, "textconv.txt diff=hostile\nattribute.dat -diff\n");

    const { code, errors } = enforce("hidden", {
      cwd: "sub",
      config: {
        "color.diff": "always",
        "color.ui": "always",
        "core.attributesFile": attributes,
        "diff.external": "true",
        "diff.hostile.textconv": "true",
        "diff.renames": "copies",
        "diff.relative": "true",
        "diff.submodule": "log",
      },
      extraEnv: { GIT_EXTERNAL_DIFF: "true" },
    });

    expect(code).toBe(1);
    expect(errors).toEqual([
      SECRET_HEADING,
      "  attribute.dat:2",
      "  binary.bin:2",
      "  copy.txt:13",
      "  textconv.txt:1",
    ]);
  });

  it("names the file and line of each match, read by hunk structure, and prints no value", () => {
    // Req: a match is located without its value, and added content that looks like a diff header
    // is still scanned; covers line numbers across hunks, context lines, and missing newlines.
    const { code, errors, output } = enforce("locations", {
      config: { "diff.suppressBlankEmpty": "true", "diff.interHunkContext": "9" },
      extraEnv: { GIT_DIFF_OPTS: "--unified=3" },
    });

    expect(code).toBe(1);
    expect(errors).toEqual([
      SECRET_HEADING,
      "  app.txt:3",
      "  app.txt:8",
      "  headers.txt:5",
      "  headers.txt:6",
    ]);
    expect(output).not.toContain(VALUE);
  });

  it("names a file correctly under prefix and path quoting settings", () => {
    // Req: the reported file name does not depend on the user configuration and stays unambiguous.
    const { errors } = enforce("names", {
      config: {
        "core.quotePath": "true",
        "diff.noprefix": "true",
        "diff.mnemonicPrefix": "true",
        "diff.srcPrefix": "b/",
        "diff.dstPrefix": "w/",
      },
    });

    expect(errors).toEqual([
      SECRET_HEADING,
      "   lead.txt:1",
      '  "quo\\"te.txt":1',
      "  sp ace.txt:1",
      '  "tab\\there.txt":1',
      "  é.txt:1",
    ]);
  });

  it("passes a line that carries the noscan marker", () => {
    // Req: the noscan marker still works on the parsed content of a real patch.
    expect(enforce("noscan").code).toBe(0);
  });

  it("passes a push that adds the current icon files", () => {
    // Req: scanning binary files as text gives no false positive on the committed binaries.
    expect(enforce("icons").errors).toEqual([]);
  });
});

describe("changed files of a real Git diff", () => {
  it("blocks a .env file in a directory with a non-ASCII name", () => {
    // Req: Git path quoting must not hide a forbidden path.
    const { code, output } = enforce("dotenv");

    expect(code).toBe(1);
    expect(output).toContain("dé/.env");
  });

  it("passes non-ASCII Rust and JS/TS files to their checks", () => {
    // Req: the changed-file checks match a file with a non-ASCII name.
    const { output, run } = enforce("sources");

    expect(run).toHaveBeenCalledWith(
      "rustfmt",
      expect.arrayContaining(["é.rs"]),
      expect.anything(),
    );
    expect(output).toContain("é.ts:1 - undocumented");
  });

  it("returns a leading space and non-ASCII characters unchanged", () => {
    // Req: each path reaches the checks exactly as Git stores it.
    expect(getChangedFiles("@{upstream}", gitRun("sources"))).toEqual([
      " lead.txt",
      "é.rs",
      "é.ts",
    ]);
  });

  it("lists every path under settings that hide paths", () => {
    // Req: `diff.ignoreSubmodules` and `diff.relative` must not remove a path from the changed files.
    const run = gitRun("gitlink", {
      cwd: "sub",
      config: { "diff.ignoreSubmodules": "all", "diff.relative": "true" },
    });

    expect(getChangedFiles("@{upstream}", run)).toEqual(["vendor/.env"]);
  });

  it("blocks the push when real Git cannot read the diff", () => {
    // Req: a diff that Git rejects fails closed; the fake-run cases do not exercise real arguments.
    const { code, output } = enforce("missing-branch");

    expect(code).toBe(1);
    expect(output).toContain("git diff failed");
  });
});
