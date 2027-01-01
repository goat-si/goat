import { afterEach, vi } from "vitest";
import { GhosttyTerminalCore } from "../core";
import { GhosttyTerminalSurface, type GhosttyTerminalSurfaceOptions } from "../surface";
vi.mock("../vendor/ghostty-vt.wasm?url", async () => ({
  default: (await import("../vendor/ghostty-vt.wasm?inline")).default,
}));
vi.mock("../vendor/ghostty-write-pty.wasm?url&no-inline", async () => ({
  default: (await import("../vendor/ghostty-write-pty.wasm?inline")).default,
}));

const surfaces = new Set<GhosttyTerminalSurface>();

export function key(
  surface: GhosttyTerminalSurface,
  key: string,
  code: string,
  modifiers: Partial<
    Pick<
      KeyboardEvent,
      | "altKey"
      | "ctrlKey"
      | "metaKey"
      | "shiftKey"
      | "isComposing"
      | "repeat"
      | "keyCode"
      | "getModifierState"
    >
  > = {},
  type = "keydown",
  target: EventTarget = surface.input,
) {
  const event = Object.assign(new Event(type, { cancelable: true }), {
    key,
    code,
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    isComposing: false,
    repeat: false,
    keyCode: 0,
    getModifierState: () => false,
    ...modifiers,
  });
  target.dispatchEvent(event);
  return event;
}

