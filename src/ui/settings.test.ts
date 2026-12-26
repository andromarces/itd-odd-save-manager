import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { renderAppShell, type AppElements } from "./dom";
import { setupSettingsFeature } from "./settings";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

/**
 * Renders the application shell used by the settings feature.
 */
function createElements(): AppElements {
  document.body.innerHTML = '<div id="app"></div>';
  return renderAppShell();
}

describe("setupSettingsFeature max-backups normalization", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("passes a positive integer through unchanged", async () => {
    const elements = createElements();
    elements.maxBackupsInput.value = "50";

    setupSettingsFeature(elements);
    elements.maxBackupsInput.dispatchEvent(new Event("change"));

    await vi.waitFor(() => expect(invoke).toHaveBeenCalled());
    const args = vi.mocked(invoke).mock.calls[0][1] as Record<string, unknown>;
    expect(args["max_backups_per_game"]).toBe(50);
  });

  it("falls back to 100 when the input is empty", async () => {
    const elements = createElements();
    // Without the template default, 100 can only come from the fallback
    elements.maxBackupsInput.defaultValue = "";
    elements.maxBackupsInput.value = "";

    setupSettingsFeature(elements);
    elements.maxBackupsInput.dispatchEvent(new Event("change"));

    await vi.waitFor(() => expect(invoke).toHaveBeenCalled());
    const args = vi.mocked(invoke).mock.calls[0][1] as Record<string, unknown>;
    expect(args["max_backups_per_game"]).toBe(100);
  });

  it("clamps a negative value to 0 and writes it back into the input", async () => {
    const elements = createElements();
    elements.maxBackupsInput.value = "-5";

    setupSettingsFeature(elements);
    elements.maxBackupsInput.dispatchEvent(new Event("change"));

    await vi.waitFor(() => expect(invoke).toHaveBeenCalled());
    const args = vi.mocked(invoke).mock.calls[0][1] as Record<string, unknown>;
    expect(args["max_backups_per_game"]).toBe(0);
    expect(elements.maxBackupsInput.value).toBe("0");
  });

  it("truncates a decimal to its integer part", async () => {
    const elements = createElements();
    elements.maxBackupsInput.value = "3.7";

    setupSettingsFeature(elements);
    elements.maxBackupsInput.dispatchEvent(new Event("change"));

    await vi.waitFor(() => expect(invoke).toHaveBeenCalled());
    const args = vi.mocked(invoke).mock.calls[0][1] as Record<string, unknown>;
    expect(args["max_backups_per_game"]).toBe(3);
  });
});
