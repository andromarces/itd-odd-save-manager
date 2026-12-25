import { defineConfig } from "vite-plus";

export default defineConfig({
  staged: {
    "*": "oxfmt --no-error-on-unmatched-pattern",
    "**/*.rs": "rustfmt --edition 2021",
  },
  server: {
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
  test: {
    environment: "jsdom",
    coverage: {
      provider: "v8",
      reporter: ["text", "lcov"],
      reportsDirectory: "coverage",
    },
  },
});
