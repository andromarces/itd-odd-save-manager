import { invoke } from "@tauri-apps/api/core";
import { getInvokeErrorMessage, logActivity } from "./utils";

const INIT_WATCHER_DEFERRED_MESSAGE = "window not yet visible";

/**
 * Indicates whether init_watcher should be retried based on the error message.
 */
export function isInitWatcherDeferredError(message: string): boolean {
  return message.includes(INIT_WATCHER_DEFERRED_MESSAGE);
}

/**
 * Initializes the watcher after the UI is painted, retrying until visible.
 */
export function initWatcherAfterPaint(): void {
  /**
   * Attempts watcher initialization and retries if the UI is not visible yet.
   */
  const retryInitWatcher = (attempt: number): void => {
    void invoke("init_watcher")
      .then(() => {
        logActivity("Watcher initialized.");
      })
      .catch((error) => {
        const message = getInvokeErrorMessage(error);
        if (isInitWatcherDeferredError(message)) {
          const delayMs = Math.min(1000, 50 + attempt * 50);
          setTimeout(() => {
            retryInitWatcher(attempt + 1);
          }, delayMs);
          return;
        }

        logActivity(`Failed to initialize watcher: ${message}`);
      });
  };

  requestAnimationFrame(() => {
    requestAnimationFrame(() => {
      retryInitWatcher(0);
    });
  });
}
