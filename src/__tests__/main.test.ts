import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  transformCallback: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

/**
 * Initializes the DOM container expected by the shell renderer.
 */
function setupDom(): void {
  document.body.innerHTML = '<div id="app"></div>';
}

describe("restore confirmation message", () => {
  beforeEach(async () => {
    vi.resetModules();
    vi.clearAllMocks();
    setupDom();

    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_config") {
        return Promise.resolve({
          save_path: null,
          auto_launch_game: false,
          auto_close: false,
          max_backups_per_game: 100,
        });
      }
      if (command === "is_auto_detection_supported") {
        return Promise.resolve(true);
      }
      return Promise.resolve(undefined);
    });
  });

  /**
   * Verifies the display label for backup rows.
   */
  it("uses a game label for backups", async () => {
    const { getBackupDisplayName } = await import("../ui/backups/render");

    const label = getBackupDisplayName({
      path: "C:\\Backups\\gamesave_1.sav",
      filename: "gamesave_1.sav",
      original_filename: "gamesave_1.sav",
      original_path: "C:\\Saves\\gamesave_1.sav",
      size: 1024,
      modified: "2025-01-01T12:00:00Z",
      game_number: 1,
      locked: false,
      hash: "mock-hash",
    });

    expect(label).toBe("Game 2");
  });

  /**
   * Verifies that auto-detection is hidden when unsupported.
   */
  it("hides auto-detection when unsupported", async () => {
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_config") {
        return Promise.resolve({
          save_path: null,
          auto_launch_game: false,
          auto_close: false,
          max_backups_per_game: 100,
        });
      }
      if (command === "is_auto_detection_supported") {
        return Promise.resolve(false);
      }
      return Promise.resolve(undefined);
    });

    const { renderAppShell } = await import("../ui/dom");
    const { createConfigFeature } = await import("../ui/config");

    const elements = renderAppShell();
    const configFeature = createConfigFeature(elements, {
      loadBackups: vi.fn().mockResolvedValue(undefined),
      setRefreshAvailability: vi.fn(),
    });

    await configFeature.applyAutoDetectionAvailability();

    expect(document.querySelector("#detect")).toBeNull();
    const emptyMessage = document.querySelector("#paths li.empty");
    expect(emptyMessage).not.toBeNull();
    expect(emptyMessage?.textContent).toBeTruthy();
  });
});

describe("failed actions", () => {
  beforeEach(() => {
    vi.resetModules();
    vi.clearAllMocks();
    setupDom();
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.stubGlobal("alert", vi.fn());
    vi.stubGlobal("prompt", vi.fn().mockReturnValue("note text"));
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  // Requirement: each failed action gives one alert and one log entry; no other test uses the real alert and log path.
  it.each([
    ["lock", "toggle_backup_lock_command", '[data-action="lock"]'],
    ["note", "set_backup_note_command", '[data-action="note"]'],
    ["delete", "delete_backup_command", '[data-action="delete"]'],
    ["batch delete", "batch_delete_backups_command", "#master-delete-confirm"],
    ["settings", "set_game_settings", "#auto-close-check"],
  ])("gives one alert and one log entry when %s fails", async (_name, failing, selector) => {
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === failing) return Promise.reject("disk full");
      if (command === "get_backups_command") {
        return Promise.resolve([
          {
            path: "C:\\Backups\\save_1.sav",
            filename: "save_1.sav",
            original_filename: "save_1.sav",
            original_path: "C:\\Saves\\save_1.sav",
            size: 1,
            modified: "2025-01-01T12:00:00Z",
            game_number: 0,
            locked: false,
            hash: "hash",
          },
        ]);
      }
      if (command === "get_config") {
        return Promise.resolve({
          save_path: null,
          auto_launch_game: false,
          auto_close: false,
          max_backups_per_game: 100,
        });
      }
      return Promise.resolve(null);
    });

    const { renderAppShell } = await import("../ui/dom");
    const { createBackupsFeature } = await import("../ui/backups");
    const { setupSettingsFeature } = await import("../ui/settings");

    const elements = renderAppShell();
    elements.masterDeleteDialog.showModal = vi.fn();
    elements.masterDeleteDialog.close = vi.fn();
    const backups = createBackupsFeature(elements);
    const settings = setupSettingsFeature(elements);
    elements.manualInput.value = "C:\\Saves";
    await backups.loadBackups();
    elements.masterDeleteButton.click();
    const log = document.querySelector("#activity-log") as HTMLElement;
    log.innerHTML = "";

    (document.querySelector(selector) as HTMLElement).click();
    await new Promise((resolve) => setTimeout(resolve));

    expect(alert).toHaveBeenCalledTimes(1);
    expect(log.childElementCount).toBe(1);
    expect(log.textContent).toContain("disk full");

    backups.destroy();
    settings.destroy();
  });
});

