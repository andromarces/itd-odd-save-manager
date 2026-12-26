import { formatDate, invokeAction, logActivity } from "../ui_utils";
import { listen } from "@tauri-apps/api/event";
import type { AppElements } from "./dom";
import type { BackupInfo } from "./types";
import {
  createBackupRow,
  createNoteRow,
  getBackupDisplayName,
  buildRestoreConfirmationMessage,
} from "./backups/render";
import { MasterDeleteController } from "./backups/dialog";

type BackupsElements = Pick<
  AppElements,
  | "refreshBackupsButton"
  | "backupsTable"
  | "backupsList"
  | "masterDeleteButton"
  | "masterDeleteDialog"
  | "masterDeleteForm"
  | "masterDeleteGameList"
  | "masterDeleteModeRadios"
  | "masterDeleteLockedRadios"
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
  let currentBackups: BackupInfo[] = [];
  let currentBackupsMap = new Map<string, BackupInfo>();
  const busyPaths = new Set<string>(); // An action runs.
  const awaitingReload = new Set<string>(); // Changed, and the table is older than the change.
  let loadInFlight: Promise<void> | null = null;
  let loadGeneration = 0;
  let pendingRefresh = false;
  let activeLoadCount = 0;
  let capturedButtonText: string | null = null;
  let buttonShouldBeEnabled = !elements.refreshBackupsButton.disabled;

  const masterDelete = new MasterDeleteController(elements, (isDeleted) => {
    forgetBackups(isDeleted);
    return loadBackups(true);
  });

  const unlistenPromise = listen("backups-updated", () => {
    void loadBackups();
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
   * Disables the refresh button when the first concurrent load begins.
   * Captures the pre-load text only once so overlapping loads share it.
   * The disabled state is not snapshotted here; releaseRefreshButton uses
   * buttonShouldBeEnabled, which setRefreshAvailability keeps current throughout.
   */
  function acquireRefreshButton(): void {
    if (activeLoadCount === 0) {
      capturedButtonText = elements.refreshBackupsButton.textContent;
      elements.refreshBackupsButton.disabled = true;
      elements.refreshBackupsButton.textContent = "Refreshing...";
    }
    activeLoadCount++;
  }

  /**
   * Re-enables the refresh button only after all concurrent loads have finished,
   * applying the current buttonShouldBeEnabled value rather than a pre-load snapshot.
   */
  function releaseRefreshButton(): void {
    activeLoadCount = Math.max(0, activeLoadCount - 1);
    if (activeLoadCount === 0) {
      elements.refreshBackupsButton.disabled = !buttonShouldBeEnabled;
      elements.refreshBackupsButton.textContent = capturedButtonText;
    }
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
   * active load clears shared state, preventing an abandoned request's cleanup
   * from clobbering a newer in-flight promise.
   *
   * The follow-up loadBackups() call in .finally() runs before releaseRefreshButton()
   * so its acquireRefreshButton() increments the count before the release decrements
   * it, keeping the button in the busy state for the full duration.
   */
  function loadBackups(force = false): Promise<void> {
    if (force) {
      loadGeneration++; // Invalidate any in-flight result
      loadInFlight = null; // Abandon deduplication so a fresh request starts
      pendingRefresh = false; // Force supersedes any queued follow-up
    }

    if (loadInFlight) {
      pendingRefresh = true; // Schedule a follow-up once the current load settles
      return loadInFlight;
    }

    const generation = ++loadGeneration;
    acquireRefreshButton();

    const promise: Promise<void> = (async () => {
      const backups = await invokeAction<BackupInfo[]>(
        "get_backups_command",
        undefined,
        "load backups",
        {
          onError: () => {
            if (generation !== loadGeneration) return;
            elements.backupsList.innerHTML =
              '<tr><td colspan="3" class="error">Failed to load backups</td></tr>';
          },
        },
      );

      if (generation !== loadGeneration) return;

      if (backups) {
        currentBackups = backups;
        currentBackupsMap = new Map(backups.map((b) => [b.path, b]));
        renderBackups(backups);
        logActivity(`Loaded ${backups.length} backups.`);
      }
      // After the render, so that no click on a stale row passes.
      awaitingReload.clear();
    })().finally(() => {
      if (loadInFlight === promise) {
        loadInFlight = null;
        if (pendingRefresh) {
          pendingRefresh = false;
          void loadBackups(); // acquireRefreshButton() runs before releaseRefreshButton() below
        }
      }
      releaseRefreshButton();
    });

    loadInFlight = promise;
    return promise;
  }

  /**
   * Updates whether the refresh button is enabled for a valid save path.
   * Defers the DOM update when a load is active so the busy state is not
   * overridden; the value is applied by releaseRefreshButton on completion.
   */
  function setRefreshAvailability(isEnabled: boolean): void {
    buttonShouldBeEnabled = isEnabled;
    if (activeLoadCount === 0) {
      elements.refreshBackupsButton.disabled = !isEnabled;
    }
  }

  /**
   * Reloads after a change to a backup. The backup stays ignored until a load
   * that started after the change succeeds or fails.
   */
  function reloadAfterChange(path: string): void {
    awaitingReload.add(path);
    void loadBackups(true);
  }

  /**
   * Removes deleted backups from the cached list, which a failed reload keeps.
   * The table rows are left to the reload.
   */
  function forgetBackups(isDeleted: (backup: BackupInfo) => boolean): void {
    currentBackups = currentBackups.filter((backup) => !isDeleted(backup));
    currentBackupsMap = new Map(currentBackups.map((backup) => [backup.path, backup]));
  }

  /**
   * Toggles the lock status of a backup.
   */
  async function toggleBackupLock(backup: BackupInfo): Promise<void> {
    const success = await invokeAction(
      "toggle_backup_lock_command",
      {
        backup_path: backup.path,
        locked: !backup.locked,
      },
      "toggle backup lock",
      { alertOnError: true },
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

    const success = await invokeAction(
      "set_backup_note_command",
      {
        backup_filename: backup.filename,
        note: newNote.trim() || null,
      },
      "set backup note",
      { alertOnError: true },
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

    const success = await invokeAction(
      "delete_backup_command",
      {
        backup_path: backup.path,
      },
      "delete backup",
      {
        successLog: `Deleted backup: ${backup.filename}`,
        alertOnError: true,
      },
    );

    if (success !== undefined) {
      forgetBackups((cached) => cached.path === backup.path);
      reloadAfterChange(backup.path);
    }
  }

  /**
   * Restores a selected backup after user confirmation.
   */
  async function restoreBackup(backup: BackupInfo): Promise<void> {
    const message = buildRestoreConfirmationMessage(backup);
    const confirmed = window.confirm(message);
    if (!confirmed) return;

    await invokeAction(
      "restore_backup_command",
      {
        backup_path: backup.path,
      },
      "restore backup",
      {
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

  const onMasterDeleteClick = () => masterDelete.open(currentBackups);
  const onRefreshClick = () => void loadBackups();

  elements.backupsTable.addEventListener("click", handleBackupsTableClick);
  elements.masterDeleteButton.addEventListener("click", onMasterDeleteClick);
  elements.refreshBackupsButton.addEventListener("click", onRefreshClick);

  return {
    loadBackups,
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
