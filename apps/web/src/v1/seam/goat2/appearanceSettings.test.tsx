// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat/contracts";
import { SETTINGS_APPEARANCE_PATH } from "../../../settings/SettingsMode.tsx";
import { SETTINGS_GROUPS, settingsSection } from "../../../settings/SettingsNav.tsx";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import {
  REDUCED_MOTION_STORAGE_KEY,
  __resetAppearancePrefsForTests,
} from "../hooks/useAppearancePrefs.ts";
import {
  THEME_STORAGE_KEY,
  __resetThemeStoreForTests,
  getRenderedAppearance,
  getThemeMode,
} from "../hooks/useTheme.ts";
import { setGoat2Location } from "../npm/tanstack-react-router.tsx";
import { AppearanceSettingsScreen } from "./AppearanceSettingsScreen.tsx";
import { V1I18n } from "./i18n.tsx";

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
let disposeClientSettings: Disposable | null = null;

beforeEach(() => {
  localStorage.clear();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  setGoat2Location({ pathname: SETTINGS_APPEARANCE_PATH, hash: "", search: {}, state: {} });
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
  disposeClientSettings?.[Symbol.dispose]();
  disposeClientSettings = null;
  vi.restoreAllMocks();
  localStorage.clear();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  document.body.innerHTML = "";
});

function renderAppearanceScreen() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(V1I18n, null, createElement(AppearanceSettingsScreen)));
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

describe("Settings › Appearance", () => {
  it("marks /settings/appearance as live in SettingsNav", () => {
    const entry = settingsSection(SETTINGS_APPEARANCE_PATH);
    expect(entry).not.toBeNull();
    expect(entry?.label).toBe("Appearance");
    expect(entry?.live).toBe(true);
    expect(
      SETTINGS_GROUPS.flatMap((g) => g.sections).some(
        (s) => s.path === SETTINGS_APPEARANCE_PATH && s.live,
      ),
    ).toBe(true);
  });

  it("switches Light / Dark / System live and syncs store + DOM classes", () => {
    const media = installMatchMediaMock(false);
    const container = renderAppearanceScreen();

    const option = (mode: "system" | "light" | "dark") =>
      container.querySelector<HTMLButtonElement>(`button[data-theme-option="${mode}"]`)!;

    expect(option("system").getAttribute("aria-checked")).toBe("true");
    expect(document.documentElement.classList.contains("dark")).toBe(false);

    // Switch to Dark.
    act(() => {
      option("dark").click();
    });
    expect(option("dark").getAttribute("aria-checked")).toBe("true");
    expect(getThemeMode()).toBe("dark");
    expect(getRenderedAppearance()).toBe("dark");
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    expect(document.documentElement.style.colorScheme).toBe("dark");

    // Switch to Light.
    act(() => {
      option("light").click();
    });
    expect(option("light").getAttribute("aria-checked")).toBe("true");
    expect(getThemeMode()).toBe("light");
    expect(getRenderedAppearance()).toBe("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(document.documentElement.style.colorScheme).toBe("light");

    // Switch back to System and toggle OS dark mode.
    act(() => {
      option("system").click();
    });
    expect(option("system").getAttribute("aria-checked")).toBe("true");
    expect(getThemeMode()).toBe("system");

    act(() => {
      media.setMatches(true);
    });
    expect(getRenderedAppearance()).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
  });

  it("updates live font sizes, high contrast, reduced motion, and shows desktop material disclosure", async () => {
    installMatchMediaMock(false);
    const container = renderAppearanceScreen();

    // Honest disclosure for desktop-only window materials.
    const notice = container.querySelector('[data-desktop-material-notice]');
    expect(notice?.textContent).toMatch(/vibrancy|translucent/i);

    // Increase interface font size (16px -> 17px).
    const incInterface = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Increase interface font size"]',
    )!;
    await act(async () => {
      incInterface.click();
    });
    expect(container.querySelector('[data-testid="interface-font-size-value"]')?.textContent).toBe("17px");
    expect(document.documentElement.style.fontSize).toBe("17px");

    // Increase code font size (13px -> 14px).
    const incCode = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Increase code font size"]',
    )!;
    await act(async () => {
      incCode.click();
    });
    expect(container.querySelector('[data-testid="code-font-size-value"]')?.textContent).toBe("14px");
    expect(document.documentElement.style.getPropertyValue("--font-size-code")).toBe("14px");
    expect(document.documentElement.style.getPropertyValue("--diffs-font-size")).toBe("14px");

    // Toggle High contrast.
    const contrastSwitch = container.querySelector<HTMLElement>('[aria-label="High contrast"]')!;
    await act(async () => {
      contrastSwitch.click();
    });
    expect(document.documentElement.getAttribute("data-high-contrast")).toBe("true");

    // Toggle Reduce motion.
    const motionSwitch = container.querySelector<HTMLElement>('[aria-label="Reduce motion"]')!;
    act(() => {
      motionSwitch.click();
    });
    expect(document.documentElement.getAttribute("data-reduced-motion")).toBe("true");
    expect(localStorage.getItem(REDUCED_MOTION_STORAGE_KEY)).toBe("true");

    act(() => {
      motionSwitch.click();
    });
    expect(document.documentElement.hasAttribute("data-reduced-motion")).toBe(false);
    expect(localStorage.getItem(REDUCED_MOTION_STORAGE_KEY)).toBeNull();
  });
});