describe("batch delete", () => {
  beforeEach(() => {
    vi.resetModules();
    vi.clearAllMocks();
    setupDom();
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.stubGlobal("alert", vi.fn());
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  /** Builds one backup of a game. */
  const backup = (game: number, locked = false) => ({
    path: `C:\\Backups\\save_${game}_${locked}.sav`,
    filename: `save_${game}_${locked}.sav`,
    original_filename: `gamesave_${game}.sav`,
    original_path: `C:\\Saves\\gamesave_${game}.sav`,
    size: 1,
    modified: "2025-01-01T12:00:00Z",
    game_number: game,
    locked,
    hash: "hash",
  });

  /**
   * Creates the backups feature over list requests that the test settles, and
   * loads three games, the third with a locked backup.
   */
  async function setupBatch() {
    const { invoke } = await import("@tauri-apps/api/core");
    const lists: { resolve: (value: unknown) => void; reject: (error: string) => void }[] = [];
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_backups_command") {
        return new Promise((resolve, reject) => lists.push({ resolve, reject }));
      }
      return Promise.resolve(1);
    });

    const { renderAppShell } = await import("../ui/dom");
    const { createBackupsFeature } = await import("../ui/backups");
    const elements = renderAppShell();
    elements.masterDeleteDialog.showModal = vi.fn();
    elements.masterDeleteDialog.close = vi.fn();
    const feature = createBackupsFeature(elements);
    void feature.loadBackups();
    lists[0].resolve([backup(0), backup(1), backup(2, true)]);
    const flush = () => new Promise((resolve) => setTimeout(resolve));
    await flush();

    /** Opens the dialog and returns the games that it offers. */
    function offered(): string[] {
      elements.masterDeleteGameList.innerHTML = "";
      elements.masterDeleteButton.click();
      return Array.from(elements.masterDeleteGameList.children, (label) =>
        (label.textContent ?? "").trim(),
      );
    }

    /** Deletes with the given mode and locked choice for all offered games. */
    async function batchDelete(mode: string, lockedChoice: string): Promise<void> {
      offered();
      const check = (name: string, value: string) => {
        (
          document.querySelector(`input[name="${name}"][value="${value}"]`) as HTMLInputElement
        ).checked = true;
      };
      check("delete-mode", mode);
      check("delete-locked", lockedChoice);
      elements.masterDeleteConfirmBtn.click();
      await flush();
    }

    return { elements, feature, lists, offered, batchDelete, flush };
  }

  // Requirement: after a failed reload the dialog offers no game that the delete emptied; only batch cache test.
  it.each([
    ["all", "exclude", ["Game 3"]],
    ["all", "include", []],
    ["all-but-latest", "exclude", ["Game 1", "Game 2", "Game 3"]],
  ])(
    "offers the remaining games after mode %s, locked %s, and a failed reload",
    async (mode, lockedChoice, games) => {
      const { feature, lists, offered, batchDelete, flush } = await setupBatch();

      await batchDelete(mode, lockedChoice);
      lists[1].reject("disk full");
      await flush();

      expect(offered()).toEqual(games);
      feature.destroy();
    },
  );

  // Requirement: a list that was requested before a batch delete is not shown after it; no other test covers this.
  it("discards a list load that started before the batch delete", async () => {
    const { elements, feature, lists, batchDelete, flush } = await setupBatch();
    void feature.loadBackups();

    await batchDelete("all", "include");
    lists[2]?.resolve([]);
    await flush();
    lists[1].resolve([backup(0)]);
    await flush();

    expect(elements.backupsList.textContent).toContain("No backups found.");
    feature.destroy();
  });
});
