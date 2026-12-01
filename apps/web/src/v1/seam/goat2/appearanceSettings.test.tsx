// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat/contracts";
import type { HostSettings } from "@goat2/contracts-rs";
import { HostProvider } from "../../../host/HostProvider.tsx";
import type { HostClient } from "../../../host/client.ts";
import { setWebLocaleForTest } from "../../../i18n/index.ts";
import { SETTINGS_APPEARANCE_PATH } from "../../../settings/SettingsMode.tsx";
import { SETTINGS_GROUPS, settingsSection } from "../../../settings/SettingsNav.tsx";
import { GhosttyTerminalSurface } from "../../terminal/ghostty/surface";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import {
  REDUCED_MOTION_STORAGE_KEY,
  __resetAppearancePrefsForTests,
  initializeAppearance,
} from "../hooks/useAppearancePrefs.ts";
import {
  THEME_STORAGE_KEY,
  __resetThemeStoreForTests,
  getRenderedAppearance,
  getThemeMode,
  setTheme,
} from "../hooks/useTheme.ts";
import { setGoat2Location } from "../npm/tanstack-react-router.tsx";
import { AppearanceSettingsScreen } from "./AppearanceSettingsScreen.tsx";
import {
  ACTIVE_THEME_PALETTE_STORAGE_KEY,
  CUSTOM_THEMES_STORAGE_KEY,
  MIN_IMPORT_CONTRAST,
  __resetThemePaletteForTests,
  parseImportedThemeJson,
} from "./appearanceThemeImport.ts";
import { DEFAULT_HOST_SETTINGS } from "./generalSettingsHost.ts";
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
  setWebLocaleForTest(null);
  document.documentElement.lang = "en";
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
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
  setWebLocaleForTest(null);
  document.documentElement.lang = "en";
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
  document.body.innerHTML = "";
});

