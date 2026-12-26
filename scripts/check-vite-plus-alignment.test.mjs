// @vitest-environment node
import { describe, expect, it } from "vite-plus/test";

import { findDrift } from "./check-vite-plus-alignment.mjs";

/** Builds the three project files; every value defaults to the aligned state. */
function createProject({
  alias = "8.4.4001",
  core = "8.4.4001",
  vitest = "5.1.0",
  coverage = "5.1.0",
  oxlint = "1.91.0",
  oxfmt = "0.76.0",
} = {}) {
  return {
    workspaceYaml: `catalog:
  vite: npm:@voidzero-dev/vite-plus-core@${alias}
  vitest: ${vitest}
  vite-plus: 2.0.0
  "@vitest/coverage-v8": ${coverage}
overrides:
  vitest@*: "catalog:"
`,
    packageJson: JSON.stringify({ devDependencies: { oxlint, oxfmt } }),
    lockfile: `importers:

  .:
    devDependencies:
      '@vitest/coverage-v8':
        specifier: 'catalog:'
        version: ${coverage}(vitest@${vitest})
      oxfmt:
        specifier: ${oxfmt}
        version: ${oxfmt}(vite-plus@2.0.0)
      oxlint:
        specifier: ${oxlint}
        version: ${oxlint}
      vite:
        specifier: 'catalog:'
        version: '@voidzero-dev/vite-plus-core@${alias}(yaml@2.9.1)'
      vite-plus:
        specifier: 'catalog:'
        version: 2.0.0(yaml@2.9.1)

packages:

  vite-plus@2.0.0:
    resolution: {integrity: sha512-x}

snapshots:

  vite-plus@2.0.0(yaml@2.9.1):
    dependencies:
      '@vitest/browser': 5.1.0(vitest@${vitest})
      oxfmt: 0.76.0(vite-plus@2.0.0)
      oxlint: 1.91.0
      vite: '@voidzero-dev/vite-plus-core@${core}(yaml@2.9.1)'
      vitest: ${vitest}(yaml@2.9.1)

  yaml@2.9.1: {}
`,
  };
}

describe("findDrift", () => {
  it("accepts the aligned state", () => {
    // Req: an aligned tree passes the CI gate.
    expect(findDrift(createProject())).toEqual([]);
  });

  it("rejects a vite alias that differs from the core version vite-plus requires", () => {
    // Req: the alias that Dependabot skips fails with the core version vite-plus requires.
    expect(findDrift(createProject({ alias: "1.9.0", core: "8.4.4001" })).join("\n")).toContain(
      "npm:@voidzero-dev/vite-plus-core@8.4.4001",
    );
  });

  it.each([
    ["vitest", "5.0.5", "5.1.0"],
    ["coverage", "5.0.5", "5.1.0"],
    ["oxlint", "1.88.0", "1.91.0"],
    ["oxfmt", "^0.76.0", "0.76.0"],
  ])("rejects a drifted %s version", (name, drifted, required) => {
    // Req: each coupled version must equal the one that vite-plus requires.
    const problems = findDrift(createProject({ [name]: drifted })).join("\n");

    expect(problems).toContain(name === "coverage" ? "@vitest/coverage-v8" : name);
    expect(problems).toContain(required);
  });

  it("rejects a lockfile without a vite-plus dependency list", () => {
    // Req: an unreadable lockfile layout fails closed instead of passing.
    const project = { ...createProject(), lockfile: "importers:\n" };

    expect(findDrift(project)).not.toEqual([]);
  });
});
