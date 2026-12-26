import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { BackupInfo } from "./types";

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("../ui_utils", () => ({
  invokeAction: vi.fn(),
  logActivity: vi.fn(),
  formatDate: vi.fn((d: string) => d),
}));

vi.mock("./backups/dialog", () => ({
  MasterDeleteController: vi.fn().mockImplementation(function () {
    return { open: vi.fn(), destroy: vi.fn() };
  }),
}));

/** Builds a minimal BackupInfo for testing. */
function makeBackup(overrides: Partial<BackupInfo> = {}): BackupInfo {
  return {
    path: "/backups/save_1.sav",
    filename: "save_1.sav",
    original_filename: "save_1.sav",
    original_path: "/saves/save_1.sav",
    size: 1024,
    modified: "2025-01-01T12:00:00Z",
    game_number: 0,
    locked: false,
    hash: "abc123",
    note: null,
    ...overrides,
  };
}

/** Builds the minimal DOM elements required by createBackupsFeature. */
function setupDom(): {
  manualInput: HTMLInputElement;
  refreshBackupsButton: HTMLButtonElement;
  backupsTable: HTMLTableElement;
  backupsList: HTMLTableSectionElement;
  masterDeleteButton: HTMLButtonElement;
  masterDeleteDialog: HTMLDialogElement;
  masterDeleteForm: HTMLFormElement;
  masterDeleteGameList: HTMLElement;
  masterDeleteModeRadios: NodeListOf<HTMLInputElement>;
  masterDeleteLockedRadios: NodeListOf<HTMLInputElement>;
  masterDeleteCancelBtn: HTMLButtonElement;
  masterDeleteConfirmBtn: HTMLButtonElement;
} {
  document.body.innerHTML = `
    <input id="manual-input" value="/saves/game.sav" />
    <button id="refresh-btn"></button>
    <table id="backups-table">
      <tbody id="backups-list"></tbody>
    </table>
    <button id="master-delete-btn"></button>
    <dialog id="master-delete-dialog">
      <form id="master-delete-form">
        <div id="master-delete-game-list"></div>
        <div id="master-delete-modes"></div>
        <div id="master-delete-locked"></div>
        <button id="master-delete-cancel"></button>
        <button id="master-delete-confirm"></button>
      </form>
    </dialog>
  `;

  return {
    manualInput: document.getElementById("manual-input") as HTMLInputElement,
    refreshBackupsButton: document.getElementById("refresh-btn") as HTMLButtonElement,
    backupsTable: document.getElementById("backups-table") as HTMLTableElement,
    backupsList: document.getElementById("backups-list") as HTMLTableSectionElement,
    masterDeleteButton: document.getElementById("master-delete-btn") as HTMLButtonElement,
    masterDeleteDialog: document.getElementById("master-delete-dialog") as HTMLDialogElement,
    masterDeleteForm: document.getElementById("master-delete-form") as HTMLFormElement,
    masterDeleteGameList: document.getElementById("master-delete-game-list") as HTMLElement,
    masterDeleteModeRadios: document.querySelectorAll(
      "#master-delete-modes input",
    ) as NodeListOf<HTMLInputElement>,
    masterDeleteLockedRadios: document.querySelectorAll(
      "#master-delete-locked input",
    ) as NodeListOf<HTMLInputElement>,
    masterDeleteCancelBtn: document.getElementById("master-delete-cancel") as HTMLButtonElement,
    masterDeleteConfirmBtn: document.getElementById("master-delete-confirm") as HTMLButtonElement,
  };
}

