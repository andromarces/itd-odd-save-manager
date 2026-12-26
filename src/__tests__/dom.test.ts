import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

/**
 * Initializes the DOM container expected by the app module.
 */
function setupDom(): void {
  document.body.innerHTML = '<div id="app"></div>';
}

describe("tab navigation", () => {
  beforeEach(async () => {
    vi.resetModules();
    vi.clearAllMocks();
    setupDom();

    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockResolvedValue(undefined);
  });

  it("shows dashboard tab by default", async () => {
    const { renderAppShell } = await import("../ui/dom");
    const elements = renderAppShell();

    const activeButtons = Array.from(elements.tabButtons).filter((btn) =>
      btn.classList.contains("active"),
    );
    const activePanels = Array.from(elements.tabPanels).filter((panel) =>
      panel.classList.contains("active"),
    );
    const visiblePanels = Array.from(elements.tabPanels).filter((panel) => !panel.hidden);

    expect(activeButtons.length).toBe(1);
    expect(activePanels.length).toBe(1);
    expect(visiblePanels.length).toBe(1);
    expect(activePanels[0]).toBe(visiblePanels[0]);
  });

  it("switches to settings tab when clicked", async () => {
    const { renderAppShell, setupTabNavigation } = await import("../ui/dom");
    const elements = renderAppShell();
    setupTabNavigation(elements);

    const inactiveButton = Array.from(elements.tabButtons).find(
      (btn) => !btn.classList.contains("active"),
    );
    expect(inactiveButton).toBeDefined();

    inactiveButton?.click();

    const activeButtons = Array.from(elements.tabButtons).filter((btn) =>
      btn.classList.contains("active"),
    );
    const visiblePanels = Array.from(elements.tabPanels).filter((panel) => !panel.hidden);

    expect(activeButtons.length).toBe(1);
    expect(activeButtons[0]).toBe(inactiveButton);
    expect(visiblePanels.length).toBe(1);
  });

  it("updates aria-selected on tab switch", async () => {
    const { renderAppShell, setupTabNavigation } = await import("../ui/dom");
    const elements = renderAppShell();
    setupTabNavigation(elements);

    const selectedButtons = Array.from(elements.tabButtons).filter(
      (btn) => btn.getAttribute("aria-selected") === "true",
    );
    expect(selectedButtons.length).toBe(1);

    const unselectedButton = Array.from(elements.tabButtons).find(
      (btn) => btn.getAttribute("aria-selected") !== "true",
    );
    expect(unselectedButton).toBeDefined();

    unselectedButton?.click();

    const selectedAfterClick = Array.from(elements.tabButtons).filter(
      (btn) => btn.getAttribute("aria-selected") === "true",
    );
    expect(selectedAfterClick.length).toBe(1);
    expect(selectedAfterClick[0]).toBe(unselectedButton);
  });

  it("has proper ARIA relationship between tabs and panels", async () => {
    const { renderAppShell } = await import("../ui/dom");
    const elements = renderAppShell();

    for (const button of Array.from(elements.tabButtons)) {
      const controlsId = button.getAttribute("aria-controls");
      expect(controlsId).toBeTruthy();

      const controlledPanel = Array.from(elements.tabPanels).find(
        (panel) => panel.id === controlsId,
      );
      expect(controlledPanel).toBeDefined();

      const buttonId = button.id;
      expect(buttonId).toBeTruthy();
      expect(controlledPanel?.getAttribute("aria-labelledby")).toBe(buttonId);
    }
  });
});

describe("tab keyboard support", () => {
  beforeEach(() => {
    vi.resetModules();
    setupDom();
  });

  /**
   * Renders the shell with tab navigation attached.
   */
  async function renderTabs() {
    const { renderAppShell, setupTabNavigation } = await import("../ui/dom");
    const elements = renderAppShell();
    setupTabNavigation(elements);
    return { elements, tabs: Array.from(elements.tabButtons) };
  }

  /**
   * Dispatches a key press and reports whether its default action was prevented.
   */
  function press(target: HTMLElement, key: string, modifiers: KeyboardEventInit = {}): boolean {
    const event = new KeyboardEvent("keydown", {
      ...modifiers,
      key,
      bubbles: true,
      cancelable: true,
    });
    return !target.dispatchEvent(event);
  }

  /**
   * Asserts that one tab is selected, is the only tab stop, and shows its panel.
   */
  function expectActive(
    tabs: HTMLButtonElement[],
    panels: NodeListOf<HTMLElement>,
    index: number,
  ): void {
    expect(tabs.map((tab) => tab.getAttribute("aria-selected"))).toEqual(
      tabs.map((_, i) => String(i === index)),
    );
    expect(tabs.map((tab) => tab.tabIndex)).toEqual(tabs.map((_, i) => (i === index ? 0 : -1)));
    expect(Array.from(panels).filter((panel) => !panel.hidden)).toEqual([
      document.getElementById(tabs[index].getAttribute("aria-controls") ?? ""),
    ]);
  }

  // Justification: the tab role promises arrow, Home, and End keys with a single tab stop.
  it("moves focus and activates the tab with arrow, Home, and End keys", async () => {
    const { elements, tabs } = await renderTabs();
    expectActive(tabs, elements.tabPanels, 0);
    tabs[0].focus();

    const steps: [string, number][] = [
      ["ArrowRight", 1],
      ["ArrowRight", 2],
      ["ArrowRight", 0],
      ["ArrowLeft", 2],
      ["ArrowLeft", 1],
      ["Home", 0],
      ["End", 2],
    ];
    let current = 0;
    for (const [key, next] of steps) {
      expect(press(tabs[current], key)).toBe(true);
      expect(document.activeElement).toBe(tabs[next]);
      expectActive(tabs, elements.tabPanels, next);
      current = next;
    }
  });

  // Justification: a click must move the single tab stop, which the key test does not cover.
  it("keeps only the clicked tab in the tab order", async () => {
    const { elements, tabs } = await renderTabs();

    tabs[2].click();

    expectActive(tabs, elements.tabPanels, 2);
  });

  // Justification: shortcuts such as Alt+Left and keys such as Tab must keep their effect.
  it("leaves modified and unrelated keys alone", async () => {
    const { elements, tabs } = await renderTabs();
    tabs[0].focus();

    for (const modifier of ["ctrlKey", "altKey", "shiftKey", "metaKey"]) {
      expect(press(tabs[0], "ArrowRight", { [modifier]: true })).toBe(false);
    }
    expect(press(tabs[0], "Tab")).toBe(false);
    expect(press(tabs[0], "ArrowDown")).toBe(false);

    expect(document.activeElement).toBe(tabs[0]);
    expectActive(tabs, elements.tabPanels, 0);
  });
});

describe("accessible names and roles", () => {
  beforeEach(() => {
    vi.resetModules();
    setupDom();
  });

  // Justification: screen readers need a name for the input and dialog, and status updates.
  it("names the path input and delete dialog and announces the config status", async () => {
    const { renderAppShell } = await import("../ui/dom");
    const elements = renderAppShell();

    expect(elements.manualInput.getAttribute("aria-label")).toBe("Save folder path");
    const titleId = elements.masterDeleteDialog.getAttribute("aria-labelledby") ?? "";
    expect(document.getElementById(titleId)?.textContent).toBe("Delete Backups");
    expect(elements.configStatus.getAttribute("role")).toBe("status");
  });
});
