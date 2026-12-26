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
  ])("rejects an unreadable version in %s", (key, name, content) => {
    // Req: a missing version fails closed, and a dependency version never stands in for it.
    const problems = findVersionProblems({ ...createRelease(), [key]: content }).join("\n");

    expect(problems).toContain(`${name} (unreadable)`);
  });
});
