import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { createBackupsFeature } from "./backups";
import { createConfigFeature } from "./config";
import { renderAppShell, type AppElements } from "./dom";
import type { AppConfig } from "./types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

/**
 * Renders the application shell used by the config feature.
 */
function createElements(): AppElements {
  document.body.innerHTML = '<div id="app"></div>';
  return renderAppShell();
}

describe("config refresh availability", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("enables refresh when config provides a valid save path", async () => {
    vi.mocked(invoke).mockResolvedValue({
      save_path: "C:\\Saves",
      auto_launch_game: false,
      auto_close: false,
      max_backups_per_game: 100,
    });

    const elements = createElements();
    const setRefreshAvailability = vi.fn();

    const feature = createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability,
    });

    await feature.loadConfig();

    expect(setRefreshAvailability).toHaveBeenLastCalledWith(true);
  });

  it("disables refresh when no save path is configured", async () => {
    vi.mocked(invoke).mockResolvedValue({
      save_path: null,
      auto_launch_game: false,
      auto_close: false,
      max_backups_per_game: 100,
    });

    const elements = createElements();
    const setRefreshAvailability = vi.fn();

    const feature = createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability,
    });

    await feature.loadConfig();

    expect(setRefreshAvailability).toHaveBeenLastCalledWith(false);
  });

  it("disables refresh when the input diverges from the valid path", async () => {
    vi.mocked(invoke).mockResolvedValue({
      save_path: "C:\\Saves",
      auto_launch_game: false,
      auto_close: false,
      max_backups_per_game: 100,
    });

    const elements = createElements();
    const setRefreshAvailability = vi.fn();

    const feature = createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability,
    });

    await feature.loadConfig();

    elements.manualInput.value = "C:\\Other";
    elements.manualInput.dispatchEvent(new Event("input", { bubbles: true }));

    expect(setRefreshAvailability).toHaveBeenLastCalledWith(false);
  });

  it("enables refresh after a successful save path validation", async () => {
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "set_save_path") {
        return Promise.resolve("C:\\Saves");
      }
      return Promise.resolve(undefined);
    });

    const elements = createElements();
    elements.manualInput.value = "C:\\Saves";
    const setRefreshAvailability = vi.fn();

    const feature = createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability,
    });

    await feature.savePath();

    expect(setRefreshAvailability).toHaveBeenLastCalledWith(true);
    expect(elements.manualInput.value).toBe("C:\\Saves");
  });

  it("calls loadBackups with force=true after a successful path save", async () => {
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "set_save_path") {
        return Promise.resolve("C:\\Saves");
      }
      return Promise.resolve(undefined);
    });

    const elements = createElements();
    elements.manualInput.value = "C:\\Saves";
    const loadBackups = vi.fn().mockResolvedValue(undefined);

    const feature = createConfigFeature(elements, {
      loadBackups,
      setRefreshAvailability: vi.fn(),
    });

    await feature.savePath();

    expect(loadBackups).toHaveBeenCalledWith(true);
  });

  it("preserves the attempted path in the input when set_save_path rejects", async () => {
    vi.mocked(invoke).mockRejectedValue(
      "The provided path must exist, or be a new file path within an existing directory.",
    );

    const elements = createElements();
    elements.manualInput.value = "C:\\Invalid\\Path";
    const setRefreshAvailability = vi.fn();

    const feature = createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability,
    });

    await feature.savePath();

    expect(elements.manualInput.value).toBe("C:\\Invalid\\Path");
  });

  it("shows the backend error message in the status area when set_save_path rejects", async () => {
    vi.mocked(invoke).mockRejectedValue(
      "The provided path must exist, or be a new file path within an existing directory.",
    );

    const elements = createElements();
    elements.manualInput.value = "C:\\Invalid\\Path";

    const feature = createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability: vi.fn(),
    });

    await feature.savePath();

    expect(elements.configStatus.textContent).toBe(
      "The provided path must exist, or be a new file path within an existing directory.",
    );
    expect(elements.configStatus.classList.contains("error")).toBe(true);
  });
});

