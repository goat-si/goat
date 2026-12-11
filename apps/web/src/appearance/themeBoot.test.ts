// @vitest-environment jsdom
// theme-boot.js decides appearance safe mode before any app style loads: ?safeAppearance=1 (or the Desktop
// --safe-mode flag, which adds it) and three unfinished boots with a custom look; a healthy boot clears the count.
import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  APPEARANCE_BOOT_STRIKES_KEY,
  __resetSafeAppearanceForTests,
  safeAppearanceReason,
  scheduleAppearanceBootHealthy,
} from "../appearanceSafeMode.ts";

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
