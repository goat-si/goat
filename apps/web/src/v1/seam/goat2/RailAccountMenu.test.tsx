// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  THEME_STORAGE_KEY,
  __resetThemeStoreForTests,
  getRenderedAppearance,
  getThemeMode,
  setTheme,
} from "../hooks/useTheme.ts";
import { RailAccountMenu, type RailAccountMenuProps } from "./RailAccountMenu.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function installMatchMediaMock(initialMatches: boolean) {
  let matches = initialMatches;
  const listeners = new Set<(event: MediaQueryListEvent) => void>();
  const mql = {
    get matches() {
      return matches;
    },
    media: "(prefers-color-scheme: dark)",
    onchange: null,
    addEventListener: (_type: string, listener: (event: MediaQueryListEvent) => void) => {
      listeners.add(listener);
    },
    removeEventListener: (_type: string, listener: (event: MediaQueryListEvent) => void) => {
      listeners.delete(listener);
    },
    addListener: (listener: (event: MediaQueryListEvent) => void) => {
      listeners.add(listener);
    },
    removeListener: (listener: (event: MediaQueryListEvent) => void) => {
      listeners.delete(listener);
    },
    dispatchEvent: () => true,
  } as unknown as MediaQueryList;

  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn(() => mql),
  });

  return {
    setMatches(next: boolean) {
      matches = next;
      const event = { matches: next, media: "(prefers-color-scheme: dark)" } as MediaQueryListEvent;
      for (const listener of [...listeners]) listener(event);
    },
  };
}

let cleanup: (() => void) | null = null;

