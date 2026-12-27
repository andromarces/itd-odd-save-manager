import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { renderAppShell } from "./dom";
import { setupSteamLaunch } from "./steamLaunch";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const ONE = [{ id: "1", name: "First" }];
const TWO = [...ONE, { id: "2", name: "Second" }];
const THREE = [...TWO, { id: "3", name: "Third" }];

/**
 * Answers the commands from a list of accounts and one launch state per account. An `Error` rejects
 * with its message.
 */
function stubBackend(accounts: unknown, states: Record<string, string | Error>): void {
  const answer = (value: unknown) =>
    value instanceof Error ? Promise.reject(value.message) : Promise.resolve(value);
  vi.mocked(invoke).mockImplementation((command: string, args?: unknown) => {
    const { account } = (args ?? {}) as { account: string };
    return answer(command === "get_steam_accounts" ? accounts : states[account]);
  });
}

const focusListeners: EventListener[] = [];

/**
 * Moves a focused element out of the document and back, as a browser drops focus from a disabled
 * control.
 */
function dropFocus(element: HTMLElement): void {
  const parent = element.parentNode;
  const next = element.nextSibling;
  if (!parent) return;
  element.remove();
  parent.insertBefore(element, next);
}

describe("setupSteamLaunch", () => {
  beforeEach(() => {
    vi.stubGlobal("alert", vi.fn());
    vi.spyOn(console, "error").mockImplementation(() => {});
    const addEventListener = window.addEventListener.bind(window);
    vi.spyOn(window, "addEventListener").mockImplementation((type, listener, options) => {
      if (type === "focus") focusListeners.push(listener as EventListener);
      return addEventListener(type, listener, options);
    });
    document.body.innerHTML = '<div id="app"></div>';
  });

  afterEach(() => {
    for (const listener of focusListeners.splice(0)) window.removeEventListener("focus", listener);
    vi.mocked(invoke).mockReset();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  // Requirement: the checkbox shows the state that Steam holds, and one account needs no choice.
  // The only check of the first read.
  it.each([
    ["on", true, "Exit Steam"],
    ["off", false, "Exit Steam"],
    ["other_copy", false, "another copy"],
  ])("shows the state %s", async (state, checked, hint) => {
    stubBackend(ONE, { 1: state });
    const elements = renderAppShell();
    expect(elements.steamLaunchCheck.disabled).toBe(true);

    await setupSteamLaunch(elements);

    expect(elements.steamLaunchCheck.disabled).toBe(false);
    expect(elements.steamLaunchCheck.checked).toBe(checked);
    expect(elements.steamLaunchHint.textContent).toContain(hint);
    expect(elements.steamAccountRow.hidden).toBe(true);
  });

  // Requirement: without a readable state, no edit is possible and the reason shows, with no alert
  // at each start. The other tests of one account have a readable state.
  it.each([
    ["the accounts", new Error("Steam was not found"), {}],
    ["the state", ONE, { 1: new Error("Steam was not found") }],
  ])("stays disabled with the reason when %s cannot be read", async (_, accounts, states) => {
    stubBackend(accounts, states);
    const elements = renderAppShell();

    await setupSteamLaunch(elements);

    expect(elements.steamLaunchCheck.disabled).toBe(true);
    expect(elements.steamLaunchHint.textContent).toBe("Steam was not found");
    expect(alert).not.toHaveBeenCalled();
  });

  // Requirement: with several accounts, the user selects one, and an edit goes to the account whose
  // state shows. The only check of more than one account.
  it("shows and edits the selected account", async () => {
    stubBackend(TWO, { 1: "on", 2: new Error("No settings for the game") });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    expect(elements.steamAccountRow.hidden).toBe(false);
    expect([...select.options].map((o) => o.text)).toEqual(["First (1)", "Second (2)"]);
    expect(box.checked).toBe(true);

    select.value = "2";
    select.dispatchEvent(new Event("change"));
    await vi.waitFor(() =>
      expect(elements.steamLaunchHint.textContent).toBe("No settings for the game"),
    );
    expect(box.checked).toBe(false);
    expect(box.disabled).toBe(true);
    expect(select.disabled).toBe(false);

    stubBackend(TWO, { 2: "off" });
    select.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    box.click();
    expect(invoke).toHaveBeenLastCalledWith("set_steam_launch", { account: "2", enabled: true });
  });

  // Requirement: an edit blocks a second edit and a change of the account, and shows the state that
  // Steam then has. The only check of a successful edit.
  it("sends an edit and shows the returned state", async () => {
    stubBackend(ONE, { 1: "other_copy" });
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);
    let finish = (_state: string): void => {};
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "get_steam_launch") return Promise.resolve("on");
      if (command === "set_steam_launch")
        return new Promise((resolve) => {
          finish = resolve;
        });
      return Promise.resolve(ONE);
    });

    box.focus();
    box.click();
    expect(invoke).toHaveBeenLastCalledWith("set_steam_launch", { account: "1", enabled: true });
    expect(box.disabled).toBe(true);
    expect(elements.steamAccountSelect.disabled).toBe(true);

    finish("on");
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(elements.steamAccountSelect.disabled).toBe(false);
    expect(box.checked).toBe(true);
    expect(elements.steamLaunchHint.textContent).not.toContain("another copy");
    expect(document.activeElement).toBe(box);
  });

  // Requirement: a manual Steam edit shows after the window gets focus, and a failed read can
  // recover without changing the selected account.
  it("reads the state again when the window gets focus", async () => {
    stubBackend(TWO, { 1: new Error("Start the game once from Steam, then try again."), 2: "on" });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    expect(box.disabled).toBe(true);
    expect(select.value).toBe("1");

    stubBackend(TWO, { 1: "off", 2: "on" });
    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(box.checked).toBe(false);
    expect(select.value).toBe("1");
  });

  // Requirement: a focus refresh does not disturb a pending change.
  it("does not refresh while a change is pending", async () => {
    stubBackend(ONE, { 1: "off" });
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);

    let finish = (_state: string): void => {};
    vi.mocked(invoke).mockImplementation((command: string, args?: unknown) => {
      const { account } = (args ?? {}) as { account: string };
      if (command === "set_steam_launch") return new Promise((resolve) => (finish = resolve));
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      return Promise.resolve(account === "1" ? "on" : "off");
    });

    box.click();
    expect(box.disabled).toBe(true);
    expect(elements.steamAccountSelect.disabled).toBe(true);
    const readCallsBefore = vi
      .mocked(invoke)
      .mock.calls.filter((c) => c[0] === "get_steam_launch").length;
    window.dispatchEvent(new Event("focus"));
    // The pending change keeps control and no read starts.
    expect(box.disabled).toBe(true);
    expect(elements.steamAccountSelect.disabled).toBe(true);
    expect(vi.mocked(invoke).mock.calls.filter((c) => c[0] === "get_steam_launch").length).toBe(
      readCallsBefore,
    );

    finish("on");
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(box.checked).toBe(true);
  });

  // Requirement: focus during a delayed successful save runs one refresh after the save ends, and
  // several focus events during that save still cause one refresh.
  it("runs one refresh after a save that receives focus while pending", async () => {
    stubBackend(ONE, { 1: "on" });
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(true);

    let finish = (_state: string): void => {};
    let reads = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "set_steam_launch")
        return new Promise((resolve) => {
          finish = resolve;
        });
      if (command === "get_steam_launch") {
        reads++;
        return Promise.resolve("off");
      }
      return Promise.resolve(ONE);
    });

    box.click();
    expect(box.disabled).toBe(true);
    window.dispatchEvent(new Event("focus"));
    window.dispatchEvent(new Event("focus"));
    expect(reads).toBe(0);
    expect(box.disabled).toBe(true);

    finish("on");
    await vi.waitFor(() => expect(reads).toBe(1));
    await vi.waitFor(() => expect(box.checked).toBe(false));
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(reads).toBe(1);
  });

  // Requirement: focus during the refresh after a failed save runs one newer refresh, whether the
  // stale reply would have succeeded or failed.
  it.each(["other_copy", new Error("The Steam settings file cannot be read.")])(
    "runs one refresh after focus during the failed-save refresh (%s)",
    async (recovery) => {
      stubBackend(ONE, { 1: "on" });
      const elements = renderAppShell();
      const box = elements.steamLaunchCheck;
      await setupSteamLaunch(elements);
      expect(box.checked).toBe(true);

      let finishRecovery: (value: unknown) => void = () => {};
      let reads = 0;
      vi.mocked(invoke).mockImplementation((command: string) => {
        if (command === "get_steam_accounts") return Promise.resolve(ONE);
        if (command === "set_steam_launch")
          return Promise.reject(
            "The Steam settings file changed while this app was reading it. Try again.",
          );
        if (command === "get_steam_launch") {
          reads++;
          if (reads === 1)
            return new Promise((resolve, reject) => {
              finishRecovery = (value) =>
                value instanceof Error ? reject(value.message) : resolve(value as string);
            });
          return Promise.resolve("off");
        }
        return Promise.resolve(ONE);
      });

      box.click();
      await vi.waitFor(() => expect(reads).toBe(1));
      window.dispatchEvent(new Event("focus"));
      window.dispatchEvent(new Event("focus"));
      expect(reads).toBe(1);

      finishRecovery(recovery);
      await vi.waitFor(() => expect(reads).toBe(2), { timeout: 3000 });
      await vi.waitFor(() => expect(box.disabled).toBe(false));
      expect(reads).toBe(2);
      expect(box.checked).toBe(false);
      expect(elements.steamLaunchHint.textContent).toContain("Exit Steam");
      expect(alert).toHaveBeenCalledWith(
        expect.stringContaining("The Steam settings file changed while this app was reading it."),
      );
    },
  );

  // Requirement: focus while the failed-save error alert is open coalesces into one full refresh
  // after the alert closes.
  it("runs one refresh after focus while the save error alert is open", async () => {
    stubBackend(ONE, { 1: "on" });
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(true);

    let reads = 0;
    let alerts = 0;
    vi.mocked(alert).mockImplementation(() => {
      alerts++;
      window.dispatchEvent(new Event("focus"));
      window.dispatchEvent(new Event("focus"));
    });
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "set_steam_launch")
        return Promise.reject(
          "The Steam settings file changed while this app was reading it. Try again.",
        );
      if (command === "get_steam_launch") {
        reads++;
        return Promise.resolve("on");
      }
      return Promise.resolve(ONE);
    });

    box.click();
    await vi.waitFor(() => expect(reads).toBe(1), { timeout: 3000 });
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(alerts).toBe(1);
    expect(reads).toBe(1);
    expect(box.checked).toBe(true);
    expect(alert).toHaveBeenCalledWith(
      expect.stringContaining("The Steam settings file changed while this app was reading it."),
    );
  });

  // Requirement: an old reply for one account does not overwrite the account that is selected now.
  it("ignores a stale account reply after the selection changes", async () => {
    stubBackend(TWO, { 1: "on", 2: "on" });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(true);

    let finishOld: (value: string) => void = () => {};
    vi.mocked(invoke).mockImplementation((command: string, args?: unknown) => {
      const { account } = (args ?? {}) as { account: string };
      if (command === "get_steam_accounts") return Promise.resolve(TWO);
      if (command === "get_steam_launch" && account === "1")
        return new Promise((resolve) => {
          finishOld = resolve;
        });
      if (command === "get_steam_launch") return Promise.resolve("off");
      return Promise.resolve(TWO);
    });

    select.value = "1";
    select.dispatchEvent(new Event("change"));
    select.value = "2";
    select.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(box.checked).toBe(false));

    finishOld("on");
    await Promise.resolve();
    await Promise.resolve();
    expect(box.checked).toBe(false);
    expect(select.value).toBe("2");
  });

  // Requirement: focus before the account list resolves does not send an empty account id.
  it("does not read launch state with an empty account while accounts are loading", async () => {
    const finishAccounts: Array<(value: unknown) => void> = [];
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts")
        return new Promise((resolve) => {
          finishAccounts.push(resolve);
        });
      return Promise.resolve("off");
    });
    const elements = renderAppShell();
    const pending = setupSteamLaunch(elements);

    window.dispatchEvent(new Event("focus"));
    await Promise.resolve();
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith("get_steam_launch", { account: "" });
    expect(finishAccounts).toHaveLength(1);

    finishAccounts[0](ONE);
    await vi.waitFor(() => expect(finishAccounts).toHaveLength(2));
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith("get_steam_launch", { account: "" });

    finishAccounts[1](ONE);
    await pending;
    await vi.waitFor(() => expect(elements.steamLaunchCheck.disabled).toBe(false));
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith("get_steam_launch", { account: "" });
  });

  // Requirement: after a failed account list, focus reads the list again and no request uses an
  // empty account id.
  it("retries loading accounts on focus after the account list failed", async () => {
    stubBackend(new Error("Steam was not found"), {});
    const elements = renderAppShell();
    await setupSteamLaunch(elements);
    expect(elements.steamLaunchCheck.disabled).toBe(true);

    stubBackend(ONE, { 1: "off" });
    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(elements.steamLaunchCheck.disabled).toBe(false));
    expect(elements.steamLaunchCheck.checked).toBe(false);
    expect(elements.steamAccountSelect.value).toBe("1");
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith("get_steam_launch", { account: "" });
  });

  // Requirement: focus during the first account list request causes one new account list request
  // when the older request fails, then reads the selected account state.
  it("retries the account list once when focus arrives during the first failed request", async () => {
    let finishAccounts: (error: Error) => void = () => {};
    let accountCalls = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") {
        accountCalls++;
        if (accountCalls === 1)
          return new Promise((_resolve, reject) => {
            finishAccounts = reject;
          });
        return Promise.resolve(ONE);
      }
      if (command === "get_steam_launch") return Promise.resolve("off");
      return Promise.resolve(ONE);
    });
    const elements = renderAppShell();
    const pending = setupSteamLaunch(elements);
    await vi.waitFor(() => expect(accountCalls).toBe(1));
    window.dispatchEvent(new Event("focus"));
    finishAccounts(new Error("Steam was not found"));
    await pending;
    await vi.waitFor(() => expect(accountCalls).toBe(2));
    await vi.waitFor(() => expect(elements.steamLaunchCheck.disabled).toBe(false));
    expect(elements.steamLaunchCheck.checked).toBe(false);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("get_steam_launch", { account: "1" });
    expect(accountCalls).toBe(2);
  });

  // Requirement: focus during a retried account list request causes one new account list request
  // when that retry fails, then reads the selected account state.
  it("retries the account list once when focus arrives during a failed retry", async () => {
    let finishRetry: (error: Error) => void = () => {};
    let accountCalls = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") {
        accountCalls++;
        if (accountCalls === 1) return Promise.reject("Steam was not found");
        if (accountCalls === 2)
          return new Promise((_resolve, reject) => {
            finishRetry = reject;
          });
        return Promise.resolve(ONE);
      }
      if (command === "get_steam_launch") return Promise.resolve("off");
      return Promise.resolve(ONE);
    });
    const elements = renderAppShell();
    await setupSteamLaunch(elements);
    expect(elements.steamLaunchCheck.disabled).toBe(true);
    expect(accountCalls).toBe(1);

    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(accountCalls).toBe(2));
    window.dispatchEvent(new Event("focus"));
    finishRetry(new Error("Steam was not found"));
    await vi.waitFor(() => expect(accountCalls).toBe(3));
    await vi.waitFor(() => expect(elements.steamLaunchCheck.disabled).toBe(false));
    expect(elements.steamLaunchCheck.checked).toBe(false);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("get_steam_launch", { account: "1" });
    expect(accountCalls).toBe(3);
  });

  // Requirement: a focus event reads the account list again, shows an added account, and keeps the
  // selected account when the new list still holds it.
  it("reads the account list on focus and keeps the selected account", async () => {
    stubBackend(TWO, { 1: "off", 2: "on" });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    select.value = "2";
    select.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(box.checked).toBe(true));

    let listCalls = 0;
    vi.mocked(invoke).mockImplementation((command: string, args?: unknown) => {
      const { account } = (args ?? {}) as { account?: string };
      if (command === "get_steam_accounts") {
        listCalls++;
        return Promise.resolve(THREE);
      }
      if (command === "get_steam_launch") return Promise.resolve(account === "2" ? "on" : "off");
      return Promise.resolve(TWO);
    });

    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(listCalls).toBe(1));
    await vi.waitFor(() =>
      expect([...select.options].map((o) => o.text)).toEqual([
        "First (1)",
        "Second (2)",
        "Third (3)",
      ]),
    );
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(select.value).toBe("2");
    expect(elements.steamAccountRow.hidden).toBe(false);
    expect(box.checked).toBe(true);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("get_steam_launch", { account: "2" });
  });

  // Requirement: focus during a list request makes that success stale, so a newer list read runs and
  // its options show.
  it("reads the account list again when focus arrives during a successful list read", async () => {
    stubBackend(ONE, { 1: "off" });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    expect(box.disabled).toBe(false);

    let finishList: (accounts: unknown) => void = () => {};
    let listCalls = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") {
        listCalls++;
        if (listCalls === 1)
          return new Promise((resolve) => {
            finishList = resolve;
          });
        return Promise.resolve(THREE);
      }
      if (command === "get_steam_launch") return Promise.resolve("off");
      return Promise.resolve(ONE);
    });

    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(listCalls).toBe(1));
    window.dispatchEvent(new Event("focus"));
    finishList(TWO);
    await vi.waitFor(() => expect(listCalls).toBe(2));
    await vi.waitFor(() =>
      expect([...select.options].map((o) => o.text)).toEqual([
        "First (1)",
        "Second (2)",
        "Third (3)",
      ]),
    );
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(select.value).toBe("1");
  });

  // Requirement: when the selected account disappears from the list read, the selected account falls
  // back to the first account of the new list.
  it("falls back to the first account when the selected account disappears", async () => {
    stubBackend(TWO, { 1: "off", 2: "on" });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    select.value = "2";
    select.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(box.checked).toBe(true));

    vi.mocked(invoke).mockImplementation((command: string, args?: unknown) => {
      const { account } = (args ?? {}) as { account?: string };
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "get_steam_launch") return Promise.resolve(account === "1" ? "off" : "on");
      return Promise.resolve(ONE);
    });

    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect([...select.options].map((o) => o.text)).toEqual(["First (1)"]));
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(select.value).toBe("1");
    expect(box.checked).toBe(false);
    expect(elements.steamAccountRow.hidden).toBe(true);
  });

  // Requirement: a reply to a read that started before an edit does not change the display after the
  // edit completes.
  it("ignores a read reply that arrives after an edit", async () => {
    stubBackend(ONE, { 1: "off" });
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(false);

    let finishOldRead: (value: string) => void = () => {};
    let reads = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "get_steam_launch") {
        reads++;
        if (reads === 1)
          return new Promise((resolve) => {
            finishOldRead = resolve;
          });
        return Promise.resolve("on");
      }
      if (command === "set_steam_launch") return Promise.resolve("on");
      return Promise.resolve(ONE);
    });

    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(reads).toBe(1));
    box.checked = true;
    box.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    await vi.waitFor(() => expect(reads).toBe(2));
    expect(box.checked).toBe(true);

    finishOldRead("off");
    await Promise.resolve();
    await Promise.resolve();
    expect(box.checked).toBe(true);
  });

  // Requirement: a focus refresh keeps the controls usable, and a click during it saves the shown
  // account while the focus refresh reply is ignored.
  it("saves the shown account when clicked during a focus refresh", async () => {
    stubBackend(ONE, { 1: "on" });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(true);
    expect(box.disabled).toBe(false);

    let refreshRead: (value: string) => void = () => {};
    let reads = 0;
    vi.mocked(invoke).mockImplementation((command: string, args?: unknown) => {
      const { account, enabled } = (args ?? {}) as { account?: string; enabled?: boolean };
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "get_steam_launch") {
        reads++;
        if (reads === 1)
          return new Promise((resolve) => {
            refreshRead = resolve;
          });
        return Promise.resolve(account === "1" ? "off" : "on");
      }
      if (command === "set_steam_launch") return Promise.resolve(enabled === false ? "off" : "on");
      return Promise.resolve(ONE);
    });

    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(reads).toBe(1));
    expect(box.disabled).toBe(false);
    expect(select.disabled).toBe(false);

    box.click();
    expect(invoke).toHaveBeenLastCalledWith("set_steam_launch", { account: "1", enabled: false });

    refreshRead("on");
    await vi.waitFor(() => expect(reads).toBe(2));
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(box.checked).toBe(false);
    expect(select.disabled).toBe(false);
  });

  // Requirement: account selection disables the checkbox until the state of the selected account
  // arrives, and no save is possible in between.
  it("disables the checkbox after account selection until the new state arrives", async () => {
    stubBackend(TWO, { 1: "on", 2: "off" });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(true);
    expect(box.disabled).toBe(false);

    let finishList: (accounts: unknown) => void = () => {};
    let finishState: (state: string) => void = () => {};
    let stateCalls = 0;
    let saveCalls = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts")
        return new Promise((resolve) => {
          finishList = resolve;
        });
      if (command === "get_steam_launch") {
        stateCalls++;
        return new Promise((resolve) => {
          finishState = resolve;
        });
      }
      if (command === "set_steam_launch") {
        saveCalls++;
        return Promise.resolve("off");
      }
      return Promise.resolve(TWO);
    });

    select.value = "2";
    select.dispatchEvent(new Event("change"));
    expect(box.disabled).toBe(true);
    expect(select.disabled).toBe(false);

    box.dispatchEvent(new Event("change"));
    expect(saveCalls).toBe(0);

    finishList(TWO);
    await vi.waitFor(() => expect(stateCalls).toBe(1));
    expect(box.disabled).toBe(true);
    box.dispatchEvent(new Event("change"));
    expect(saveCalls).toBe(0);

    finishState("off");
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(box.checked).toBe(false);
    expect(select.value).toBe("2");
    expect(saveCalls).toBe(0);
  });

  // Requirement: account selection clears the previous account state and shows a neutral hint until
  // the selected account state arrives.
  it("clears the checkbox and hint after account selection", async () => {
    stubBackend(TWO, { 1: "on", 2: "off" });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(true);
    expect(elements.steamLaunchHint.textContent).toContain("Exit Steam");

    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return new Promise(() => {});
      return Promise.resolve(TWO);
    });
    select.value = "2";
    select.dispatchEvent(new Event("change"));
    expect(box.disabled).toBe(true);
    expect(box.checked).toBe(false);
    expect(elements.steamLaunchHint.textContent).toBe("Reading the Steam launch option.");
  });

  // Requirement: when the selected account disappears from the list, the checkbox is cleared and
  // disabled with a neutral hint until the fallback account state arrives.
  it("clears the checkbox and hint during an account fallback", async () => {
    stubBackend(TWO, { 1: "off", 2: "on" });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    select.value = "2";
    select.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(box.checked).toBe(true));

    let finishState: (state: string) => void = () => {};
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "get_steam_launch")
        return new Promise((resolve) => {
          finishState = resolve;
        });
      return Promise.resolve(ONE);
    });
    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(select.value).toBe("1"));
    await vi.waitFor(() => expect(box.disabled).toBe(true));
    expect(box.checked).toBe(false);
    expect(elements.steamLaunchHint.textContent).toBe("Reading the Steam launch option.");

    finishState("off");
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(select.value).toBe("1");
    expect(box.checked).toBe(false);
    expect(elements.steamLaunchHint.textContent).toContain("Exit Steam");
  });

  // Requirement: during the alert of a refused save, the attempted checkmark is cleared and the
  // disabled checkbox shows a neutral hint until the refresh after the alert replies.
  it("clears the checkbox and hint during the alert of a refused save", async () => {
    stubBackend(ONE, { 1: "off" });
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(false);

    let alertDisabled: boolean | undefined;
    let alertChecked: boolean | undefined;
    let alertHint: string | null | undefined;
    vi.mocked(alert).mockImplementation(() => {
      alertDisabled = box.disabled;
      alertChecked = box.checked;
      alertHint = elements.steamLaunchHint.textContent;
    });
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "set_steam_launch") return Promise.reject("Steam is running.");
      if (command === "get_steam_launch") return Promise.resolve("off");
      return Promise.resolve(ONE);
    });

    box.click();
    await vi.waitFor(() => expect(alert).toHaveBeenCalled(), { timeout: 3000 });
    expect(alertDisabled).toBe(true);
    expect(alertChecked).toBe(false);
    expect(alertHint).toBe("Reading the Steam launch option.");
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(box.checked).toBe(false);
    expect(elements.steamLaunchHint.textContent).toContain("Exit Steam");
  });

  // Requirement: a refused save holds the checkbox focus through its refresh and restores it when
  // the checkbox is enabled again.
  it("restores focus after a refused save and its refresh", async () => {
    stubBackend(ONE, { 1: "on" });
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(true);

    let finishState: (state: string) => void = () => {};
    let stateCalls = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "set_steam_launch") return Promise.reject("Steam is running.");
      if (command === "get_steam_launch") {
        stateCalls++;
        return new Promise((resolve) => {
          finishState = resolve;
        });
      }
      return Promise.resolve(ONE);
    });

    box.focus();
    expect(document.activeElement).toBe(box);
    box.click();
    expect(box.disabled).toBe(true);
    dropFocus(box);
    expect(document.activeElement).toBe(document.body);

    await vi.waitFor(() => expect(stateCalls).toBe(1), { timeout: 3000 });
    expect(document.activeElement).toBe(document.body);
    finishState("on");
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(box.checked).toBe(true);
    expect(document.activeElement).toBe(box);
  });

  // Requirement: after a successful save, focus returns after the refresh falls back to another
  // account and enables the checkbox again.
  it("restores focus after a successful save and account fallback", async () => {
    stubBackend(TWO, { 1: "off", 2: "on" });
    const elements = renderAppShell();
    const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);
    select.value = "2";
    select.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(box.checked).toBe(true));
    expect(box.disabled).toBe(false);

    let finishList: ((accounts: unknown) => void) | undefined;
    let finishState: (state: string) => void = () => {};
    let stateCalls = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts")
        return new Promise((resolve) => {
          finishList = resolve;
        });
      if (command === "set_steam_launch") return Promise.resolve("on");
      if (command === "get_steam_launch") {
        stateCalls++;
        return new Promise((resolve) => {
          finishState = resolve;
        });
      }
      return Promise.resolve(TWO);
    });

    box.focus();
    box.click();
    expect(box.disabled).toBe(true);
    dropFocus(box);
    await vi.waitFor(() => expect(finishList).toBeDefined(), { timeout: 3000 });
    finishList?.(ONE);
    await vi.waitFor(() => expect(box.disabled).toBe(true));
    await vi.waitFor(() => expect(stateCalls).toBe(1));
    finishState("off");
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(select.value).toBe("1");
    expect(box.checked).toBe(false);
    expect(document.activeElement).toBe(box);
  });

  // Requirement: focus moved to another control during a save refresh stays there.
  it("leaves focus on another control moved during a save refresh", async () => {
    stubBackend(ONE, { 1: "on" });
    const elements = renderAppShell();
    const { launchGameButton: other, steamLaunchCheck: box } = elements;
    await setupSteamLaunch(elements);

    let finishState: ((state: string) => void) | undefined;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "set_steam_launch") return Promise.reject("Steam is running.");
      if (command === "get_steam_launch")
        return new Promise((resolve) => {
          finishState = resolve;
        });
      return Promise.resolve(ONE);
    });

    box.focus();
    box.click();
    expect(box.disabled).toBe(true);
    dropFocus(box);
    await vi.waitFor(() => expect(finishState).toBeDefined(), { timeout: 3000 });
    other.focus();
    expect(document.activeElement).toBe(other);
    finishState?.("on");
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(box.checked).toBe(true);
    expect(document.activeElement).toBe(other);
  });

  // Requirement: a save always refreshes the full account list and state after it ends, so a new
  // account appears after a successful save or a failed save that interrupted a refresh.
  it.each(["success", "failure"])(
    "shows a new account after a %s save that interrupts a refresh",
    async (outcome) => {
      stubBackend(ONE, { 1: "off" });
      const elements = renderAppShell();
      const { steamAccountSelect: select, steamLaunchCheck: box } = elements;
      await setupSteamLaunch(elements);
      expect(box.checked).toBe(false);
      expect(box.disabled).toBe(false);

      let finishOldList: (accounts: unknown) => void = () => {};
      let listCalls = 0;
      vi.mocked(invoke).mockImplementation((command: string, args?: unknown) => {
        const { account } = (args ?? {}) as { account?: string };
        if (command === "get_steam_accounts") {
          listCalls++;
          if (listCalls === 1)
            return new Promise((resolve) => {
              finishOldList = resolve;
            });
          return Promise.resolve(TWO);
        }
        if (command === "get_steam_launch") {
          if (account === "2") return Promise.resolve("on");
          if (listCalls >= 2) return Promise.resolve(outcome === "success" ? "on" : "off");
          return Promise.resolve("off");
        }
        if (command === "set_steam_launch")
          return outcome === "success"
            ? Promise.resolve("on")
            : Promise.reject("Steam is running.");
        return Promise.resolve(ONE);
      });

      window.dispatchEvent(new Event("focus"));
      await vi.waitFor(() => expect(listCalls).toBe(1));

      box.click();
      finishOldList(ONE);

      await vi.waitFor(() => expect(listCalls).toBe(2), { timeout: 3000 });
      await vi.waitFor(() =>
        expect([...select.options].map((o) => o.text)).toEqual(["First (1)", "Second (2)"]),
      );
      await vi.waitFor(() => expect(box.disabled).toBe(false));
      expect(select.value).toBe("1");
      expect(box.checked).toBe(outcome === "success");
    },
  );

  // Requirement: a refused save reads the stored state again, shows it, and keeps the save error.
  it("reads the stored state after a refused save", async () => {
    let reads = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "get_steam_launch") {
        reads++;
        return Promise.resolve(reads === 1 ? "on" : "off");
      }
      if (command === "set_steam_launch")
        return Promise.reject(
          "The Steam settings file changed while this app was reading it. Try again.",
        );
      return Promise.resolve(ONE);
    });
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(true);

    box.click();

    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(reads).toBe(2);
    expect(box.checked).toBe(false);
    expect(elements.steamLaunchHint.textContent).toContain("Exit Steam");
    expect(alert).toHaveBeenCalledWith(
      expect.stringContaining("The Steam settings file changed while this app was reading it."),
    );
  });

  // Requirement: when the read after a failed save fails, the checkbox shows the unavailable state
  // and the failed save error stays visible.
  it("shows the unavailable state when the read after a failed save fails", async () => {
    let reads = 0;
    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "get_steam_accounts") return Promise.resolve(ONE);
      if (command === "get_steam_launch") {
        reads++;
        return reads === 1
          ? Promise.resolve("on")
          : Promise.reject("The Steam settings file cannot be read.");
      }
      if (command === "set_steam_launch")
        return Promise.reject("The Steam settings file cannot be read after the change.");
      return Promise.resolve(ONE);
    });
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);
    expect(box.checked).toBe(true);

    box.click();
    await vi.waitFor(() => expect(reads).toBe(2));

    expect(box.disabled).toBe(true);
    expect(box.checked).toBe(false);
    expect(elements.steamLaunchHint.textContent).toBe("The Steam settings file cannot be read.");
    expect(alert).toHaveBeenCalledWith(
      expect.stringContaining("The Steam settings file cannot be read after the change."),
    );
  });

  // Requirement: a refused edit disables the checkbox, keeps the save error alert, and shows the
  // stored state after the refresh that follows the alert.
  it("returns to the stored state when the edit fails", async () => {
    stubBackend(ONE, { 1: "on" });
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);
    vi.mocked(invoke).mockRejectedValueOnce("Steam is running.");
    let disabledAtAlert: boolean | undefined;
    vi.mocked(alert).mockImplementation(() => (disabledAtAlert = box.disabled));

    box.click();

    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(disabledAtAlert).toBe(true);
    expect(box.checked).toBe(true);
    expect(alert).toHaveBeenCalledWith(expect.stringContaining("Steam is running."));
  });
});