describe("config auto-detection availability", () => {
  it("hides auto-detection when unsupported", async () => {
    const config: AppConfig = {
      save_path: null,
      auto_launch_game: false,
      auto_close: false,
      max_backups_per_game: 100,
    };
    const responses: Record<string, unknown> = {
      get_config: config,
      set_save_path: "C:\\Saves",
      detect_steam_save_paths: [],
      is_auto_detection_supported: false,
    };
    vi.mocked(invoke).mockImplementation((command: string) => Promise.resolve(responses[command]));
    const feature = createConfigFeature(createElements(), {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability: vi.fn(),
    });

    await feature.applyAutoDetectionAvailability();

    expect(document.querySelector("#detect")).toBeNull();
    const emptyMessage = document.querySelector("#paths li.empty");
    expect(emptyMessage).not.toBeNull();
    expect(emptyMessage?.textContent).toBeTruthy();
  });
});

describe("detected path buttons", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  /**
   * Runs one detection against a backend that answers with `detect`.
   */
  async function detectWith(detect: () => Promise<string[]>) {
    vi.mocked(invoke).mockImplementation(detect);

    const elements = createElements();
    createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability: vi.fn(),
    });

    elements.detectButton.click();
    // The button is enabled again when the detection ends.
    await vi.waitFor(() => expect(elements.detectButton.disabled).toBe(false));
    return elements;
  }

  // Justification: only a native button gives a detected path keyboard focus and activation.
  it("offers each detected path as a native button that selects it", async () => {
    const elements = await detectWith(() => Promise.resolve(["C:\\A", "C:\\B"]));
    const buttons = Array.from(elements.pathsList.querySelectorAll("button"));

    expect(buttons.map((button) => [button.type, button.textContent])).toEqual([
      ["button", "C:\\A"],
      ["button", "C:\\B"],
    ]);

    buttons[1].click();

    expect(elements.manualInput.value).toBe("C:\\B");
    expect(elements.configStatus.textContent).toBe(
      'Path selected from list. Click "Set Path" to save.',
    );
  });

  // Justification: a message must not be focusable or selectable as if it were a path.
  it("offers no button for the empty and error messages", async () => {
    const empty = await detectWith(() => Promise.resolve([]));
    expect(empty.pathsList.textContent).toBe("No save paths detected.");
    expect(empty.pathsList.querySelector("button")).toBeNull();

    const failed = await detectWith(() => Promise.reject(new Error("boom")));
    expect(failed.pathsList.textContent).toBe("Detection failed");
    expect(failed.pathsList.querySelector("button")).toBeNull();
  });
});

