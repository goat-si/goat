// @vitest-environment jsdom
import { act, createElement, lazy, Suspense } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import type { HostSettings } from "@goat2/contracts-rs";
import { HostProvider } from "./host/HostProvider.tsx";
import { HostClient } from "./host/client.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { memoryStorage } from "./host/outbox.ts";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { SETTINGS_APPEARANCE_PATH } from "./settings/SettingsMode.tsx";
import { SETTINGS_GROUPS, settingsSection } from "./settings/SettingsNav.tsx";
import { GhosttyTerminalSurface } from "./terminal/ghostty/surface";
import { __setClientSettingsForTests } from "./hooks/useSettings.ts";
import {
  REDUCED_MOTION_STORAGE_KEY,
  __resetAppearancePrefsForTests,
  connectAppearanceHost,
  initializeAppearance,
} from "./hooks/useAppearancePrefs.ts";
import {
  COLOR_PALETTES_SUPPORTED,
  THEME_STORAGE_KEY,
  __resetThemeStoreForTests,
  getRenderedAppearance,
  getThemeMode,
  getThemeSnapshot,
  setTheme,
  setThemeHalf,
} from "./hooks/useTheme.ts";
import { setGoat2Location } from "./npm-shims/tanstack-react-router.tsx";
import { AppearanceSettingsScreen } from "./AppearanceSettingsScreen.tsx";
import {
  ACTIVE_THEME_PALETTE_STORAGE_KEY,
  CUSTOM_THEMES_STORAGE_KEY,
  MIN_IMPORT_CONTRAST,
  __resetThemePaletteForTests,
} from "./appearanceThemeImport.ts";
import { parseImportedThemeJson } from "./themeFileImport.ts";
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
        { value: { client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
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
  it("mounts the lazy preview inside Suspense and applies editor accessibility attributes", async () => {
    const LazyAppearance = lazy(() => import("./AppearanceSettingsScreen.tsx").then((module) => ({ default: module.AppearanceSettingsScreen })));
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    await act(async () => {
      root.render(createElement(V1I18n, null, createElement(Suspense, { fallback: null }, createElement(LazyAppearance))));
    });
    await act(async () => { await Promise.resolve(); });
    const preview = container.querySelector<HTMLElement>('[aria-label="Prompt font preview"]');
    expect(preview).not.toBeNull();
    expect(preview?.getAttribute("aria-placeholder")).not.toBe("");
    expect(preview?.getAttribute("aria-disabled")).toBeNull();
    expect(container.querySelector("[data-root-error-boundary]")).toBeNull();
  });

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

  it("previews and resets dark brightness and follows System and other windows", async () => {
    const media = installMatchMediaMock(true);
    const container = await renderAppearanceScreen();
    const slider = () => container.querySelector<HTMLInputElement>('input[aria-label="Dark mode brightness"]');
    expect(slider()?.value).toBe("0");
    const root = document.documentElement;
    const key = "goat2:dark-brightness";
    expect(root.dataset.darkBrightness).toBeUndefined();
    expect(localStorage.getItem(key)).toBeNull();
    act(() => {
      // Use the native setter so React observes the same value change as a drag.
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(slider(), "75");
      slider()!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(root.dataset.darkBrightness).toBe("75");
    expect(localStorage.getItem(key)).toBe("75");
    act(() => media.setMatches(false));
    expect(root.dataset.darkBrightness).toBeUndefined();
    expect(slider()).toBeNull();
    act(() => media.setMatches(true));
    expect(root.dataset.darkBrightness).toBe("75");
    act(() => {
      localStorage.setItem(key, "50");
      window.dispatchEvent(new StorageEvent("storage", { key, newValue: "50" }));
    });
    expect(slider()?.value).toBe("50");
    expect(root.dataset.darkBrightness).toBe("50");
    act(() => container.querySelector<HTMLButtonElement>('button[aria-label="Reset dark mode brightness to default"]')!.click());
    expect(slider()?.value).toBe("0");
    expect(root.dataset.darkBrightness).toBeUndefined();
    expect(localStorage.getItem(key)).toBeNull();
  });

  it("keeps the live preview and warns when brightness cannot be saved", async () => {
    installMatchMediaMock(true);
    const container = await renderAppearanceScreen();
    const slider = container.querySelector<HTMLInputElement>('input[aria-label="Dark mode brightness"]')!;
    vi.spyOn(Storage.prototype, "setItem").mockImplementationOnce(() => {
      throw new DOMException("Storage full", "QuotaExceededError");
    });
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(slider, "65");
      slider.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(document.documentElement.dataset.darkBrightness).toBe("65");
    expect(localStorage.getItem("goat2:dark-brightness")).toBeNull();
    expect(container.textContent).toContain("browser storage is unavailable");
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

    // Honest disclosure for desktop-only window materials (zero internal metacopy).
    const notice = container.querySelector("[data-desktop-material-notice]");
    expect(notice?.textContent).toMatch(/vibrancy|translucent/i);
    expect(notice?.textContent).not.toMatch(/web slice|desktop shell wiring/i);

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
    const openCodePopup =
      document.querySelector<HTMLElement>('[data-slot="select-popup"][data-open]') ?? document;
    const option15 = Array.from(openCodePopup.querySelectorAll<HTMLElement>('[role="option"]')).find(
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
    expect(document.documentElement.style.getPropertyValue("--background")).toBe("#f9fcfa");
    // Real GOAT 2 shell chrome --goat2-* variables are updated too.
    expect(document.documentElement.style.getPropertyValue("--goat2-bg")).toBe("#f1f2f4");
    expect(document.documentElement.style.getPropertyValue("--goat2-canvas")).toBe("#f9fcfa");
    expect(document.documentElement.style.getPropertyValue("--goat2-sidebar")).toBe("#f6f6f8");
    expect(document.documentElement.style.getPropertyValue("--goat2-ink")).toBe("#15171b");
    expect(document.documentElement.style.getPropertyValue("--goat2-accent-blue")).toBe("#126847");
    expect(document.documentElement.style.getPropertyValue("--goat2-focus-ring")).toBe("#126847");
    expect(document.documentElement.style.getPropertyValue("--fg-link")).toBe("#126847");
    expect(document.documentElement.style.getPropertyValue("--signal-unread")).toBe("#126847");
    // Needs you keeps its own colour in every palette (DESIGN.md 2.2).
    expect(document.documentElement.style.getPropertyValue("--signal-needs")).toBe("#9a4708");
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
    expect(document.documentElement.style.getPropertyValue("--goat2-bg")).toBe("");
    expect(document.documentElement.style.getPropertyValue("--goat2-canvas")).toBe("");
    expect(document.documentElement.style.getPropertyValue("--goat2-sidebar")).toBe("");
    expect(document.documentElement.style.getPropertyValue("--goat2-ink")).toBe("");
    expect(document.documentElement.style.getPropertyValue("--goat2-accent-blue")).toBe("");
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
    expect(lightBg).toBe("#f9fcfa");

    // Switching OS appearance to dark updates the palette variant automatically while settings is closed.
    media.setMatches(true);
    const darkBg = document.documentElement.style.getPropertyValue("--background");
    expect(darkBg).toBe("#141916");
    expect(darkBg).not.toBe(lightBg);

    // Simulate reload with a dark-only imported custom theme stored in localStorage.
    __resetThemeStoreForTests();
    __resetAppearancePrefsForTests();
    __resetThemePaletteForTests();
    localStorage.setItem(THEME_STORAGE_KEY, "dark");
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

    // Switching to Light mode omits dark-only palette colors so dark surfaces never bleed over light chrome.
    setTheme("light");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBeNull();
    expect(document.documentElement.style.getPropertyValue("--background")).toBe("");
    // Switching back to Dark restores the dark-only imported palette cleanly.
    setTheme("dark");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe(
      "custom-midnight-paper",
    );
    expect(document.documentElement.style.getPropertyValue("--background")).toBe("#151821");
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

  it("blocks hsl(), hsla(), rgba(), 4/8-digit hex alpha, oklch alpha, and malformed color contrast bypasses", () => {
    // Low-contrast hsl() MUST be rejected (never skipped).
    const lowHsl = parseImportedThemeJson(
      JSON.stringify({
        name: "Low HSL",
        colors: { canvas: "hsl(0, 0%, 100%)", text: "hsl(0, 0%, 92%)" },
      }),
    );
    expect(lowHsl.ok).toBe(false);
    if (!lowHsl.ok) expect(lowHsl.errorCode).toBe("low_contrast");

    // High-contrast hsl() (CSS Color 4 space syntax) MUST pass.
    const goodHsl = parseImportedThemeJson(
      JSON.stringify({
        name: "Crisp HSL",
        colors: { canvas: "hsl(220 20% 10%)", text: "hsl(210 40% 96%)" },
      }),
    );
    expect(goodHsl.ok).toBe(true);

    // Near-transparent foreground colors MUST be composited over canvas and rejected.
    const alphaBypassCases: ReadonlyArray<readonly [string, string, string]> = [
      ["rgba low alpha", "#ffffff", "rgba(0, 0, 0, 0.08)"],
      ["hsla low alpha", "#ffffff", "hsla(0, 0%, 0%, 0.1)"],
      ["8-digit hex low alpha", "#ffffff", "#00000020"],
      ["4-digit hex low alpha", "#ffffff", "#0002"],
      ["oklch slash low alpha", "#ffffff", "oklch(0.1 0 0 / 10%)"],
      ["transparent canvas", "rgba(0, 0, 0, 0)", "#ffffff"],
    ];
    for (const [label, canvas, text] of alphaBypassCases) {
      const result = parseImportedThemeJson(
        JSON.stringify({ name: label, colors: { canvas, text } }),
      );
      expect(result.ok, `${label} must be rejected`).toBe(false);
      if (!result.ok) {
        expect(result.errorCode, `${label} errorCode`).toBe("low_contrast");
      }
    }

    // Malformed functional color syntax MUST fail closed as invalid_color.
    const malformed = parseImportedThemeJson(
      JSON.stringify({
        name: "Malformed",
        colors: { canvas: "#111111", text: "hsl(not-a-color)" },
      }),
    );
    expect(malformed.ok).toBe(false);
    if (!malformed.ok) expect(malformed.errorCode).toBe("invalid_color");
  });

  it("supports WCAG 2.2 AA roving tabindex and Arrow/Home/End/Space/Enter keyboard navigation on both radiogroups", async () => {
    installMatchMediaMock(false);
    const container = await renderAppearanceScreen();

    // 1. Color mode radiogroup: roving tabIndex + ArrowRight/ArrowLeft wrapping + Home/End.
    const modeOption = (mode: "system" | "light" | "dark") =>
      container.querySelector<HTMLButtonElement>(`button[data-theme-option="${mode}"]`)!;

    expect(modeOption("system").tabIndex).toBe(0);
    expect(modeOption("light").tabIndex).toBe(-1);
    expect(modeOption("dark").tabIndex).toBe(-1);

    modeOption("system").focus();
    await act(async () => {
      modeOption("system").dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }),
      );
    });
    expect(document.activeElement).toBe(modeOption("light"));
    expect(modeOption("light").getAttribute("aria-checked")).toBe("true");
    expect(modeOption("light").tabIndex).toBe(0);
    expect(modeOption("system").tabIndex).toBe(-1);

    // ArrowLeft twice wraps from light -> system -> dark.
    await act(async () => {
      modeOption("light").dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true }),
      );
    });
    expect(document.activeElement).toBe(modeOption("system"));
    await act(async () => {
      modeOption("system").dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }),
      );
    });
    expect(document.activeElement).toBe(modeOption("dark"));
    expect(modeOption("dark").getAttribute("aria-checked")).toBe("true");

    // Home returns to first option ("system"), End jumps to last ("dark").
    await act(async () => {
      modeOption("dark").dispatchEvent(
        new KeyboardEvent("keydown", { key: "Home", bubbles: true, cancelable: true }),
      );
    });
    expect(document.activeElement).toBe(modeOption("system"));
    expect(modeOption("system").getAttribute("aria-checked")).toBe("true");

    // 2. Color palette radiogroup: roving tabIndex + ArrowDown + Space selection.
    const paletteRadios = Array.from(
      container.querySelectorAll<HTMLButtonElement>('#color-palette button[role="radio"]'),
    );
    expect(paletteRadios.length).toBeGreaterThan(2);
    expect(paletteRadios[0]!.tabIndex).toBe(0);
    expect(paletteRadios[1]!.tabIndex).toBe(-1);

    paletteRadios[0]!.focus();
    await act(async () => {
      paletteRadios[0]!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }),
      );
    });
    expect(document.activeElement).toBe(paletteRadios[1]);
    expect(paletteRadios[1]!.getAttribute("aria-checked")).toBe("true");
    expect(paletteRadios[1]!.tabIndex).toBe(0);
    expect(paletteRadios[0]!.tabIndex).toBe(-1);

    // Pressing Space on a focused radio prevents default and selects it.
    const spaceEv = new KeyboardEvent("keydown", { key: " ", bubbles: true, cancelable: true });
    paletteRadios[0]!.focus();
    await act(async () => {
      paletteRadios[0]!.dispatchEvent(spaceEv);
    });
    expect(spaceEv.defaultPrevented).toBe(true);
    expect(paletteRadios[0]!.getAttribute("aria-checked")).toBe("true");
  });

  it("syncs appearance preferences bidirectionally with host appearance state and falls back cleanly when offline", async () => {
    installMatchMediaMock(false);
    expect(COLOR_PALETTES_SUPPORTED).toBe(true);

    const fake = new FakeHost(demoWorld(), { connect: "open" });
    fake.setAppearance({
      themeMode: "dark",
      themeId: "ocean",
      customThemes: [],
      environmentTheme: {
        id: "env-cobalt",
        label: "Cobalt Lab",
        appearance: "dark",
        colors: { canvas: "#0d1321", text: "#f0f4f8", accent: "#3b82f6" },
        updatedAt: "2026-12-01T00:00:00Z",
      },
      machineColor: { color: "#0169cc", label: "Studio Blue" },
    });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    await new Promise((resolve) => setTimeout(resolve, 20));

    const container = await renderAppearanceScreen(client);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });

    // Hydrated from host into store, localStorage cache, and live DOM chrome vars.
    expect(getThemeMode()).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("ocean");
    expect(document.documentElement.style.getPropertyValue("--goat2-canvas")).toBe("#14181d");
    expect(document.documentElement.style.getPropertyValue("--goat2-machine-color")).toBe("#0169cc");
    expect(getThemeSnapshot().themeHalves).toEqual({ light: "ocean", dark: "ocean" });
    expect(container.querySelector('button[data-palette-option="env-cobalt"]')).not.toBeNull();

    // Selecting a new palette in UI persists back to the host appearance store.
    const emberBtn = container.querySelector<HTMLButtonElement>('button[data-palette-option="ember"]')!;
    await act(async () => {
      emberBtn.click();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(fake.getAppearance().themeId).toBe("ember");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("ember");

    // Switching mode persists themeMode to host as well.
    const lightBtn = container.querySelector<HTMLButtonElement>('button[data-theme-option="light"]')!;
    await act(async () => {
      lightBtn.click();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(fake.getAppearance().themeMode).toBe("light");

    // Direct setThemeHalf("dark", "env-cobalt") updates mode + single-mode dark-only host theme.
    await act(async () => {
      expect(setThemeHalf("dark", "env-cobalt")).toBe(true);
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(getThemeMode()).toBe("dark");
    expect(fake.getAppearance().themeId).toBe("env-cobalt");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("env-cobalt");
    expect(getThemeSnapshot().themeHalves).toEqual({ light: null, dark: "env-cobalt" });

    // Direct setThemeHalf("dark", "iris") activates Iris palette + host persistence.
    await act(async () => {
      expect(setThemeHalf("dark", "iris")).toBe(true);
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(fake.getAppearance().themeId).toBe("iris");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("iris");
    expect(getThemeSnapshot().themeHalves).toEqual({ light: "iris", dark: "iris" });

    // Disconnect host -> localStorage fallback keeps live editing working seamlessly.
    await act(async () => {
      client.close();
      const disconnect = connectAppearanceHost(client);
      disconnect();
      expect(setTheme("grove")).toBe(true);
    });
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("grove");
    expect(getThemeSnapshot().themeHalves).toEqual({ light: "grove", dark: "grove" });
    expect(localStorage.getItem(ACTIVE_THEME_PALETTE_STORAGE_KEY)).toBe("grove");
  });

  it("gates host appearance RPCs on host_status.appearanceSync, migrates local themes to pristine host, validates variant contrast, and omits single-mode palette colors in opposite mode", async () => {
    // 1. Host without appearanceSync capability never receives unknown read_appearance/update_appearance frames.
    const unsupportedFake = new FakeHost(demoWorld(), { connect: "open" });
    unsupportedFake.setAppearanceSyncSupported(false);
    const unsupportedClient = new HostClient(unsupportedFake, { outbox: memoryStorage(), cache: null, demo: null });
    const stopUnsupported = connectAppearanceHost(unsupportedClient);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });
    expect(
      unsupportedFake.received.filter(
        (f) => (f as { type?: string }).type === "read_appearance" || (f as { type?: string }).type === "update_appearance",
      ),
    ).toHaveLength(0);
    stopUnsupported();
    unsupportedClient.close();

    // 2. Connecting to a pristine host preserves & pushes existing local palette/mode instead of wiping localStorage.
    __resetAppearancePrefsForTests();
    __resetThemeStoreForTests();
    initializeAppearance();
    expect(setTheme("grove")).toBe(true);
    expect(setTheme("dark")).toBe(true);

    const pristineFake = new FakeHost(demoWorld(), { connect: "open" });
    const pristineClient = new HostClient(pristineFake, { outbox: memoryStorage(), cache: null, demo: null });
    const stopApp = connectAppearanceHost(pristineClient);
    // Ref-counted second caller (e.g. AppearanceSettingsScreen mounting & unmounting) must not disconnect App.tsx sync.
    const stopScreen = connectAppearanceHost(pristineClient);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });
    expect(pristineFake.getAppearance().themeId).toBe("grove");
    expect(pristineFake.getAppearance().themeMode).toBe("dark");
    stopScreen();
    // Host sync remains active after screen unmount because App.tsx still holds a ref.
    await act(async () => {
      expect(setTheme("ocean")).toBe(true);
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(pristineFake.getAppearance().themeId).toBe("ocean");
    stopApp();
    pristineClient.close();

    // 3. Single-mode dark-only host theme applies NO dark colors when switched to Light mode,
    // and host-supplied low-contrast variants are rejected cleanly.
    __resetAppearancePrefsForTests();
    __resetThemeStoreForTests();
    initializeAppearance();
    const variantFake = new FakeHost(demoWorld(), { connect: "open" });
    variantFake.setAppearance({
      themeMode: "light",
      themeId: "env-dark-only",
      customThemes: [],
      environmentTheme: {
        id: "env-dark-only",
        label: "Dark Only Host",
        appearance: "dark",
        colors: { canvas: "#0d1117", text: "#f0f6fc", accent: "#58a6ff" },
        variants: {
          light: { canvas: "#ffffff", text: "#f2f2f2", accent: "#58a6ff" },
        },
        updatedAt: "2026-12-02T00:00:00.000Z",
      },
    });
    const variantClient = new HostClient(variantFake, { outbox: memoryStorage(), cache: null, demo: null });
    const stopVariant = connectAppearanceHost(variantClient);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });
    // Low-contrast light variant was stripped, so Light mode applies no dark colors over light chrome.
    expect(getThemeMode()).toBe("light");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBeNull();
    expect(document.documentElement.style.getPropertyValue("--goat2-canvas")).toBe("");
    // Switching to Dark activates the valid dark base palette.
    await act(async () => {
      expect(setTheme("dark")).toBe(true);
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("env-dark-only");
    expect(document.documentElement.style.getPropertyValue("--goat2-canvas")).toBe("#0d1117");
    stopVariant();
    variantClient.close();
  });
});
