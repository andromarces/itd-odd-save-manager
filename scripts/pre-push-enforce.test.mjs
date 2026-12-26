// @vitest-environment node
import { describe, expect, it, vi } from "vite-plus/test";

import {
  checkForbiddenPaths,
  checkGitignoreSanity,
  checkRustSuppressions,
  checkSuppressionComments,
  classifyFiles,
  getAddedLines,
  getChangedFiles,
  hasSecretPattern,
  isForbiddenPath,
  isSuppressed,
  resolveBase,
  runEnforce,
} from "./pre-push-enforce.mjs";

// No part of the value occurs in this source, so a search of the test output for a part is exact.
const VALUE = Array.from("ABCDEF", (letter) => `q${letter}z`).join("");
const CREDENTIAL = `${["pass", "word"].join("")}=${VALUE}`;

/**
 * Runs the hook and captures its output channels, so that a failed assertion cannot show diff
 * content. `printed` states whether the whole output is the given messages on `error`. A file that
 * is not in `sources` reads as a sound `.gitignore`.
 */
function enforceCaptured(run, sources = {}) {
  const output = [];
  const capture =
    (channel) =>
    (...parts) => {
      output.push(`${channel} ${parts.join(" ")}`);
      return true;
    };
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
      readFile: (file) => sources[file] ?? ".env\n.env.*\n",
    });
  } catch {
    // The cause can quote the diff, so it is not passed on.
    throw new Error("runEnforce threw");
  } finally {
    for (const spy of spies) spy.mockRestore();
  }
  const printed = (...messages) =>
    output.join("\n") === messages.map((message) => `error ${message}`).join("\n");
  return { code, printed };
}

describe("resolveBase", () => {
  it("returns '@{upstream}' when upstream is configured", () => {
    // Req: configured upstream is used as the diff base of the diff-scoped checks.
    const run = vi.fn(() => ({ status: 0 }));
    expect(resolveBase(run)).toBe("@{upstream}");
  });

  it("returns merge-base SHA against origin/main when upstream is absent", () => {
    // Req: falls back to merge-base against origin/main to scope the diff to branch-only commits.
    const SHA = "abc1234def5678";
    const run = vi
      .fn()
      .mockReturnValueOnce({ status: 1 }) // @{upstream} not found
      .mockReturnValueOnce({ status: 0 }) // origin/main exists
      .mockReturnValueOnce({ status: 0, stdout: `${SHA}\n` }); // merge-base result
    expect(resolveBase(run)).toBe(SHA);
  });

  it("falls back to origin/master when origin/main is not reachable", () => {
    // Req: origin/master is tried when origin/main is absent to maximise branch coverage.
    const SHA = "deadbeef123456";
    const run = vi
      .fn()
      .mockReturnValueOnce({ status: 1 }) // @{upstream} not found
      .mockReturnValueOnce({ status: 1 }) // origin/main not found
      .mockReturnValueOnce({ status: 0 }) // origin/master exists
      .mockReturnValueOnce({ status: 0, stdout: `${SHA}\n` }); // merge-base result
    expect(resolveBase(run)).toBe(SHA);
  });

  it("returns null when no upstream or remote default branch is reachable", () => {
    // Req: null signals the orchestrator to skip the diff-scoped checks rather than fail the push.
    const run = vi.fn(() => ({ status: 1 }));
    expect(resolveBase(run)).toBeNull();
  });
});

describe("getChangedFiles", () => {
  it("returns the list of files changed between base and HEAD", () => {
    // Req: only files within the diff are passed to the diff-scoped checks.
    const run = vi.fn(() => ({ status: 0, stdout: "src/a.ts\0src/b.ts\0" }));
    expect(getChangedFiles("@{upstream}", run)).toEqual(["src/a.ts", "src/b.ts"]);
  });

  it("returns an empty array when no files changed", () => {
    // Req: empty diff produces no files for the checks on changed files.
    const run = vi.fn(() => ({ status: 0, stdout: "" }));
    expect(getChangedFiles("@{upstream}", run)).toEqual([]);
  });

  it("excludes deleted files by passing --diff-filter=d to git", () => {
    // Req: deleted files must not reach the diff-scoped checks that read each path.
    const run = vi.fn(() => ({ status: 0, stdout: "src/a.ts\0" }));
    getChangedFiles("@{upstream}", run);
    expect(run).toHaveBeenCalledWith(
      expect.any(String),
      expect.arrayContaining(["--diff-filter=d"]),
      expect.any(Object),
    );
  });
});

