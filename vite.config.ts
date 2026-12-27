import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { defineConfig } from "vite-plus";

/**
 * Formats each file through the standard input of `rustfmt`, which leaves the modules that the file
 * declares alone. Writes only a file whose bytes change. An error of `rustfmt`, or empty output for a
 * file with content, leaves the file as it was and throws. The current folder is the folder of the
 * file, so that a `rustfmt` configuration file applies.
 */
function formatRustFiles(files: readonly string[]) {
  for (const file of files) {
    const input = readFileSync(file);
    const args = ["--edition", "2024"];
    // `rustfmt` writes LF for CRLF input, so a file whose first line end is CRLF asks for CRLF.
    if (input[input.indexOf("\n") - 1] === 0x0d) args.push("--config", "newline_style=Windows");
    let output: Buffer;
    try {
      output = execFileSync("rustfmt", args, {
        cwd: path.dirname(file),
        input,
        maxBuffer: Infinity,
        stdio: "pipe",
      });
    } catch (cause) {
      const { stderr, message } = cause as Error & { stderr?: Buffer };
      throw new Error(`rustfmt failed on ${file}: ${stderr?.toString() || message}`);
    }
    if (output.length === 0 && input.toString().trim() !== "") {
      throw new Error(`rustfmt gave empty output for ${file}`);
    }
    if (!output.equals(input)) writeFileSync(file, output);
  }
}

export default defineConfig({
  staged: {
    "*": "oxfmt --no-error-on-unmatched-pattern",
    "**/*.rs": { title: "rustfmt", task: formatRustFiles },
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
