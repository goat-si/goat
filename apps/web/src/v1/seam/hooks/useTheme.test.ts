// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  THEME_STORAGE_KEY,
  __resetThemeStoreForTests,
  getRenderedAppearance,
  getThemeMode,
  initializeTheme,
  setTheme,
  subscribeRenderedAppearance,
  subscribeTheme,
  useRenderedAppearance,
  useTheme,
} from "./useTheme.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

interface MockMediaController {
  setMatches(matches: boolean): void;
}

function installMatchMediaMock(initialMatches: boolean): MockMediaController {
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

beforeEach(() => {
  localStorage.clear();
  __resetThemeStoreForTests();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.restoreAllMocks();
  localStorage.clear();
  __resetThemeStoreForTests();
  document.body.innerHTML = "";
});

describe("useTheme reactive store", () => {
  it("defaults to system mode and resolves light/dark from matchMedia", () => {
    const media = installMatchMediaMock(false);
    initializeTheme();
    expect(getThemeMode()).toBe("system");
    expect(getRenderedAppearance()).toBe("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("system");
    expect(document.documentElement.style.colorScheme).toBe("light");

    media.setMatches(true);
    expect(getThemeMode()).toBe("system");
    expect(getRenderedAppearance()).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    expect(document.documentElement.style.colorScheme).toBe("dark");

    media.setMatches(false);
    expect(getRenderedAppearance()).toBe("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(document.documentElement.style.colorScheme).toBe("light");
  });

  it("persists light/dark/system in localStorage and syncs DOM classes", () => {
    const media = installMatchMediaMock(true);
    initializeTheme();
    expect(getRenderedAppearance()).toBe("dark");

    expect(setTheme("light")).toBe(true);
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("light");
    expect(getThemeMode()).toBe("light");
    expect(getRenderedAppearance()).toBe("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("light");
    expect(document.documentElement.style.colorScheme).toBe("light");

    // OS changes do not override explicit light mode.
    media.setMatches(false);
    media.setMatches(true);
    expect(getRenderedAppearance()).toBe("light");

    expect(setTheme("dark")).toBe(true);
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");
    expect(getRenderedAppearance()).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.style.colorScheme).toBe("dark");

    expect(setTheme("system")).toBe(true);
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("system");
    expect(getRenderedAppearance()).toBe("dark");
  });

  it("falls back cleanly to system on malformed localStorage values", () => {
    installMatchMediaMock(true);
    localStorage.setItem(THEME_STORAGE_KEY, "invalid-neon-theme");
    initializeTheme();
    expect(getThemeMode()).toBe("system");
    expect(getRenderedAppearance()).toBe("dark");
  });

  it("handles SecurityError and QuotaExceededError gracefully without throwing", () => {
    installMatchMediaMock(false);
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new DOMException("Access denied", "SecurityError");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("Quota exceeded", "QuotaExceededError");
    });

    initializeTheme();
    expect(getThemeMode()).toBe("system");
    expect(getRenderedAppearance()).toBe("light");

    const ok = setTheme("dark");
    expect(ok).toBe(false);
    expect(getThemeMode()).toBe("dark");
    expect(getRenderedAppearance()).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.style.colorScheme).toBe("dark");
  });

  it("notifies subscribeRenderedAppearance only when resolved appearance actually changes", () => {
    installMatchMediaMock(false);
    initializeTheme();
    const themeSpy = vi.fn();
    const renderedSpy = vi.fn();
    const unsubTheme = subscribeTheme(themeSpy);
    const unsubRendered = subscribeRenderedAppearance(renderedSpy);

    // system (light) -> light: mode changes, resolved stays light.
    setTheme("light");
    expect(themeSpy).toHaveBeenCalledTimes(1);
    expect(renderedSpy).toHaveBeenCalledTimes(0);

    // light -> dark: both fire.
    setTheme("dark");
    expect(themeSpy).toHaveBeenCalledTimes(2);
    expect(renderedSpy).toHaveBeenCalledTimes(1);

    unsubTheme();
    unsubRendered();
  });

  it("updates reactively on cross-tab storage events and inside React hooks", () => {
    const media = installMatchMediaMock(false);

    function Probe() {
      const { theme, resolvedTheme, themeHalves } = useTheme();
      const appearance = useRenderedAppearance();
      return createElement("div", {
        "data-testid": "theme-probe",
        "data-mode": theme,
        "data-resolved": resolvedTheme,
        "data-appearance": appearance,
        "data-halves": String(themeHalves),
      });
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(createElement(Probe));
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const probe = () => container.querySelector<HTMLElement>('[data-testid="theme-probe"]');
    expect(probe()?.dataset.mode).toBe("system");
    expect(probe()?.dataset.resolved).toBe("light");
    expect(probe()?.dataset.appearance).toBe("light");
    expect(probe()?.dataset.halves).toBe("null");

    act(() => {
      media.setMatches(true);
    });
    expect(probe()?.dataset.resolved).toBe("dark");
    expect(probe()?.dataset.appearance).toBe("dark");

    act(() => {
      window.dispatchEvent(
        new StorageEvent("storage", {
          key: THEME_STORAGE_KEY,
          newValue: "light",
        }),
      );
    });
    expect(probe()?.dataset.mode).toBe("light");
    expect(probe()?.dataset.resolved).toBe("light");
    expect(probe()?.dataset.appearance).toBe("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
  });
});