describe("getAddedLines", () => {
  it("returns the added content and excludes diff headers", () => {
    // Req: only genuinely added content is passed to secret-pattern detection.
    const diffOutput =
      "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1,2 @@\n-old\n+first\n+second\n";
    const run = vi.fn(() => ({ status: 0, stdout: diffOutput }));
    expect(getAddedLines("@{upstream}", run)).toEqual([
      { file: "f", line: 1, text: "first" },
      { file: "f", line: 2, text: "second" },
    ]);
  });
});

describe("runEnforce diff reads", () => {
  const DEFAULT_MAX_BUFFER = 1024 * 1024;

  /**
   * Fakes git and the check tools. Like spawnSync, a diff larger than `maxBuffer` ends with
   * ENOBUFS.
   */
  function diffRun({ names = "", patch = "", failedRead, failure }) {
    return vi.fn((command, args, options) => {
      if (!args.includes("diff")) return { status: 0 };
      const read = args.includes("--name-only") ? "names" : "patch";
      if (read === failedRead) return failure;
      const stdout = read === "names" ? names : patch;
      if (stdout.length > (options.maxBuffer ?? DEFAULT_MAX_BUFFER)) {
        return { status: null, error: new Error("spawnSync git ENOBUFS"), stdout: "" };
      }
      return { status: 0, stdout };
    });
  }

  // Diff output that a failed read can hold.
  const partial = `@@ -0,0 +1 @@\n+${CREDENTIAL}`;
  const FAILURES = [
    [
      "a nonzero status",
      { status: 128, stderr: `fatal: bad object ${VALUE}`, stdout: partial },
      `fatal: bad object ${VALUE}`,
    ],
    ["a null status", { status: null, signal: "SIGKILL", stdout: partial }, "SIGKILL"],
    [
      "a spawn error",
      { status: 0, error: new Error(`spawnSync git ENOBUFS ${VALUE}`), stdout: partial },
      `spawnSync git ENOBUFS ${VALUE}`,
    ],
  ];

  describe.each(["names", "patch"])("of the %s", (failedRead) => {
    it.each(FAILURES)("blocks the push and names %s", (_, failure, named) => {
      // Req: an unreadable diff must block the push, not read as "no changes", and print the reason
      // only; covers each read.
      const { code, printed } = enforceCaptured(diffRun({ failedRead, failure }));

      expect(code).toBe(1);
      expect(printed(`Push blocked, cannot read the diff. git diff failed: ${named}`)).toBe(true);
    });
  });

  it.each([
    [
      "blocks a secret",
      `+${CREDENTIAL}\n`,
      1,
      ["Potential secrets detected in added lines:", "  big.txt:100001"],
    ],
    ["passes a clean change", "+const x = 1;\n", 0, []],
  ])("%s in a diff over 1 MiB", (_, lastLine, code, messages) => {
    // Req: a large valid push is still read and scanned to its last line by both diff reads, and
    // the output holds the location of a match only.
    const names = "docs/page.md\0".repeat(100_000);
    const hunk = `+++ b/big.txt\n@@ -0,0 +1,100001 @@\n`;
    const patch = `${hunk}${"+filler text\n".repeat(100_000)}${lastLine}`;
    const result = enforceCaptured(diffRun({ names, patch }));

    expect(result.printed(...messages)).toBe(true);
    expect(result.code).toBe(code);
  });
});

describe("classifyFiles", () => {
  it("separates the JS/TS/framework and Rust files that the policy scans read", () => {
    // Req: the suppression scan and the Rust steps read JS/TS and Rust files, not prose or styles.
    const files = ["src/a.ts", "src/lib.rs", "README.md", "styles.css", "app.vue", "b.mjs"];
    expect(classifyFiles(files)).toEqual({
      jsTs: ["src/a.ts", "app.vue", "b.mjs"],
      rust: ["src/lib.rs"],
    });
  });
});

