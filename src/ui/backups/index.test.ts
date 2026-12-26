import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { listen } from "@tauri-apps/api/event";
import { createBackupsFeature } from ".";
import { MasterDeleteController } from "./dialog";
import { renderAppShell, type AppElements } from "../dom";
import type { BackupInfo, BackupList } from "../types";
import { safeInvoke } from "../utils";

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("../utils", async (importOriginal) => ({
  getElement: (await importOriginal<typeof import("../utils")>()).getElement,
  holdFocus: (await importOriginal<typeof import("../utils")>()).holdFocus,
  safeInvoke: vi.fn(),
  logActivity: vi.fn(),
  formatDate: vi.fn((d: string) => d),
}));

vi.mock("./dialog", () => ({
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

/** Builds a list response for the given backups. */
function listOf(...backups: BackupInfo[]): BackupList {
  return { save_path: "/saves", backups };
}

/** Renders the application shell with a save path already entered. */
function setupDom(): AppElements {
  document.body.innerHTML = '<div id="app"></div>';
  const elements = renderAppShell();
  elements.manualInput.value = "/saves/game.sav";
  return elements;
}

describe("createBackupsFeature - loadBackups serialization", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(safeInvoke).mockReset();
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  /**
   * Verifies that a second overlapping loadBackups call does not immediately
   * issue a concurrent backend request — it joins the in-flight load, and its
   * promise settles only once the shared result is in the table.
   */
  it("does not issue a concurrent second backend call when two loads overlap", async () => {
    const elements = setupDom();

    let resolve!: (v: BackupList) => void;
    const deferred = new Promise<BackupList>((res) => {
      resolve = res;
    });
    vi.mocked(safeInvoke)
      .mockReturnValueOnce(deferred)
      // The follow-up load stays pending, so only the first load can fill the table
      .mockReturnValue(new Promise(() => {}));
    // A macrotask boundary, which runs after every queued microtask
    const drainMicrotasks = () => new Promise<void>((done) => setTimeout(done, 0));

    const feature = createBackupsFeature(elements);

    feature.loadBackups();
    const joined = feature.loadBackups(); // Joins in-flight — must not start a second concurrent request
    let tableWhenJoinedSettled: string | undefined;
    void joined.then(() => {
      tableWhenJoinedSettled = elements.backupsList.innerHTML;
    });
    await drainMicrotasks();

    expect(tableWhenJoinedSettled).toBeUndefined();

    // Before the deferred resolves: only one backend call should have been issued
    expect(vi.mocked(safeInvoke)).toHaveBeenCalledTimes(1);

    resolve(listOf(makeBackup({ filename: "once.sav", path: "/b/once.sav" })));
    await deferred; // Let the first load settle

    expect(elements.backupsList.innerHTML).toContain("once.sav");

    await drainMicrotasks();
    expect(tableWhenJoinedSettled).toContain("once.sav");

    feature.destroy();
  });

  /**
   * Verifies that a single load applies its result, and that a subsequent load
   * after completion issues a new backend request.
   */
  it("issues a new backend call after the previous load completes", async () => {
    const elements = setupDom();

    const backup = makeBackup({ filename: "seq.sav", path: "/b/seq.sav" });
    vi.mocked(safeInvoke).mockResolvedValue(listOf(backup));

    const feature = createBackupsFeature(elements);

    await feature.loadBackups();

    expect(elements.backupsList.innerHTML).toContain("seq.sav");

    await feature.loadBackups();

    expect(vi.mocked(safeInvoke)).toHaveBeenCalledTimes(2);

    feature.destroy();
  });

  /**
   * Verifies that a force load while another is in flight starts a new backend
   * call immediately and discards the superseded in-flight result.
   */
  it("force load starts a new request and discards the superseded in-flight result", async () => {
    const elements = setupDom();

    const oldBackup = makeBackup({ filename: "old.sav", path: "/b/old.sav" });
    const newBackup = makeBackup({ filename: "new.sav", path: "/b/new.sav" });

    let resolveOld!: (v: BackupList) => void;
    let resolveNew!: (v: BackupList) => void;

    vi.mocked(safeInvoke)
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
    expect(vi.mocked(safeInvoke)).toHaveBeenCalledTimes(2);

    // Old result arrives — should be discarded (generation mismatch)
    resolveOld(listOf(oldBackup));
    await oldCall;
    expect(elements.backupsList.innerHTML).not.toContain("old.sav");

    // New result arrives — should be applied
    resolveNew(listOf(newBackup));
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

    let resolveOld!: (v: BackupList) => void;
    let resolveNew!: (v: BackupList) => void;

    vi.mocked(safeInvoke)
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

    // Old settles — its finally should not touch the new in-flight
    resolveOld(listOf());
    await oldCall; // Settles after the old finally handler

    // A further load must join the new in-flight request, not start a third one
    void feature.loadBackups();
    expect(vi.mocked(safeInvoke)).toHaveBeenCalledTimes(2);

    const backup = makeBackup({
      filename: "intact.sav",
      path: "/b/intact.sav",
    });
    resolveNew(listOf(backup));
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

    const followUpBackup = makeBackup({
      filename: "follow.sav",
      path: "/b/follow.sav",
    });

    let resolveFirst!: (v: BackupList) => void;

    vi.mocked(safeInvoke)
      .mockReturnValueOnce(
        new Promise((res) => {
          resolveFirst = res;
        }),
      )
      .mockResolvedValue(listOf(followUpBackup));

    const feature = createBackupsFeature(elements);

    const first = feature.loadBackups(); // In-flight
    feature.loadBackups(); // Event arrives — marks pendingRefresh

    // Only one backend call so far
    expect(vi.mocked(safeInvoke)).toHaveBeenCalledTimes(1);

    resolveFirst(listOf()); // First load completes; .finally() triggers the follow-up
    await first; // first resolves after .finally() completes

    // Follow-up backend call should have been issued by .finally()
    expect(vi.mocked(safeInvoke)).toHaveBeenCalledTimes(2);

    feature.destroy();
  });
});

describe("createBackupsFeature - refresh button state", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(safeInvoke).mockReset();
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

    let resolve!: (v: BackupList) => void;
    vi.mocked(safeInvoke).mockReturnValue(
      new Promise((res) => {
        resolve = res;
      }),
    );

    const feature = createBackupsFeature(elements);
    const load = feature.loadBackups();

    expect(elements.refreshBackupsButton.disabled).toBe(true);
    expect(elements.refreshBackupsButton.textContent).toBe("Refreshing...");

    resolve(listOf());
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

    let resolveOld!: (v: BackupList) => void;
    let resolveNew!: (v: BackupList) => void;

    vi.mocked(safeInvoke)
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
    resolveOld(listOf());
    await oldCall;

    expect(elements.refreshBackupsButton.disabled).toBe(true);
    expect(elements.refreshBackupsButton.textContent).toBe("Refreshing...");

    // Force load completes — button must now restore
    resolveNew(listOf());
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

    let resolveFirst!: (v: BackupList) => void;
    let resolveFollowUp!: (v: BackupList) => void;

    vi.mocked(safeInvoke)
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
    resolveFirst(listOf());
    await first;

    // Button must still be busy while the follow-up load runs
    expect(elements.refreshBackupsButton.disabled).toBe(true);
    expect(elements.refreshBackupsButton.textContent).toBe("Refreshing...");

    // Follow-up completes — button restores
    resolveFollowUp(listOf());
    // Wait for the follow-up promise (it is the new loadInFlight, not tracked directly)
    await Promise.resolve();
    await vi.waitUntil(() => !elements.refreshBackupsButton.disabled);

    expect(elements.refreshBackupsButton.textContent).toBe("Refresh");

    feature.destroy();
  });

  // Requirement: only the current load keeps Refresh busy; the other force test settles the older load first.
  it("frees the button when the current load settles, whatever a superseded load does", async () => {
    const elements = setupDom();
    elements.refreshBackupsButton.textContent = "Refresh";
    elements.refreshBackupsButton.disabled = false;

    const settle: ((v: BackupList) => void)[] = [];
    vi.mocked(safeInvoke).mockImplementation(
      () => new Promise((res) => settle.push(res as (v: unknown) => void)),
    );

    const feature = createBackupsFeature(elements);
    const older = feature.loadBackups();
    const forced = feature.loadBackups(true);
    settle[1](listOf());
    await forced;

    expect(elements.refreshBackupsButton.disabled).toBe(false);
    expect(elements.refreshBackupsButton.textContent).toBe("Refresh");

    const next = feature.loadBackups();
    settle[0](listOf());
    await older;

    expect(elements.refreshBackupsButton.disabled).toBe(true);
    expect(elements.refreshBackupsButton.textContent).toBe("Refreshing...");

    settle[2](listOf());
    await next;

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

    let resolve!: (v: BackupList) => void;
    vi.mocked(safeInvoke).mockReturnValue(
      new Promise((res) => {
        resolve = res;
      }),
    );

    const feature = createBackupsFeature(elements);
    feature.setRefreshAvailability(true);

    const load = feature.loadBackups();

    // Path becomes invalid during the load
    feature.setRefreshAvailability(false);

    resolve(listOf());
    await load;

    // Button must remain disabled — availability was revoked mid-load
    expect(elements.refreshBackupsButton.disabled).toBe(true);

    feature.destroy();
  });
});

