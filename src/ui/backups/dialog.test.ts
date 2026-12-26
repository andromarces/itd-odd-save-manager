import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { renderAppShell, type AppElements } from "../dom";
import { createBackupsFeature } from "../backups";
import type { BackupList } from "../types";
import { MasterDeleteController } from "./dialog";
import * as uiUtils from "../utils";

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("../utils", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../utils")>();
  return {
    ...actual,
    safeInvoke: vi.fn(),
    logActivity: vi.fn(),
  };
});

/**
 * Renders the application shell and stubs the dialog methods that jsdom lacks.
 */
function createAppElements(): AppElements {
  document.body.innerHTML = '<div id="app"></div>';
  const elements = renderAppShell();
  elements.masterDeleteDialog.showModal = vi.fn();
  elements.masterDeleteDialog.close = vi.fn();
  return elements;
}

/** Builds a list response with one game 1 backup in the given save folder. */
function listFrom(savePath: string): BackupList {
  return {
    save_path: savePath,
    backups: [
      {
        game_number: 0,
        path: `${savePath}/.backups/one`,
        filename: "one",
        modified: "",
        original_path: "",
        original_filename: "",
        size: 0,
        hash: "",
        locked: false,
      },
    ],
  };
}

/**
 * Submits the confirmed dialog and returns the arguments of the batch delete request.
 */
async function submitDelete(elements: AppElements): Promise<unknown> {
  elements.masterDeleteForm.dispatchEvent(new Event("submit", { cancelable: true }));
  await vi.waitFor(() => expect(elements.masterDeleteDialog.close).toHaveBeenCalled());
  return vi
    .mocked(uiUtils.safeInvoke)
    .mock.calls.find(([command]) => command === "batch_delete_backups_command")?.[1];
}