describe("isForbiddenPath", () => {
  it("flags .env and .env.* files as forbidden, ignoring unrelated files", () => {
    // Req: secrets-bearing dotenv files must never be committed.
    expect(isForbiddenPath(".env")).toBe(true);
    expect(isForbiddenPath(".env.local")).toBe(true);
    expect(isForbiddenPath("config/.env.production")).toBe(true);
    expect(isForbiddenPath("README.md")).toBe(false);
    expect(isForbiddenPath("src/env.ts")).toBe(false);
  });
});

describe("checkForbiddenPaths", () => {
  it("returns only the forbidden files from the given list", () => {
    // Req: non-forbidden files are not included in the violation report.
    expect(checkForbiddenPaths([".env", "src/main.ts", ".env.local"])).toEqual([
      ".env",
      ".env.local",
    ]);
  });
});

describe("checkGitignoreSanity", () => {
  it("passes when .gitignore contains both .env and .env.* entries", () => {
    // Req: both exact and glob entries must be present to protect all dotenv variants.
    expect(checkGitignoreSanity(() => ".env\n.env.*\nnode_modules\n")).toBe(true);
  });

  it("fails when the .env entry is absent", () => {
    // Req: missing .env entry leaves the exact file unprotected.
    expect(checkGitignoreSanity(() => ".env.*\nnode_modules\n")).toBe(false);
  });

  it("fails when .gitignore cannot be read", () => {
    // Req: unreadable or absent .gitignore is treated as a sanity failure.
    expect(
      checkGitignoreSanity(() => {
        throw new Error("ENOENT");
      }),
    ).toBe(false);
  });
});

describe("hasSecretPattern", () => {
  it("detects credential assignments in added lines", () => {
    // Req: common secret assignment patterns in added code are flagged before push.
    expect(hasSecretPattern("+  password=supersecret")).toBe(true); // noscan
    expect(hasSecretPattern("+  api_key=xyz123abc")).toBe(true); // noscan
    expect(hasSecretPattern("+  TOKEN=Bearer abc123")).toBe(true); // noscan
    expect(hasSecretPattern("+  secret=my-secret-value")).toBe(true); // noscan
  });

  it("does not flag ordinary code or log lines", () => {
    // Req: benign added lines must not produce false-positive secret rejections.
    expect(hasSecretPattern("+  const x = 42;")).toBe(false);
    expect(hasSecretPattern("+  console.log('done');")).toBe(false);
    expect(hasSecretPattern("+  // password is validated elsewhere")).toBe(false);
  });

  it("does not flag token or secret variable assignments whose value is a function call or property access", () => {
    // Req: common benign patterns like token = getToken() or secret = response.secret must not block a push.
    expect(hasSecretPattern("+  const token = getToken()")).toBe(false);
    expect(hasSecretPattern("+  const secret = computeSecret(x)")).toBe(false);
    expect(hasSecretPattern("+  const token = response.token")).toBe(false);
  });

  // Built at run time, so that no source line of these samples matches the secret scan.
  const word = (...parts) => parts.join("");
  const keyHeader = (type) => `-----BEGIN ${type} PRIVATE ${"KEY"}-----`;

  // Req: quoted keys, prefixed or camelCase names, and typed key headers are flagged before push;
  // the other cases cover only bare assignment names.
  it.each([
    ["quoted password JSON key", `"${word("pass", "word")}": "${VALUE}"`],
    ["quoted API key JSON key", `"${word("api", "_key")}": "${VALUE}"`],
    ["prefixed password environment name", `${word("DB_PASS", "WORD")}=${VALUE}`],
    ["prefixed token environment name", `${word("GITHUB_TOK", "EN")}=${VALUE}`],
    ["suffixed secret environment name", `${word("AWS_SEC", "RET_ACCESS_KEY")}=${VALUE}`],
    ["camelCase token name", `${word("authTok", "en")} = "${VALUE}"`],
    ["OpenSSH private key header", keyHeader("OPENSSH")],
    ["EC private key header", keyHeader("EC")],
    ["encrypted private key header", keyHeader("ENCRYPTED")],
  ])("detects the %s", (_form, line) => {
    expect(hasSecretPattern(line)).toBe(true);
  });
});

