import { afterEach, describe, expect, it } from "vite-plus/test";

import { formatDate, getInvokeErrorMessage, withBusyButton } from "./utils";

describe("getInvokeErrorMessage", () => {
  it("returns the message for Error instances", () => {
    const message = getInvokeErrorMessage(new Error("boom"));
    expect(message).toBe("boom");
  });

  it("stringifies plain objects", () => {
    const message = getInvokeErrorMessage({ code: "E_INIT" });
    expect(message).toBe('{"code":"E_INIT"}');
  });

  it("returns strings as-is", () => {
    const message = getInvokeErrorMessage("simple error");
    expect(message).toBe("simple error");
  });
});

describe("formatDate", () => {
  // Requirement: the output is dd/MMM/yyyy hh:mm:ss AM/PM in local time, with ASCII spaces.
  // Not redundant: the backup row tests do not compare exact strings at these edges.
  it.each([
    ["midnight", new Date(2025, 0, 15, 0, 0, 0), "15/Jan/2025 12:00:00 AM"],
    ["noon", new Date(2025, 11, 31, 12, 0, 0), "31/Dec/2025 12:00:00 PM"],
    ["a one-digit day", new Date(2025, 8, 5, 13, 4, 9), "05/Sep/2025 01:04:09 PM"],
  ])("formats %s", (_name, date, expected) => {
    expect(formatDate(date.toISOString())).toBe(expected);
  });

  // Requirement: a value that is not a date is shown as it is.
  // Not redundant: the other cases use valid dates.
  it("returns an invalid input unchanged", () => {
    expect(formatDate("not a date")).toBe("not a date");
  });
});

describe("withBusyButton focus", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  /**
   * Renders a focused button and another button.
   */
  function renderButtons() {
    document.body.innerHTML = "<button>Save</button><button>Other</button>";
    const [button, other] = Array.from(document.querySelectorAll("button"));
    button.focus();
    return { button, other };
  }

  /**
   * Moves the focus to the page body, as Chromium does when the focused button is disabled.
   */
  function dropFocus(other: HTMLButtonElement): void {
    other.focus();
    other.blur();
  }

  // Requirement: a button keeps the focus after its action, also after a failed action.
  // Not redundant: no other test covers the focus of a busy button.
  it.each(["resolves", "rejects"])("gives the focus back when the action %s", async (result) => {
    const { button, other } = renderButtons();

    const run = withBusyButton(button, "Saving...", () => {
      dropFocus(other);
      expect(document.activeElement).toBe(document.body);
      return result === "resolves" ? Promise.resolve() : Promise.reject(new Error("boom"));
    });
    await run.catch(() => {});

    expect(document.activeElement).toBe(button);
  });

  // Requirement: the focus is never taken from another element.
  // Not redundant: the restore test has no element that takes the focus.
  it("leaves the focus on an element that took it during the action", async () => {
    const { button, other } = renderButtons();

    await withBusyButton(button, "Saving...", async () => other.focus());

    expect(document.activeElement).toBe(other);
  });

  // Requirement: a button without the focus before the action does not get it.
  // Not redundant: the other focus tests start with a focused button.
  it("does not focus a button that had no focus before the action", async () => {
    const { button, other } = renderButtons();
    dropFocus(other);

    await withBusyButton(button, "Saving...", () => Promise.resolve());

    expect(document.activeElement).toBe(document.body);
  });
});
