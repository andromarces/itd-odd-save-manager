import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { createBackupsFeature } from ".";
import { renderAppShell } from "../dom";
import { setupSettingsFeature } from "../settings";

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

describe("failed actions", () => {
  beforeEach(() => {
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
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === failing) return Promise.reject("disk full");
      if (command === "get_backups_command") {
        return Promise.resolve({
          save_path: "C:\\Saves",
          backups: [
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
          ],
        });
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

describe("unknown backup list", () => {
  beforeEach(() => {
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

  const list = {
    save_path: "C:\\Saves",
    backups: [
      {
        path: "C:\\Backups\\save_1.sav",
        filename: "save_1.sav",
        original_filename: "gamesave_0.sav",
        original_path: "C:\\Saves\\gamesave_0.sav",
        size: 1,
        modified: "2025-01-01T12:00:00Z",
        game_number: 0,
        locked: false,
        hash: "hash",
      },
    ],
  };

  // Requirement: a failed delete reloads the list with one alert, because the backend can delete the backup and still fail. Not redundant: the failed actions table does not check the reload.
  it("reloads the list after a failed delete", async () => {
    let deleted = false;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_backups_command") {
        return Promise.resolve(deleted ? { ...list, backups: [] } : list);
      }
      deleted = true;
      return Promise.reject("The backup was deleted, but the backup index was not updated.");
    });
    const elements = renderAppShell();
    const backups = createBackupsFeature(elements);
    await backups.loadBackups();

    elements.backupsList.querySelector<HTMLElement>('[data-action="delete"]')!.click();

    await vi.waitFor(() => expect(elements.backupsList.textContent).toContain("No backups found."));
    expect(alert).toHaveBeenCalledOnce();

    backups.destroy();
  });

  // Requirement: a failed load with no cached backup turns Batch Delete off, so it does not report that none exist. Not redundant: no other test reads the button after a failed load.
  it("turns Batch Delete off until a list load succeeds", async () => {
    vi.mocked(invoke).mockRejectedValue("The backup index could not be read.");
    const elements = renderAppShell();
    const backups = createBackupsFeature(elements);

    await backups.loadBackups();
    expect(elements.masterDeleteButton.disabled).toBe(true);

    vi.mocked(invoke).mockResolvedValue(list);
    await backups.loadBackups();
    expect(elements.masterDeleteButton.disabled).toBe(false);

    backups.destroy();
  });

  // Requirement: after a path change, no backup of the previous folder can be acted on, and Batch Delete stays off until a load succeeds. Not redundant: the other failed load tests stay in one folder, which keeps the cache.
  it("drops the listed backups on a path change until a load succeeds", async () => {
    const folderB = {
      save_path: "C:\\Other",
      backups: [{ ...list.backups[0], path: "C:\\Other\\save_2.sav", game_number: 1 }],
    };
    vi.mocked(invoke).mockResolvedValue(list);
    const elements = renderAppShell();
    elements.masterDeleteDialog.showModal = vi.fn();
    const backups = createBackupsFeature(elements);
    await backups.loadBackups();
    // The panel of Set Path is hidden until its tab is selected.
    elements.saveButton.closest("[hidden]")!.removeAttribute("hidden");
    elements.saveButton.focus();

    vi.mocked(invoke).mockRejectedValue("The backup index could not be read.");
    const change = backups.loadBackups(true);
    // The table still shows the previous folder while the load runs.
    elements.backupsList.querySelector<HTMLElement>('[data-action="delete"]')!.click();
    expect(confirm).not.toHaveBeenCalled();
    expect(elements.masterDeleteButton.disabled).toBe(true);
    expect(document.activeElement).toBe(elements.saveButton);

    await change;
    elements.masterDeleteButton.click();
    expect(elements.masterDeleteDialog.showModal).not.toHaveBeenCalled();

    await backups.loadBackups();
    expect(elements.masterDeleteButton.disabled).toBe(true);

    vi.mocked(invoke).mockResolvedValue(folderB);
    await backups.loadBackups();
    elements.masterDeleteButton.click();
    expect(elements.masterDeleteGameList.textContent?.trim()).toBe("Game 2");

    backups.destroy();
  });
});

describe("batch delete", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    setupDom();
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  const backup = (name: string) => ({
    path: `C:\\Backups\\${name}`,
    filename: name,
    original_filename: "gamesave_0.sav",
    original_path: "C:\\Saves\\gamesave_0.sav",
    size: 1,
    modified: "2025-01-01T12:00:00Z",
    game_number: 0,
    locked: false,
    hash: "hash",
  });

  // Requirement: with no other load pending, a partly failed batch delete gives one alert and one log entry, reloads the list, and keeps the dialog open. Not redundant: covers the silent reload of a changed list.
  it("reloads the list after a partly failed batch delete", async () => {
    const message = "Deleted 1 backup. 1 backup could not be deleted.";
    let listed = [backup("gone"), backup("held")];
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_backups_command") {
        return Promise.resolve({ save_path: "C:\\Saves", backups: listed });
      }
      listed = [backup("held")];
      return Promise.reject(message);
    });
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.stubGlobal("alert", vi.fn());

    const elements = renderAppShell();
    elements.masterDeleteDialog.showModal = vi.fn();
    elements.masterDeleteDialog.close = vi.fn();
    const feature = createBackupsFeature(elements);
    await feature.loadBackups();
    elements.masterDeleteButton.click();
    const log = document.querySelector("#activity-log") as HTMLElement;
    log.innerHTML = "";

    elements.masterDeleteConfirmBtn.click();
    await new Promise((resolve) => setTimeout(resolve));

    expect(alert).toHaveBeenCalledExactlyOnceWith(`Failed to batch delete: ${message}`);
    expect(log.childElementCount).toBe(1);
    expect(log.textContent).toContain(message);
    expect(log.textContent).not.toContain("Batch delete completed");
    const rows = elements.backupsList.querySelectorAll<HTMLElement>('[data-action="delete"]');
    expect(Array.from(rows, (button) => button.dataset.backupId)).toEqual([backup("held").path]);
    expect(elements.masterDeleteDialog.close).not.toHaveBeenCalled();
    feature.destroy();
  });

  // Requirement: a failed batch delete keeps the Loaded entry of an ordinary load that it supersedes. Not redundant: covers the preserved log entry after a failed delete.
  it.each([
    ["a load in flight", ["delete", "update", "fail"]],
    ["a queued follow-up", ["delete", "fail", "update", "delete", "fail"]],
  ])("logs the reload once when it supersedes %s", async (_name, steps) => {
    const message = "Deleted 1 backup. 1 backup could not be deleted.";
    const lists: ((value: unknown) => void)[] = [];
    let fail = (_reason: string): void => {};
    vi.mocked(invoke).mockImplementation((command: string) => {
      return new Promise((resolve, reject) => {
        if (command === "get_backups_command") lists.push(resolve);
        else fail = reject;
      });
    });
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.stubGlobal("alert", vi.fn());
    const flush = () => new Promise((resolve) => setTimeout(resolve));
    const list = (...names: string[]) => ({ save_path: "C:\\Saves", backups: names.map(backup) });

    const elements = renderAppShell();
    elements.masterDeleteDialog.showModal = vi.fn();
    elements.masterDeleteDialog.close = vi.fn();
    const feature = createBackupsFeature(elements);
    const update = vi.mocked(listen).mock.calls[0][1] as () => void;
    void feature.loadBackups();
    lists[0](list("gone", "held"));
    await flush();
    elements.masterDeleteButton.click();
    const log = document.querySelector("#activity-log") as HTMLElement;
    log.innerHTML = "";

    const run: Record<string, () => void> = {
      delete: () => elements.masterDeleteConfirmBtn.click(),
      update,
      fail: () => fail(message),
    };
    for (const step of steps) {
      run[step]();
      await flush();
    }
    lists.at(-1)!(list("held"));
    await flush();
    lists.at(-2)!(list("gone", "held"));
    await flush();

    const rows = elements.backupsList.querySelectorAll<HTMLElement>('[data-action="delete"]');
    expect(Array.from(rows, (button) => button.dataset.backupId)).toEqual([backup("held").path]);
    const failures = steps.filter((step) => step === "fail");
    expect(Array.from(log.children, (entry) => entry.lastChild?.textContent)).toEqual([
      ...failures.map(() => `Failed to batch delete: ${message}`),
      "Loaded 1 backups.",
    ]);
    feature.destroy();
  });

  // Requirement: a list that was requested before a batch delete is not shown after it; no other test covers this.
  it("discards a list load that started before the batch delete", async () => {
    const lists: ((value: unknown) => void)[] = [];
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_backups_command") {
        return new Promise((resolve) => lists.push(resolve));
      }
      return Promise.resolve(1);
    });
    const oldList = {
      save_path: "C:\\Saves",
      backups: [
        {
          path: "C:\\Backups\\save_0.sav",
          filename: "save_0.sav",
          original_filename: "gamesave_0.sav",
          original_path: "C:\\Saves\\gamesave_0.sav",
          size: 1,
          modified: "2025-01-01T12:00:00Z",
          game_number: 0,
          locked: false,
          hash: "hash",
        },
      ],
    };
    const flush = () => new Promise((resolve) => setTimeout(resolve));

    const elements = renderAppShell();
    elements.masterDeleteDialog.showModal = vi.fn();
    elements.masterDeleteDialog.close = vi.fn();
    const feature = createBackupsFeature(elements);
    void feature.loadBackups();
    lists[0](oldList);
    await flush();
    void feature.loadBackups();

    elements.masterDeleteButton.click();
    elements.masterDeleteConfirmBtn.click();
    await flush();
    lists[2]?.({ ...oldList, backups: [] });
    await flush();
    lists[1](oldList);
    await flush();

    expect(elements.backupsList.textContent).toContain("No backups found.");
    feature.destroy();
  });
});

describe("backup update events", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    setupDom();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  // Requirement: a rejected listen call gives a log entry and leaves the feature usable.
  // Not redundant: every other test resolves listen. An unhandled rejection fails the run.
  it("logs a rejected listen call and still loads backups", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.mocked(listen).mockRejectedValueOnce("events denied");
    vi.mocked(invoke).mockResolvedValue({ save_path: "C:\\Saves", backups: [] });
    const flush = () => new Promise((resolve) => setTimeout(resolve));

    const elements = renderAppShell();
    const feature = createBackupsFeature(elements);
    await flush();
    await feature.loadBackups();
    feature.destroy();
    await flush();

    const log = document.querySelector("#activity-log") as HTMLElement;
    expect(log.textContent).toContain("Failed to watch for backup updates: events denied");
    expect(log.textContent).toContain("Loaded 0 backups.");
  });
});
