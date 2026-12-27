import { invoke } from "@tauri-apps/api/core";
import type { StatusType } from "./types";

export interface SafeInvokeOptions {
  actionName: string;
  successLog?: string;
  successAlert?: string;
  alertOnError?: boolean;
  onError?: (error: unknown) => void | Promise<void>;
}

/**
 * Helper to safely query DOM elements. Throws if not found.
 */
export function getElement<T extends HTMLElement>(selector: string): T {
  const element = document.querySelector<T>(selector);
  if (!element) {
    throw new Error(`Element not found: ${selector}`);
  }
  return element;
}

/**
 * Normalizes an invoke error into a readable string.
 */
export function getInvokeErrorMessage(error: unknown): string {
  if (error instanceof Error) {
    return error.message;
  }
  if (typeof error === "object" && error !== null) {
    try {
      return JSON.stringify(error);
    } catch {
      return String(error);
    }
  }
  return String(error);
}

/**
 * Appends a message to the activity log with a timestamp. The log scrolls to the new entry,
 * unless its panel is hidden.
 */
export function logActivity(message: string): void {
  const container = document.querySelector<HTMLDivElement>("#activity-log");
  if (!container) return;

  const entry = document.createElement("div");
  entry.className = "log-entry";

  const time = document.createElement("span");
  time.className = "time";
  time.textContent = new Date().toLocaleTimeString();

  entry.appendChild(time);
  entry.appendChild(document.createTextNode(message));

  container.appendChild(entry);

  // Cap the log size
  const MAX_LOG_ENTRIES = 100;
  while (container.childElementCount > MAX_LOG_ENTRIES) {
    container.firstElementChild?.remove();
  }

  if (!container.closest<HTMLElement>("[data-tab-panel]")?.hidden) {
    container.scrollTop = container.scrollHeight;
  }
}

/**
 * Resolves after two animation frames, which give the page a chance to paint, or after a 500 ms
 * timer, because a hidden or minimized window can get no frame.
 */
function waitForPaint(): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, 500);
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
  });
}

/**
 * Helper to safely invoke Tauri commands with standardized logging and error handling.
 * `onError` runs before the error alert and is awaited when it returns a promise. With both
 * options, the alert first waits for `waitForPaint`. The alert opens also when `onError` throws.
 */
export async function safeInvoke<T>(
  command: string,
  args: Record<string, unknown> | undefined,
  options: SafeInvokeOptions,
): Promise<T | undefined> {
  try {
    const data = await invoke<T>(command, args);

    if (options.successLog) {
      logActivity(options.successLog);
    }

    if (options.successAlert) {
      alert(options.successAlert);
    }

    return data;
  } catch (error) {
    const msg = `Failed to ${options.actionName}`;
    const errorStr = getInvokeErrorMessage(error);

    console.error(`${msg}:`, error);
    logActivity(`${msg}: ${errorStr}`);

    try {
      await options.onError?.(error);
    } finally {
      // Also after a throw of `onError`.
      if (options.alertOnError) {
        // The alert blocks the page, so the change of `onError` gets a chance to be painted.
        if (options.onError) await waitForPaint();
        alert(`${msg}: ${errorStr}`);
      }
    }

    return undefined;
  }
}

/**
 * Keeps the keyboard focus across a time in which a control is disabled. Call it before the control
 * is disabled, and call the returned function after the control has its final state. That function
 * gives the focus back to an enabled control that had it, unless another element received the focus
 * in between, even one that lost it again. It also removes the focus listener.
 */
export function holdFocus(
  btn: HTMLButtonElement | HTMLInputElement | HTMLSelectElement,
): () => void {
  const hadFocus = document.activeElement === btn;
  let focusMoved = false;
  const trackFocus = (event: FocusEvent): void => {
    if (event.target !== btn) focusMoved = true;
  };
  if (hadFocus) document.addEventListener("focusin", trackFocus, true);
  return () => {
    document.removeEventListener("focusin", trackFocus, true);
    // A browser moves the focus from a disabled control to the body.
    const active = document.activeElement;
    const free = !active || active === document.body || active === btn;
    if (hadFocus && !focusMoved && !btn.disabled && free) {
      btn.focus({ preventScroll: true });
    }
  };
}

/**
 * Helper to manage button state during async operations.
 * Captures the current text, disables the button, sets busy text, runs the action,
 * and finally restores the original state. Returns the result of the action.
 * The focus follows the rule of `holdFocus`.
 */
export async function withBusyButton<T>(
  btn: HTMLButtonElement,
  busyText: string,
  action: () => Promise<T>,
): Promise<T> {
  const originalText = btn.textContent;
  const wasDisabled = btn.disabled;
  const restoreFocus = holdFocus(btn);
  btn.disabled = true;
  btn.textContent = busyText;
  try {
    return await action();
  } finally {
    btn.disabled = wasDisabled;
    btn.textContent = originalText;
    restoreFocus();
  }
}

/**
 * Standardizes status text updates across the UI.
 * Applies the 'status-text' class and optionally 'success' or 'error'.
 */
export function updateStatus(
  element: HTMLElement,
  message: string,
  type: StatusType = "info",
): void {
  element.textContent = message;
  element.classList.add("status-text");
  element.classList.toggle("success", type === "success");
  element.classList.toggle("error", type === "error");
}

/**
 * Formats an ISO date string as dd/MMM/yyyy hh:mm:ss AM/PM. The output shows the date and time
 * fields of the text, with no conversion by its offset or to the zone of the webview. Returns the
 * input for an invalid date.
 */
export function formatDate(isoString: string): string {
  // The fields, read and formatted as UTC, so that no zone changes them.
  const date = new Date(isoString.replace(/(Z|[+-]\d{2}:\d{2})?$/i, "Z"));
  // The first check rejects a bad offset, which the replacement above removes.
  if (Number.isNaN(new Date(isoString).getTime()) || Number.isNaN(date.getTime())) {
    return isoString;
  }

  // Parts, because the en-US order and spacing differ from the output format.
  const formatter = new Intl.DateTimeFormat("en-US", {
    timeZone: "UTC",
    day: "2-digit",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: true,
  });
  const parts: Partial<Record<Intl.DateTimeFormatPartTypes, string>> = {};
  for (const { type, value } of formatter.formatToParts(date)) parts[type] = value;

  return `${parts.day}/${parts.month}/${parts.year} ${parts.hour}:${parts.minute}:${parts.second} ${parts.dayPeriod}`;
}
