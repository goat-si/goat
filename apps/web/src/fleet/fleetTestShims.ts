// Shared jsdom shims and keyboard helpers for Fleet screen tests.
import { vi } from "vitest";

export function keyDownEvent(
  key: string,
  options: {
    code?: string;
    repeat?: boolean;
    shiftKey?: boolean;
    isComposing?: boolean;
    keyCode?: number;
    bubbles?: boolean;
    cancelable?: boolean;
  } = {},
): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    key,
    code: options.code as string,
    repeat: options.repeat ?? false,
    shiftKey: options.shiftKey ?? false,
    isComposing: options.isComposing ?? false,
    bubbles: options.bubbles ?? true,
    cancelable: options.cancelable ?? true,
  });
  if (options.keyCode !== undefined) {
    Object.defineProperty(event, "keyCode", { configurable: true, value: options.keyCode });
  }
  return event;
}

export function installGraphJsdomShims() {
  const originalResizeObserver = globalThis.ResizeObserver;
  const originalMatchMedia = window.matchMedia;
  const originalPointerEvent = globalThis.PointerEvent;
  const originalSetPointerCapture = Element.prototype.setPointerCapture;
  const svgProto = SVGSVGElement.prototype as SVGSVGElement & {
    pauseAnimations?: () => void;
    unpauseAnimations?: () => void;
  };
  const originalPause = svgProto.pauseAnimations;
  const originalUnpause = svgProto.unpauseAnimations;

  const observed = new Map<Element, { observer: ResizeObserver; callback: ResizeObserverCallback }>();
  const pendingDeliveries: Array<() => void> = [];
  class MockResizeObserver implements ResizeObserver {
    readonly #callback: ResizeObserverCallback;
    constructor(callback: ResizeObserverCallback) {
      this.#callback = callback;
    }
    observe(target: Element) {
      observed.set(target, { observer: this, callback: this.#callback });
      pendingDeliveries.push(() => {
        if (!observed.has(target)) return;
        const isFullscreenCanvas = target.closest("[data-fleet-graph-fullscreen-canvas]") !== null;
        const width = isFullscreenCanvas ? 1440 : 760;
        const height = isFullscreenCanvas ? 820 : 360;
        const entry = {
          target,
          contentRect: {
            width,
            height,
            x: 0,
            y: 0,
            top: 0,
            left: 0,
            right: width,
            bottom: height,
            toJSON: () => ({}),
          },
          borderBoxSize: [],
          contentBoxSize: [],
          devicePixelContentBoxSize: [],
        } as ResizeObserverEntry;
        this.#callback([entry], this);
      });
    }
    unobserve(target: Element) {
      observed.delete(target);
    }
    disconnect() {
      observed.clear();
    }
  }

  const flushResize = () => {
    while (pendingDeliveries.length > 0) {
      const next = pendingDeliveries.shift();
      next?.();
    }
  };

  Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: MockResizeObserver });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }),
  });
  if (typeof globalThis.PointerEvent === "undefined") {
    Object.defineProperty(globalThis, "PointerEvent", { configurable: true, value: MouseEvent });
  }
  Element.prototype.setPointerCapture = vi.fn();
  svgProto.pauseAnimations = vi.fn();
  svgProto.unpauseAnimations = vi.fn();

  return {
    flushResize,
    restore: () => {
      pendingDeliveries.length = 0;
      observed.clear();
      Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: originalResizeObserver });
      Object.defineProperty(window, "matchMedia", { configurable: true, value: originalMatchMedia });
      Object.defineProperty(globalThis, "PointerEvent", { configurable: true, value: originalPointerEvent });
      Element.prototype.setPointerCapture = originalSetPointerCapture;
      svgProto.pauseAnimations = originalPause;
      svgProto.unpauseAnimations = originalUnpause;
    },
  };
}
