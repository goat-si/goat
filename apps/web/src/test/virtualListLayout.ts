import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { vi } from "vitest";

export function createTestDom() {
  const mounted = new Map<HTMLDivElement, ReturnType<typeof createRoot>>();
  function mount(attached = true) {
    const host = document.createElement("div");
    if (attached) document.body.appendChild(host);
    const root = createRoot(host);
    mounted.set(host, root);
    return { host, root };
  }
  function render(node: ReactNode) {
    const { host, root } = mount();
    act(() => root.render(node));
    return host;
  }
  function cleanup() {
    for (const [host, root] of mounted) {
      act(() => root.unmount());
      host.remove();
      mounted.delete(host);
    }
  }
  return { mount, render, cleanup };
}

export function installMatchMediaMock(matches: boolean) {
  type Listener = (event: MediaQueryListEvent) => void;
  const listeners = new Set<Listener>();
  const media = "(prefers-color-scheme: dark)";
  const mql = {
    media, onchange: null,
    get matches() { return matches; },
    addEventListener: (_type: string, fn: Listener) => listeners.add(fn),
    removeEventListener: (_type: string, fn: Listener) => listeners.delete(fn),
    addListener: (fn: Listener) => listeners.add(fn),
    removeListener: (fn: Listener) => listeners.delete(fn),
    dispatchEvent: () => true,
  };
  vi.stubGlobal("matchMedia", vi.fn(() => mql));
  return {
    setMatches(next: boolean) {
      matches = next;
      const event = { matches, media } as MediaQueryListEvent;
      for (const listener of [...listeners]) listener(event);
    },
  };
}

function staticMedia(media: string, dispatched = false): MediaQueryList {
  return {
    matches: false, media, onchange: null,
    addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {},
    dispatchEvent: () => dispatched,
  };
}

export function installComposerMedia() {
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true, configurable: true, value: (query: string) => staticMedia(query),
    });
  }
}

export function installSettingsLayout() {
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  }
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      configurable: true, writable: true, value: vi.fn(() => staticMedia("", true)),
    });
  }
}

export const VIEWPORT_HEIGHT = 600;
const ROW_HEIGHT = 58;
const HEADER_HEIGHT = 32;

function measureElementHeight(el: Element): number {
  const cls = typeof el.className === "string" ? el.className : "";
  if (cls.includes("overflow-x-hidden")) return VIEWPORT_HEIGHT;
  if (el.querySelector?.('[data-testid="sidebar-priority-header"], [data-testid="sidebar-pinned-header"], [data-testid="sidebar-snoozed-header"], [data-testid="sidebar-settled-header"]')) {
    return HEADER_HEIGHT;
  }
  return ROW_HEIGHT;
}

export function installJsdomLayoutMocks() {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: () => staticMedia(""),
  });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", {
    configurable: true,
    get() {
      return measureElementHeight(this);
    },
  });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", {
    configurable: true,
    value: 260,
  });
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
    configurable: true,
    get() {
      return measureElementHeight(this);
    },
  });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    value: 260,
  });
  HTMLElement.prototype.getBoundingClientRect = function () {
    const h = measureElementHeight(this);
    return {
      width: 260,
      height: h,
      top: 0,
      left: 0,
      right: 260,
      bottom: h,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    } as DOMRect;
  };
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    private cb: ResizeObserverCallback;
    constructor(cb: ResizeObserverCallback) {
      this.cb = cb;
    }
    observe(target: Element) {
      const h = measureElementHeight(target);
      this.cb(
        [
          {
            target,
            contentRect: { width: 260, height: h, top: 0, left: 0, right: 260, bottom: h, x: 0, y: 0, toJSON: () => ({}) },
            borderBoxSize: [{ blockSize: h, inlineSize: 260 }],
            contentBoxSize: [{ blockSize: h, inlineSize: 260 }],
            devicePixelContentBoxSize: [{ blockSize: h, inlineSize: 260 }],
          } as unknown as ResizeObserverEntry,
        ],
        this as unknown as ResizeObserver,
      );
    }
    unobserve() {}
    disconnect() {}
  };
  Element.prototype.getAnimations = () => [];
  Element.prototype.scrollIntoView = () => {};
}
