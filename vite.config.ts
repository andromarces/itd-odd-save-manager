import { defineConfig } from "vite-plus";

export default defineConfig({
  staged: {
    "*": "oxfmt --no-error-on-unmatched-pattern",
    "**/*.rs": "rustfmt --edition 2021",
  },
  server: {
    // tauri.conf.json expects port 5173.
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
  test: {
    environment: "jsdom",
    coverage: {
      provider: "v8",
      include: ["src/**/*.ts"],
      reporter: ["text", "lcov"],
      reportsDirectory: "coverage",
    },
  },
});
