import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { renderAppShell } from "./dom";
import { setupSteamLaunch } from "./steamLaunch";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

describe("setupSteamLaunch", () => {
  beforeEach(() => {
    vi.stubGlobal("alert", vi.fn());
    vi.spyOn(console, "error").mockImplementation(() => {});
    document.body.innerHTML = '<div id="app"></div>';
  });

  afterEach(() => {
    vi.mocked(invoke).mockReset();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  // Requirement: the checkbox shows the state that Steam holds. The only check of the first read.
  it.each([
    ["on", true, "Exit Steam"],
    ["off", false, "Exit Steam"],
    ["other_copy", false, "another copy"],
  ])("shows the state %s", async (state, checked, hint) => {
    vi.mocked(invoke).mockResolvedValueOnce(state);
    const { steamLaunchCheck: box, steamLaunchHint } = renderAppShell();
    expect(box.disabled).toBe(true);

    await setupSteamLaunch({ steamLaunchCheck: box, steamLaunchHint });

    expect(invoke).toHaveBeenCalledWith("get_steam_launch");
    expect(box.disabled).toBe(false);
    expect(box.checked).toBe(checked);
    expect(steamLaunchHint.textContent).toContain(hint);
  });

  // Requirement: without a readable state, no edit is possible and the reason shows, with no alert
  // at each start. The other tests have a readable state.
  it("stays disabled with the reason when the state cannot be read", async () => {
    vi.mocked(invoke).mockRejectedValueOnce("Steam was not found");
    const elements = renderAppShell();

    await setupSteamLaunch(elements);

    expect(elements.steamLaunchCheck.disabled).toBe(true);
    expect(elements.steamLaunchHint.textContent).toBe("Steam was not found");
    expect(alert).not.toHaveBeenCalled();
  });

  // Requirement: an edit is sent once, blocks a second edit, and shows the state that Steam then
  // has. The only check of a successful edit.
  it("sends an edit and shows the returned state", async () => {
    let finish = (_state: string): void => {};
    vi.mocked(invoke)
      .mockResolvedValueOnce("other_copy")
      .mockReturnValueOnce(new Promise((resolve) => (finish = resolve)));
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);

    box.focus();
    box.click();
    expect(invoke).toHaveBeenLastCalledWith("set_steam_launch", { enabled: true });
    expect(box.disabled).toBe(true);

    finish("on");
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(box.checked).toBe(true);
    expect(elements.steamLaunchHint.textContent).not.toContain("another copy");
    expect(document.activeElement).toBe(box);
  });

  // Requirement: a refused edit returns the checkbox to the stored state before the alert opens.
  // The only check of a failed edit.
  it("returns to the stored state when the edit fails", async () => {
    vi.mocked(invoke).mockResolvedValueOnce("on").mockRejectedValueOnce("Steam is running.");
    const elements = renderAppShell();
    const box = elements.steamLaunchCheck;
    await setupSteamLaunch(elements);
    let checkedAtAlert: boolean | undefined;
    vi.mocked(alert).mockImplementation(() => (checkedAtAlert = box.checked));

    box.click();

    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(checkedAtAlert).toBe(true);
    expect(box.checked).toBe(true);
    expect(alert).toHaveBeenCalledWith(expect.stringContaining("Steam is running."));
  });
});
