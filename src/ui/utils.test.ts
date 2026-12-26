import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import { formatDate, getInvokeErrorMessage, safeInvoke, withBusyButton } from "./utils";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.reject("boom")),
}));

describe("safeInvoke error alert", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  /**
   * Starts a failed call with both error options. Frames run only when the test runs them.
   */
  async function failWithHandler(onError: () => void = () => {}) {
    vi.useFakeTimers();
    vi.spyOn(console, "error").mockImplementation(() => {});
    const alertStub = vi.fn();
    vi.stubGlobal("alert", alertStub);
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => frames.push(frame));
    const run = safeInvoke("get_config", undefined, {
      actionName: "load config",
      alertOnError: true,
      onError,
    });
    // Attached at once, so that a rejection is never unhandled.
    const thrown = run.then(
      () => undefined,
      (error: unknown) => error,
    );
    await vi.advanceTimersByTimeAsync(0);
    return { alertStub, frames, run, thrown };
  }

  // Requirement: the alert blocks the page, so it waits two frames, which give the change of
  // `onError` a chance to be painted. Not redundant: no other test holds the frames back.
  it("opens after two frames when an error handler changed the page", async () => {
    const { alertStub, frames, run } = await failWithHandler();

    frames.shift()?.(0);
    await vi.advanceTimersByTimeAsync(0);
    expect(alertStub).not.toHaveBeenCalled();

    frames.shift()?.(0);
    await vi.advanceTimersByTimeAsync(0);
    expect(alertStub).toHaveBeenCalledExactlyOnceWith("Failed to load config: boom");
    await run;
  });

  // Requirement: the alert also opens when no frame comes, as in a hidden or minimized window.
  // Not redundant: the test above runs the frames.
  it("opens when no frame comes", async () => {
    const { alertStub, run } = await failWithHandler();

    await vi.advanceTimersByTimeAsync(500);

    expect(alertStub).toHaveBeenCalledOnce();
    await run;
  });

  // Requirement: an exception of `onError` keeps the alert, and still reaches the caller.
  // Not redundant: the handlers of the other tests return.
  it("opens once when the error handler throws", async () => {
    const failure = new Error("handler");
    const { alertStub, thrown } = await failWithHandler(() => {
      throw failure;
    });

    await vi.advanceTimersByTimeAsync(500);

    expect(alertStub).toHaveBeenCalledExactlyOnceWith("Failed to load config: boom");
    expect(await thrown).toBe(failure);
  });
});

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
  // Requirement: the output is dd/MMM/yyyy hh:mm:ss AM/PM, with ASCII spaces, and shows the fields
  // of the text in every zone. No one zone matches both offsets.
  // Not redundant: the backup row tests do not compare exact strings at these edges or offsets.
  it.each([
    ["midnight", "2025-01-15T00:00:00", "15/Jan/2025 12:00:00 AM"],
    ["noon", "2025-12-31T12:00:00", "31/Dec/2025 12:00:00 PM"],
    ["a one-digit day", "2025-09-05T13:04:09", "05/Sep/2025 01:04:09 PM"],
  ])("formats %s with the fields of the text", (_name, fields, expected) => {
    for (const zone of ["+14:00", "-12:00", "Z", ""]) {
      expect(formatDate(fields + zone)).toBe(expected);
    }
  });

  // Requirement: a value that is not a date is shown as it is, a bad offset included.
  // Not redundant: the other cases use valid dates.
  it.each(["not a date", "2025-01-15T00:00:00+99:00"])("returns %s unchanged", (input) => {
    expect(formatDate(input)).toBe(input);
  });
});

describe("withBusyButton focus", () => {
  afterEach(() => {
    document.body.innerHTML = "";
    vi.restoreAllMocks();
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
   * Moves the focus to the page body without a focus on another element, as Chromium does when
   * the focused button is disabled.
   */
  function dropFocus(button: HTMLButtonElement): void {
    const next = button.nextSibling;
    button.remove();
    document.body.insertBefore(button, next);
  }

  /**
   * Starts a busy action that ends when the returned function is called.
   */
  function startAction(button: HTMLButtonElement) {
    let finish!: () => void;
    const run = withBusyButton(
      button,
      "Saving...",
      () => new Promise<void>((resolve) => (finish = resolve)),
    );
    dropFocus(button);
    return () => {
      finish();
      return run;
    };
  }

  // Requirement: a button keeps the focus after its action, also after a failed action, and no
  // focus listener stays behind. Not redundant: no other test covers the restore or its cleanup.
  it.each(["resolves", "rejects"])("gives the focus back when the action %s", async (result) => {
    const { button } = renderButtons();
    const added = vi.spyOn(document, "addEventListener");
    const removed = vi.spyOn(document, "removeEventListener");

    const run = withBusyButton(button, "Saving...", () => {
      dropFocus(button);
      expect(document.activeElement).toBe(document.body);
      return result === "resolves" ? Promise.resolve() : Promise.reject(new Error("boom"));
    });
    await run.catch(() => {});

    expect(document.activeElement).toBe(button);
    expect(removed.mock.calls).toEqual(added.mock.calls);
  });

  // Requirement: the focus is not restored when another element received it during the action.
  // Not redundant: the restore test has no element that takes the focus.
  it.each([
    ["keeps it", false],
    ["loses it to the body", true],
  ])("does not restore the focus when another element %s", async (_name, leaves) => {
    const { button, other } = renderButtons();
    const expected = leaves ? document.body : other;

    await withBusyButton(button, "Saving...", async () => {
      dropFocus(button);
      other.focus();
      if (leaves) other.blur();
    });

    expect(document.activeElement).toBe(expected);
  });

  // Requirement: of two overlapping busy buttons, only the one focused last gets the focus back.
  // Not redundant: only this test has a second action that disables the element that took the focus.
  it("gives the focus to the later of two overlapping busy buttons", async () => {
    const { button, other } = renderButtons();
    const finishFirst = startAction(button);
    other.focus();
    const finishSecond = startAction(other);

    await finishFirst();
    expect(document.activeElement).toBe(document.body);
    await finishSecond();

    expect(document.activeElement).toBe(other);
  });

  // Requirement: a button without the focus before the action does not get it.
  // Not redundant: the other focus tests start with a focused button.
  it("does not focus a button that had no focus before the action", async () => {
    const { button } = renderButtons();
    button.blur();

    await withBusyButton(button, "Saving...", () => Promise.resolve());

    expect(document.activeElement).toBe(document.body);
  });
});
