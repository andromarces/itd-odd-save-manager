import { beforeEach, describe, expect, it } from "vite-plus/test";

import { renderAppShell, setupTabNavigation } from "./dom";
import { logActivity } from "./utils";

describe("tab navigation", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="app"></div>';
  });

  it("shows dashboard tab by default", () => {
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

  it("switches to settings tab and updates aria-selected when clicked", () => {
    const elements = renderAppShell();
    setupTabNavigation(elements);
    const buttons = Array.from(elements.tabButtons);
    const selected = () => buttons.filter((btn) => btn.getAttribute("aria-selected") === "true");

    expect(selected().length).toBe(1);

    const inactiveButton = buttons.find((btn) => !btn.classList.contains("active"));
    expect(inactiveButton).toBeDefined();
    expect(inactiveButton?.getAttribute("aria-selected")).not.toBe("true");

    inactiveButton?.click();

    const activeButtons = buttons.filter((btn) => btn.classList.contains("active"));
    const visiblePanels = Array.from(elements.tabPanels).filter((panel) => !panel.hidden);

    expect(activeButtons.length).toBe(1);
    expect(activeButtons[0]).toBe(inactiveButton);
    expect(visiblePanels.length).toBe(1);
    expect(selected().length).toBe(1);
    expect(selected()[0]).toBe(inactiveButton);
  });

  it("has proper ARIA relationship between tabs and panels", () => {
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
    document.body.innerHTML = '<div id="app"></div>';
  });

  /**
   * Renders the shell with tab navigation attached.
   */
  function renderTabs() {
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
  it("moves focus and activates the tab with arrow, Home, and End keys", () => {
    const { elements, tabs } = renderTabs();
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
  it("keeps only the clicked tab in the tab order", () => {
    const { elements, tabs } = renderTabs();

    tabs[2].click();

    expectActive(tabs, elements.tabPanels, 2);
  });

  // Justification: shortcuts such as Alt+Left and keys such as Tab must keep their effect.
  it("leaves modified and unrelated keys alone", () => {
    const { elements, tabs } = renderTabs();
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
    document.body.innerHTML = '<div id="app"></div>';
  });

  // Justification: screen readers need a name for the input and dialog, and status updates.
  it("names the path input and delete dialog and announces the config status", () => {
    const elements = renderAppShell();

    expect(elements.manualInput.getAttribute("aria-label")).toBe("Save folder path");
    const titleId = elements.masterDeleteDialog.getAttribute("aria-labelledby") ?? "";
    expect(document.getElementById(titleId)?.textContent).toBe("Delete Backups");
    expect(elements.configStatus.getAttribute("role")).toBe("status");
  });
});

describe("activity log scroll", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="app"></div>';
  });

  /**
   * Renders the tabs with a log that has a height only while its panel is visible, as in a browser.
   */
  function renderLog() {
    const elements = renderAppShell();
    setupTabNavigation(elements);
    const log = document.querySelector<HTMLElement>("#activity-log")!;
    const panel = document.querySelector<HTMLElement>("#panel-log")!;
    Object.defineProperty(log, "scrollHeight", { get: () => (panel.hidden ? 0 : 500) });
    Object.defineProperty(log, "scrollTop", { value: 0, writable: true });
    return { log, tabs: Array.from(elements.tabButtons) };
  }

  // Requirement: an entry that arrives while the log panel is hidden does not scroll the log.
  // Not redundant: the other scroll tests have a visible panel.
  it("does not scroll while the log panel is hidden", () => {
    const { log } = renderLog();
    log.scrollTop = 123;

    logActivity("hidden entry");

    expect(log.scrollTop).toBe(123);
  });

  // Requirement: opening the Log tab scrolls the log to its end.
  // Not redundant: covers the two ways to open the tab, which the tab tests do not check for scroll.
  it.each([
    ["click", (tabs: HTMLButtonElement[]) => tabs[2].click()],
    [
      "keyboard",
      (tabs: HTMLButtonElement[]) =>
        tabs[0].dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true })),
    ],
  ])("scrolls to the end when the Log tab opens by %s", (_name, open) => {
    const { log, tabs } = renderLog();
    logActivity("hidden entry");

    open(tabs);

    expect(log.scrollTop).toBe(500);
  });

  // Requirement: an entry that arrives while the log panel is visible scrolls the log to its end.
  // Not redundant: guards against a skip that never scrolls.
  it("scrolls while the log panel is visible", () => {
    const { log, tabs } = renderLog();
    tabs[2].click();
    log.scrollTop = 0;

    logActivity("visible entry");

    expect(log.scrollTop).toBe(500);
  });
});
