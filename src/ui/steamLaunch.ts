import { invoke } from "@tauri-apps/api/core";
import type { AppElements } from "./dom";
import type { SteamLaunch } from "./types";
import { getInvokeErrorMessage, holdFocus, safeInvoke } from "./utils";

type SteamLaunchElements = Pick<AppElements, "steamLaunchCheck" | "steamLaunchHint">;

const HINT =
  "Exit Steam before you change this. Clear it before you move, delete, or uninstall this app, or the game will not start from Steam.";
const OTHER_COPY_HINT =
  "Steam starts another copy of this app. Exit Steam and select this to use this copy.";

/**
 * Sets up the checkbox for the Steam launch option of the game. Steam holds the only stored state.
 * The checkbox stays disabled, with the reason as its hint, when that state cannot be read.
 */
export async function setupSteamLaunch({
  steamLaunchCheck: box,
  steamLaunchHint: hint,
}: SteamLaunchElements): Promise<void> {
  function show(state: SteamLaunch): void {
    box.checked = state === "on";
    hint.textContent = state === "other_copy" ? OTHER_COPY_HINT : HINT;
  }

  async function save(): Promise<void> {
    const enabled = box.checked;
    const restoreFocus = holdFocus(box);
    box.disabled = true;
    const state = await safeInvoke<SteamLaunch>(
      "set_steam_launch",
      { enabled },
      {
        actionName: "change the Steam launch option",
        successLog: `Updated the Steam launch option: ${enabled ? "on" : "off"}`,
        alertOnError: true,
        onError: () => (box.checked = !enabled),
      },
    );
    if (state) show(state);
    box.disabled = false;
    restoreFocus();
  }

  box.addEventListener("change", () => void save());
  try {
    show(await invoke<SteamLaunch>("get_steam_launch"));
    box.disabled = false;
  } catch (error) {
    console.error("Failed to read the Steam launch option:", error);
    hint.textContent = getInvokeErrorMessage(error);
  }
}
