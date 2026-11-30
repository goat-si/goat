// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat/contracts";
import { SETTINGS_APPEARANCE_PATH } from "../../../settings/SettingsMode.tsx";
import { SETTINGS_GROUPS, settingsSection } from "../../../settings/SettingsNav.tsx";
import { GhosttyTerminalSurface } from "../../terminal/ghostty/surface";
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

function mockGhosttySurfaceCreate() {
  // Unit project runs without React Compiler; keep TerminalFontPreview's WASM load pending in jsdom
  // so unmemoized ref callbacks do not re-mount in a loop or fetch relative .wasm URLs.
  return vi
    .spyOn(GhosttyTerminalSurface, "create")
    .mockImplementation(() => new Promise<GhosttyTerminalSurface>(() => {}));
}

let cleanup: (() => void) | null = null;
let disposeClientSettings: Disposable | null = null;

beforeEach(() => {
  localStorage.clear();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  setGoat2Location({ pathname: SETTINGS_APPEARANCE_PATH, hash: "", search: {}, state: {} });
  mockGhosttySurfaceCreate();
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

async function renderAppearanceScreen() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(V1I18n, null, createElement(AppearanceSettingsScreen)));
  });
  await act(async () => {
    await Promise.resolve();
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

  it("switches Light / Dark / System live and syncs store + DOM classes", async () => {
    const media = installMatchMediaMock(false);
    const container = await renderAppearanceScreen();

    const option = (mode: "system" | "light" | "dark") =>
      container.querySelector<HTMLButtonElement>(`button[data-theme-option="${mode}"]`)!;

    expect(option("system").getAttribute("aria-checked")).toBe("true");
    expect(document.documentElement.classList.contains("dark")).toBe(false);

    // Switch to Dark.
    await act(async () => {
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
    await act(async () => {
      option("light").click();
    });
    expect(option("light").getAttribute("aria-checked")).toBe("true");
    expect(getThemeMode()).toBe("light");
    expect(getRenderedAppearance()).toBe("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(document.documentElement.style.colorScheme).toBe("light");

    // Switch back to System and toggle OS dark mode.
    await act(async () => {
      option("system").click();
    });
    expect(option("system").getAttribute("aria-checked")).toBe("true");
    expect(getThemeMode()).toBe("system");

    await act(async () => {
      media.setMatches(true);
    });
    expect(getRenderedAppearance()).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
  });

  it("renders verbatim Typography section alongside high contrast, reduced motion, and desktop material disclosure", async () => {
    installMatchMediaMock(false);
    const container = await renderAppearanceScreen();

    // Honest disclosure for desktop-only window materials.
    const notice = container.querySelector("[data-desktop-material-notice]");
    expect(notice?.textContent).toMatch(/vibrancy|translucent/i);

    // Verbatim GOAT 1 TypographySection is mounted with Interface font, Monospace font, and Word wrap.
    expect(container.querySelector("#typography")).not.toBeNull();
    expect(container.querySelector('[aria-label="Interface font size"]')).not.toBeNull();
    expect(container.querySelector('[aria-label="Code font size"]')).not.toBeNull();
    expect(
      container.querySelector('[aria-label="Show advanced typography settings"]'),
    ).not.toBeNull();

    // Select a new interface font size (16 px -> 18 px) through GOAT 1's Select control.
    const interfaceSizeTrigger = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Interface font size"]',
    )!;
    await act(async () => {
      interfaceSizeTrigger.click();
    });
    const option18 = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (el) => el.textContent?.trim() === "18 px",
    );
    expect(option18).toBeDefined();
    await act(async () => {
      option18!.click();
    });
    expect(document.documentElement.style.fontSize).toBe("18px");

    // Select a new code font size (13 px -> 15 px) through GOAT 1's Select control.
    const codeSizeTrigger = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Code font size"]',
    )!;
    await act(async () => {
      codeSizeTrigger.click();
    });
    const option15 = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (el) => el.textContent?.trim() === "15 px",
    );
    expect(option15).toBeDefined();
    await act(async () => {
      option15!.click();
    });
    expect(document.documentElement.style.getPropertyValue("--font-size-code")).toBe("15px");
    expect(document.documentElement.style.getPropertyValue("--diffs-font-size")).toBe("15px");

    // Toggle High contrast.
    const contrastSwitch = container.querySelector<HTMLElement>('[aria-label="High contrast"]')!;
    await act(async () => {
      contrastSwitch.click();
    });
    expect(document.documentElement.getAttribute("data-high-contrast")).toBe("true");

    // Toggle Reduce motion.
    const motionSwitch = container.querySelector<HTMLElement>('[aria-label="Reduce motion"]')!;
    await act(async () => {
      motionSwitch.click();
    });
    expect(document.documentElement.getAttribute("data-reduced-motion")).toBe("true");
    expect(localStorage.getItem(REDUCED_MOTION_STORAGE_KEY)).toBe("true");

    await act(async () => {
      motionSwitch.click();
    });
    expect(document.documentElement.hasAttribute("data-reduced-motion")).toBe(false);
    expect(localStorage.getItem(REDUCED_MOTION_STORAGE_KEY)).toBeNull();
  });
});
