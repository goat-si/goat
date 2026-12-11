// @vitest-environment jsdom
// PRD part6 done condition 1 (VS Code theme import): Settings > Appearance turns a VS Code color theme .json into
// GOAT 2 color tokens the way GOAT 1 does (v1 apps/web/src/vscodeThemeImport.ts @916b5ccc1b2), offers it as a
// selectable palette and keeps it across a restart. Each test drives the screen and reads what the window paints.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { setWebLocaleForTest } from "../../../i18n/index.ts";
import { SETTINGS_APPEARANCE_PATH } from "../../../settings/SettingsMode.tsx";
import { GhosttyTerminalSurface } from "../../terminal/ghostty/surface";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { __resetAppearancePrefsForTests, initializeAppearance } from "../hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests, setTheme } from "../hooks/useTheme.ts";
import { setGoat2Location } from "../npm/tanstack-react-router.tsx";
import { AppearanceSettingsScreen } from "./AppearanceSettingsScreen.tsx";
import { __resetThemePaletteForTests, parseColorToRgba } from "./appearanceThemeImport.ts";
import { V1I18n } from "./i18n.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function installMatchMedia(dark: boolean) {
  const mql = {
    matches: dark,
    media: "(prefers-color-scheme: dark)",
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => true,
  } as unknown as MediaQueryList;
  Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: vi.fn(() => mql) });
}

function resetStores() {
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
}

let cleanup: (() => void) | null = null;
let disposeClientSettings: Disposable | null = null;

beforeEach(() => {
  localStorage.clear();
  setWebLocaleForTest(null);
  document.documentElement.lang = "en";
  resetStores();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  setGoat2Location({ pathname: SETTINGS_APPEARANCE_PATH, hash: "", search: {}, state: {} });
  vi.spyOn(GhosttyTerminalSurface, "create").mockImplementation(() => new Promise<GhosttyTerminalSurface>(() => {}));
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
  resetStores();
  document.documentElement.removeAttribute("style");
  document.body.innerHTML = "";
});

async function renderScreen() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(V1I18n, null, createElement(AppearanceSettingsScreen)));
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

