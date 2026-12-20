// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { SETTINGS_KEYBINDINGS_PATH } from "./settings/SettingsMode.tsx";
import { SETTINGS_GROUPS, settingsSection } from "./settings/SettingsNav.tsx";
import { LIVE_SETTINGS_SEARCH_ITEMS, searchSettings } from "./components/settings/settingsSearch.ts";
import { __setClientSettingsForTests } from "./hooks/useSettings.ts";
import { setGoat2Location } from "./npm-shims/tanstack-react-router.tsx";
import { ShortcutsSettingsScreen } from "./ShortcutsSettingsScreen.tsx";
import { V1I18n } from "./i18n.tsx";
import {
  DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH,
  KEYBINDINGS_STORAGE_KEY,
  __resetKeybindingsForTests,
  attachHostKeybindingsBridge,
  getCustomKeybindingRules,
  upsertLocalKeybindingRule,
} from "./keybindingsStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
let disposeClientSettings: Disposable | null = null;

function setNativeInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

beforeEach(() => {
  localStorage.clear();
  __resetKeybindingsForTests();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  setGoat2Location({ pathname: SETTINGS_KEYBINDINGS_PATH, hash: "", search: {}, state: {} });
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: vi.fn(() => ({
        matches: false,
        media: "",
        onchange: null,
        addEventListener: () => {},
        removeEventListener: () => {},
        addListener: () => {},
        removeListener: () => {},
        dispatchEvent: () => true,
      })),
    });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  disposeClientSettings?.[Symbol.dispose]();
  disposeClientSettings = null;
  vi.restoreAllMocks();
  localStorage.clear();
  __resetKeybindingsForTests();
  document.body.innerHTML = "";
});

async function renderShortcutsScreen(query?: string) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  await act(async () => {
    root.render(createElement(V1I18n, null, createElement(ShortcutsSettingsScreen)));
  });
  // Exercise the real search so edits only re-render the relevant rows. Conflict
  // checks still use the full catalog, including commands outside the search.
  if (query) {
    const search = container.querySelector<HTMLInputElement>('input[role="searchbox"]');
    expect(search).not.toBeNull();
    await act(async () => setNativeInputValue(search!, query));
  }
  return container;
}

