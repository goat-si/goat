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
    value: () => ({
      matches: false,
      media: "",
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }),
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