export function createHarness() {
  vi.useFakeTimers();
  const frames = new Map<number, FrameRequestCallback>();
  const resizeTargets = new Map<(entries: { target: Element }[]) => void, Set<Element>>();
  const paint = vi.fn((_operation: string, _args: ReadonlyArray<unknown>) => {});
  let frameId = 0;
  const requestFrame = vi.fn((callback: FrameRequestCallback) => {
    frames.set(++frameId, callback);
    return frameId;
  });

  class TerminalTestElement extends EventTarget {
    style: Record<string, string> = {};
    parentElement: TerminalTestElement | null = null;
    clientWidth = 168;
    clientHeight = 104;
    width = 300;
    height = 150;
    value = "";
    children: TerminalTestElement[] = [];
    private readonly captures = new Set<number>();

    setAttribute() {}
    attachShadow() {
      return new TerminalTestElement();
    }
    append(...children: TerminalTestElement[]) {
      for (const child of children) child.parentElement = this;
    }
    replaceChildren(...children: TerminalTestElement[]) {
      this.children = children;
      this.append(...children);
    }
    remove() {
      this.parentElement = null;
    }
    getContext() {
      return context;
    }
    focus() {
      fakeDocument.activeElement = this;
      this.dispatchEvent(new Event("focus"));
    }
    setPointerCapture(pointerId: number) {
      this.captures.add(pointerId);
    }
    hasPointerCapture(pointerId: number) {
      return this.captures.has(pointerId);
    }
    releasePointerCapture(pointerId: number) {
      this.captures.delete(pointerId);
    }
    getBoundingClientRect() {
      return { left: 0, top: 0, right: 168, bottom: 104, width: 168, height: 104 };
    }
  }

  const canvas = new TerminalTestElement();
  let firstCanvas = true;
  const mount = new TerminalTestElement();
  const context = {
    canvas,
    beginPath() {},
    clip() {},
    clearRect() {},
    getTransform: () => ({ a: 1, d: 1 }),
    rect() {},
    resetTransform() {},
    restore() {},
    save() {},
    setTransform() {},
    fillRect: (...args: number[]) => paint("fillRect", args),
    strokeRect: (...args: number[]) => paint("strokeRect", args),
    fillText: (...args: [string, number, number, number?]) => paint("fillText", args),
    measureText: (text: string) => ({
      width: text.length * 8,
      actualBoundingBoxAscent: 9,
      actualBoundingBoxDescent: 3,
    }),
  };
  const fakeDocument = Object.assign(new EventTarget(), {
    hidden: false,
    activeElement: null as TerminalTestElement | null,
    createElement(tag: string) {
      if (tag !== "canvas" || !firstCanvas) return new TerminalTestElement();
      firstCanvas = false;
      return canvas;
    },
    fonts: Object.assign(new EventTarget(), { load: async () => [], add() {} }),
  });
  vi.stubGlobal("document", fakeDocument);
  vi.stubGlobal(
    "window",
    Object.assign(new EventTarget(), {
      devicePixelRatio: 1,
      innerHeight: 104,
      requestAnimationFrame: requestFrame,
      cancelAnimationFrame: (id: number) => frames.delete(id),
      setTimeout,
      clearTimeout,
      setInterval,
      clearInterval,
      matchMedia: () => Object.assign(new EventTarget(), { matches: false }),
    }),
  );
  // Paste chunks yield through a message task; deliver it on the fake clock.
  vi.stubGlobal(
    "MessageChannel",
    class {
      readonly port1 = { onmessage: null as (() => void) | null, close() {} };
      // discipline-allow: test-fixed-sleep fake MessageChannel dispatches one task on the virtual clock, no child or elapsed-time wait
      readonly port2 = { postMessage: () => setTimeout(() => this.port1.onmessage?.(), 0) };
    },
  );
  vi.stubGlobal(
    "ResizeObserver",
    class {
      private readonly callback: (entries: { target: Element }[]) => void;

      constructor(callback: (entries: { target: Element }[]) => void) {
        this.callback = callback;
        resizeTargets.set(callback, new Set());
      }
      observe(target: Element) {
        resizeTargets.get(this.callback)?.add(target);
      }
      unobserve(target: Element) {
        resizeTargets.get(this.callback)?.delete(target);
      }
      disconnect() {
        resizeTargets.delete(this.callback);
      }
    },
  );
  const snapshot = vi.spyOn(GhosttyTerminalCore.prototype, "snapshot");
  const onData = vi.fn<(data: string) => void>();

  return {
    canvas,
    mount,
    frames,
    paint,
    requestFrame,
    snapshot,
    onData,
    get renderedSnapshot() {
      const result = snapshot.mock.results.at(-1);
      if (result?.type !== "return") throw new Error("No terminal snapshot was rendered");
      return result.value;
    },
    flushFrame() {
      const queued = [...frames.values()];
      frames.clear();
      for (const callback of queued) callback(0);
    },
    resize() {
      for (const [callback, targets] of resizeTargets) {
        callback([...targets].map((target) => ({ target })));
      }
    },
    pointer(
      type: string,
      clientX: number,
      buttons: number,
      modifiers: boolean | Partial<Pick<MouseEvent, "ctrlKey" | "metaKey" | "shiftKey">> = {},
      button = 0,
      clientY = 5,
    ) {
      canvas.dispatchEvent(
        Object.assign(new Event(type, { cancelable: true }), {
          clientX,
          clientY,
          pointerId: 1,
          button,
          buttons,
          ...(typeof modifiers === "boolean" ? { shiftKey: modifiers } : modifiers),
        }),
      );
    },
    touch(type: string, clientY: number, pointerId = 2) {
      canvas.dispatchEvent(
        Object.assign(new Event(type, { cancelable: true }), {
          clientX: 40,
          clientY,
          pointerId,
          pointerType: "touch",
          isPrimary: pointerId === 2,
          button: 0,
          buttons: type === "pointerup" ? 0 : 1,
          shiftKey: false,
        }),
      );
    },
    async create(options: Partial<GhosttyTerminalSurfaceOptions> = {}) {
      const surface = await GhosttyTerminalSurface.create(mount as unknown as HTMLElement, {
        theme: {
          foreground: { r: 255, g: 255, b: 255 },
          background: { r: 0, g: 0, b: 0 },
          cursor: { r: 255, g: 255, b: 255 },
        },
        onData,
        onResize() {},
        onSelectionChange() {},
        beforeKey: () => false,
        onLinkActivate() {},
        inputBatchMs: 0,
        ...options,
        get visible() {
          return options.visible ?? true;
        },
      });
      surfaces.add(surface);
      return surface;
    },
  };
}

afterEach(() => {
  for (const surface of surfaces) surface.dispose();
  surfaces.clear();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});
