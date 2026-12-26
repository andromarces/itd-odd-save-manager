import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { createConfigFeature } from "./config";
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
    // A successful save, as the backend answers it.
    vi.mocked(invoke).mockResolvedValue(null);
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

describe("setupSettingsFeature saving", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.stubGlobal("alert", vi.fn());
    vi.spyOn(console, "error").mockImplementation(() => {});
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  type Settings = {
    auto_launch_game: boolean;
    auto_close: boolean;
    max_backups_per_game: number;
  };

  const initial: Settings = {
    auto_launch_game: false,
    auto_close: false,
    max_backups_per_game: 100,
  };

  /**
   * Creates the feature over a backend that stores settings. Each save stays
   * pending until the test settles it.
   */
  async function setupFeature() {
    const elements = createElements();
    // A field in the hidden settings panel cannot take focus.
    elements.tabPanels.forEach((panel) => (panel.hidden = false));
    elements.maxBackupsInput.value = String(initial.max_backups_per_game);

    let stored: Settings = { ...initial };
    const saves: ((outcome: "stored" | "rejected" | "stored-then-failed") => void)[] = [];
    let readGate = Promise.resolve();
    vi.mocked(invoke).mockImplementation((command: string, args?: unknown) => {
      if (command === "get_config") {
        return readGate.then(() => ({ save_path: null, ...stored }));
      }
      return new Promise((resolve, reject) => {
        saves.push((outcome) => {
          const sent = args as Settings;
          if (outcome === "stored") stored = { ...sent };
          // A watcher restart failure keeps the new flags and returns to the old limit.
          if (outcome === "stored-then-failed") {
            stored = { ...sent, max_backups_per_game: stored.max_backups_per_game };
          }
          if (outcome === "stored") resolve(null);
          else reject("write failed");
        });
      });
    });
    setupSettingsFeature(elements);

    /** Changes one control as a user does. */
    function change(input: HTMLInputElement, value: string | boolean): void {
      if (typeof value === "boolean") input.checked = value;
      else input.value = value;
      input.dispatchEvent(new Event("change"));
    }

    /** Types in the limit field as a user does: focus, then an input event. */
    function typeLimit(value: string): void {
      elements.maxBackupsInput.focus();
      elements.maxBackupsInput.value = value;
      elements.maxBackupsInput.dispatchEvent(new Event("input"));
    }

    /** Settles the oldest pending save and flushes its continuations. */
    async function settle(outcome: "stored" | "rejected" | "stored-then-failed") {
      await vi.waitFor(() => expect(saves.length).toBeGreaterThan(0));
      saves.shift()?.(outcome);
      await new Promise((resolve) => setTimeout(resolve));
    }

    /** Reads the three controls in the backend shape. */
    function shown(): Settings {
      return {
        auto_launch_game: elements.autoLaunchCheck.checked,
        auto_close: elements.autoCloseCheck.checked,
        max_backups_per_game: Number(elements.maxBackupsInput.value),
      };
    }

    /** Holds settings reads until the returned function is called. */
    function holdRead(): () => void {
      let release!: () => void;
      readGate = new Promise((resolve) => (release = resolve));
      return release;
    }

    return { elements, change, typeLimit, settle, shown, holdRead, stored: () => stored };
  }

  // Requirement: exponent notation saves its full value; the other limit tests use plain digits.
  it("saves 1000 for 1e3", async () => {
    const { elements, change, settle, stored } = await setupFeature();

    change(elements.maxBackupsInput, "1e3");
    await settle("stored");

    expect(stored().max_backups_per_game).toBe(1000);
    expect(elements.maxBackupsInput.value).toBe("1000");
  });

  // Requirement: a refused save while the settings cannot be read leaves no value that looks
  // saved, the limit fallback included. Not redundant: the other failure tests can read the settings.
  it("shows no value as saved after a refused save with unreadable settings", async () => {
    const elements = createElements();
    vi.mocked(invoke).mockRejectedValue("cause");
    await createConfigFeature(elements, {
      loadBackups: vi.fn(),
      setRefreshAvailability: vi.fn(),
    }).loadConfig();
    setupSettingsFeature(elements);
    vi.mocked(alert).mockClear();

    elements.autoCloseCheck.click();
    expect(elements.maxBackupsInput.value).toBe("");
    await new Promise((resolve) => setTimeout(resolve));

    expect(alert).toHaveBeenCalledExactlyOnceWith("Failed to save game settings: cause");
    expect([
      elements.autoLaunchCheck.indeterminate,
      elements.autoCloseCheck.indeterminate,
      elements.maxBackupsInput.value,
    ]).toEqual([true, true, ""]);
  });

  // Requirement: an edit of unknown controls saves nothing and shows the stored settings. Not
  // redundant: the other unknown-state test can never read them.
  it("saves nothing from unknown controls and shows the stored settings", async () => {
    const elements = createElements();
    let reads = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "set_game_settings") return Promise.reject("write failed");
      if (++reads === 1) return Promise.reject("read failed");
      return Promise.resolve({
        save_path: null,
        auto_launch_game: true,
        auto_close: false,
        max_backups_per_game: 500,
      });
    });
    setupSettingsFeature(elements);
    const flush = () => new Promise((resolve) => setTimeout(resolve));
    elements.autoCloseCheck.click();
    await flush();
    vi.mocked(invoke).mockClear();

    elements.autoCloseCheck.click();
    await flush();

    expect(vi.mocked(invoke).mock.calls.map((call) => call[0])).toEqual(["get_config"]);
    expect([
      elements.autoLaunchCheck.indeterminate,
      elements.autoLaunchCheck.checked,
      elements.autoCloseCheck.checked,
      elements.maxBackupsInput.value,
    ]).toEqual([false, true, false, "500"]);
  });

  // Requirement: a failed save puts the saved values back in all three controls.
  it.each(["autoLaunchCheck", "autoCloseCheck", "maxBackupsInput"] as const)(
    "restores the controls after a failed %s save",
    async (key) => {
      const { elements, change, settle, shown } = await setupFeature();

      change(elements[key], key === "maxBackupsInput" ? "5" : true);
      await settle("rejected");

      expect(shown()).toEqual(initial);
    },
  );

  // Requirement: an older failure does not overwrite a newer edit that is saved; only overlap test of this order.
  it("keeps a newer saved edit when an older pending save fails", async () => {
    const { elements, change, settle, shown, stored } = await setupFeature();

    change(elements.autoLaunchCheck, true);
    change(elements.maxBackupsInput, "7");
    await settle("rejected");
    expect(elements.maxBackupsInput.value).toBe("7");
    await settle("stored");

    expect(shown()).toEqual(stored());
    expect(stored().max_backups_per_game).toBe(7);
  });

  // Requirement: after a newer failure the controls show the older stored edit, not the loaded values.
  it("restores the latest stored values when a newer pending save fails", async () => {
    const { elements, change, settle, shown } = await setupFeature();

    change(elements.autoLaunchCheck, true);
    change(elements.maxBackupsInput, "7");
    await settle("stored");
    await settle("rejected");

    expect(shown()).toEqual({ ...initial, auto_launch_game: true });
  });

  // Requirement: controls agree with the backend when it keeps a part of a failed save.
  it("shows the kept flags and the old limit after a watcher restart failure", async () => {
    const { elements, change, settle, shown } = await setupFeature();

    elements.autoCloseCheck.checked = true;
    change(elements.maxBackupsInput, "5");
    await settle("stored-then-failed");

    expect(shown()).toEqual({ ...initial, auto_close: true });
  });

  // Requirement: a restore keeps a limit that is being typed; the other failure tests have no draft.
  it.each(["save", "settings read"])(
    "keeps a limit that is typed while the failed %s runs",
    async (during) => {
      const { elements, change, typeLimit, settle, holdRead } = await setupFeature();
      const releaseRead = during === "settings read" ? holdRead() : () => {};

      change(elements.autoCloseCheck, true);
      if (during === "save") typeLimit("25");
      await settle("rejected");
      if (during === "settings read") typeLimit("25");
      releaseRead();
      await new Promise((resolve) => setTimeout(resolve));

      expect(elements.maxBackupsInput.value).toBe("25");
      expect(elements.autoCloseCheck.checked).toBe(false);
    },
  );

  // Requirement: a draft that reads like the failed value is still a draft; the other drafts differ from it.
  it("keeps a draft that passes through the text of the failed save", async () => {
    const { elements, change, typeLimit, settle, holdRead, stored } = await setupFeature();
    const releaseRead = holdRead();

    typeLimit("10");
    change(elements.maxBackupsInput, "10");
    await settle("rejected");
    typeLimit("1");
    typeLimit("10"); // On the way to 101.
    releaseRead();
    await new Promise((resolve) => setTimeout(resolve));
    expect(elements.maxBackupsInput.value).toBe("10");

    typeLimit("101");
    change(elements.maxBackupsInput, "101");
    await settle("stored");
    expect(stored().max_backups_per_game).toBe(101);
    expect(elements.maxBackupsInput.value).toBe("101");
  });

  // Requirement: a draft that ends with no change event leaves no unsaved limit; no other test ends a draft so.
  it.each(["before", "after"])(
    "shows the backend limit when a draft is undone and left %s the settings read",
    async (when) => {
      const { elements, change, typeLimit, settle, holdRead } = await setupFeature();
      const releaseRead = holdRead();

      typeLimit("10");
      change(elements.maxBackupsInput, "10");
      await settle("rejected");
      typeLimit("101");
      typeLimit("10"); // Back to the committed text, so a browser fires no change event.
      if (when === "before") elements.maxBackupsInput.blur();
      releaseRead();
      await new Promise((resolve) => setTimeout(resolve));
      const requests = vi.mocked(invoke).mock.calls.length;

      if (when === "after") {
        // A window that loses focus fires blur and keeps the field focused.
        elements.maxBackupsInput.dispatchEvent(new Event("blur"));
        expect(elements.maxBackupsInput.value).toBe("10");
        elements.maxBackupsInput.blur();
      }

      expect(elements.maxBackupsInput.value).toBe("100");
      expect(vi.mocked(invoke).mock.calls.length).toBe(requests);
    },
  );
});
