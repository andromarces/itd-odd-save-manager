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

  const CANCELED = Symbol("canceled");
  type Canceled = typeof CANCELED;
  type Answer<T> = { ok: true; value: T } | { ok: false; error: unknown };

  let shownAccount: string | null = null;
  let busy = false;
  let refreshNeeded = false;
  let running = false;
  let activeRun: Promise<void> | null = null;
  let cancelRequest: (() => void) | null = null;

  function updateControls(): void {
    box.disabled = busy || shownAccount === null || shownAccount !== accountSelect.value;
  }

  // A newer event or a save can cancel the wait; a reply that arrives later is ignored.
  async function attempt<T>(request: Promise<T>): Promise<Answer<T> | Canceled> {
    let cancel: () => void = () => {};
    const canceled = new Promise<Canceled>((resolve) => {
      cancel = () => resolve(CANCELED);
    });
    cancelRequest = cancel;
    try {
      return await Promise.race([
        request.then(
          (value) => ({ ok: true as const, value }),
          (error) => ({ ok: false as const, error }),
        ),
        canceled,
      ]);
    } finally {
      if (cancelRequest === cancel) cancelRequest = null;
    }
  }

  // Keeps the selected account when the new list holds it; otherwise the first option is the
  // default. An unchanged list keeps its option elements, so an open list and focus stay undisturbed.
  function updateAccounts(accounts: SteamAccount[]): void {
    const selected = accountSelect.value;
    const unchanged =
      accountSelect.options.length === accounts.length &&
      accounts.every((account, index) => {
        const option = accountSelect.options[index];
        return option.value === account.id && option.text === `${account.name} (${account.id})`;
      });
    if (!unchanged) {
      accountSelect.replaceChildren(
        ...accounts.map(({ id, name }) => new Option(`${name} (${id})`, id)),
      );
      if (accounts.some(({ id }) => id === selected)) accountSelect.value = selected;
    }
    accountRow.hidden = accounts.length < 2;
    if (accountSelect.value !== selected) {
      shownAccount = null;
      updateControls();
    }
  }

  // Runs one pass at a time: account list, then the selected account state. A newer event repeats
  // the pass, and a save pauses the pass until its own refresh starts after the save.
  async function runRefresh(): Promise<void> {
    if (running) return activeRun ?? Promise.resolve();
    running = true;
    const run = (async () => {
      try {
        while (refreshNeeded && !busy) {
          refreshNeeded = false;
          const accounts = await attempt(invoke<SteamAccount[]>("get_steam_accounts"));
          if (accounts === CANCELED) continue;
          if (!accounts.ok) {
            shownAccount = null;
            showUnknown(accounts.error);
            updateControls();
            return;
          }
          updateAccounts(accounts.value);
          const account = accountSelect.value;
          if (!account) {
            shownAccount = null;
            updateControls();
            return;
          }
          const result = await attempt(invoke<SteamLaunch>("get_steam_launch", { account }));
          if (result === CANCELED) continue;
          if (!result.ok) {
            shownAccount = null;
            showUnknown(result.error);
            updateControls();
            return;
          }
          shownAccount = account;
          show(result.value);
          updateControls();
        }
      } finally {
        running = false;
        activeRun = null;
      }
    })();
    activeRun = run;
    return run;
  }

  function requestRefresh(): Promise<void> {
    refreshNeeded = true;
    cancelRequest?.();
    if (busy) return activeRun ?? Promise.resolve();
    return runRefresh();
  }

  async function save(): Promise<void> {
    if (busy) return;
    const account = shownAccount;
    if (account === null || account !== accountSelect.value) return;
    busy = true;
    cancelRequest?.();
    const enabled = box.checked;
    const restoreFocus = holdFocus(box);
    accountSelect.disabled = true;
    updateControls();
    try {
      const state = await safeInvoke<SteamLaunch>(
        "set_steam_launch",
        { account, enabled },
        {
          actionName: "change the Steam launch option",
          successLog: `Updated the Steam launch option: ${enabled ? "on" : "off"}`,
          alertOnError: true,
          onError: () => {
            shownAccount = null;
            updateControls();
          },
        },
      );
      if (state && accountSelect.value === account) {
        shownAccount = account;
        show(state);
      } else {
        shownAccount = null;
      }
      updateControls();
    } finally {
      busy = false;
      accountSelect.disabled = false;
      updateControls();
      restoreFocus();
      void requestRefresh();
    }
  }

  box.addEventListener("change", () => void save());
  accountSelect.addEventListener("change", () => {
    shownAccount = null;
    updateControls();
    void requestRefresh();
  });
  window.addEventListener("focus", () => void requestRefresh());
  updateControls();
  await requestRefresh();
}
