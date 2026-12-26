import { beforeEach, describe, expect, it } from "vite-plus/test";

import { renderAppShell, setupTabNavigation } from "./dom";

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
