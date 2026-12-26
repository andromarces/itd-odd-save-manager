import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { renderAppShell, type AppElements } from "../dom";
import { createBackupsFeature } from "../backups";
import type { BackupList } from "../types";
import { MasterDeleteController } from "./dialog";
import * as uiUtils from "../../ui_utils";

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("../../ui_utils", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../ui_utils")>();
  return {
    ...actual,
    invokeAction: vi.fn(),
    logActivity: vi.fn(),
  };
});

/**
 * Builds the minimal DOM elements required for dialog controller tests.
 */
function createAppElements(): AppElements {
  document.body.innerHTML = "";

  const detectButton = document.createElement("button");
  const pathsList = document.createElement("ul");
  const manualInput = document.createElement("input");
  const saveButton = document.createElement("button");
  const configStatus = document.createElement("p");
  const refreshBackupsButton = document.createElement("button");
  const masterDeleteButton = document.createElement("button");
  const backupsTable = document.createElement("table");
  const backupsList = document.createElement("tbody");
  backupsTable.appendChild(backupsList);
  const launchGameButton = document.createElement("button");
  const autoLaunchCheck = document.createElement("input");
  const autoCloseCheck = document.createElement("input");
  const maxBackupsInput = document.createElement("input");

  const tabButtonOne = document.createElement("button");
  tabButtonOne.className = "tab-button";
  const tabButtonTwo = document.createElement("button");
  tabButtonTwo.className = "tab-button";
  const tabButtonThree = document.createElement("button");
  tabButtonThree.className = "tab-button";

  const tabPanelOne = document.createElement("div");
  tabPanelOne.className = "tab-panel";
  const tabPanelTwo = document.createElement("div");
  tabPanelTwo.className = "tab-panel";
  const tabPanelThree = document.createElement("div");
  tabPanelThree.className = "tab-panel";

  const masterDeleteDialog = document.createElement("dialog") as HTMLDialogElement;
  masterDeleteDialog.showModal = vi.fn();
  masterDeleteDialog.close = vi.fn();

  const masterDeleteForm = document.createElement("form");
  const masterDeleteGameList = document.createElement("div");

  const deleteModeAll = document.createElement("input");
  deleteModeAll.name = "delete-mode";
  const deleteModeLatest = document.createElement("input");
  deleteModeLatest.name = "delete-mode";

  const deleteLockedExclude = document.createElement("input");
  deleteLockedExclude.name = "delete-locked";
  const deleteLockedInclude = document.createElement("input");
  deleteLockedInclude.name = "delete-locked";

  const masterDeleteCancelBtn = document.createElement("button");
  const masterDeleteConfirmBtn = document.createElement("button");

  document.body.append(
    detectButton,
    pathsList,
    manualInput,
    saveButton,
    configStatus,
    refreshBackupsButton,
    masterDeleteButton,
    backupsTable,
    launchGameButton,
    autoLaunchCheck,
    autoCloseCheck,
    maxBackupsInput,
    tabButtonOne,
    tabButtonTwo,
    tabButtonThree,
    tabPanelOne,
    tabPanelTwo,
    tabPanelThree,
    masterDeleteDialog,
    masterDeleteForm,
    masterDeleteGameList,
    deleteModeAll,
    deleteModeLatest,
    deleteLockedExclude,
    deleteLockedInclude,
    masterDeleteCancelBtn,
    masterDeleteConfirmBtn,
  );

  const tabButtons = document.querySelectorAll<HTMLButtonElement>(".tab-button");
  const tabPanels = document.querySelectorAll<HTMLElement>(".tab-panel");
  const masterDeleteModeRadios = document.querySelectorAll<HTMLInputElement>(
    'input[name="delete-mode"]',
  );
  const masterDeleteLockedRadios = document.querySelectorAll<HTMLInputElement>(
    'input[name="delete-locked"]',
  );

  return {
    detectButton,
    pathsList,
    manualInput,
    saveButton,
    configStatus,
    refreshBackupsButton,
    masterDeleteButton,
    backupsTable,
    backupsList,
    launchGameButton,
    autoLaunchCheck,
    autoCloseCheck,
    maxBackupsInput,
    tabButtons,
    tabPanels,
    masterDeleteDialog,
    masterDeleteForm,
    masterDeleteGameList,
    masterDeleteModeRadios,
    masterDeleteLockedRadios,
    masterDeleteCancelBtn,
    masterDeleteConfirmBtn,
  };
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

/** Renders the shipped markup, so that the dialog has its real default choices. */
function renderShell(): AppElements {
  document.body.innerHTML = '<div id="app"></div>';
  const elements = renderAppShell();
  elements.masterDeleteDialog.showModal = vi.fn();
  elements.masterDeleteDialog.close = vi.fn();
  return elements;
}

/**
 * Submits the confirmed dialog and returns the arguments of the batch delete request.
 */
async function submitDelete(elements: AppElements): Promise<unknown> {
  elements.masterDeleteForm.dispatchEvent(new Event("submit", { cancelable: true }));
  await vi.waitFor(() => expect(elements.masterDeleteDialog.close).toHaveBeenCalled());
  return vi
    .mocked(uiUtils.invokeAction)
    .mock.calls.find(([command]) => command === "batch_delete_backups_command")?.[1];
}

describe("MasterDeleteController", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    vi.mocked(uiUtils.invokeAction).mockReset();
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
    const elements = renderShell();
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
    const elements = renderShell();
    elements.manualInput.value = "/a";
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));
    vi.mocked(uiUtils.invokeAction).mockResolvedValue(listFrom("/a"));
    const feature = createBackupsFeature(elements);
    await feature.loadBackups();

    elements.masterDeleteButton.click();
    vi.mocked(uiUtils.invokeAction).mockResolvedValue(listFrom("/b"));
    await feature.loadBackups(true);

    expect(await submitDelete(elements)).toMatchObject({ save_path: "/a" });
    feature.destroy();
  });

  /**
   * Requirement: the save path and the backups are replaced only by the current load.
   * Not redundant: the force-load test checks the rendered rows, not the stored save path.
   */
  it("keeps the save path of the current load when a superseded load ends late", async () => {
    const elements = renderShell();
    elements.manualInput.value = "/a";
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));
    let resolveOld!: (list: BackupList) => void;
    vi.mocked(uiUtils.invokeAction)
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

  it("re-enables the confirm button even if onComplete throws", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const elements = createAppElements();
    const onComplete = vi.fn().mockRejectedValue(new Error("Refresh failed"));

    // Mock window.confirm to return true
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));

    // Mock invokeAction to return a successful count
    vi.mocked(uiUtils.invokeAction).mockResolvedValue(5);

    const controller = new MasterDeleteController(elements, onComplete);

    // Setup some dummy backups to allow opening
    controller.open(listFrom("/a"));

    // Submit the form - we don't await dispatchEvent because it's synchronous
    elements.masterDeleteForm.dispatchEvent(new Event("submit"));

    // Wait for the button to be re-enabled.
    // We use vi.waitFor to handle the async nature of the submit handler.
    await vi.waitFor(() => {
      if (elements.masterDeleteConfirmBtn.disabled !== false) {
        throw new Error("Button still disabled");
      }
    });

    expect(elements.masterDeleteConfirmBtn.disabled).toBe(false);
    expect(onComplete).toHaveBeenCalled();
  });
});