describe("createBackupsFeature - refresh button focus", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(safeInvoke).mockReset();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  /**
   * Creates the feature with a focused refresh button, over loads that the test settles in order.
   */
  function setupFocusedRefresh() {
    const elements = setupDom();
    const button = elements.refreshBackupsButton;
    button.disabled = false;
    button.focus();

    const settlers: (() => void)[] = [];
    vi.mocked(safeInvoke).mockImplementation(
      () =>
        new Promise((resolve) =>
          settlers.push(() => (resolve as (value: unknown) => void)(listOf())),
        ),
    );

    const feature = createBackupsFeature(elements);
    const emitUpdate = () => void vi.mocked(listen).mock.calls[0][1](undefined as never);

    /** Ends one load, by request order, and flushes its continuations. */
    async function settle(index: number): Promise<void> {
      settlers[index]();
      await new Promise((resolve) => setTimeout(resolve));
    }

    /**
     * Moves the focus to the page body without a focus on another element, as Chromium does when
     * the focused button is disabled.
     */
    function dropFocus(): void {
      const { parentNode, nextSibling } = button;
      button.remove();
      parentNode!.insertBefore(button, nextSibling);
      expect(document.activeElement).toBe(document.body);
    }

    return { elements, button, feature, emitUpdate, settle, dropFocus };
  }

  // Requirement: Refresh keeps the focus after a load, one from an event included.
  // Not redundant: the busy state tests do not check the focus.
  it.each(["a click", "a backups-updated event"])(
    "gives the focus back after a refresh from %s",
    async (source) => {
      const { button, emitUpdate, settle, dropFocus } = setupFocusedRefresh();

      if (source === "a click") button.click();
      else emitUpdate();
      dropFocus();
      await settle(0);

      expect(document.activeElement).toBe(button);
    },
  );

  // Requirement: a focus that moved during a load stays where it was put.
  // Not redundant: the restore test has no element that takes the focus.
  it.each([
    ["keeps it", false],
    ["loses it to the body", true],
  ])("does not take the focus back when another element %s", async (_name, leaves) => {
    const { elements, feature, settle, dropFocus } = setupFocusedRefresh();
    const other = elements.masterDeleteButton;

    void feature.loadBackups();
    dropFocus();
    other.focus();
    if (leaves) other.blur();
    await settle(0);

    expect(document.activeElement).toBe(leaves ? document.body : other);
  });

  // Requirement: with overlapping loads, the focus returns only after the last one.
  // Not redundant: only this test checks the focus across a queued and a forced load.
  it.each([
    ["an event queues a follow-up", false],
    ["a forced load abandons the first", true],
  ])("gives the focus back after the last load when %s", async (_name, force) => {
    const { button, feature, emitUpdate, settle, dropFocus } = setupFocusedRefresh();

    button.click();
    dropFocus();
    if (force) void feature.loadBackups(true);
    else emitUpdate();
    await settle(0);

    expect(button.disabled).toBe(true);
    expect(document.activeElement).toBe(document.body);

    await settle(1);

    expect(document.activeElement).toBe(button);
  });

  // Requirement: a button that became unavailable during a load stays disabled and gets no focus.
  // Not redundant: the availability test starts without the focus on the button.
  it("does not restore the focus to a button that became unavailable during the load", async () => {
    const { button, feature, settle, dropFocus } = setupFocusedRefresh();

    button.click();
    dropFocus();
    feature.setRefreshAvailability(false);
    const focus = vi.spyOn(button, "focus");
    await settle(0);

    expect(button.disabled).toBe(true);
    expect(focus).not.toHaveBeenCalled();
  });
});

