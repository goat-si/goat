// @vitest-environment jsdom
// theme-boot.js decides appearance safe mode before any app style loads: ?safeAppearance=1 (or the Desktop
// --safe-mode flag, which adds it) and three unfinished boots with a custom look; a healthy boot clears the count.
import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setActiveThemePalette } from "../appearanceHostSync.ts";
import {
  APPEARANCE_BOOT_STRIKES_KEY,
  __resetSafeAppearanceForTests,
  safeAppearanceReason,
  scheduleAppearanceBootHealthy,
} from "../appearanceSafeMode.ts";
import { __resetThemePaletteForTests } from "../appearanceThemeImport.ts";
import { __resetAppearancePrefsForTests, initializeAppearance } from "../hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests } from "../hooks/useTheme.ts";

const BOOT = readFileSync(path.join(import.meta.dirname, "../../public/theme-boot.js"), "utf8");

function boot(search = ""): void {
  window.history.replaceState(null, "", "/" + search);
  document.documentElement.removeAttribute("data-safe-appearance");
  new Function(BOOT)();
}

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: () => ({ matches: false }),
  });
});

afterEach(() => {
  __resetSafeAppearanceForTests();
  vi.useRealTimers();
  document.documentElement.removeAttribute("data-safe-appearance");
});

it("enters safe mode from the query flag and keeps it for the session", () => {
  boot("?safeAppearance=1");
  expect(safeAppearanceReason()).toBe("requested");
  boot("");
  expect(safeAppearanceReason()).toBe("requested");
});

it("falls back to safe mode after three unfinished boots with a custom palette, and a healthy boot clears the count", () => {
  localStorage.setItem("goat2:theme-palette", "warm-paper");
  boot();
  boot();
  boot();
  expect(safeAppearanceReason()).toBeNull();
  expect(localStorage.getItem(APPEARANCE_BOOT_STRIKES_KEY)).toBe("3");
  boot();
  expect(safeAppearanceReason()).toBe("crash-loop");

  sessionStorage.clear();
  localStorage.setItem(APPEARANCE_BOOT_STRIKES_KEY, "2");
  boot();
  expect(safeAppearanceReason()).toBeNull();
  vi.useFakeTimers();
  scheduleAppearanceBootHealthy(10_000);
  vi.advanceTimersByTime(10_000);
  expect(localStorage.getItem(APPEARANCE_BOOT_STRIKES_KEY)).toBeNull();
});

it("never counts boots with the default look", () => {
  boot();
  boot();
  boot();
  boot();
  expect(localStorage.getItem(APPEARANCE_BOOT_STRIKES_KEY)).toBeNull();
  expect(safeAppearanceReason()).toBeNull();
});

