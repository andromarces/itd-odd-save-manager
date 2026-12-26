import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { renderAppShell, type AppElements } from "../dom";
import { MasterDeleteController } from "./dialog";
import * as uiUtils from "../../ui_utils";

vi.mock("../../ui_utils", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../ui_utils")>();
  return {
    ...actual,
    invokeAction: vi.fn(),
    logActivity: vi.fn(),
  };
});

/**
 * Renders the application shell and stubs the dialog methods that jsdom lacks.
 */
function createAppElements(): AppElements {
  document.body.innerHTML = '<div id="app"></div>';
  const elements = renderAppShell();
  elements.masterDeleteDialog.showModal = vi.fn();
  elements.masterDeleteDialog.close = vi.fn();
  return elements;
}

describe("MasterDeleteController", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("closes the dialog when cancel is clicked", () => {
    const elements = createAppElements();
    const onComplete = vi.fn().mockResolvedValue(undefined);
    const closeSpy = vi.fn();

    Object.defineProperty(elements.masterDeleteDialog, "close", {
      value: closeSpy,
    });

    new MasterDeleteController(elements, onComplete);

    elements.masterDeleteCancelBtn.click();

    expect(closeSpy).toHaveBeenCalledTimes(1);
  });

  it("re-enables the confirm button before onComplete runs", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const elements = createAppElements();
    let disabledDuringDelete: boolean | undefined;
    let disabledAtComplete: boolean | undefined;
    const onComplete = vi.fn(() => {
      disabledAtComplete = elements.masterDeleteConfirmBtn.disabled;
      return Promise.reject(new Error("Refresh failed"));
    });

    // Mock window.confirm to return true
    vi.stubGlobal("confirm", vi.fn().mockReturnValue(true));

    // Mock invokeAction to return a successful count
    vi.mocked(uiUtils.invokeAction).mockImplementation(() => {
      disabledDuringDelete = elements.masterDeleteConfirmBtn.disabled;
      return Promise.resolve(5);
    });

    const controller = new MasterDeleteController(elements, onComplete);

    // Setup some dummy backups to allow opening
    controller.open([
      {
        game_number: 0,
        path: "p",
        filename: "f",
        modified: "",
        original_path: "",
        original_filename: "",
        size: 0,
        hash: "",
        locked: false,
      },
    ]);

    // Submit the form - we don't await dispatchEvent because it's synchronous
    elements.masterDeleteForm.dispatchEvent(new Event("submit"));

    await vi.waitFor(() => expect(onComplete).toHaveBeenCalled());

    expect(disabledDuringDelete).toBe(true);
    expect(disabledAtComplete).toBe(false);
    expect(elements.masterDeleteConfirmBtn.disabled).toBe(false);
  });
});
