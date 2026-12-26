// @vitest-environment node
import { describe, expect, it } from "vite-plus/test";

import { findVersionProblems } from "./check-release-version.mjs";

const FILES = ["package.json", "src-tauri/Cargo.toml", "src-tauri/tauri.conf.json"];

/** Builds the check input; every file defaults to version 1.0.0 on a branch ref. */
function createRelease({ pkg = "1.0.0", crate = "1.0.0", tauri = "1.0.0", ...ref } = {}) {
  return {
    packageJson: JSON.stringify({ name: "app", version: pkg }, null, 2),
    cargoToml: `[package]
name = "app"
version = "${crate}"

[dependencies.serde]
version = "9.9.9"
`,
    tauriConfig: JSON.stringify({ version: tauri }, null, 2),
    refType: "branch",
    refName: "main",
    ...ref,
  };
}

describe("findVersionProblems", () => {
  it("accepts equal versions on a branch ref, with CRLF line endings", () => {
    // Req: a manual run on a branch passes, also with a Windows checkout of the files.
    const release = createRelease({ refName: "v9.9.9" });
    for (const key of ["packageJson", "cargoToml", "tauriConfig"]) {
      release[key] = release[key].replaceAll("\n", "\r\n");
    }

    expect(findVersionProblems(release)).toEqual([]);
  });

  it("accepts the tag v<version>", () => {
    // Req: the release tag of the app version passes.
    expect(findVersionProblems(createRelease({ refType: "tag", refName: "v1.0.0" }))).toEqual([]);
  });

  it.each([
    ["a literal string value", "[package]", "version = '1.0.0'"],
    ["an indented key", "[package]", '  version = "1.0.0"'],
    ["no spaces around =", "[package]", 'version="1.0.0"'],
    ["tabs around =", "[package]", 'version\t=\t"1.0.0"'],
    ["a basic quoted key", "[package]", '"version" = "1.0.0"'],
    ["a literal quoted key", "[package]", "'version' = '1.0.0'"],
    ["spaces inside the brackets", "[ package ]", 'version = "1.0.0"'],
    ["an indented header", "  [package]", 'version = "1.0.0"'],
    ["a basic quoted header", '["package"]', 'version = "1.0.0"'],
    ["a literal quoted header", "['package']", 'version = "1.0.0"'],
    ["trailing comments", "[package] # app", 'version = "1.0.0" # release'],
  ])("reads a [package] version with %s", (_form, header, line) => {
    // Req: every single-line TOML spelling of the app version passes its tag, with LF or CRLF.
    const lf = `${header}\nname = "app"\n${line}\n`;

    for (const cargoToml of [lf, lf.replaceAll("\n", "\r\n")]) {
      const release = createRelease({ refType: "tag", refName: "v1.0.0" });

      expect(findVersionProblems({ ...release, cargoToml })).toEqual([]);
    }
  });

  it.each(["v1.0.1-rc.1", "v1.0.0-rc.1", "1.0.0"])("rejects the tag %s", (refName) => {
    // Req: a tag that is not exactly v<version> fails and names the tag and the expected tag.
    const problems = findVersionProblems(createRelease({ refType: "tag", refName })).join("\n");

    expect(problems).toContain(`tag ${refName} `);
    expect(problems).toContain("v1.0.0.");
  });

  it.each(["pkg", "crate", "tauri"])("rejects a different %s version", (file) => {
    // Req: unequal versions fail every run, and the message names each file with its version.
    const release = createRelease({ [file]: "1.0.1" });
    const versions = ["pkg", "crate", "tauri"].map((key) => (key === file ? "1.0.1" : "1.0.0"));
    const problems = findVersionProblems(release).join("\n");

    for (const [index, name] of FILES.entries()) {
      expect(problems).toContain(`${name} ${versions[index]}`);
    }
  });

  it.each([
    ["packageJson", "package.json", "{"],
    [
      "cargoToml",
      "src-tauri/Cargo.toml",
      '[package]\nname = "app"\n\n[dependencies.a]\nversion = "1.0.0"\n',
    ],
    ["tauriConfig", "src-tauri/tauri.conf.json", "{}"],
    [
      "cargoToml",
      "src-tauri/Cargo.toml",
      '[package]\nname = "app"\n\n  [dependencies.a]\nversion = "1.0.0"\n',
    ],
    ["cargoToml", "src-tauri/Cargo.toml", '[package.metadata]\nversion = "1.0.0"\n'],
    ["cargoToml", "src-tauri/Cargo.toml", "[package]\nversion = \"1.0.0'\n"],
  ])("rejects an unreadable version in %s", (key, name, content) => {
    // Req: a missing or malformed version fails closed, and another table never stands in for it.
    const problems = findVersionProblems({ ...createRelease(), [key]: content }).join("\n");

    expect(problems).toContain(`${name} (unreadable)`);
  });
});
