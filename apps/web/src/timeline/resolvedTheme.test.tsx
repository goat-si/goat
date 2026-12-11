// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetThemeStoreForTests, setTheme } from "../hooks/useTheme.ts";

const capturedResolvedThemes: Array<"light" | "dark" | undefined> = [];

vi.mock("../components/chat/MessagesTimeline.tsx", () => ({
  MessagesTimeline: (props: { readonly resolvedTheme?: "light" | "dark" }) => {
    capturedResolvedThemes.push(props.resolvedTheme);
    return createElement("div", {
      "data-testid": "mock-timeline",
      "data-resolved-theme": props.resolvedTheme,
    });
  },
}));

import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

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

beforeEach(() => {
  capturedResolvedThemes.length = 0;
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

describe("V1ThreadTimeline live resolvedTheme", () => {
  it("passes live resolvedTheme from useRenderedAppearance to MessagesTimeline", () => {
    const media = installMatchMediaMock(false);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(V1ThreadTimeline, {
          threadId: "t-resolved-theme",
          lines: [],
          streaming: {},
          running: false as unknown as NonNullable<import("react").ComponentProps<typeof V1ThreadTimeline>["running"]>,
          onOpenThread: () => {},
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const el = () => container.querySelector<HTMLElement>('[data-testid="mock-timeline"]');
    expect(el()?.dataset.resolvedTheme).toBe("light");

    act(() => {
      setTheme("dark");
    });
    expect(el()?.dataset.resolvedTheme).toBe("dark");

    act(() => {
      setTheme("light");
    });
    expect(el()?.dataset.resolvedTheme).toBe("light");

    act(() => {
      setTheme("system");
      media.setMatches(true);
    });
    expect(el()?.dataset.resolvedTheme).toBe("dark");

    act(() => {
      media.setMatches(false);
    });
    expect(el()?.dataset.resolvedTheme).toBe("light");
    expect(capturedResolvedThemes).toEqual(["light", "dark", "light", "dark", "light"]);
  });
});