describe("Settings › Shortcuts (KeybindingsSettingsPanel)", () => {
  it("resolves /settings/keybindings to live General in SettingsNav and keeps it searchable in CommandPalette settings", () => {
    const entry = settingsSection(SETTINGS_KEYBINDINGS_PATH);
    expect(entry).not.toBeNull();
    expect(entry?.label).toBe("General");
    expect(entry?.live).toBe(true);
    expect(
      SETTINGS_GROUPS.flatMap((g) => g.sections).some(
        (s) => s.path === entry?.path && s.live,
      ),
    ).toBe(true);

    const hits = searchSettings("shortcuts", LIVE_SETTINGS_SEARCH_ITEMS);
    expect(hits.some((item) => item.to === SETTINGS_KEYBINDINGS_PATH)).toBe(true);
  });

  it("renders verbatim KeybindingsSettingsPanel with lead, search box, enabled Add button, disabled Open JSON button, and shortcut rows", async () => {
    const container = await renderShortcutsScreen();

    expect(container.textContent).toContain("Keyboard shortcuts for this app.");
    expect(container.querySelector('input[role="searchbox"]')).not.toBeNull();

    const addButton = [...container.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Add keybinding"),
    );
    expect(addButton).toBeDefined();
    expect(addButton?.disabled).toBe(false);

    const openJsonButton = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Open keybindings.json"]',
    );
    expect(openJsonButton).not.toBeNull();
    expect(openJsonButton?.disabled).toBe(true);

    // Default shortcut rows exist (e.g. sidebar.toggle anchor).
    expect(container.querySelector("#keybinding-sidebar\\.toggle")).not.toBeNull();
  });

  it("filters rows via search input and clears search on Escape", async () => {
    const container = await renderShortcutsScreen();
    const searchInput = container.querySelector<HTMLInputElement>('input[role="searchbox"]');
    expect(searchInput).not.toBeNull();

    await act(async () => {
      setNativeInputValue(searchInput!, "Sidebar: Toggle");
    });

    expect(container.querySelector("#keybinding-sidebar\\.toggle")).not.toBeNull();
    expect(container.querySelector("#keybinding-diff\\.toggle")).toBeNull();

    // Press Escape to clear search
    await act(async () => {
      searchInput!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
      );
    });

    expect(searchInput!.value).toBe("");
    expect(container.querySelector("#keybinding-diff\\.toggle")).not.toBeNull();
  });

  it("rebinds a shortcut interactively and persists the Custom override to localStorage", async () => {
    const container = await renderShortcutsScreen("sidebar.toggle");
    const row = container.querySelector<HTMLElement>("#keybinding-sidebar\\.toggle");
    expect(row).not.toBeNull();

    // Click the keybinding pill button to start recording
    const pillButton = row!.querySelector<HTMLButtonElement>(
      'button[aria-label^="Edit shortcut for"]',
    );
    expect(pillButton).not.toBeNull();
    await act(async () => {
      pillButton!.click();
    });

    const captureInput = row!.querySelector<HTMLInputElement>("input[data-keybinding-capture]");
    expect(captureInput).not.toBeNull();

    // Record Ctrl+Shift+L (or Meta+Shift+L depending on jsdom platform)
    await act(async () => {
      captureInput!.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "l",
          code: "KeyL",
          ctrlKey: true,
          shiftKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
    });

    const saveButton = [...row!.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Save",
    );
    expect(saveButton).toBeDefined();
    expect(saveButton?.disabled).toBe(false);

    await act(async () => {
      saveButton!.click();
    });

    expect(getCustomKeybindingRules()).toEqual([
      { command: "sidebar.toggle", key: "mod+shift+l" },
    ]);
    expect(localStorage.getItem(KEYBINDINGS_STORAGE_KEY)).toContain("mod+shift+l");
    expect(container.querySelector("#keybinding-sidebar\\.toggle")?.textContent).toContain("Custom");
  });

  it("unassigns a default shortcut and resets a custom shortcut back to default", async () => {
    // 1. Render default, open row actions menu for sidebar.toggle, and click Unassign.
    const container = await renderShortcutsScreen("sidebar.toggle");
    const row = container.querySelector<HTMLElement>("#keybinding-sidebar\\.toggle");
    expect(row).not.toBeNull();

    const actionsTrigger = row!.querySelector<HTMLButtonElement>('button[aria-label^="Actions for"]');
    expect(actionsTrigger).not.toBeNull();
    await act(async () => {
      actionsTrigger!.click();
    });

    const unassignItem = [...document.querySelectorAll('[role="menuitem"]')].find((el) =>
      el.textContent?.includes("Unassign"),
    ) as HTMLElement | undefined;
    expect(unassignItem).toBeDefined();
    await act(async () => {
      unassignItem!.click();
    });

    expect(getCustomKeybindingRules()).toEqual([
      { command: "sidebar.toggle", key: "mod+b", when: "false" },
    ]);
    expect(container.querySelector("#keybinding-sidebar\\.toggle")?.textContent).toContain(
      "Unassigned",
    );

    // 2. Open row actions menu again and click "Reset to default".
    const updatedRow = container.querySelector<HTMLElement>("#keybinding-sidebar\\.toggle");
    const updatedTrigger = updatedRow!.querySelector<HTMLButtonElement>(
      'button[aria-label^="Actions for"]',
    );
    await act(async () => {
      updatedTrigger!.click();
    });

    const resetItem = [...document.querySelectorAll('[role="menuitem"]')].find((el) =>
      el.textContent?.includes("Reset to default"),
    ) as HTMLElement | undefined;
    expect(resetItem).toBeDefined();
    await act(async () => {
      resetItem!.click();
    });

    const restoredRow = container.querySelector<HTMLElement>("#keybinding-sidebar\\.toggle");
    expect(restoredRow).not.toBeNull();
    expect(restoredRow?.textContent).not.toContain("Unassigned");
    expect(restoredRow?.textContent).not.toContain("Custom");
  });

  it("opens the Add keybinding row and reflects newly added custom bindings", async () => {
    // Keep both sidebar.toggle and diff.toggle visible for the external store update.
    const container = await renderShortcutsScreen(".toggle");

    const addButton = [...container.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Add keybinding"),
    );
    await act(async () => {
      addButton!.click();
    });

    expect(container.textContent).toContain("New keybinding");

    // Pick a command in the combobox list & record a shortcut, then Save.
    const comboboxOption = [...document.querySelectorAll('[role="option"]')].find((el) =>
      el.textContent?.includes("Sidebar: Toggle"),
    ) as HTMLElement | undefined;
    expect(comboboxOption).toBeDefined();
    await act(async () => {
      comboboxOption!.click();
    });

    const newKeyInput = container.querySelector<HTMLInputElement>("input[data-keybinding-capture]");
    expect(newKeyInput).not.toBeNull();
    await act(async () => {
      newKeyInput!.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "y",
          code: "KeyY",
          ctrlKey: true,
          altKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
    });

    const saveButton = [...container.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Save",
    );
    expect(saveButton).toBeDefined();
    expect(saveButton?.disabled).toBe(false);
    await act(async () => {
      saveButton!.click();
    });

    // New custom binding saved alongside preserved default binding for sidebar.toggle.
    expect(getCustomKeybindingRules()).toEqual([
      { command: "sidebar.toggle", key: "mod+b" },
      { command: "sidebar.toggle", key: "mod+alt+y" },
    ]);
    expect(container.textContent).not.toContain("New keybinding");

    // Also verify external store updates re-render the screen reactively.
    await act(async () => {
      upsertLocalKeybindingRule({
        command: "diff.toggle",
        key: "mod+alt+d",
        when: "!terminalFocus",
        replace: { command: "diff.toggle", key: "mod+d", when: "!terminalFocus" },
      });
    });
    expect(container.querySelector("#keybinding-diff\\.toggle")?.textContent).toContain("Custom");
  }, 15_000);

  it("enables Open keybindings.json reactively when a host keybindings bridge is attached and disables it on detach", async () => {
    const container = await renderShortcutsScreen("sidebar.toggle");
    const openJsonButton = () =>
      container.querySelector<HTMLButtonElement>('button[aria-label="Open keybindings.json"]');

    expect(openJsonButton()?.disabled).toBe(true);

    let detach: (() => void) | null = null;
    await act(async () => {
      detach = attachHostKeybindingsBridge({
        configPath: DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH,
        load: async () => ({ rules: [], configPath: DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH }),
        save: async () => ({ ok: true, configPath: DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH }),
      });
    });
    expect(openJsonButton()?.disabled).toBe(false);

    await act(async () => {
      detach?.();
    });
    expect(openJsonButton()?.disabled).toBe(true);
  });

  it("warns while recording a shortcut that another command already uses in the same condition, and not for a free key", async () => {
    const container = await renderShortcutsScreen("sidebar.toggle");
    const row = container.querySelector<HTMLElement>("#keybinding-sidebar\\.toggle")!;
    await act(async () => {
      row.querySelector<HTMLButtonElement>('button[aria-label^="Edit shortcut for"]')!.click();
    });
    const capture = row.querySelector<HTMLInputElement>("input[data-keybinding-capture]")!;
    const record = (init: KeyboardEventInit) =>
      act(async () => {
        capture.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));
      });
    const warning = () => row.querySelector<HTMLElement>('[aria-label^="Conflicts with"]');

    // Ctrl+Shift+L is free: no warning.
    await record({ key: "l", code: "KeyL", ctrlKey: true, shiftKey: true });
    expect(warning()).toBeNull();

    // Ctrl+K is the command palette's default (mod is Ctrl off macOS): the row says so before saving.
    await record({ key: "k", code: "KeyK", ctrlKey: true });
    expect(warning()?.getAttribute("aria-label")).toBe("Conflicts with Command Palette: Toggle.");
  });

  it("disables visual Condition/Group actions and hides visual editor behind an opaque mask on invalid When expression", async () => {
    const container = await renderShortcutsScreen("sidebar.toggle");
    const row = container.querySelector<HTMLElement>("#keybinding-sidebar\\.toggle")!;
    await act(async () => {
      row.querySelector<HTMLButtonElement>('button[aria-label^="Edit shortcut for"]')!.click();
    });

    const whenTrigger = row.querySelector<HTMLButtonElement>('button[aria-label^="Edit when clause for"]');
    expect(whenTrigger).not.toBeNull();
    await act(async () => {
      whenTrigger!.click();
    });

    const exprInput = document.querySelector<HTMLInputElement>('input[aria-label="When expression"]');
    expect(exprInput).not.toBeNull();
    await act(async () => {
      setNativeInputValue(exprInput!, "terminalFocus &&");
    });

    const mask = document.querySelector<HTMLElement>("[data-when-parse-error-mask]");
    expect(mask).not.toBeNull();
    expect(mask?.className).toContain("bg-popover");
    expect(mask?.className).not.toContain("backdrop-blur");

    // Header Condition/Group buttons are disabled and cannot overwrite the invalid draft via click or keyboard.
    const popup = mask!.closest<HTMLElement>('[data-slot="popover-popup"]')!;
    const conditionBtns = [...popup.querySelectorAll<HTMLButtonElement>("button")].filter(
      (b) => b.textContent?.trim() === "Condition" || b.textContent?.trim() === "Group",
    );
    expect(conditionBtns.length).toBe(2);
    for (const btn of conditionBtns) {
      expect(btn.disabled).toBe(true);
      await act(async () => {
        btn.click();
        btn.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      });
    }
    expect(exprInput!.value).toBe("terminalFocus &&");

    // Fixing the expression restores the visual editor and re-enables Condition/Group buttons.
    await act(async () => {
      setNativeInputValue(exprInput!, "terminalFocus");
    });
    expect(document.querySelector("[data-when-parse-error-mask]")).toBeNull();
    const restoredBtns = [...popup.querySelectorAll<HTMLButtonElement>("button")].filter(
      (b) => b.textContent?.trim() === "Condition" || b.textContent?.trim() === "Group",
    );
    expect(restoredBtns.every((b) => !b.disabled)).toBe(true);
  });
});
