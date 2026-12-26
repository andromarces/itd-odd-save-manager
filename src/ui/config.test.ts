import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { createConfigFeature } from "./config";
import { renderAppShell, type AppElements } from "./dom";
import type { AppConfig } from "./types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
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