describe("cached boot colours", () => {
  const root = () => document.documentElement;

  function resetAppearanceModules(): void {
    __resetThemeStoreForTests();
    __resetAppearancePrefsForTests();
    __resetThemePaletteForTests();
    root().removeAttribute("style");
    root().removeAttribute("data-theme-palette");
  }

  it.each([
    ["42", "42"], ["101", "100"], ["-1", undefined], ["bad", undefined], ["Infinity", undefined],
  ] as const)(
    "bounds dark brightness %s before first paint and after reload",
    (stored, expected) => {
      localStorage.setItem("goat2:theme", "dark");
      localStorage.setItem("goat2:dark-brightness", stored);
      boot();
      expect(root().dataset.darkBrightness).toBe(expected);
      initializeAppearance();
      expect(root().dataset.darkBrightness).toBe(expected);
      resetAppearanceModules();
      initializeAppearance();
      expect(root().dataset.darkBrightness).toBe(expected);
    },
  );

  it("suspends the lift for other palettes and safe mode and restores Desktop chrome", () => {
    localStorage.setItem("goat2:theme", "dark");
    localStorage.setItem("goat2:dark-brightness", "100");
    initializeAppearance();
    const chrome = () => document.querySelector('meta[name="theme-color"]')?.getAttribute("content");
    expect(chrome()).toBe("#1f1f21");
    setActiveThemePalette("ocean");
    expect(root().dataset.darkBrightness).toBeUndefined();
    setActiveThemePalette("default");
    expect(root().dataset.darkBrightness).toBe("100");
    expect(chrome()).toBe("#1f1f21");
    resetAppearanceModules();
    boot("?safeAppearance=1");
    initializeAppearance();
    expect(root().dataset.darkBrightness).toBeUndefined();
  });

  /** The last session: dark mode with a palette, painted by the app. Returns the background it painted. */
  function lastSession(paletteId: string): string {
    localStorage.setItem("goat2:theme", "dark");
    resetAppearanceModules();
    initializeAppearance();
    setActiveThemePalette(paletteId);
    const painted = root().style.getPropertyValue("--goat2-bg");
    expect(painted).not.toBe("");
    // The page closes: module state and every inline style are gone, localStorage stays.
    resetAppearanceModules();
    return painted;
  }

  afterEach(() => {
    resetAppearanceModules();
  });

  it("restores the kept palette's shell colours before the app mounts", () => {
    const painted = lastSession("ocean");
    boot();
    expect(root().classList.contains("dark")).toBe(true);
    expect(root().style.getPropertyValue("--goat2-bg")).toBe(painted);
    expect(root().style.getPropertyValue("--surface-well")).not.toBe("");
    expect(root().style.backgroundColor).not.toBe("");
  });

  it("hands the boot colours over to the app, which drops them when the person picks Default", () => {
    lastSession("ocean");
    boot();
    initializeAppearance();
    setActiveThemePalette("default");
    expect(root().style.getPropertyValue("--goat2-bg")).toBe("");
    expect(root().style.backgroundColor).toBe("");
    resetAppearanceModules();
    boot();
    expect(root().style.getPropertyValue("--goat2-bg")).toBe("");
  });

  it("paints nothing cached in requested safe mode or after three unfinished boots", () => {
    lastSession("ocean");
    boot("?safeAppearance=1");
    expect(safeAppearanceReason()).toBe("requested");
    expect(root().style.getPropertyValue("--goat2-bg")).toBe("");
    expect(root().style.backgroundColor).toBe("");

    sessionStorage.clear();
    root().removeAttribute("style");
    localStorage.setItem(APPEARANCE_BOOT_STRIKES_KEY, "3");
    boot();
    expect(safeAppearanceReason()).toBe("crash-loop");
    expect(root().style.getPropertyValue("--goat2-bg")).toBe("");
    expect(root().style.backgroundColor).toBe("");
  });

  it("fails closed on malformed, unsafe, unknown or stale cache entries", () => {
    localStorage.setItem("goat2:theme", "dark");
    localStorage.setItem("goat2:theme-palette", "hostile");
    localStorage.setItem("goat2:theme-boot", "{not json");
    expect(() => boot()).not.toThrow();
    expect(root().getAttribute("data-theme")).toBe("dark");
    expect(root().style.getPropertyValue("--goat2-bg")).toBe("");

    localStorage.setItem(
      "goat2:theme-boot",
      JSON.stringify({
        palette: "hostile",
        dark: {
          "--goat2-bg": "url(https://example.invalid/x.png)",
          "--goat2-canvas": "#123456; color: red",
          "--goat2-sidebar": "rgb(1 (2) 3)",
          "--surface-well": "expression(alert(1))",
          "--evil-property": "#ffffff",
          "--goat2-ink": 42,
        },
      }),
    );
    boot();
    for (const prop of ["--goat2-bg", "--goat2-canvas", "--goat2-sidebar", "--surface-well", "--evil-property", "--goat2-ink"]) {
      expect(root().style.getPropertyValue(prop), prop).toBe("");
    }
    expect(root().style.backgroundColor).toBe("");

    // A cache written for another palette than the one now selected is ignored.
    localStorage.setItem("goat2:theme-boot", JSON.stringify({ palette: "ocean", dark: { "--goat2-bg": "#202631" } }));
    boot();
    expect(root().style.getPropertyValue("--goat2-bg")).toBe("");

    // An array or a half that is not an object paints nothing either.
    localStorage.setItem("goat2:theme-boot", JSON.stringify({ palette: "hostile", dark: ["#202631"] }));
    boot();
    localStorage.setItem("goat2:theme-boot", JSON.stringify([1, 2]));
    boot();
    expect(root().style.getPropertyValue("--goat2-bg")).toBe("");
  });

  it("applies only the half that matches the resolved appearance", () => {
    localStorage.setItem("goat2:theme", "light");
    localStorage.setItem("goat2:theme-palette", "env-slate");
    localStorage.setItem("goat2:theme-boot", JSON.stringify({ palette: "env-slate", dark: { "--goat2-bg": "#1a1f29" } }));
    boot();
    expect(root().style.getPropertyValue("--goat2-bg")).toBe("");
    localStorage.setItem("goat2:theme", "dark");
    boot();
    expect(root().style.getPropertyValue("--goat2-bg")).toBe("#1a1f29");
    expect(root().style.backgroundColor).toBe("rgb(26, 31, 41)");
  });
});

