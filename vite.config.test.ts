// @vitest-environment node
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { execFileSync } from "node:child_process";
import os from "node:os";
import path from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vite-plus/test";

import config from "./vite.config.ts";

// The real call, which one test replaces for one call.
vi.mock(import("node:child_process"), async (importOriginal) => {
  const actual = await importOriginal();
  return { ...actual, execFileSync: vi.fn(actual.execFileSync) as typeof actual.execFileSync };
});

type Task = { task: (files: string[]) => unknown };

const { task } = (config.staged as unknown as Record<string, Task>)["**/*.rs"];

const OLD = new Date("2000-01-01T00:00:00Z");
const TRAY = "fn  unstaged( ) {}\n";
const BROKEN = "fn  broken( {\n";

let dir: string;
let failure: unknown;

const file = (name: string) => path.join(dir, name);
const read = (name: string) => readFileSync(file(name), "utf8");

// One run of the task for all cases. The file that `rustfmt` rejects is last.
beforeAll(async () => {
  dir = mkdtempSync(path.join(os.tmpdir(), "rust staged-"));
  mkdirSync(file("with space"));
  writeFileSync(file("lib.rs"), "mod tray;\nfn  staged( ) {}\n");
  writeFileSync(file("tray.rs"), TRAY);
  writeFileSync(file("with space/rustfmt.toml"), "hard_tabs = true\n");
  writeFileSync(file("with space/crlf.rs"), "fn  a( ) {\r\nlet x = 1;\r\n}");
  writeFileSync(file("formatted.rs"), "fn formatted() {}\n");
  utimesSync(file("formatted.rs"), OLD, OLD);
  writeFileSync(file("broken.rs"), BROKEN);

  const names = ["lib.rs", "with space/crlf.rs", "formatted.rs", "broken.rs"];
  try {
    await task(names.map(file));
  } catch (cause) {
    failure = cause;
  }
}, 120_000);

afterAll(() => {
  rmSync(dir, { recursive: true, force: true });
});

describe("staged Rust task", () => {
  // Requirement: a staged Rust file with a wrong format is formatted; no other test runs the task.
  it("formats a staged file", () => {
    expect(read("lib.rs")).toBe("mod tray;\nfn staged() {}\n");
  });

  // Requirement: a declared module that is not staged stays as it was; the case above reads `lib.rs` only.
  it("leaves a declared module as it was", () => {
    expect(read("tray.rs")).toBe(TRAY);
  });

  // Requirement: CRLF, a path with a space, and the `rustfmt` configuration of the folder apply; the
  // cases above use LF and the default configuration. The last line end is added, as `rustfmt` does.
  it("keeps CRLF and uses the configuration of the folder of the file", () => {
    expect(read("with space/crlf.rs")).toBe("fn a() {\r\n\tlet x = 1;\r\n}\r\n");
  });

  // Requirement: a file that needs no change is not written; the other cases all change their file.
  it("does not write a formatted file", () => {
    expect(statSync(file("formatted.rs")).mtime).toEqual(OLD);
  });

  // Requirement: an error of `rustfmt` fails the task and keeps the file; only this case has an error.
  it("fails on a file that rustfmt rejects and leaves it as it was", () => {
    expect(String(failure)).toContain("broken.rs");
    expect(read("broken.rs")).toBe(BROKEN);
  });

  // Requirement: empty output for a file with content fails the task and keeps the file; no known
  // input makes `rustfmt` give it, so the cases above cannot reach this.
  it("fails on empty output for a file with content and leaves it as it was", () => {
    writeFileSync(file("emptied.rs"), "fn emptied() {}\n");
    vi.mocked(execFileSync).mockReturnValueOnce(Buffer.alloc(0));
    expect(() => task([file("emptied.rs")])).toThrow("emptied.rs");
    expect(read("emptied.rs")).toBe("fn emptied() {}\n");
  });
});