async function uploadThemeFiles(container: HTMLElement, files: ReadonlyArray<{ name: string; body: string }>) {
  const toggle = container.querySelector<HTMLButtonElement>("[data-theme-import-toggle]")!;
  if (toggle.getAttribute("aria-expanded") !== "true") {
    await act(async () => {
      toggle.click();
    });
  }
  const input = container.querySelector<HTMLInputElement>("[data-theme-import-file]")!;
  const list = files.map((file) => new File([file.body], file.name, { type: "application/json" }));
  Object.defineProperty(input, "files", { configurable: true, value: list });
  await act(async () => {
    input.dispatchEvent(new Event("change", { bubbles: true }));
  });
  for (let i = 0; i < 5; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

function painted(property: string): string {
  return document.documentElement.style.getPropertyValue(property).trim();
}

function luminance(color: string): number {
  const rgba = parseColorToRgba(color);
  if (!rgba) throw new Error(`not a color: ${color}`);
  const lin = (c: number) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  return 0.2126 * lin(rgba.r) + 0.7152 * lin(rgba.g) + 0.0722 * lin(rgba.b);
}

function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

function channels(color: string) {
  const rgba = parseColorToRgba(color)!;
  return { r: Math.round(rgba.r * 255), g: Math.round(rgba.g * 255), b: Math.round(rgba.b * 255) };
}

// Trimmed from the Solarized Light/Dark themes VS Code ships: JSONC comments, a trailing comma, translucent
// selection colors and no workbench foreground (the text color only lives in tokenColors).
const SOLARIZED_LIGHT = `{
  // Solarized Light
  "name": "Solarized Light",
  "type": "light",
  "colors": {
    "editor.background": "#FDF6E3",
    "sideBar.background": "#EEE8D5",
    "editorWidget.background": "#EEE8D5",
    "input.background": "#DDD6C1",
    "focusBorder": "#B49471",
    "button.background": "#AC9D57",
    "list.activeSelectionBackground": "#DFCA8866",
    "list.hoverBackground": "#DFCA8844",
  },
  "tokenColors": [{ "settings": { "foreground": "#657B83" } }]
}`;

const SOLARIZED_DARK = `{
  "name": "Solarized Dark",
  "type": "dark",
  "colors": {
    "editor.background": "#002B36",
    "sideBar.background": "#00212B",
    "editorWidget.background": "#00212B",
    "input.background": "#003847",
    "focusBorder": "#2AA19899",
    "button.background": "#2AA19899",
    "list.activeSelectionBackground": "#005A6F",
  },
  "tokenColors": [{ "settings": { "foreground": "#839496" } }]
}`;

describe("Settings › Appearance › VS Code theme import", () => {
  it("turns a VS Code theme without a workbench foreground into readable GOAT 2 tokens and selects it", async () => {
    installMatchMedia(false);
    const container = await renderScreen();
    await uploadThemeFiles(container, [{ name: "solarized-light-color-theme.json", body: SOLARIZED_LIGHT }]);

    expect(container.querySelector("[data-theme-import-error]")?.textContent ?? null).toBeNull();
    const option = container.querySelector<HTMLElement>('[data-palette-option="custom-solarized-light"]');
    expect(option?.textContent).toContain("Solarized Light");
    expect(option?.getAttribute("aria-checked")).toBe("true");

    const background = painted("--background");
    expect(channels(background)).toEqual({ r: 0xfd, g: 0xf6, b: 0xe3 });
    // Text is derived the way GOAT 1 does it: readable on the canvas.
    expect(contrast(painted("--foreground"), background)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(painted("--muted-foreground"), background)).toBeGreaterThanOrEqual(4.5);
    // Surfaces the file does not name are tinted from its canvas, never GOAT's neutral white defaults.
    for (const surface of ["--popover", "--secondary", "--muted"]) {
      const { r, b } = channels(painted(surface));
      expect(r - b, `${surface} ${painted(surface)} keeps the Solarized cream tint`).toBeGreaterThanOrEqual(5);
    }
  });

  it("repairs a foreground that is too dim instead of refusing the file", async () => {
    installMatchMedia(true);
    const container = await renderScreen();
    const dim = JSON.stringify({
      name: "Dim Night",
      type: "dark",
      colors: { "editor.background": "#1e1e1e", "editor.foreground": "#3a3a3a", "button.background": "#0e639c" },
    });
    await uploadThemeFiles(container, [{ name: "dim-night.json", body: dim }]);

    expect(container.querySelector("[data-theme-import-error]")?.textContent ?? null).toBeNull();
    expect(container.querySelector('[data-palette-option="custom-dim-night"]')?.getAttribute("aria-checked")).toBe("true");
    expect(contrast(painted("--foreground"), painted("--background"))).toBeGreaterThanOrEqual(4.5);
  });

  it("pairs a Light and a Dark file of one family into one theme for both modes, and keeps it after a restart", async () => {
    installMatchMedia(false);
    const container = await renderScreen();
    await uploadThemeFiles(container, [
      { name: "solarized-light-color-theme.json", body: SOLARIZED_LIGHT },
      { name: "solarized-dark-color-theme.json", body: SOLARIZED_DARK },
    ]);

    expect(container.querySelector("[data-theme-import-error]")?.textContent ?? null).toBeNull();
    const options = [...container.querySelectorAll<HTMLElement>("[data-custom-palette-card]")];
    expect(options.map((card) => card.getAttribute("data-custom-palette-card"))).toEqual(["custom-solarized"]);
    expect(container.querySelector('[data-palette-option="custom-solarized"]')?.textContent).toContain("Solarized");
    expect(channels(painted("--background"))).toEqual({ r: 0xfd, g: 0xf6, b: 0xe3 });

    await act(async () => {
      setTheme("dark");
    });
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("custom-solarized");
    expect(channels(painted("--background"))).toEqual({ r: 0x00, g: 0x2b, b: 0x36 });

    // Restart: a fresh window reads the saved appearance before Settings (or the host) is ever reached.
    cleanup?.();
    cleanup = null;
    document.documentElement.removeAttribute("style");
    document.documentElement.removeAttribute("data-theme-palette");
    resetStores();
    installMatchMedia(true);
    initializeAppearance();
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("custom-solarized");
    expect(channels(painted("--background"))).toEqual({ r: 0x00, g: 0x2b, b: 0x36 });
    await act(async () => {
      setTheme("light");
    });
    expect(channels(painted("--background"))).toEqual({ r: 0xfd, g: 0xf6, b: 0xe3 });
  });
});


describe("Settings › Appearance › VS Code themes without a name", () => {
  const unnamed = (background: string, type: "light" | "dark") =>
    JSON.stringify({ type, colors: { "editor.background": background, "editor.foreground": type === "dark" ? "#eeeeee" : "#111111" } });

  it("names each unnamed file after its file name, so a second import keeps the first", async () => {
    installMatchMedia(true);
    const container = await renderScreen();
    await uploadThemeFiles(container, [{ name: "night-owl.json", body: unnamed("#011627", "dark") }]);
    await uploadThemeFiles(container, [{ name: "monokai-pro.json", body: unnamed("#2d2a2e", "dark") }]);

    const cards = [...container.querySelectorAll<HTMLElement>("[data-custom-palette-card]")];
    expect(cards.map((card) => card.getAttribute("data-custom-palette-card"))).toEqual(["custom-night-owl", "custom-monokai-pro"]);
    expect(container.querySelector('[data-palette-option="custom-night-owl"]')?.textContent).toContain("Night Owl");
  });

  it("pairs an unnamed Light and Dark file by their file names", async () => {
    installMatchMedia(false);
    const container = await renderScreen();
    await uploadThemeFiles(container, [
      { name: "ayu-light.json", body: unnamed("#fafafa", "light") },
      { name: "ayu-dark.json", body: unnamed("#0b0e14", "dark") },
    ]);
    const cards = [...container.querySelectorAll<HTMLElement>("[data-custom-palette-card]")];
    expect(cards.map((card) => card.getAttribute("data-custom-palette-card"))).toEqual(["custom-ayu"]);
  });

  it("numbers a second pasted unnamed theme instead of replacing the first", async () => {
    installMatchMedia(true);
    const container = await renderScreen();
    const toggle = container.querySelector<HTMLButtonElement>("[data-theme-import-toggle]")!;
    await act(async () => {
      toggle.click();
    });
    const paste = async (json: string) => {
      const textarea = container.querySelector<HTMLTextAreaElement>("[data-theme-import-textarea]")!;
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
      await act(async () => {
        setter?.call(textarea, json);
        textarea.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>("[data-theme-import-apply]")!.click();
      });
    };
    await paste(unnamed("#011627", "dark"));
    await paste(unnamed("#2d2a2e", "dark"));

    const cards = [...container.querySelectorAll<HTMLElement>("[data-custom-palette-card]")];
    expect(cards).toHaveLength(2);
    expect(cards.map((card) => card.textContent)).toEqual([
      expect.stringContaining("VS Code theme"),
      expect.stringContaining("VS Code theme 2"),
    ]);
  });
});

