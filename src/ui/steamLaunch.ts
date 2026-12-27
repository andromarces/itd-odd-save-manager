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

  let busy = false;
  let refreshNeeded = false;
  let running = false;
  let activeRun: Promise<void> | null = null;
  let cancelRequest: (() => void) | null = null;
  let readAccount: string | null = null;
  let restoreReadFocus: (() => void) | null = null;

  // A newer event can cancel the wait; a reply that arrives later is ignored.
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
  }

  // Runs one refresh at a time: account list, then selected account state. An event during a request
  // makes its result stale, so the pass repeats. A save pauses the runner and runs it again after
  // the save and its alert.
  async function runRefresh(): Promise<void> {
    if (running) return activeRun ?? Promise.resolve();
    running = true;
    const run = (async () => {
      try {
        while (refreshNeeded && !busy) {
          refreshNeeded = false;
          const accounts = await attempt(invoke<SteamAccount[]>("get_steam_accounts"));
          if (accounts === CANCELED) continue;
          if (refreshNeeded) continue;
          if (!accounts.ok) {
            box.disabled = true;
            accountSelect.disabled = false;
            showUnknown(accounts.error);
            return;
          }
          updateAccounts(accounts.value);
          const account = accountSelect.value;
          if (!account) {
            box.disabled = true;
            accountSelect.disabled = false;
            return;
          }
          if (!restoreReadFocus) restoreReadFocus = holdFocus(accountSelect);
          box.disabled = true;
          accountSelect.disabled = true;
          readAccount = account;
          const result = await attempt(invoke<SteamLaunch>("get_steam_launch", { account }));
          readAccount = null;
          if (result === CANCELED || refreshNeeded) {
            if (busy && restoreReadFocus) {
              restoreReadFocus();
              restoreReadFocus = null;
            }
            continue;
          }
          if (result.ok) {
            show(result.value);
            box.disabled = false;
          } else {
            showUnknown(result.error);
            box.disabled = true;
          }
          accountSelect.disabled = false;
          restoreReadFocus();
          restoreReadFocus = null;
        }
      } finally {
        if (restoreReadFocus) {
          restoreReadFocus();
          restoreReadFocus = null;
        }
        running = false;
        activeRun = null;
      }
    })();
    activeRun = run;
    return run;
  }

  function requestRefresh(): Promise<void> {
    refreshNeeded = true;
    if (readAccount !== null && accountSelect.value !== readAccount) cancelRequest?.();
    if (busy) return activeRun ?? Promise.resolve();
    return runRefresh();
  }

  async function save(): Promise<void> {
    if (busy) return;
    const account = accountSelect.value;
    if (!account) return;
    busy = true;
    cancelRequest?.();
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
            const result = await attempt(invoke<SteamLaunch>("get_steam_launch", { account }));
            if (result === CANCELED || accountSelect.value !== account) return;
            if (result.ok) {
              show(result.value);
              readOk = true;
            } else {
              showUnknown(result.error);
            }
          },
        },
      );
      if (state) {
        if (accountSelect.value === account) {
          show(state);
          readOk = true;
        }
      } else if (!failed) {
        const result = await attempt(invoke<SteamLaunch>("get_steam_launch", { account }));
        if (result !== CANCELED && accountSelect.value === account) {
          if (result.ok) {
            show(result.value);
            readOk = true;
          } else {
            showUnknown(result.error);
          }
        }
      }
    } finally {
      busy = false;
      if (refreshNeeded) {
        await runRefresh();
      } else {
        box.disabled = !readOk;
        accountSelect.disabled = false;
      }
      restoreFocus();
    }
  }

  box.addEventListener("change", () => void save());
  accountSelect.addEventListener("change", () => void requestRefresh());
  window.addEventListener("focus", () => void requestRefresh());
  await requestRefresh();
}