describe("MasterDeleteController", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    vi.mocked(uiUtils.safeInvoke).mockReset();
  });

  it("closes the dialog when cancel is clicked", () => {
    const elements = createAppElements();
    const onComplete = vi.fn().mockResolvedValue(undefined);
    const closeSpy = vi.fn();

    Object.defineProperty(elements.masterDeleteDialog, "close", {
      value: closeSpy,
    });

    new MasterDeleteController(elements, onComplete);

    elements.masterDeleteCancelBtn.click();

    expect(closeSpy).toHaveBeenCalledTimes(1);
  });

  /**
   * Requirement: the dialog opens with the safe choices after a cancelled dangerous choice.
   * Not redundant: the other tests do not open the dialog twice.
   */
  it("restores the safe choices when the dialog opens again", () => {
    const elements = createAppElements();
    const controller = new MasterDeleteController(elements, vi.fn());
    const choice = (name: string, value: string) =>
      document.querySelector<HTMLInputElement>(`input[name="${name}"][value="${value}"]`)!;

    controller.open(listFrom("/a"));
    choice("delete-mode", "all").checked = true;
    choice("delete-locked", "include").checked = true;
    elements.masterDeleteCancelBtn.click();
    controller.open(listFrom("/a"));

    expect(choice("delete-mode", "all-but-latest").checked).toBe(true);
    expect(choice("delete-locked", "exclude").checked).toBe(true);
  });

  /**
   * Requirement: a delete is bound to the save folder that the list showed when the dialog
   * opened. Not redundant: only this test reloads the list while the dialog is open.
   */
  it("sends the save path from the time the dialog opened", async () => {
    const elements = createAppElements();
    elements.manualInput.value = "/a";
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));
    vi.mocked(uiUtils.safeInvoke).mockResolvedValue(listFrom("/a"));
    const feature = createBackupsFeature(elements);
    await feature.loadBackups();

    elements.masterDeleteButton.click();
    vi.mocked(uiUtils.safeInvoke).mockResolvedValue(listFrom("/b"));
    await feature.loadBackups(true);

    expect(await submitDelete(elements)).toMatchObject({ save_path: "/a" });
    feature.destroy();
  });

  /**
   * Requirement: the save path and the backups are replaced only by the current load.
   * Not redundant: the force-load test checks the rendered rows, not the stored save path.
   */
  it("keeps the save path of the current load when a superseded load ends late", async () => {
    const elements = createAppElements();
    elements.manualInput.value = "/a";
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));
    let resolveOld!: (list: BackupList) => void;
    vi.mocked(uiUtils.safeInvoke)
      .mockReturnValueOnce(new Promise<BackupList>((resolve) => (resolveOld = resolve)))
      .mockResolvedValue(listFrom("/b"));
    const feature = createBackupsFeature(elements);
    const oldLoad = feature.loadBackups();
    await feature.loadBackups(true);
    resolveOld(listFrom("/a"));
    await oldLoad;

    elements.masterDeleteButton.click();

    expect(await submitDelete(elements)).toMatchObject({ save_path: "/b" });
    feature.destroy();
  });

  /**
   * Requirement: the delete request holds the choices of the form, numeric game numbers included.
   * Not redundant: the other tests check only the save path of the request.
   */
  it.each([
    ["the default choices", "all-but-latest", "exclude", true, false],
    ["the other choices", "all", "include", false, true],
  ])("sends %s", async (_name, mode, locked, keepLatest, deleteLocked) => {
    const elements = createAppElements();
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));
    vi.mocked(uiUtils.safeInvoke).mockResolvedValue(1);
    new MasterDeleteController(elements, vi.fn().mockResolvedValue(undefined)).open(listFrom("/a"));
    for (const [name, value] of [
      ["delete-mode", mode],
      ["delete-locked", locked],
    ]) {
      document.querySelector<HTMLInputElement>(`input[name="${name}"][value="${value}"]`)!.checked =
        true;
    }

    expect(await submitDelete(elements)).toEqual({
      save_path: "/a",
      game_numbers: [0],
      keep_latest: keepLatest,
      delete_locked: deleteLocked,
    });
  });

  /**
   * Requirement: a submit without a selected game alerts, sends nothing, and does not navigate.
   * Not redundant: the other submits have a selected game.
   */
  it("alerts and sends nothing when no game is selected", () => {
    const elements = createAppElements();
    vi.stubGlobal("alert", vi.fn());
    new MasterDeleteController(elements, vi.fn()).open(listFrom("/a"));
    elements.masterDeleteGameList.querySelector("input")!.checked = false;
    const submit = new Event("submit", { cancelable: true });

    elements.masterDeleteForm.dispatchEvent(submit);

    expect(submit.defaultPrevented).toBe(true);
    expect(alert).toHaveBeenCalledWith("Please select at least one game.");
    expect(uiUtils.safeInvoke).not.toHaveBeenCalled();
  });

  it("re-enables the confirm button even if onComplete throws", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const elements = createAppElements();
    let disabledDuringDelete: boolean | undefined;
    let disabledAtComplete: boolean | undefined;
    const onComplete = vi.fn(() => {
      disabledAtComplete = elements.masterDeleteConfirmBtn.disabled;
      return Promise.reject(new Error("Refresh failed"));
    });

    // Mock window.confirm to return true
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));

    // Mock safeInvoke to return a successful count
    vi.mocked(uiUtils.safeInvoke).mockImplementation(() => {
      disabledDuringDelete = elements.masterDeleteConfirmBtn.disabled;
      return Promise.resolve(5);
    });

    const controller = new MasterDeleteController(elements, onComplete);

    // Setup some dummy backups to allow opening
    controller.open(listFrom("/a"));

    // Submit the form - we don't await dispatchEvent because it's synchronous
    elements.masterDeleteForm.dispatchEvent(new Event("submit"));

    await vi.waitFor(() => expect(onComplete).toHaveBeenCalled());

    expect(disabledDuringDelete).toBe(true);
    expect(disabledAtComplete).toBe(false);
    expect(elements.masterDeleteConfirmBtn.disabled).toBe(false);
  });
});