describe("isSuppressed", () => {
  it("returns true when the line contains the noscan marker as a whole word", () => {
    // Req: lines carrying the noscan marker are excluded from secret-pattern scanning.
    expect(isSuppressed("+  password=supersecret // noscan")).toBe(true);
    expect(isSuppressed("+  api_key=xyz # noscan")).toBe(true);
    expect(isSuppressed("+  secret=val // NOSCAN")).toBe(true);
  });

  it("returns false for lines without the noscan marker", () => {
    // Req: ordinary lines without the marker remain subject to secret scanning.
    expect(isSuppressed("+  password=supersecret")).toBe(false); // noscan
    expect(isSuppressed("+  const x = 42;")).toBe(false);
  });

  it("does not treat partial word matches as suppression markers", () => {
    // Req: the marker must appear as a whole word to avoid accidental suppression on unrelated identifiers.
    expect(isSuppressed("+  const noscanResult = true;")).toBe(false);
  });
});

describe("checkSuppressionComments", () => {
  it("accepts a line-scoped eslint-disable-next-line with an explicit rule", () => {
    // Req: single-line suppressions naming a specific rule satisfy the narrow-suppression policy.
    const content = "// eslint-disable-next-line no-console\nconsole.log('x');\n";
    expect(checkSuppressionComments(["src/a.ts"], () => content)).toEqual([]);
  });

  it("accepts a line-scoped eslint-disable-line with an explicit rule", () => {
    // Req: inline suppressions naming a specific rule satisfy the narrow-suppression policy.
    const content = "console.log('x'); // eslint-disable-line no-console\n";
    expect(checkSuppressionComments(["src/a.ts"], () => content)).toEqual([]);
  });

  it("accepts an oxlint-disable-next-line with an explicit rule", () => {
    // Req: oxlint-disable-next-line with an explicit rule satisfies the narrow-suppression policy.
    const content = "// oxlint-disable-next-line no-console\nconsole.log('x');\n";
    expect(checkSuppressionComments(["src/a.ts"], () => content)).toEqual([]);
  });

  it("rejects a file-wide eslint-disable with no rule name", () => {
    // Req: blanket disable comments with no rule name are broader than policy permits.
    const content = "/* eslint-disable */\nconsole.log('x');\n";
    const violations = checkSuppressionComments(["src/a.ts"], () => content);
    expect(violations).toHaveLength(1);
    expect(violations[0]).toMatchObject({ file: "src/a.ts", line: 1 });
  });

  it("rejects a block-scoped eslint-disable even when a rule name is present", () => {
    // Req: block-scope disable is broader than line-scope and is prohibited even with an explicit rule.
    const content = "/* eslint-disable no-console */\nconsole.log('x');\n";
    const violations = checkSuppressionComments(["src/a.ts"], () => content);
    expect(violations).toHaveLength(1);
    expect(violations[0]).toMatchObject({ file: "src/a.ts", line: 1 });
  });

  it("rejects an eslint-disable-next-line with no rule name", () => {
    // Req: line-scoped suppressions without an explicit rule name are not sufficiently narrow.
    const content = "// eslint-disable-next-line\nconsole.log('x');\n";
    const violations = checkSuppressionComments(["src/a.ts"], () => content);
    expect(violations).toHaveLength(1);
    expect(violations[0]).toMatchObject({ file: "src/a.ts", line: 1 });
  });

  it("rejects a block-scoped oxlint-disable even when a rule name is present", () => {
    // Req: oxlint-disable block directives are subject to the same scope policy as eslint-disable.
    const content = "/* oxlint-disable no-console */\nconsole.log('x');\n";
    const violations = checkSuppressionComments(["src/a.ts"], () => content);
    expect(violations).toHaveLength(1);
    expect(violations[0]).toMatchObject({ file: "src/a.ts", line: 1 });
  });

  it("does not flag directive keywords that appear inside string literals", () => {
    // Req: string content is not a suppression comment; flagging it would cause false positives
    //      when test fixtures or documentation strings contain directive-shaped text.
    const content = 'const msg = "/* eslint-disable no-console */";\n';
    expect(checkSuppressionComments(["src/a.ts"], () => content)).toEqual([]);
  });

  it("does not flag directive keywords inside a multiline template literal", () => {
    // Req: template literal content spanning multiple lines is not a suppression comment;
    //      flagging it would cause false positives when multiline test fixtures contain
    //      directive-shaped text on intermediate lines.
    const content = "const s = `first line\neslint-disable-next-line no-console\nthird`;\n";
    expect(checkSuppressionComments(["src/a.ts"], () => content)).toEqual([]);
  });

  it("skips non-JS/TS files", () => {
    // Req: suppression scan applies only to JS/TS/framework files, not prose or config files.
    const content = "/* eslint-disable no-console */\n";
    expect(checkSuppressionComments(["README.md"], () => content)).toEqual([]);
  });

  it("does not flag directive keywords inside a regex literal", () => {
    // Req: regex literals are not suppression comments; flagging them causes false positives
    //      when the scanner's own pattern definitions contain directive-shaped text.
    const content = "const re = /(eslint-disable|oxlint-disable)/;\n";
    expect(checkSuppressionComments(["src/a.ts"], () => content)).toEqual([]);
  });

  it("does not flag directive keywords mentioned mid-sentence in a prose comment", () => {
    // Req: prose comments that reference directive names for documentation purposes are not
    //      suppression directives and must not be flagged.
    const content =
      "// Note: oxlint-disable-next-line with an explicit rule is the allowed form.\n";
    expect(checkSuppressionComments(["src/a.ts"], () => content)).toEqual([]);
  });
});