function renderMenu(props: Partial<RailAccountMenuProps> = {}) {
  const onOpen = props.onOpen ?? vi.fn();
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const merged: RailAccountMenuProps = {
    active: false,
    build: "b4fa7e2 · goat2",
    platform: "MacIntel",
    onOpen,
    ...props,
  };
  act(() => {
    root.render(createElement(RailAccountMenu, merged));
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return { host, onOpen };
}

async function openMenu(host: HTMLElement) {
  const trigger = host.querySelector<HTMLButtonElement>('button[aria-label="Account and settings"]')!;
  await act(async () => {
    trigger.click();
    await Promise.resolve();
  });
  return trigger;
}

beforeEach(() => {
  localStorage.clear();
  __resetThemeStoreForTests();
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.restoreAllMocks();
  localStorage.clear();
  __resetThemeStoreForTests();
  document.body.innerHTML = "";
});

describe("RailAccountMenu (compact 5-row popover)", () => {
  it("renders the compact identity header, Settings (with platform shortcut), Keyboard shortcuts, 3-way Theme picker, and clickable build row without dumping 14 settings pages", async () => {
    installMatchMediaMock(false);
    const onOpen = vi.fn();
    const { host } = renderMenu({ onOpen, active: true, build: "b4fa7e2 · goat2" });

    const trigger = await openMenu(host);
    expect(trigger.getAttribute("aria-current")).toBe("page");
    expect(trigger.getAttribute("data-active")).toBe("true");
    expect(trigger.getAttribute("aria-expanded")).toBe("true");

    const popup = document.body.querySelector<HTMLElement>('[data-slot="menu-popup"]');
    expect(popup).not.toBeNull();

    // 1. Non-interactive identity header defaults honestly to Local mode.
    const header = popup!.querySelector<HTMLElement>("[data-rail-account-header]");
    expect(header).not.toBeNull();
    expect(header!.getAttribute("role")).toBeNull();
    expect(header!.querySelector("[data-rail-account-name]")?.textContent).toBe("Local mode");
    expect(header!.querySelector("[data-rail-account-subtitle]")?.textContent).toBe(
      "Settings & preferences",
    );

    // 2. Compact menu structure: 3 menuitem actions + 3 menuitemradio theme controls; no 14-item Settings dump.
    const menuItems = popup!.querySelectorAll('[role="menuitem"]');
    const radioItems = popup!.querySelectorAll('[role="menuitemradio"]');
    expect(menuItems.length).toBe(3);
    expect(radioItems.length).toBe(3);
    expect(popup!.textContent).not.toContain("Providers");
    expect(popup!.textContent).not.toContain("Storage");
    expect(popup!.textContent).not.toContain("Developer");

    // 3. Settings item shows macOS shortcut hint (aria-hidden so accessible name stays "Settings") and opens /settings/general by default.
    const settingsItem = popup!.querySelector<HTMLElement>('[data-rail-account-action="settings"]')!;
    expect(settingsItem.textContent).toContain("Settings");
    expect(settingsItem.getAttribute("aria-keyshortcuts")).toBe("Meta+,");
    const shortcutEl = settingsItem.querySelector('[data-slot="menu-shortcut"]');
    expect(shortcutEl?.textContent).toBe("⌘,");
    expect(shortcutEl?.getAttribute("aria-hidden")).toBe("true");
    await act(async () => {
      settingsItem.click();
    });
    expect(onOpen).toHaveBeenCalledWith("/settings/general");
  });

  it("uses Ctrl+, on non-macOS, omits data-active when inactive, honors last settingsPath, custom identity, and routes Keyboard shortcuts & build row to keybindings/about", async () => {
    installMatchMediaMock(false);
    const onOpen = vi.fn();
    const { host } = renderMenu({
      onOpen,
      active: false,
      platform: "Linux x86_64",
      settingsPath: "/settings/appearance",
      identity: { name: "Jun", subtitle: "pen-macbookair" },
      build: "Demo",
    });

    const trigger = await openMenu(host);
    // Avoid data-active="false" which would hit app.css [data-active="false"] !important hover override.
    expect(trigger.getAttribute("data-active")).toBeNull();
    expect(trigger.getAttribute("aria-current")).toBeNull();
    const popup = document.body.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;

    expect(popup.querySelector("[data-rail-account-name]")?.textContent).toBe("Jun");
    expect(popup.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("pen-macbookair");

    const settingsItem = popup.querySelector<HTMLElement>('[data-rail-account-action="settings"]')!;
    expect(settingsItem.getAttribute("aria-keyshortcuts")).toBe("Control+,");
    expect(settingsItem.querySelector('[data-slot="menu-shortcut"]')?.textContent).toBe("Ctrl+,");
    await act(async () => {
      settingsItem.click();
    });
    expect(onOpen).toHaveBeenNthCalledWith(1, "/settings/appearance");

    // Re-open and click Keyboard shortcuts -> /settings/keybindings.
    await openMenu(host);
    const shortcutsItem = document.body.querySelector<HTMLElement>(
      '[data-rail-account-action="shortcuts"]',
    )!;
    expect(shortcutsItem.textContent).toContain("Keyboard shortcuts");
    await act(async () => {
      shortcutsItem.click();
    });
    expect(onOpen).toHaveBeenNthCalledWith(2, "/settings/keybindings");

    // Re-open and click build row -> /settings/about.
    await openMenu(host);
    const buildItem = document.body.querySelector<HTMLElement>("[data-rail-account-build]")!;
    expect(buildItem.textContent).toContain("Demo");
    expect(buildItem.getAttribute("aria-label")).toBe("About GOAT (Demo)");
    expect(buildItem.getAttribute("aria-disabled")).not.toBe("true");
    await act(async () => {
      buildItem.click();
    });
    expect(onOpen).toHaveBeenNthCalledWith(3, "/settings/about");
  });

  it("omits the build row when build is null and falls back to Local mode on blank identity name", async () => {
    installMatchMediaMock(false);
    const { host } = renderMenu({
      build: null,
      identity: { name: "   ", subtitle: "" },
    });

    await openMenu(host);
    const popup = document.body.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;
    expect(popup.querySelector("[data-rail-account-name]")?.textContent).toBe("Local mode");
    expect(popup.querySelector("[data-rail-account-subtitle]")?.textContent).toBe(
      "Settings & preferences",
    );
    expect(popup.querySelector("[data-rail-account-build]")).toBeNull();
    expect(popup.querySelectorAll('[role="menuitem"]').length).toBe(2);
  });

  it("switches System / Light / Dark live through useTheme(), syncs html.dark & localStorage, and stays reactive to external Appearance changes", async () => {
    const media = installMatchMediaMock(false);
    const { host } = renderMenu();

    await openMenu(host);
    const getRadio = (mode: "system" | "light" | "dark") =>
      document.body.querySelector<HTMLElement>(`[data-rail-account-theme="${mode}"]`)!;
    const getStatus = () =>
      document.body.querySelector<HTMLElement>("[data-rail-account-theme-status]")?.textContent;

    // Initial state: System (Light).
    expect(getRadio("system").getAttribute("aria-checked")).toBe("true");
    expect(getRadio("light").getAttribute("aria-checked")).toBe("false");
    expect(getRadio("dark").getAttribute("aria-checked")).toBe("false");
    expect(getStatus()).toBe("Auto (Light)");
    expect(document.documentElement.classList.contains("dark")).toBe(false);

    // Click Dark -> switches live, persists to goat2:theme, toggles html.dark, keeps popover open.
    await act(async () => {
      getRadio("dark").click();
    });
    expect(document.body.querySelector('[data-slot="menu-popup"]')).not.toBeNull();
    expect(getThemeMode()).toBe("dark");
    expect(getRenderedAppearance()).toBe("dark");
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("dark");
    expect(getRadio("dark").getAttribute("aria-checked")).toBe("true");
    expect(getStatus()).toBe("Dark");

    // Click Light -> removes html.dark and updates storage.
    await act(async () => {
      getRadio("light").click();
    });
    expect(getThemeMode()).toBe("light");
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(getRadio("light").getAttribute("aria-checked")).toBe("true");
    expect(getStatus()).toBe("Light");

    // Click System -> follows OS matchMedia changes live.
    await act(async () => {
      getRadio("system").click();
    });
    expect(getThemeMode()).toBe("system");
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("system");
    expect(getRadio("system").getAttribute("aria-checked")).toBe("true");
    expect(getStatus()).toBe("Auto (Light)");

    await act(async () => {
      media.setMatches(true);
    });
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(getStatus()).toBe("Auto (Dark)");

    // External update (same store as AppearanceSettingsScreen) updates RailAccountMenu reactively.
    await act(async () => {
      setTheme("light");
    });
    expect(getRadio("light").getAttribute("aria-checked")).toBe("true");
    expect(getRadio("system").getAttribute("aria-checked")).toBe("false");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(getStatus()).toBe("Light");
  });

  it("dismisses cleanly on Escape", async () => {
    installMatchMediaMock(false);
    const { host } = renderMenu();

    await openMenu(host);
    expect(document.body.querySelector('[data-slot="menu-popup"]')).not.toBeNull();

    await act(async () => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      await Promise.resolve();
    });
    expect(document.body.querySelector('[data-slot="menu-popup"]')).toBeNull();
  });
});
