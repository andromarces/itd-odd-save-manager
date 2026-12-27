import { invoke } from "@tauri-apps/api/core";
import type { AppElements } from "./dom";
import type { SteamAccount, SteamLaunch } from "./types";
import { getInvokeErrorMessage, holdFocus, safeInvoke } from "./utils";

type SteamLaunchElements = Pick<
  AppElements,
  "steamLaunchCheck" | "steamLaunchHint" | "steamAccountRow" | "steamAccountSelect"
>;

const HINT =
  "Exit Steam before you change this. Clear it before you move, delete, or uninstall this app, or the game will not start from Steam. Steam shows the game as running until this app closes, so also select 'Close app when game exits'.";
const OTHER_COPY_HINT =
  "Steam starts another copy of this app. Exit Steam and select this to use this copy.";

/**
 * Sets up the checkbox for the Steam launch option of the game, and the choice of the Steam account
 * when there are several. Steam holds the only stored state, and an edit goes to the account whose
 * state shows. The checkbox stays disabled, with the reason as its hint, when that state cannot be
 * read.
 */
export async function setupSteamLaunch({
  steamLaunchCheck: box,
  steamLaunchHint: hint,
  steamAccountRow: accountRow,
  steamAccountSelect: accountSelect,
}: SteamLaunchElements): Promise<void> {
  function show(state: SteamLaunch): void {
    box.checked = state === "on";
    hint.textContent = state === "other_copy" ? OTHER_COPY_HINT : HINT;
  }

  function showUnknown(error: unknown): void {
    console.error("Failed to read the Steam launch option:", error);
    box.checked = false;
    hint.textContent = getInvokeErrorMessage(error);
  }

  let busy = false;
  let refreshPending = false;
  let loadId = 0;
  let accountsLoaded = false;
  let accountsPromise: Promise<boolean> | null = null;

  async function loadAccounts(): Promise<boolean> {
    if (accountsPromise) return accountsPromise;
    accountsPromise = (async () => {
      try {
        const accounts = await invoke<SteamAccount[]>("get_steam_accounts");
        accountSelect.replaceChildren(
          ...accounts.map(({ id, name }) => new Option(`${name} (${id})`, id)),
        );
        accountRow.hidden = accounts.length < 2;
        accountsLoaded = true;
        return true;
      } catch (error) {
        accountsLoaded = false;
        showUnknown(error);
        return false;
      } finally {
        accountsPromise = null;
      }
    })();
    return accountsPromise;
  }

  // Reads the launch state for `account` and updates the display only if `id` and the selected
  // account still match. Returns whether the display updated.
  async function readLaunch(account: string, id: number): Promise<boolean> {
    try {
      const state = await invoke<SteamLaunch>("get_steam_launch", { account });
      if (id !== loadId || accountSelect.value !== account) return false;
      show(state);
      return true;
    } catch (error) {
      if (id !== loadId || accountSelect.value !== account) return false;
      showUnknown(error);
      return false;
    }
  }

  async function load(): Promise<void> {
    if (busy) {
      refreshPending = true;
      return;
    }
    if (!accountsLoaded) {
      const ok = await loadAccounts();
      if (busy) {
        refreshPending = true;
        return;
      }
      if (!ok) {
        box.disabled = true;
        accountSelect.disabled = false;
        return;
      }
    }
    const account = accountSelect.value;
    if (!account) {
      box.disabled = true;
      accountSelect.disabled = false;
      return;
    }
    const id = ++loadId;
    const restoreFocus = holdFocus(accountSelect);
    box.disabled = true;
    accountSelect.disabled = true;
    const ok = await readLaunch(account, id);
    if (ok && id === loadId && !busy) box.disabled = false;
    if (id === loadId && !busy) {
      accountSelect.disabled = false;
      restoreFocus();
    }
  }

  async function save(): Promise<void> {
    if (busy) return;
    const account = accountSelect.value;
    if (!account) return;
    busy = true;
    loadId++;
    const enabled = box.checked;
    const restoreFocus = holdFocus(box);
    box.disabled = true;
    accountSelect.disabled = true;
    let failed = false;
    let readOk = false;
    try {
      const state = await safeInvoke<SteamLaunch>(
        "set_steam_launch",
        { account, enabled },
        {
          actionName: "change the Steam launch option",
          successLog: `Updated the Steam launch option: ${enabled ? "on" : "off"}`,
          alertOnError: true,
          onError: async () => {
            failed = true;
            readOk = await readLaunch(account, ++loadId);
          },
        },
      );
      if (state) {
        show(state);
        readOk = true;
      } else if (!failed) {
        readOk = await readLaunch(account, ++loadId);
      }
    } finally {
      busy = false;
      if (refreshPending) {
        refreshPending = false;
        await load();
      } else {
        box.disabled = !readOk;
        accountSelect.disabled = false;
      }
      restoreFocus();
    }
  }

  box.addEventListener("change", () => void save());
  accountSelect.addEventListener("change", () => void load());
  window.addEventListener("focus", () => void load());
  await load();
}
