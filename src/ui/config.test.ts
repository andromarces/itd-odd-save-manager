import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

/**
 * Builds the DOM elements required by the config feature.
 */
function createElements(): {
  manualInput: HTMLInputElement;
  saveButton: HTMLButtonElement;
  configStatus: HTMLParagraphElement;
  detectButton: HTMLButtonElement;
  pathsList: HTMLUListElement;
  autoLaunchCheck: HTMLInputElement;
  autoCloseCheck: HTMLInputElement;
  maxBackupsInput: HTMLInputElement;
} {
  document.body.innerHTML = "";

  const manualInput = document.createElement("input");
  const saveButton = document.createElement("button");
  saveButton.textContent = "Set Path";
  const configStatus = document.createElement("p");
  const detectButton = document.createElement("button");
  const pathsList = document.createElement("ul");
  const autoLaunchCheck = document.createElement("input");
  const autoCloseCheck = document.createElement("input");
  const maxBackupsInput = document.createElement("input");

  return {
    manualInput,
    saveButton,
    configStatus,
    detectButton,
    pathsList,
    autoLaunchCheck,
    autoCloseCheck,
    maxBackupsInput,
  };
}

describe("config refresh availability", () => {
  beforeEach(async () => {
    vi.resetModules();
    vi.clearAllMocks();
    document.body.innerHTML = "";
  });

  it("enables refresh when config provides a valid save path", async () => {
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockResolvedValue({
      save_path: "C:\\Saves",
      auto_launch_game: false,
      auto_close: false,
      max_backups_per_game: 100,
    });

    const { createConfigFeature } = await import("./config");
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
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockResolvedValue({
      save_path: null,
      auto_launch_game: false,
      auto_close: false,
      max_backups_per_game: 100,
    });

    const { createConfigFeature } = await import("./config");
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
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockResolvedValue({
      save_path: "C:\\Saves",
      auto_launch_game: false,
      auto_close: false,
      max_backups_per_game: 100,
    });

    const { createConfigFeature } = await import("./config");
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
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "set_save_path") {
        return Promise.resolve("C:\\Saves");
      }
      return Promise.resolve(undefined);
    });

    const { createConfigFeature } = await import("./config");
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
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "set_save_path") {
        return Promise.resolve("C:\\Saves");
      }
      return Promise.resolve(undefined);
    });

    const { createConfigFeature } = await import("./config");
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
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockRejectedValue(
      "The provided path must exist, or be a new file path within an existing directory.",
    );

    const { createConfigFeature } = await import("./config");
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
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockRejectedValue(
      "The provided path must exist, or be a new file path within an existing directory.",
    );

    const { createConfigFeature } = await import("./config");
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

describe("detected path buttons", () => {
  beforeEach(() => {
    vi.resetModules();
    vi.clearAllMocks();
  });

  /**
   * Runs one detection against a backend that answers with `detect`.
   */
  async function detectWith(detect: () => Promise<string[]>) {
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(detect);

    const { createConfigFeature } = await import("./config");
    const elements = createElements();
    const feature = createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability: vi.fn(),
    });

    await feature.detectSteamSavePaths();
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
