import { invoke } from "@tauri-apps/api/core";
import { invokeAction, logActivity } from "../ui_utils";
import type { AppElements } from "./dom";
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

  /**
   * Shows the settings that the running backend uses, as `get_config` returns
   * them, without a second alert or log entry. A save that fails can still change
   * a part of them. A limit that differs from the submitted one is being typed,
   * so it stays, and its change event saves it.
   */
  async function showStoredSettings(submittedLimit: string): Promise<void> {
    try {
      const config = await invoke<AppConfig>("get_config");
      // A save that was queued during the read holds newer control values.
      if (pendingSaves > 1) return;
      elements.autoLaunchCheck.checked = config.auto_launch_game;
      elements.autoCloseCheck.checked = config.auto_close;
      if (elements.maxBackupsInput.value === submittedLimit) {
        elements.maxBackupsInput.value = String(config.max_backups_per_game);
      }
    } catch (error) {
      console.error("Failed to read the stored settings:", error);
    }
  }

  /**
   * Saves the game settings. Saves run one at a time in the order of the edits,
   * and only the last pending save restores the controls after a failure.
   */
  function saveGameSettings(): void {
    const autoLaunch = elements.autoLaunchCheck.checked;
    const autoClose = elements.autoCloseCheck.checked;

    const rawMax = Math.trunc(elements.maxBackupsInput.valueAsNumber);
    const maxBackups = isNaN(rawMax) ? 100 : Math.max(0, rawMax);
    const submittedLimit = String(maxBackups);
    elements.maxBackupsInput.value = submittedLimit;

    pendingSaves++;
    saveQueue = saveQueue.then(async () => {
      const success = await invokeAction(
        "set_game_settings",
        {
          auto_launch_game: autoLaunch,
          auto_close: autoClose,
          max_backups_per_game: maxBackups,
        },
        "save game settings",
        {
          successLog: `Updated game settings: Auto-Launch=${autoLaunch}, Auto-Close=${autoClose}, Max-Backups=${maxBackups}`,
          alertOnError: true,
        },
      );
      if (success === undefined && pendingSaves === 1) await showStoredSettings(submittedLimit);
      pendingSaves--;
    });
  }

  /**
   * Launches the game via the backend command.
   */
  async function launchGame(): Promise<void> {
    logActivity("Launching game...");

    await invokeAction("launch_game", undefined, "launch game", {
      successLog: "Game launch command sent.",
      alertOnError: true,
    });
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

  return {
    destroy: () => {
      elements.launchGameButton.removeEventListener("click", handleLaunchGameClick);
      elements.autoLaunchCheck.removeEventListener("change", saveGameSettings);
      elements.autoCloseCheck.removeEventListener("change", saveGameSettings);
      elements.maxBackupsInput.removeEventListener("change", saveGameSettings);
    },
  };
}
