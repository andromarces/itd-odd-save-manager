import { formatDate, getInvokeErrorMessage, holdFocus, logActivity, safeInvoke } from "../utils";
import { listen } from "@tauri-apps/api/event";
import type { AppElements } from "../dom";
import type { BackupInfo, BackupList } from "../types";
import {
  createBackupRow,
  createNoteRow,
  getBackupDisplayName,
  buildRestoreConfirmationMessage,
} from "./render";
import { MasterDeleteController } from "./dialog";

type BackupsElements = Pick<
  AppElements,
  | "refreshBackupsButton"
  | "backupsTable"
  | "backupsList"
  | "masterDeleteButton"
  | "masterDeleteDialog"
  | "masterDeleteForm"
  | "masterDeleteGameList"
  | "masterDeleteCancelBtn"
  | "masterDeleteConfirmBtn"
>;

export interface BackupsFeature {
  loadBackups: (force?: boolean) => Promise<void>;
  setRefreshAvailability: (isEnabled: boolean) => void;
  destroy: () => void;
}

/**
 * Creates the backups feature, wiring the UI and returning feature actions.
 */
export function createBackupsFeature(elements: BackupsElements): BackupsFeature {
  let currentList: BackupList = { save_path: null, backups: [] };
  let currentBackupsMap = new Map<string, BackupInfo>();
  const busyPaths = new Set<string>(); // An action runs.
  const awaitingReload = new Set<string>(); // Changed, and the table is older than the change.
  let loadInFlight: Promise<void> | null = null;
  let loadInFlightLogs = false; // Whether the load in flight logs when it succeeds.
  let loadGeneration = 0;
  let tableHasTemplate = true; // The first load replaces the "No backups found." template row.
  let pendingRefresh = false;
  let idleButtonText: string | null = null; // Set while the refresh button shows busy.
  let restoreRefreshFocus = (): void => {}; // Set with idleButtonText.
  let buttonShouldBeEnabled = !elements.refreshBackupsButton.disabled;

  const masterDelete = new MasterDeleteController(elements, (logLoaded) =>
    loadBackups(true, logLoaded),
  );

  const unlistenPromise = listen("backups-updated", () => {
    void loadBackups();
  }).catch((error: unknown) => {
    console.error("Failed to watch for backup updates:", error);
    logActivity(`Failed to watch for backup updates: ${getInvokeErrorMessage(error)}`);
    return () => {};
  });

  /**
   * Renders the list of backups into the table body. Focus on a row button moves
   * to the button of the same action and backup, without scrolling.
   */
  function renderBackups(backups: BackupInfo[]): void {
    const active = document.activeElement;
    const focused =
      active instanceof HTMLButtonElement && elements.backupsList.contains(active)
        ? active.dataset
        : null;

    if (backups.length === 0) {
      elements.backupsList.innerHTML =
        '<tr><td colspan="3" class="empty">No backups found.</td></tr>';
      return;
    }

    const fragment = document.createDocumentFragment();
    backups.forEach((backup) => {
      fragment.appendChild(createBackupRow(backup));
      if (backup.note) {
        fragment.appendChild(createNoteRow(backup.note));
      }
    });

    elements.backupsList.replaceChildren(fragment);

    if (focused) {
      // Dataset comparison, because a Windows path in a selector needs escaping.
      Array.from(elements.backupsList.querySelectorAll("button"))
        .find(
          (button) =>
            button.dataset.backupId === focused.backupId &&
            button.dataset.action === focused.action,
        )
        ?.focus({ preventScroll: true });
    }
  }

  /**
   * Shows the refresh button as busy. The idle text and the focus are captured
   * only on the change from idle, so a load that replaces another one keeps them.
   */
  function showRefreshBusy(): void {
    if (idleButtonText !== null) return;
    idleButtonText = elements.refreshBackupsButton.textContent;
    restoreRefreshFocus = holdFocus(elements.refreshBackupsButton);
    elements.refreshBackupsButton.disabled = true;
    elements.refreshBackupsButton.textContent = "Refreshing...";
  }

  /**
   * Restores the refresh button with the current availability, which
   * setRefreshAvailability can change during a load, and the focus by the rule of
   * `holdFocus`.
   */
  function showRefreshIdle(): void {
    elements.refreshBackupsButton.disabled = !buttonShouldBeEnabled;
    elements.refreshBackupsButton.textContent = idleButtonText;
    idleButtonText = null;
    restoreRefreshFocus();
  }

  /**
   * Loads backups from the backend and updates the table.
   *
   * When force is true (e.g. after a path change), any in-flight request is
   * invalidated via the generation counter and abandoned so a fresh request
   * starts immediately. When force is false and a load is already in flight,
   * the call joins the existing promise and sets pendingRefresh so a follow-up
   * fetch is scheduled once the current load completes.
   *
   * The closed-over promise reference in .finally() ensures only the currently
   * active load changes shared state, so an abandoned request's cleanup changes
   * nothing. The refresh button is busy while a load is current, a queued
   * follow-up included.
   *
   * When logLoaded is false, a successful load of this request adds no log
   * entry, unless the request is forced and supersedes a load that would add
   * one, in flight or queued.
   */
  function loadBackups(force = false, logLoaded = true): Promise<void> {
    if (force) {
      // A queued follow-up exists only while a load is in flight, and it logs.
      if (loadInFlight && (loadInFlightLogs || pendingRefresh)) logLoaded = true;
      loadGeneration++; // Invalidate any in-flight result
      loadInFlight = null; // Abandon deduplication so a fresh request starts
      pendingRefresh = false; // Force supersedes any queued follow-up
    }

    if (loadInFlight) {
      pendingRefresh = true; // Schedule a follow-up once the current load settles
      return loadInFlight;
    }

    const generation = ++loadGeneration;
    loadInFlightLogs = logLoaded;
    showRefreshBusy();
    if (tableHasTemplate) {
      tableHasTemplate = false;
      elements.backupsList.innerHTML =
        '<tr><td colspan="3" class="empty">Loading backups...</td></tr>';
    }

    const promise: Promise<void> = (async () => {
      const list = await safeInvoke<BackupList>("get_backups_command", undefined, {
        actionName: "load backups",
        onError: () => {
          if (generation !== loadGeneration) return;
          elements.backupsList.innerHTML =
            '<tr><td colspan="3" class="error">Failed to load backups</td></tr>';
        },
      });

      if (generation !== loadGeneration) return;

      // Without a cached backup, Batch Delete would report that none exist after a failed load.
      elements.masterDeleteButton.disabled = !list && currentList.backups.length === 0;
      if (list) {
        const { backups } = list;
        currentList = list;
        currentBackupsMap = new Map(backups.map((b) => [b.path, b]));
        renderBackups(backups);
        if (logLoaded) logActivity(`Loaded ${backups.length} backups.`);
      }
      // After the render, so that no click on a stale row passes.
      awaitingReload.clear();
    })().finally(() => {
      if (loadInFlight !== promise) return;
      loadInFlight = null;
      if (pendingRefresh) {
        pendingRefresh = false;
        void loadBackups(); // The button stays busy for the follow-up.
      } else {
        showRefreshIdle();
      }
    });

    loadInFlight = promise;
    return promise;
  }

  /**
   * `loadBackups` for other modules, where `force` means that the save path changed. The listed
   * backups then belong to another folder, so they are dropped, and Batch Delete stays off until a
   * load succeeds.
   */
  function loadForCaller(force?: boolean): Promise<void> {
    if (force) {
      currentList = { save_path: null, backups: [] };
      currentBackupsMap.clear();
      elements.masterDeleteButton.disabled = true;
    }
    return loadBackups(force);
  }

  /**
   * Updates whether the refresh button is enabled for a valid save path.
   * Defers the DOM update when a load is current so the busy state is not
   * overridden; the value is applied when the current load settles.
   */
  function setRefreshAvailability(isEnabled: boolean): void {
    buttonShouldBeEnabled = isEnabled;
    if (!loadInFlight) {
      elements.refreshBackupsButton.disabled = !isEnabled;
    }
  }

  /**
   * Reloads after a change to a backup. The backup stays ignored until a load
   * that started after the change succeeds or fails. `logLoaded` is as in `loadBackups`.
   */
  function reloadAfterChange(path: string, logLoaded = true): void {
    awaitingReload.add(path);
    void loadBackups(true, logLoaded);
  }

  /**
   * Toggles the lock status of a backup.
   */
  async function toggleBackupLock(backup: BackupInfo): Promise<void> {
    const success = await safeInvoke(
      "toggle_backup_lock_command",
      {
        backup_path: backup.path,
        locked: !backup.locked,
      },
      { actionName: "toggle backup lock", alertOnError: true },
    );

    if (success !== undefined) reloadAfterChange(backup.path);
  }

  /**
   * Edits the note for a backup.
   */
  async function editBackupNote(backup: BackupInfo): Promise<void> {
    const currentNote = backup.note || "";
    const newNote = window.prompt("Enter note for this backup:", currentNote);
    if (newNote === null) return;

    const success = await safeInvoke(
      "set_backup_note_command",
      {
        backup_path: backup.path,
        note: newNote.trim() || null,
      },
      { actionName: "set backup note", alertOnError: true },
    );

    if (success !== undefined) reloadAfterChange(backup.path);
  }

  /**
   * Deletes a specific backup after user confirmation.
   */
  async function deleteBackup(backup: BackupInfo): Promise<void> {
    const confirmed = window.confirm(
      `Are you sure you want to delete the backup for ${getBackupDisplayName(
        backup,
      )} from ${formatDate(backup.modified)}?\nThis action cannot be undone.`,
    );
    if (!confirmed) return;

    const success = await safeInvoke(
      "delete_backup_command",
      {
        backup_path: backup.path,
      },
      {
        actionName: "delete backup",
        successLog: `Deleted backup: ${backup.filename}`,
        alertOnError: true,
      },
    );

    if (success !== undefined) {
      // Until the reload ends, Batch Delete reads the cached list.
      currentList.backups = currentList.backups.filter((cached) => cached.path !== backup.path);
      currentBackupsMap.delete(backup.path);
    }
    // The backend can delete the backup and still return an error. That reload is silent.
    reloadAfterChange(backup.path, success !== undefined);
  }

  /**
   * Restores a selected backup after user confirmation.
   */
  async function restoreBackup(backup: BackupInfo): Promise<void> {
    const message = buildRestoreConfirmationMessage(backup);
    const confirmed = window.confirm(message);
    if (!confirmed) return;

    await safeInvoke(
      "restore_backup_command",
      {
        backup_path: backup.path,
      },
      {
        actionName: "restore backup",
        successLog: `Restored backup: ${backup.filename}`,
        successAlert: "Restore successful!",
        alertOnError: true,
      },
    );
  }

  const rowActions = new Map([
    ["restore", restoreBackup],
    ["lock", toggleBackupLock],
    ["note", editBackupNote],
    ["delete", deleteBackup],
  ]);

  /**
   * Handles delegated clicks on the backups table. A backup whose action still
   * runs ignores clicks. Buttons stay enabled, because a disabled button loses focus.
   */
  function handleBackupsTableClick(event: Event): void {
    const button = (event.target as HTMLElement).closest("button");
    const id = button?.dataset.backupId;
    const backup = id ? currentBackupsMap.get(id) : undefined;
    const action = rowActions.get(button?.dataset.action ?? "");
    if (!backup || !action) return;
    if (busyPaths.has(backup.path) || awaitingReload.has(backup.path)) return;

    busyPaths.add(backup.path);
    void action(backup).finally(() => busyPaths.delete(backup.path));
  }

  const onMasterDeleteClick = () => masterDelete.open(currentList);
  const onRefreshClick = () => void loadBackups();

  elements.backupsTable.addEventListener("click", handleBackupsTableClick);
  elements.masterDeleteButton.addEventListener("click", onMasterDeleteClick);
  elements.refreshBackupsButton.addEventListener("click", onRefreshClick);

  return {
    loadBackups: loadForCaller,
    setRefreshAvailability,
    destroy: () => {
      void unlistenPromise.then((unlisten) => unlisten());
      masterDelete.destroy();
      elements.backupsTable.removeEventListener("click", handleBackupsTableClick);
      elements.masterDeleteButton.removeEventListener("click", onMasterDeleteClick);
      elements.refreshBackupsButton.removeEventListener("click", onRefreshClick);
    },
  };
}
