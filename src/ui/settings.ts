import { invoke } from "@tauri-apps/api/core";
import { logActivity, safeInvoke, withBusyButton } from "./utils";
import { showSettings, type AppElements } from "./dom";
import type { AppConfig } from "./types";

type SettingsElements = Pick<
  AppElements,
  "launchGameButton" | "autoLaunchCheck" | "autoCloseCheck" | "maxBackupsInput"
>;

export interface SettingsFeature {
  destroy: () => void;
}

/**
 * Sets up the game launcher and settings feature.
 */
export function setupSettingsFeature(elements: SettingsElements): SettingsFeature {
  let saveQueue = Promise.resolve();
  let pendingSaves = 0;
  let limitTyped = false; // Text was typed in the limit field after the last save started.
  let skippedLimit: string | null = null; // Backend limit that a restore left out for a draft.

  /**
   * Shows `config` in the controls, or the unknown state for `null`. A limit that
   * is being typed stays.
   */
  function showControls(config: AppConfig | null): void {
    // A task that was queued during the read holds newer control values.
    if (pendingSaves > 1) return;
    const limit = showSettings(elements, config);
    // Without focus, a draft either fired `change`, which queued a task, or ended unchanged.
    if (limitTyped && document.activeElement === elements.maxBackupsInput) {
      skippedLimit = limit;
    } else {
      elements.maxBackupsInput.value = limit;
    }
  }

  /**
   * Shows the settings that the running backend uses, as `get_config` returns
   * them, without a second alert or log entry. A save that fails can still change
   * a part of them.
   */
  async function showStoredSettings(): Promise<void> {
    let config: AppConfig | null = null;
    try {
      config = await invoke<AppConfig>("get_config");
    } catch (error) {
      console.error("Failed to read the stored settings:", error);
    }
    showControls(config);
  }

  /**
   * Reads the settings again for an edit of unknown controls. Nothing is saved:
   * the controls hold no saved value to combine with the edit.
   */
  async function readUnknownSettings(): Promise<void> {
    const config = await safeInvoke<AppConfig>("get_config", undefined, {
      actionName: "save game settings",
      alertOnError: true,
    });
    showControls(config ?? null);
  }

  /**
   * Runs `task` after the earlier saves and reads.
   */
  function enqueue(task: () => Promise<void>): void {
    pendingSaves++;
    saveQueue = saveQueue.then(async () => {
      await task();
      pendingSaves--;
    });
  }

  /**
   * Saves the game settings. Saves run one at a time in the order of the edits,
   * and only the last pending save restores the controls after a failure. Unknown
   * controls are never saved.
   */
  function saveGameSettings(): void {
    limitTyped = false;
    skippedLimit = null;
    if (elements.maxBackupsInput.hasAttribute("data-unknown")) {
      enqueue(readUnknownSettings);
      return;
    }

    const autoLaunch = elements.autoLaunchCheck.checked;
    const autoClose = elements.autoCloseCheck.checked;

    const rawMax = Math.trunc(elements.maxBackupsInput.valueAsNumber);
    const maxBackups = isNaN(rawMax) ? 100 : Math.max(0, rawMax);
    elements.maxBackupsInput.value = String(maxBackups);

    enqueue(async () => {
      const success = await safeInvoke(
        "set_game_settings",
        {
          auto_launch_game: autoLaunch,
          auto_close: autoClose,
          max_backups_per_game: maxBackups,
        },
        {
          actionName: "save game settings",
          successLog: `Updated game settings: Auto-Launch=${autoLaunch}, Auto-Close=${autoClose}, Max-Backups=${maxBackups}`,
          alertOnError: true,
        },
      );
      if (success === undefined && pendingSaves === 1) await showStoredSettings();
    });
  }

  /**
   * Marks the limit field as holding typed text.
   */
  function handleLimitInput(): void {
    limitTyped = true;
  }

  /**
   * Ends a draft that fired no `change` event, which a browser fires before
   * `blur`. A window that loses focus keeps the field focused, and the draft.
   */
  function handleLimitBlur(): void {
    if (skippedLimit === null || document.activeElement === elements.maxBackupsInput) return;
    elements.maxBackupsInput.value = skippedLimit;
    skippedLimit = null;
  }

  /**
   * Launches the game via the backend command.
   */
  async function launchGame(): Promise<void> {
    logActivity("Launching game...");

    await withBusyButton(elements.launchGameButton, "Launching...", () =>
      safeInvoke("launch_game", undefined, {
        actionName: "launch game",
        successLog: "Game launch command sent.",
        alertOnError: true,
      }),
    );
  }

  /**
   * Handles the launch game button click.
   */
  function handleLaunchGameClick(): void {
    void launchGame();
  }

  elements.launchGameButton.addEventListener("click", handleLaunchGameClick);
  elements.autoLaunchCheck.addEventListener("change", saveGameSettings);
  elements.autoCloseCheck.addEventListener("change", saveGameSettings);
  elements.maxBackupsInput.addEventListener("change", saveGameSettings);
  elements.maxBackupsInput.addEventListener("input", handleLimitInput);
  elements.maxBackupsInput.addEventListener("blur", handleLimitBlur);

  return {
    destroy: () => {
      elements.launchGameButton.removeEventListener("click", handleLaunchGameClick);
      elements.autoLaunchCheck.removeEventListener("change", saveGameSettings);
      elements.autoCloseCheck.removeEventListener("change", saveGameSettings);
      elements.maxBackupsInput.removeEventListener("change", saveGameSettings);
      elements.maxBackupsInput.removeEventListener("input", handleLimitInput);
      elements.maxBackupsInput.removeEventListener("blur", handleLimitBlur);
    },
  };
}