describe("createBackupsFeature - row actions", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(safeInvoke).mockReset();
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
    const requests: Pending[] = [];
    vi.mocked(safeInvoke).mockImplementation(
      (command: string) =>
        new Promise((settle) => {
          requests.push({ command, settle: settle as (value: unknown) => void });
        }),
    );

    const feature = createBackupsFeature(elements);

    /** Settles the oldest or newest open request of a command and flushes its continuations. */
    async function settle(
      command: string,
      value: unknown,
      which: "oldest" | "newest" = "oldest",
    ): Promise<void> {
      const commands = requests.map((request) => request.command);
      const index = which === "oldest" ? commands.indexOf(command) : commands.lastIndexOf(command);
      expect(index).toBeGreaterThan(-1);
      requests.splice(index, 1)[0].settle(value);
      await new Promise((resolve) => setTimeout(resolve));
    }

    /** Loads the given list into the table. */
    async function show(backups: BackupInfo[]): Promise<void> {
      void feature.loadBackups();
      await settle("get_backups_command", listOf(...backups));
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
      return vi.mocked(safeInvoke).mock.calls.filter(([name]) => name === command).length;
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
    await settle(
      "get_backups_command",
      listOf({ ...backupA, modified: "2025-02-02T12:00:00Z", locked: true }),
    );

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
    await settle("get_backups_command", listOf({ ...backupB, note: "from backend" }));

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

    await settle("get_backups_command", listOf(backupA, backupB)); // superseded, so not rendered
    button(pathA, "lock").click();
    expect(sent("toggle_backup_lock_command")).toBe(2);

    await settle("get_backups_command", listOf({ ...backupA, locked: true }, backupB));
    button(pathA, "lock").click();
    expect(sent("toggle_backup_lock_command")).toBe(3);
  });

  // Requirement: any settled reload newer than the action frees the backup; the only test with a hung older reload.
  it.each([
    ["succeeds", listOf({ ...backupA, locked: true }, backupB)],
    ["fails", undefined],
  ])("frees a backup when a later reload %s and its own never settles", async (_name, result) => {
    const { feature, show, settle, button, sent } = await setupFeature();
    await show([backupA, backupB]);

    button(pathA, "lock").click();
    await settle("toggle_backup_lock_command", null);
    button(pathB, "lock").click();
    await settle("toggle_backup_lock_command", null);
    await settle("get_backups_command", result, "newest");
    if (!result) {
      void feature.loadBackups();
      await settle("get_backups_command", listOf(backupA, backupB), "newest");
    }

    button(pathA, "lock").click();
    expect(sent("toggle_backup_lock_command")).toBe(3);
  });

  // Requirement: Batch Delete does not offer a deleted backup when the reload fails; other tests reload successfully.
  it("drops a deleted backup from Batch Delete when the reload fails", async () => {
    vi.spyOn(window, "confirm").mockReturnValue(true);
    const { elements, show, settle, button } = await setupFeature();
    await show([backupA, backupB]);

    button(pathB, "delete").click();
    await settle("delete_backup_command", null);
    await settle("get_backups_command", undefined);
    elements.masterDeleteButton.click();

    const dialog = vi.mocked(MasterDeleteController).mock.results[0].value;
    expect(dialog.open).toHaveBeenCalledWith(listOf(backupA));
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
    await settle("get_backups_command", listOf(backupA, { ...backupB, locked: true }));

    expect(document.activeElement).toBe(button(pathB, "lock"));
    expect(document.activeElement?.textContent).toBe("Unlock");
    expect(focus).toHaveBeenCalledWith({ preventScroll: true });
  });

  // Requirement: a render never takes focus from outside the table and tolerates a removed backup.
  it("does not move focus from outside the table or fail when the focused backup is gone", async () => {
    const { elements, show, button } = await setupFeature();
    await show([backupA]);

    elements.masterDeleteButton.focus();
    await show([backupA]);
    expect(document.activeElement).toBe(elements.masterDeleteButton);

    button(pathA, "lock").focus();
    await show([backupB]);
    expect(document.activeElement).toBe(document.body);
    expect(elements.backupsList.textContent).toContain("Game 2");
  });
});

describe("createBackupsFeature - note edit", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(safeInvoke).mockReset();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  /**
   * Requirement: a note edit names the backup by its full path, so the backend can bind it to
   * the configured folder. Not redundant: the failed-load note test does not check the request.
   */
  it("sends the backup path with a note edit", async () => {
    const elements = setupDom();
    const backup = makeBackup({ path: "/a/.backups/one" });
    vi.spyOn(window, "prompt").mockReturnValue("a note");
    vi.mocked(safeInvoke).mockResolvedValue(listOf(backup));

    const feature = createBackupsFeature(elements);
    await feature.loadBackups();

    const button = document.createElement("button");
    button.dataset.backupId = backup.path;
    button.dataset.action = "note";
    elements.backupsList.appendChild(button);
    button.click();

    expect(vi.mocked(safeInvoke)).toHaveBeenLastCalledWith(
      "set_backup_note_command",
      { backup_path: "/a/.backups/one", note: "a note" },
      expect.objectContaining({ actionName: "set backup note" }),
    );

    feature.destroy();
  });
});