describe("createBackupsFeature - loadBackups serialization", () => {
  beforeEach(() => {
    vi.resetModules();
    vi.clearAllMocks();
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  /**
   * Verifies that a second overlapping loadBackups call does not immediately
   * issue a concurrent backend request — it joins the in-flight promise.
   */
  it("does not issue a concurrent second backend call when two loads overlap", async () => {
    const elements = setupDom();

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    let resolve!: (v: BackupInfo[]) => void;
    const deferred = new Promise<BackupInfo[]>((res) => {
      resolve = res;
    });
    vi.mocked(invokeAction).mockReturnValue(deferred);

    const feature = createBackupsFeature(elements);

    feature.loadBackups();
    feature.loadBackups(); // Joins in-flight — must not start a second concurrent request

    // Before the deferred resolves: only one backend call should have been issued
    expect(vi.mocked(invokeAction)).toHaveBeenCalledTimes(1);

    resolve([makeBackup({ filename: "once.sav", path: "/b/once.sav" })]);
    await deferred; // Let the first load settle

    expect(elements.backupsList.innerHTML).toContain("once.sav");

    feature.destroy();
  });

  /**
   * Verifies that both overlapping callers receive the shared result.
   */
  it("returns the same promise to both overlapping callers", async () => {
    const elements = setupDom();

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    let resolve!: (v: BackupInfo[]) => void;
    const deferred = new Promise<BackupInfo[]>((res) => {
      resolve = res;
    });
    vi.mocked(invokeAction).mockReturnValue(deferred);

    const feature = createBackupsFeature(elements);

    const call1 = feature.loadBackups();
    const call2 = feature.loadBackups();

    expect(call1).toBe(call2);

    resolve([]);
    await Promise.all([call1, call2]);

    feature.destroy();
  });

  /**
   * Verifies that a subsequent load after completion issues a new backend request.
   */
  it("issues a new backend call after the previous load completes", async () => {
    const elements = setupDom();

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    const backup = makeBackup({ filename: "seq.sav", path: "/b/seq.sav" });
    vi.mocked(invokeAction).mockResolvedValue([backup]);

    const feature = createBackupsFeature(elements);

    await feature.loadBackups();
    await feature.loadBackups();

    expect(vi.mocked(invokeAction)).toHaveBeenCalledTimes(2);

    feature.destroy();
  });

  /**
   * Verifies that a single load call applies its result normally.
   */
  it("applies the result when only one call is in flight", async () => {
    const elements = setupDom();

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    const backup = makeBackup({ filename: "only.sav", path: "/b/only.sav" });
    vi.mocked(invokeAction).mockResolvedValue([backup]);

    const feature = createBackupsFeature(elements);
    await feature.loadBackups();

    expect(elements.backupsList.innerHTML).toContain("only.sav");

    feature.destroy();
  });

  /**
   * Verifies that a force load while another is in flight starts a new backend
   * call immediately and discards the superseded in-flight result.
   */
  it("force load starts a new request and discards the superseded in-flight result", async () => {
    const elements = setupDom();

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    const oldBackup = makeBackup({ filename: "old.sav", path: "/b/old.sav" });
    const newBackup = makeBackup({ filename: "new.sav", path: "/b/new.sav" });

    let resolveOld!: (v: BackupInfo[]) => void;
    let resolveNew!: (v: BackupInfo[]) => void;

    vi.mocked(invokeAction)
      .mockReturnValueOnce(
        new Promise((res) => {
          resolveOld = res;
        }),
      )
      .mockReturnValueOnce(
        new Promise((res) => {
          resolveNew = res;
        }),
      );

    const feature = createBackupsFeature(elements);

    const oldCall = feature.loadBackups(); // In-flight with old path
    const newCall = feature.loadBackups(true); // Force: path changed

    // Both backend calls should have been issued immediately
    expect(vi.mocked(invokeAction)).toHaveBeenCalledTimes(2);

    // Old result arrives — should be discarded (generation mismatch)
    resolveOld([oldBackup]);
    await oldCall;
    expect(elements.backupsList.innerHTML).not.toContain("old.sav");

    // New result arrives — should be applied
    resolveNew([newBackup]);
    await newCall;
    expect(elements.backupsList.innerHTML).toContain("new.sav");

    feature.destroy();
  });

  /**
   * Verifies that the abandoned in-flight promise's finally handler does not
   * clobber the new in-flight reference set by a force load.
   */
  it("abandoned in-flight finally does not clear the new in-flight reference", async () => {
    const elements = setupDom();

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    let resolveOld!: (v: BackupInfo[]) => void;
    let resolveNew!: (v: BackupInfo[]) => void;

    vi.mocked(invokeAction)
      .mockReturnValueOnce(
        new Promise((res) => {
          resolveOld = res;
        }),
      )
      .mockReturnValueOnce(
        new Promise((res) => {
          resolveNew = res;
        }),
      );

    const feature = createBackupsFeature(elements);

    feature.loadBackups();
    const newCall = feature.loadBackups(true);

    // Old settles — its finally should not touch the new in-flight
    resolveOld([]);
    await Promise.resolve(); // Flush microtasks from old finally

    // The new call should still be resolvable (in-flight not clobbered)
    const backup = makeBackup({
      filename: "intact.sav",
      path: "/b/intact.sav",
    });
    resolveNew([backup]);
    await newCall;

    expect(elements.backupsList.innerHTML).toContain("intact.sav");

    feature.destroy();
  });

  /**
   * Verifies that a refresh requested while a load is in flight triggers a
   * follow-up fetch once the current load completes.
   */
  it("schedules a follow-up fetch when a refresh arrives during an active load", async () => {
    const elements = setupDom();

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    const followUpBackup = makeBackup({
      filename: "follow.sav",
      path: "/b/follow.sav",
    });

    let resolveFirst!: (v: BackupInfo[]) => void;

    vi.mocked(invokeAction)
      .mockReturnValueOnce(
        new Promise((res) => {
          resolveFirst = res;
        }),
      )
      .mockResolvedValue([followUpBackup]);

    const feature = createBackupsFeature(elements);

    const first = feature.loadBackups(); // In-flight
    feature.loadBackups(); // Event arrives — marks pendingRefresh

    // Only one backend call so far
    expect(vi.mocked(invokeAction)).toHaveBeenCalledTimes(1);

    resolveFirst([]); // First load completes; .finally() triggers the follow-up
    await first; // first resolves after .finally() completes

    // Follow-up backend call should have been issued by .finally()
    expect(vi.mocked(invokeAction)).toHaveBeenCalledTimes(2);

    feature.destroy();
  });
});

describe("createBackupsFeature - row actions after a failed load", () => {
  beforeEach(() => {
    vi.resetModules();
    vi.clearAllMocks();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  /** Regression: a lock action after a failed load restores the list. */
  it("reloads the list after a lock action that follows a failed load", async () => {
    const elements = setupDom();
    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    const backup = makeBackup({ filename: "stale.sav", path: "/b/stale.sav" });

    vi.mocked(invokeAction)
      .mockResolvedValueOnce([backup]) // first load: success
      .mockImplementationOnce(
        async (
          _action: unknown,
          _params: unknown,
          _label: unknown,
          options?: { onError?: () => void },
        ) => {
          options?.onError?.(); // second load: failure sets the error row
          return undefined;
        },
      )
      .mockResolvedValueOnce(null) // toggle lock: success
      .mockResolvedValueOnce([backup]); // reload

    const feature = createBackupsFeature(elements);

    await feature.loadBackups();
    await feature.loadBackups();

    expect(elements.backupsList.innerHTML).toContain("error");

    // Inject a synthetic button and fire the lock action via table-level delegation
    const btn = document.createElement("button");
    btn.dataset.backupId = backup.path;
    btn.dataset.action = "lock";
    elements.backupsList.appendChild(btn);
    btn.dispatchEvent(new MouseEvent("click", { bubbles: true }));

    // The reload renders the backup again
    await vi.waitUntil(() => elements.backupsList.textContent?.includes("Game 1"));
    expect(elements.backupsList.innerHTML).not.toContain("error");

    feature.destroy();
  });

  /** Regression: a note action after a failed load restores the list. */
  it("reloads the list after a note action that follows a failed load", async () => {
    const elements = setupDom();
    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    const backup = makeBackup({ filename: "stale.sav", path: "/b/stale.sav" });
    vi.spyOn(window, "prompt").mockReturnValue("updated note");

    vi.mocked(invokeAction)
      .mockResolvedValueOnce([backup]) // first load: success
      .mockImplementationOnce(
        async (
          _action: unknown,
          _params: unknown,
          _label: unknown,
          options?: { onError?: () => void },
        ) => {
          options?.onError?.(); // second load: failure sets the error row
          return undefined;
        },
      )
      .mockResolvedValueOnce(null) // set note: success
      .mockResolvedValueOnce([backup]); // reload

    const feature = createBackupsFeature(elements);

    await feature.loadBackups();
    await feature.loadBackups();

    expect(elements.backupsList.innerHTML).toContain("error");

    // Inject a synthetic button and fire the note action via table-level delegation
    const btn = document.createElement("button");
    btn.dataset.backupId = backup.path;
    btn.dataset.action = "note";
    elements.backupsList.appendChild(btn);
    btn.dispatchEvent(new MouseEvent("click", { bubbles: true }));

    // The reload renders the backup again
    await vi.waitUntil(() => elements.backupsList.textContent?.includes("Game 1"));
    expect(elements.backupsList.innerHTML).not.toContain("error");

    feature.destroy();
  });
});

describe("createBackupsFeature - refresh button state", () => {
  beforeEach(() => {
    vi.resetModules();
    vi.clearAllMocks();
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  /**
   * Verifies the button is disabled and shows the busy label while a load is active,
   * then restored to its original state after completion.
   */
  it("disables the button during a load and restores it after completion", async () => {
    const elements = setupDom();
    elements.refreshBackupsButton.textContent = "Refresh";
    elements.refreshBackupsButton.disabled = false;

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    let resolve!: (v: BackupInfo[]) => void;
    vi.mocked(invokeAction).mockReturnValue(
      new Promise((res) => {
        resolve = res;
      }),
    );

    const feature = createBackupsFeature(elements);
    const load = feature.loadBackups();

    expect(elements.refreshBackupsButton.disabled).toBe(true);
    expect(elements.refreshBackupsButton.textContent).toBe("Refreshing...");

    resolve([]);
    await load;

    expect(elements.refreshBackupsButton.disabled).toBe(false);
    expect(elements.refreshBackupsButton.textContent).toBe("Refresh");

    feature.destroy();
  });

  /**
   * Verifies the button stays disabled throughout a forced load while an old
   * load is still in flight, and is only restored after the forced load finishes.
   */
  it("keeps the button busy for the full duration of a force load over an old in-flight", async () => {
    const elements = setupDom();
    elements.refreshBackupsButton.textContent = "Refresh";
    elements.refreshBackupsButton.disabled = false;

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    let resolveOld!: (v: BackupInfo[]) => void;
    let resolveNew!: (v: BackupInfo[]) => void;

    vi.mocked(invokeAction)
      .mockReturnValueOnce(
        new Promise((res) => {
          resolveOld = res;
        }),
      )
      .mockReturnValueOnce(
        new Promise((res) => {
          resolveNew = res;
        }),
      );

    const feature = createBackupsFeature(elements);

    const oldCall = feature.loadBackups();
    const newCall = feature.loadBackups(true);

    // Old completes — button must stay busy because force load is still running
    resolveOld([]);
    await oldCall;

    expect(elements.refreshBackupsButton.disabled).toBe(true);
    expect(elements.refreshBackupsButton.textContent).toBe("Refreshing...");

    // Force load completes — button must now restore
    resolveNew([]);
    await newCall;

    expect(elements.refreshBackupsButton.disabled).toBe(false);
    expect(elements.refreshBackupsButton.textContent).toBe("Refresh");

    feature.destroy();
  });

  /**
   * Verifies the button stays busy during a pending follow-up load triggered by
   * a refresh event arriving mid-flight, and is only restored after the follow-up.
   */
  it("keeps the button busy through a pending follow-up load", async () => {
    const elements = setupDom();
    elements.refreshBackupsButton.textContent = "Refresh";
    elements.refreshBackupsButton.disabled = false;

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    let resolveFirst!: (v: BackupInfo[]) => void;
    let resolveFollowUp!: (v: BackupInfo[]) => void;

    vi.mocked(invokeAction)
      .mockReturnValueOnce(
        new Promise((res) => {
          resolveFirst = res;
        }),
      )
      .mockReturnValueOnce(
        new Promise((res) => {
          resolveFollowUp = res;
        }),
      );

    const feature = createBackupsFeature(elements);

    const first = feature.loadBackups();
    feature.loadBackups(); // Marks pendingRefresh

    // First load completes — follow-up starts synchronously in .finally()
    resolveFirst([]);
    await first;

    // Button must still be busy while the follow-up load runs
    expect(elements.refreshBackupsButton.disabled).toBe(true);
    expect(elements.refreshBackupsButton.textContent).toBe("Refreshing...");

    // Follow-up completes — button restores
    resolveFollowUp([]);
    // Wait for the follow-up promise (it is the new loadInFlight, not tracked directly)
    await Promise.resolve();
    await vi.waitUntil(() => !elements.refreshBackupsButton.disabled);

    expect(elements.refreshBackupsButton.textContent).toBe("Refresh");

    feature.destroy();
  });

  /**
   * Verifies that setRefreshAvailability called during a load is honored on
   * completion rather than being overwritten by a stale pre-load snapshot.
   */
  it("honors a setRefreshAvailability(false) call that occurs during a load", async () => {
    const elements = setupDom();
    elements.refreshBackupsButton.textContent = "Refresh";
    elements.refreshBackupsButton.disabled = false;

    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    let resolve!: (v: BackupInfo[]) => void;
    vi.mocked(invokeAction).mockReturnValue(
      new Promise((res) => {
        resolve = res;
      }),
    );

    const feature = createBackupsFeature(elements);
    feature.setRefreshAvailability(true);

    const load = feature.loadBackups();

    // Path becomes invalid during the load
    feature.setRefreshAvailability(false);

    resolve([]);
    await load;

    // Button must remain disabled — availability was revoked mid-load
    expect(elements.refreshBackupsButton.disabled).toBe(true);

    feature.destroy();
  });
});

describe("createBackupsFeature - row actions", () => {
  beforeEach(() => {
    vi.resetModules();
    vi.clearAllMocks();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  const pathA = "C:\\backups\\save_1.sav";
  const pathB = "C:\\backups\\save_2.sav";

  /** A request that stays pending until the test settles it. */
  type Pending = { command: string; settle: (value: unknown) => void };

  /** Creates the feature over a backend whose requests the test settles one by one. */
  async function setupFeature() {
    const elements = setupDom();
    const { invokeAction } = await import("../ui_utils");
    const { createBackupsFeature } = await import("./backups");

    const requests: Pending[] = [];
    vi.mocked(invokeAction).mockImplementation(
      (command: string) =>
        new Promise((settle) => {
          requests.push({ command, settle: settle as (value: unknown) => void });
        }),
    );

    const feature = createBackupsFeature(elements);

    /** Settles the oldest open request of a command and flushes its continuations. */
    async function settle(command: string, value: unknown): Promise<void> {
      const index = requests.findIndex((request) => request.command === command);
      expect(index).toBeGreaterThan(-1);
      requests.splice(index, 1)[0].settle(value);
      await new Promise((resolve) => setTimeout(resolve));
    }

    /** Loads the given list into the table. */
    async function show(backups: BackupInfo[]): Promise<void> {
      void feature.loadBackups();
      await settle("get_backups_command", backups);
    }

    /** Returns the current button of one action on one backup. */
    function button(path: string, action: string): HTMLButtonElement {
      const found = Array.from(elements.backupsList.querySelectorAll("button")).find(
        (b) => b.dataset.backupId === path && b.dataset.action === action,
      );
      if (!found) throw new Error(`No ${action} button for ${path}`);
      return found;
    }

    /** Counts the requests that were sent for a command. */
    function sent(command: string): number {
      return vi.mocked(invokeAction).mock.calls.filter(([name]) => name === command).length;
    }

    return { elements, feature, settle, show, button, sent };
  }

  const backupA = makeBackup({ path: pathA, filename: "save_1.sav" });
  const backupB = makeBackup({ path: pathB, filename: "save_2.sav", game_number: 1 });

  // Requirement: a refresh during a lock request must not be undone by the lock; no other test overlaps the two.
  it("shows the backend row when a refresh completes during a lock request", async () => {
    const { elements, show, settle, button } = await setupFeature();
    await show([backupA]);

    button(pathA, "lock").click();
    await show([{ ...backupA, modified: "2025-02-02T12:00:00Z" }]);
    await settle("toggle_backup_lock_command", null);
    await settle("get_backups_command", [
      { ...backupA, modified: "2025-02-02T12:00:00Z", locked: true },
    ]);

    expect(elements.backupsList.textContent).toContain("2025-02-02T12:00:00Z");
    expect(button(pathA, "lock").textContent).toBe("Unlock");
  });

  // Requirement: lock, note, and delete show the list that the backend returns; the only test of all three successes.
  it.each([
    ["lock", "toggle_backup_lock_command"],
    ["note", "set_backup_note_command"],
    ["delete", "delete_backup_command"],
  ])("renders the reloaded list after a successful %s", async (action, command) => {
    vi.spyOn(window, "prompt").mockReturnValue("note text");
    vi.spyOn(window, "confirm").mockReturnValue(true);
    const { elements, show, settle, button } = await setupFeature();
    await show([backupA]);

    button(pathA, action).click();
    await settle(command, null);
    await settle("get_backups_command", [{ ...backupB, note: "from backend" }]);

    expect(elements.backupsList.textContent).toContain("from backend");
    expect(elements.backupsList.textContent).not.toContain("Game 1");
  });

  // Requirement: a repeated click sends one request and leaves other backups usable; no other test clicks twice.
  it("sends one request for a double click on Lock and keeps other backups usable", async () => {
    const { show, button, sent } = await setupFeature();
    await show([backupA, backupB]);

    button(pathA, "lock").click();
    button(pathA, "lock").click();
    button(pathA, "restore").click();

    expect(sent("toggle_backup_lock_command")).toBe(1);
    expect(sent("restore_backup_command")).toBe(0);
    expect(button(pathA, "lock").disabled).toBe(false);

    button(pathB, "lock").click();
    expect(sent("toggle_backup_lock_command")).toBe(2);
  });

  // Requirement: a stale row sends nothing until a reload renders, even when a later reload supersedes the first.
  it("keeps a backup ignored until a reload after its action renders", async () => {
    const { show, settle, button, sent } = await setupFeature();
    await show([backupA, backupB]);

    button(pathA, "lock").click();
    await settle("toggle_backup_lock_command", null);
    button(pathB, "lock").click();
    await settle("toggle_backup_lock_command", null);

    await settle("get_backups_command", [backupA, backupB]); // superseded, so not rendered
    button(pathA, "lock").click();
    expect(sent("toggle_backup_lock_command")).toBe(2);

    await settle("get_backups_command", [{ ...backupA, locked: true }, backupB]);
    button(pathA, "lock").click();
    expect(sent("toggle_backup_lock_command")).toBe(3);
  });

  // Requirement: a canceled or failed action leaves the backup usable; the other click tests only cover success.
  it("accepts a new click after a canceled prompt or confirm and after a failure", async () => {
    const prompt = vi.spyOn(window, "prompt").mockReturnValue(null);
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    const { show, settle, button, sent } = await setupFeature();
    await show([backupA]);

    for (const action of ["note", "delete", "restore"]) {
      button(pathA, action).click();
      await new Promise((resolve) => setTimeout(resolve));
      button(pathA, action).click();
      await new Promise((resolve) => setTimeout(resolve));
    }
    expect(prompt).toHaveBeenCalledTimes(2);
    expect(confirm).toHaveBeenCalledTimes(4);

    button(pathA, "lock").click();
    await settle("toggle_backup_lock_command", undefined);
    button(pathA, "lock").click();
    expect(sent("toggle_backup_lock_command")).toBe(2);
  });

  // Requirement: the list does not depend on the path field; other tests keep a path in it.
  it("loads and updates the list while the path field is empty", async () => {
    const { elements, show } = await setupFeature();
    elements.manualInput.value = "";

    await show([backupA]);
    expect(elements.backupsList.textContent).toContain("Game 1");

    await show([backupB]);
    expect(elements.backupsList.textContent).toContain("Game 2");
  });

  // Requirement: focus follows the same action of the same backup without scrolling; no other test covers focus.
  it("keeps focus on the lock button of the same backup after Lock", async () => {
    const { show, settle, button } = await setupFeature();
    await show([backupA, backupB]);

    button(pathB, "lock").focus();
    button(pathB, "lock").click();
    const focus = vi.spyOn(HTMLElement.prototype, "focus");
    await settle("toggle_backup_lock_command", null);
    await settle("get_backups_command", [backupA, { ...backupB, locked: true }]);

    expect(document.activeElement).toBe(button(pathB, "lock"));
    expect(document.activeElement?.textContent).toBe("Unlock");
    expect(focus).toHaveBeenCalledWith({ preventScroll: true });
  });

  // Requirement: a render never takes focus from outside the table and tolerates a removed backup.
  it("does not move focus from outside the table or fail when the focused backup is gone", async () => {
    const { elements, show, button } = await setupFeature();
    await show([backupA]);

    elements.manualInput.focus();
    await show([backupA]);
    expect(document.activeElement).toBe(elements.manualInput);

    button(pathA, "lock").focus();
    await show([backupB]);
    expect(document.activeElement).toBe(document.body);
    expect(elements.backupsList.textContent).toContain("Game 2");
  });
});