describe("checkRustSuppressions", () => {
  it("rejects an inner allow attribute applied at crate or module scope", () => {
    // Req: #![allow(...)] applies to the entire module or crate and violates the narrow-suppression policy.
    const content = "#![allow(dead_code)]\npub fn foo() {}\n";
    const violations = checkRustSuppressions(["src/lib.rs"], () => content);
    expect(violations).toHaveLength(1);
    expect(violations[0]).toMatchObject({ file: "src/lib.rs", line: 1 });
  });

  it("rejects #[allow(clippy::all)] as an overly broad category", () => {
    // Req: blanket Clippy category suppressions mask too many warnings to be acceptable.
    const content = "#[allow(clippy::all)]\npub fn foo() {}\n";
    const violations = checkRustSuppressions(["src/lib.rs"], () => content);
    expect(violations).toHaveLength(1);
    expect(violations[0]).toMatchObject({ file: "src/lib.rs", line: 1 });
  });

  it("rejects #[allow(clippy::restriction)] as an overly broad category", () => {
    // Req: the restriction lint group covers many rules and is too coarse for policy compliance.
    const content = "#[allow(clippy::restriction)]\npub fn foo() {}\n";
    const violations = checkRustSuppressions(["src/lib.rs"], () => content);
    expect(violations).toHaveLength(1);
    expect(violations[0]).toMatchObject({ file: "src/lib.rs", line: 1 });
  });

  it("does not reject a narrow item-level #[expect] with a reason", () => {
    // Req: #[expect(rule, reason = "...")] is the preferred suppression form and must not be flagged.
    const content = '#[expect(dead_code, reason = "used only in tests")]\npub fn foo() {}\n';
    expect(checkRustSuppressions(["src/lib.rs"], () => content)).toEqual([]);
  });

  it("skips non-Rust files", () => {
    // Req: Rust suppression scan applies only to .rs files.
    const content = "#![allow(dead_code)]\n";
    expect(checkRustSuppressions(["src/a.ts"], () => content)).toEqual([]);
  });
});