describe("config load failure", () => {
  const cause = "The settings file could not be read.";

  beforeEach(() => {
    vi.clearAllMocks();
    vi.stubGlobal("alert", vi.fn());
    vi.spyOn(console, "error").mockImplementation(() => {});
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  // Requirement: a failed config read at startup shows the backend cause as an alert and in the
  // status line, no default value as saved, and the result of a backup list load in place of the
  // initial empty table, until a later read succeeds. Not redundant: the
  // other config tests have a config read that succeeds.
  it("shows the cause and no saved values until a read succeeds", async () => {
    vi.mocked(invoke).mockRejectedValue(cause);
    const elements = createElements();
    const loadBackups = vi.fn().mockResolvedValue(undefined);
    const feature = createConfigFeature(elements, {
      loadBackups,
      setRefreshAvailability: vi.fn(),
    });
    const shown = () => [
      elements.autoLaunchCheck.indeterminate,
      elements.autoCloseCheck.indeterminate,
      elements.maxBackupsInput.value,
    ];

    await feature.loadConfig();

    expect(alert).toHaveBeenCalledExactlyOnceWith(`Failed to load config: ${cause}`);
    expect(elements.configStatus.textContent).toBe(cause);
    expect(elements.configStatus.classList.contains("error")).toBe(true);
    expect(shown()).toEqual([true, true, ""]);
    expect(loadBackups).toHaveBeenCalledOnce();

    vi.mocked(invoke).mockResolvedValue({
      save_path: null,
      auto_launch_game: true,
      auto_close: false,
      max_backups_per_game: 7,
    });
    await feature.loadConfig();

    expect(shown()).toEqual([false, false, "7"]);
    expect(elements.autoLaunchCheck.checked).toBe(true);
  });

  // Requirement: when the startup alert opens, the page behind it already shows the error status,
  // the unknown controls, and a loading or failed backup list. Not redundant: the other tests read
  // the page after the alert, and use a stand-in for the backup list.
  it("sets the page before the startup alert opens", async () => {
    vi.mocked(invoke).mockImplementation((command: string) =>
      // The backup list load does not end, so the alert cannot see its result.
      command === "get_config" ? Promise.reject(cause) : new Promise(() => {}),
    );
    const elements = createElements();
    const backups = createBackupsFeature(elements);
    const feature = createConfigFeature(elements, {
      loadBackups: backups.loadBackups,
      setRefreshAvailability: backups.setRefreshAvailability,
    });
    let shownAtAlert: unknown;
    vi.mocked(alert).mockImplementation(() => {
      shownAtAlert = {
        status: elements.configStatus.textContent,
        error: elements.configStatus.classList.contains("error"),
        indeterminate: [
          elements.autoLaunchCheck.indeterminate,
          elements.autoCloseCheck.indeterminate,
        ],
        limit: elements.maxBackupsInput.value,
        list: elements.backupsList.textContent?.trim(),
      };
    });

    await feature.loadConfig();

    expect(shownAtAlert).toEqual({
      status: cause,
      error: true,
      indeterminate: [true, true],
      limit: "",
      list: "Loading backups...",
    });
    backups.destroy();
  });

  // Requirement: with unknown settings, a detected path fills the field and the settings error
  // stays in the status line. Not redundant: the other path hint test has readable settings.
  it("keeps the cause in the status line when a detected path fills the field", async () => {
    vi.mocked(invoke).mockImplementation((command: string) =>
      command === "get_config"
        ? Promise.reject(cause)
        : Promise.resolve(["C:\\Saves", "C:\\Other"]),
    );
    const elements = createElements();
    const setRefreshAvailability = vi.fn();
    const feature = createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability,
    });
    const shown = () => [
      elements.manualInput.value,
      elements.configStatus.textContent,
      elements.configStatus.classList.contains("error"),
    ];
    await feature.loadConfig();
    setRefreshAvailability.mockClear();

    elements.detectButton.click();
    await vi.waitFor(() => expect(elements.detectButton.disabled).toBe(false));

    expect(shown()).toEqual(["C:\\Saves", cause, true]);
    expect(setRefreshAvailability).toHaveBeenCalledOnce();

    elements.pathsList.querySelectorAll("button")[1].click();

    expect(shown()).toEqual(["C:\\Other", cause, true]);
    expect(setRefreshAvailability).toHaveBeenCalledTimes(2);
  });

  // Requirement: with unknown settings, Set Path with an empty or blank field shows the backend
  // cause and not the local path hint. Not redundant: the test above does not press Set Path.
  it("shows the cause for an empty or blank path", async () => {
    vi.mocked(invoke).mockRejectedValue(cause);
    const elements = createElements();
    const feature = createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability: vi.fn(),
    });
    await feature.loadConfig();

    for (const typed of ["", "   "]) {
      elements.configStatus.textContent = "";
      elements.manualInput.value = typed;

      await feature.savePath();

      expect(elements.configStatus.textContent).toBe(cause);
    }
  });
});
