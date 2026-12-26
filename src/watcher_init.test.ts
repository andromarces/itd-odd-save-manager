import { describe, expect, it } from "vite-plus/test";

import { isInitWatcherDeferredError } from "./watcher_init";

describe("isInitWatcherDeferredError", () => {
  it("returns true when the deferred message is present", () => {
    // Literal copy of the `init_watcher` error in src-tauri/src/commands.rs.
    const message = "Watcher initialization deferred: window not yet visible";
    expect(isInitWatcherDeferredError(message)).toBe(true);
  });

  it("returns false for unrelated errors", () => {
    expect(isInitWatcherDeferredError("permission denied")).toBe(false);
  });
});