describe("runEnforce", () => {
  /**
   * Fakes git and the check tools. `failing` names one command line that exits 1. `unstartable`
   * names the start of one command line that cannot start.
   */
  function fakeRun({ hasBase = true, changed = "", failing, unstartable } = {}) {
    return vi.fn((command, args) => {
      const line = [command, ...args].join(" ");
      if (line === failing) return { status: 1 };
      if (unstartable && line.startsWith(unstartable)) {
        return { status: null, error: new Error("spawn ENOENT") };
      }
      if (args[0] === "rev-parse") return { status: hasBase ? 0 : 1 };
      return { status: 0, stdout: args.includes("--name-only") ? changed : "" };
    });
  }

  const soundGitignore = () => ".env\n.env.*\n";
  const REPO_WIDE_CHECKS = ["pnpm run format:oxfmt:check", "pnpm run lint"];

  it.each(REPO_WIDE_CHECKS)("blocks a push with no changed files when `%s` fails", (failing) => {
    // Req: the oxfmt and lint checks cover the whole checkout, including unchanged files.
    const run = fakeRun({ failing });

    expect(runEnforce({ run, log: vi.fn(), error: vi.fn(), readFile: soundGitignore })).toBe(1);
  });

  it.each(REPO_WIDE_CHECKS)("blocks a push with no diff base when `%s` fails", (failing) => {
    // Req: an unresolved base must not skip the repo-wide checks.
    const run = fakeRun({ hasBase: false, failing });

    expect(runEnforce({ run, log: vi.fn(), error: vi.fn(), readFile: soundGitignore })).toBe(1);
  });

  it.each([...REPO_WIDE_CHECKS, "pnpm run format:rust:check"])(
    "blocks a push when `%s` cannot start",
    (unstartable) => {
      // Req: a format or lint step without an exit status must not pass the push.
      const run = fakeRun({ changed: "src-tauri/src/lib.rs\0", unstartable });

      expect(runEnforce({ run, log: vi.fn(), error: vi.fn(), readFile: soundGitignore })).toBe(1);
    },
  );

  it.each([
    ["blocks a push that changes a Rust file", "src-tauri/src/lib.rs\0", 1],
    ["is not run when no Rust file changed", "src/a.ts\0", 0],
  ])("a failing Rust format check %s", (_, changed, code) => {
    // Req: the crate-wide Rust format check gates exactly the pushes that change a Rust file; no
    // other test fails that script.
    const failing = "pnpm run format:rust:check";
    const run = fakeRun({ changed, failing });

    expect(runEnforce({ run, log: vi.fn(), error: vi.fn(), readFile: soundGitignore })).toBe(code);
    const ran = run.mock.calls.some(([command, args]) => [command, ...args].join(" ") === failing);
    expect(ran).toBe(code === 1);
  });

  it("does not block a push that changes files with undocumented functions", () => {
    // Req: doc comments are a matter for review; no other test passes such files through every step.
    const sources = {
      "src/a.ts": "export function add(a: number, b: number) {\n  return a + b;\n}\n",
      "src-tauri/src/lib.rs": "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
    };
    const run = fakeRun({ changed: "src/a.ts\0src-tauri/src/lib.rs\0" });
    const error = vi.fn();
    const readFile = (file) => sources[file] ?? soundGitignore();

    const code = runEnforce({ run, log: vi.fn(), error, readFile });

    expect(error.mock.calls).toEqual([]);
    expect(code).toBe(0);
  });

  it("skips only the diff-scoped checks and passes when no base can be resolved", () => {
    // Req: without a base, the diff-scoped checks are skipped and a sound checkout passes.
    const run = fakeRun({ hasBase: false });
    const log = vi.fn();
    const readFile = vi.fn();

    expect(runEnforce({ run, log, error: vi.fn(), readFile })).toBe(0);
    expect(log).toHaveBeenCalledWith(expect.stringContaining("Skipping"));
    expect(readFile).not.toHaveBeenCalled();
    expect(run.mock.calls.some(([, args]) => args.includes("diff"))).toBe(false);
  });

  it("returns 1 immediately on forbidden-path detection without running further checks", () => {
    // Req: fail-fast stops at the first violation so no sensitive-data overhead accumulates.
    const run = vi
      .fn()
      .mockReturnValueOnce({ status: 0 }) // resolveBase: upstream found
      .mockReturnValueOnce({ status: 0, stdout: ".env\0" }); // getChangedFiles
    const error = vi.fn();
    const readFile = vi.fn();

    const exitCode = runEnforce({ run, log: vi.fn(), error, readFile });

    expect(exitCode).toBe(1);
    expect(run).toHaveBeenCalledTimes(2); // resolveBase + getChangedFiles only
    expect(readFile).not.toHaveBeenCalled(); // gitignore check was not reached
    expect(error).toHaveBeenCalledWith("Forbidden paths in the pushed changes: .env");
  });

  it("returns 0 when there are no changed files and the gitignore is sound", () => {
    // Req: a clean push with a valid gitignore should never be blocked.
    const run = vi
      .fn()
      .mockReturnValueOnce({ status: 0 }) // resolveBase
      .mockReturnValueOnce({ status: 0, stdout: "" }) // getChangedFiles: no files
      .mockReturnValueOnce({ status: 0, stdout: "" }) // getAddedLines: no added lines
      .mockReturnValue({ status: 0 }); // repo-wide checks
    const readFile = vi.fn(() => ".env\n.env.*\n");

    expect(runEnforce({ run, log: vi.fn(), error: vi.fn(), readFile })).toBe(0);
  });

  it("returns 1 on a rejected JS/TS suppression comment before format and lint tools run", () => {
    // Req: a broad suppression directive in a changed JS/TS file is caught in step 4 and blocks
    //      the push before the slower oxfmt and oxlint tools are invoked.
    const run = vi
      .fn()
      .mockReturnValueOnce({ status: 0 }) // resolveBase
      .mockReturnValueOnce({ status: 0, stdout: "src/a.ts\0" }) // getChangedFiles
      .mockReturnValueOnce({ status: 0, stdout: "" }); // getAddedLines: no secrets
    const readFile = vi
      .fn()
      .mockReturnValueOnce(".env\n.env.*\n") // checkGitignoreSanity
      .mockReturnValueOnce("/* eslint-disable no-console */\n"); // checkSuppressionComments: src/a.ts
    const error = vi.fn();

    const exitCode = runEnforce({ run, log: vi.fn(), error, readFile });

    expect(exitCode).toBe(1);
    expect(run).toHaveBeenCalledTimes(3); // no oxfmt or oxlint invocations
    expect(error).toHaveBeenCalledWith(expect.stringContaining("suppression"));
  });

  it("returns 1 on a crate-wide Rust allow attribute before cargo clippy runs", () => {
    // Req: an inner #![allow(...)] in a changed Rust file is caught in step 4, preventing
    //      the slower cargo clippy run from executing.
    const run = vi
      .fn()
      .mockReturnValueOnce({ status: 0 }) // resolveBase
      .mockReturnValueOnce({ status: 0, stdout: "src-tauri/src/lib.rs\0" }) // getChangedFiles
      .mockReturnValueOnce({ status: 0, stdout: "" }); // getAddedLines: no secrets
    const readFile = vi
      .fn()
      .mockReturnValueOnce(".env\n.env.*\n") // checkGitignoreSanity
      .mockReturnValueOnce("#![allow(dead_code)]\npub fn foo() {}\n"); // checkRustSuppressions: lib.rs
    const error = vi.fn();

    const exitCode = runEnforce({ run, log: vi.fn(), error, readFile });

    expect(exitCode).toBe(1);
    expect(run).toHaveBeenCalledTimes(3); // no format or clippy invocations
    expect(error).toHaveBeenCalledWith(expect.stringContaining("suppression"));
  });

  it.each([
    [
      "JS/TS",
      "src/a.ts",
      `const a = 1;\nconst b = "${CREDENTIAL}"; /* eslint-disable */\n\n/* oxlint-disable */ // ${CREDENTIAL}\n`,
    ],
    [
      "Rust",
      "src-tauri/src/lib.rs",
      `use std::fs;\n#![allow(dead_code)] // ${CREDENTIAL}\n\n#[allow(clippy::all)] // ${CREDENTIAL}\n`,
    ],
  ])("reports each %s suppression by file and line only", (_language, file, source) => {
    // Req: a blocked push names each violation without its line, which can hold a secret; no other test reads the whole step 4 output.
    const run = vi
      .fn()
      .mockReturnValueOnce({ status: 0 }) // resolveBase
      .mockReturnValueOnce({ status: 0, stdout: `${file}\0` }) // getChangedFiles
      .mockReturnValueOnce({ status: 0, stdout: "" }); // getAddedLines: no secrets
    const { code, printed } = enforceCaptured(run, { [file]: source });

    expect(
      printed(
        "Broad lint suppression comments are prohibited (use line-scoped forms with explicit rule names):",
        `  ${file}:2`,
        `  ${file}:4`,
      ),
    ).toBe(true);
    expect(code).toBe(1);
  });

  it("does not block a push when a secret-pattern line carries the noscan marker", () => {
    // Req: intentionally suppressed lines must not cause false-positive push rejections, and are not
    // printed.
    const run = vi
      .fn()
      .mockReturnValueOnce({ status: 0 }) // resolveBase
      .mockReturnValueOnce({ status: 0, stdout: "" }) // getChangedFiles: no files
      .mockReturnValueOnce({
        status: 0,
        stdout: `@@ -0,0 +1 @@\n+${CREDENTIAL} // noscan\n`,
      }) // getAddedLines
      .mockReturnValue({ status: 0 }); // repo-wide checks
    const { code, printed } = enforceCaptured(run);

    expect(printed()).toBe(true);
    expect(code).toBe(0);
  });
});
