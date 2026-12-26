// @vitest-environment node
import { describe, expect, it } from "vite-plus/test";

import { findDrift } from "./check-tauri-alignment.mjs";

/** Builds the two lockfiles; every value defaults to the aligned state. */
function createProject({ crate = "2.13.1", api = "2.13.0" } = {}) {
  return {
    cargoLock: `[[package]]
name = "tauri"
version = "${crate}"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "tauri-build"
version = "2.8.1"
`,
    lockfile: `importers:

  .:
    dependencies:
      '@tauri-apps/api':
        specifier: ^2.13.0
        version: ${api}
`,
  };
}

describe("findDrift", () => {
  it("accepts versions that differ only in the patch release, with CRLF line endings", () => {
    // Req: tauri build needs only major.minor to match, also in a Windows checkout.
    const project = createProject();

    expect(
      findDrift({
        cargoLock: project.cargoLock.replaceAll("\n", "\r\n"),
        lockfile: project.lockfile.replaceAll("\n", "\r\n"),
      }),
    ).toEqual([]);
  });

  it.each([
    ["minor", "2.12.2", "2.13.0"],
    ["major", "3.13.0", "2.13.0"],
  ])("rejects a different %s release", (_part, crate, api) => {
    // Req: the CI gate names both locked versions of a mismatch that fails tauri build.
    const problems = findDrift(createProject({ crate, api })).join("\n");

    expect(problems).toContain(crate);
    expect(problems).toContain(api);
  });

  it.each(["cargoLock", "lockfile"])("rejects a %s without the version", (file) => {
    // Req: an unreadable lockfile layout fails closed instead of passing.
    const project = { ...createProject(), [file]: "" };

    expect(findDrift(project)).not.toEqual([]);
  });
});
