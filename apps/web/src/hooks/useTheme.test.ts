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
  /** The event of a change comes a moment after it, and a component can ask for the theme in between. */
  setMatches(matches: boolean, beforeEvent?: () => void): void;
}

/** As in a browser, every call makes a new list, and a list made after a change gets no event for it. */
function installMatchMediaMock(initialMatches: boolean): MockMediaController {
  let matches = initialMatches;
  const lists: { knows: boolean; readonly events: EventTarget }[] = [];
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn((media: string) => {
      const events = new EventTarget();
      lists.push({ knows: matches, events });
      return Object.defineProperties(events, { matches: { get: () => matches }, media: { value: media } });
    }),
  });

  return {
    setMatches(next, beforeEvent) {
      matches = next;
      beforeEvent?.();
      for (const list of lists.filter((each) => each.knows !== next)) {
        list.knows = next;
        list.events.dispatchEvent(new Event("change"));
      }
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

    const told = vi.fn();
    cleanup = subscribeTheme(told);
    media.setMatches(false, () => expect(getRenderedAppearance()).toBe("light"));
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(document.documentElement.style.colorScheme).toBe("light");
    expect(told).toHaveBeenCalledTimes(1);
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