async function renderAppearanceScreen(client?: HostClient) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const screen = createElement(V1I18n, null, createElement(AppearanceSettingsScreen));
  const tree = client
    ? createElement(
        HostProvider,
        { value: { client, now: () => new Date(), desktop: false, build: null } },
        screen,
      )
    : screen;
  await act(async () => {
    root.render(tree);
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

function createFakeHostClient(initialSettings: HostSettings) {
  let settings = initialSettings;
  const settingsListeners = new Set<(next: HostSettings | null) => void>();
  const connListeners = new Set<() => void>();
  const commandSpy = vi.fn(async (cmd: Record<string, unknown>) => {
    if (cmd.type === "update_settings" && typeof cmd.enableAgentThemeWrites === "boolean") {
      settings = { ...settings, enableAgentThemeWrites: cmd.enableAgentThemeWrites };
      for (const listener of settingsListeners) listener(settings);
    }
    return { ok: true as const };
  });
  const client = {
    getSnapshot: () => ({ connection: "open", everConnected: true }),
    setDocumentHidden: () => {},
    subscribe: (listener: () => void) => {
      connListeners.add(listener);
      return () => {
        connListeners.delete(listener);
      };
    },
    watchSettings: (listener: (next: HostSettings | null) => void) => {
      settingsListeners.add(listener);
      listener(settings);
      return () => {
        settingsListeners.delete(listener);
      };
    },
    command: commandSpy,
  } as unknown as HostClient;
  return { client, commandSpy };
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
      await Promise.resolve();
    });
    expect(document.documentElement.style.fontSize).toBe("18px");

    // Select a new code font size (13 px -> 15 px) through GOAT 1's Select control.
    const codeSizeTrigger = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Code font size"]',
    )!;
    await act(async () => {
      codeSizeTrigger.click();
      await Promise.resolve();
    });
    const option15 = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (el) => el.textContent?.trim() === "15 px",
    );
    expect(option15).toBeDefined();
    await act(async () => {
      option15!.click();
      await Promise.resolve();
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

  it("selects built-in color palettes, syncs DOM tokens, and resets to Default", async () => {
    installMatchMediaMock(false);
    const container = await renderAppearanceScreen();

    const groveBtn = container.querySelector<HTMLButtonElement>('button[data-palette-option="grove"]')!;
    expect(groveBtn).not.toBeNull();
    await act(async () => {
      groveBtn.click();
    });
    expect(groveBtn.getAttribute("aria-checked")).toBe("true");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("grove");
    expect(document.documentElement.style.getPropertyValue("--background")).toContain("oklch(");
    expect(localStorage.getItem(ACTIVE_THEME_PALETTE_STORAGE_KEY)).toBe("grove");

    const resetBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Reset color theme to default"]',
    )!;
    expect(resetBtn).not.toBeNull();
    await act(async () => {
      resetBtn.click();
    });
    expect(document.documentElement.hasAttribute("data-theme-palette")).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--background")).toBe("");
    expect(localStorage.getItem(ACTIVE_THEME_PALETTE_STORAGE_KEY)).toBeNull();
  });

  it("imports valid editor theme JSON, handles invalid JSON errors, and removes custom themes", async () => {
    installMatchMediaMock(false);
    const container = await renderAppearanceScreen();

    const toggle = container.querySelector<HTMLButtonElement>("[data-theme-import-toggle]")!;
    await act(async () => {
      toggle.click();
    });

    const textarea = container.querySelector<HTMLTextAreaElement>("[data-theme-import-textarea]")!;
    const applyBtn = container.querySelector<HTMLButtonElement>("[data-theme-import-apply]")!;
    const setTextareaValue = async (val: string) => {
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
      await act(async () => {
        setter?.call(textarea, val);
        textarea.dispatchEvent(new Event("input", { bubbles: true }));
      });
    };

    // Invalid JSON displays an actionable inline error.
    await setTextareaValue("{ invalid json");
    await act(async () => {
      applyBtn.click();
    });
    const errorBox = container.querySelector("[data-theme-import-error]");
    expect(errorBox?.textContent).toMatch(/invalid json/i);

    // Clear resets the error.
    const clearBtn = container.querySelector<HTMLButtonElement>("[data-theme-import-clear]")!;
    await act(async () => {
      clearBtn.click();
    });
    expect(container.querySelector("[data-theme-import-error]")).toBeNull();

    // Valid editor theme JSON imports, applies live, and persists.
    const validThemeJson = JSON.stringify({
      name: "Midnight Paper",
      type: "dark",
      colors: {
        "editor.background": "#151821",
        "editor.foreground": "#e8edf5",
        "sideBar.background": "#10131a",
        "button.background": "#2563eb",
        "button.foreground": "#ffffff",
      },
    });
    await setTextareaValue(validThemeJson);
    await act(async () => {
      applyBtn.click();
    });

    expect(container.querySelector("[data-theme-import-error]")).toBeNull();
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("custom-midnight-paper");
    expect(document.documentElement.style.getPropertyValue("--background")).toBe("#151821");
    expect(localStorage.getItem(CUSTOM_THEMES_STORAGE_KEY)).toContain("Midnight Paper");

    // Removing the imported theme reverts to Default.
    const removeBtn = container.querySelector<HTMLButtonElement>(
      'button[data-remove-custom-palette="custom-midnight-paper"]',
    )!;
    expect(removeBtn).not.toBeNull();
    await act(async () => {
      removeBtn.click();
    });
    expect(document.documentElement.hasAttribute("data-theme-palette")).toBe(false);
    expect(localStorage.getItem(CUSTOM_THEMES_STORAGE_KEY)).toBeNull();
  });

  it("toggles Agent theme changes when host is live and discloses when disconnected", async () => {
    installMatchMediaMock(false);

    // Disconnected: switch is disabled with honest disclosure.
    const offlineContainer = await renderAppearanceScreen();
    const offlineSwitch = offlineContainer.querySelector<HTMLElement>(
      '[aria-label="Agent theme changes"]',
    )!;
    expect(offlineSwitch.getAttribute("aria-disabled")).toBe("true");
    expect(offlineContainer.textContent).toContain("Connect to a GOAT host");
    cleanup?.();
    cleanup = null;

    // Connected: switch sends update_settings with enableAgentThemeWrites.
    const { client, commandSpy } = createFakeHostClient({
      ...DEFAULT_HOST_SETTINGS,
      enableAgentThemeWrites: false,
    });
    const liveContainer = await renderAppearanceScreen(client);
    const liveSwitch = liveContainer.querySelector<HTMLElement>(
      '[aria-label="Agent theme changes"]',
    )!;
    expect(liveSwitch.getAttribute("aria-disabled")).not.toBe("true");
    expect(liveSwitch.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      liveSwitch.click();
    });
    expect(commandSpy).toHaveBeenCalledWith({
      type: "update_settings",
      enableAgentThemeWrites: true,
    });
    expect(liveSwitch.getAttribute("aria-checked")).toBe("true");
  });

  it("renders Korean translations cleanly when locale is ko", async () => {
    installMatchMediaMock(false);
    setWebLocaleForTest("ko");
    const container = await renderAppearanceScreen();

    expect(container.textContent).toContain("테마");
    expect(container.textContent).toContain("화면 모드");
    expect(container.textContent).toContain("색상 테마");
    expect(container.textContent).toContain("테마 JSON 가져오기");
    expect(container.textContent).toContain("에이전트 테마 변경");
    expect(container.textContent).toContain("동작 줄이기");
  });

  it("restores built-in and imported palettes at startup via initializeAppearance without mounting settings", () => {
    const media = installMatchMediaMock(false);

    // Simulate persisted built-in palette after reload (AppearanceSettingsScreen is never mounted).
    localStorage.setItem(ACTIVE_THEME_PALETTE_STORAGE_KEY, "grove");
    initializeAppearance();

    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("grove");
    const lightBg = document.documentElement.style.getPropertyValue("--background");
    expect(lightBg).toContain("oklch(");

    // Switching OS appearance to dark updates the palette variant automatically while settings is closed.
    media.setMatches(true);
    const darkBg = document.documentElement.style.getPropertyValue("--background");
    expect(darkBg).toContain("oklch(");
    expect(darkBg).not.toBe(lightBg);

    // Simulate reload with an imported custom theme stored in localStorage.
    __resetThemeStoreForTests();
    __resetAppearancePrefsForTests();
    __resetThemePaletteForTests();
    localStorage.setItem(ACTIVE_THEME_PALETTE_STORAGE_KEY, "custom-midnight-paper");
    localStorage.setItem(
      CUSTOM_THEMES_STORAGE_KEY,
      JSON.stringify([
        {
          id: "custom-midnight-paper",
          label: "Midnight Paper",
          appearance: "dark",
          colors: {
            canvas: "#151821",
            text: "#e8edf5",
            accent: "#2563eb",
          },
          source: "editor-json",
        },
      ]),
    );
    initializeAppearance();
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe(
      "custom-midnight-paper",
    );
    expect(document.documentElement.style.getPropertyValue("--background")).toBe("#151821");

    // Switching theme mode explicitly keeps the imported palette applied.
    setTheme("light");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe(
      "custom-midnight-paper",
    );
  });

  it("enforces WCAG AA 4.5:1 minimum contrast on imported theme JSON", () => {
    expect(MIN_IMPORT_CONTRAST).toBe(4.5);
    // #888888 on #ffffff has ~3.54:1 contrast (passes 3.0, must fail 4.5).
    const res = parseImportedThemeJson(
      JSON.stringify({
        name: "Low Contrast",
        colors: {
          canvas: "#ffffff",
          text: "#888888",
        },
      }),
    );
    expect(res.ok).toBe(false);
    if (!res.ok) {
      expect(res.errorCode).toBe("low_contrast");
      expect(res.detail).toContain("4.5:1");
    }
  });
});
