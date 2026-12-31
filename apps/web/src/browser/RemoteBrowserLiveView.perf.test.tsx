// @vitest-environment jsdom
import { act, Profiler } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { LiveViewControlState, LiveViewInputEvent, PreviewFrameEvent } from "@goat2/contracts-rs";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
delete (window as { goat2Desktop?: unknown }).goat2Desktop;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}

const { HostProvider } = await import("../host/HostProvider.tsx");
const { emptyState, emptyThread } = await import("../host/store.ts");
const { thread_card__example } = await import("../../../../packages/contracts-rs/test/fixtures.gen.ts");
const { useRightPanelStore } = await import("../rightPanelStore.ts");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");
const { V1BrowserTab } = await import("./V1BrowserTab.tsx");
const { useRemoteBrowserTabLabels, useRemoteBrowserTabUrls } = await import("./remoteBrowserTabs.ts");

const HOST_REF = scopeThreadRef(GOAT2_ENVIRONMENT_ID, "t-perf" as never);

type PreviewSub = {
  readonly input: Record<string, unknown>;
  readonly cb: (event: PreviewFrameEvent) => void;
  closed: boolean;
};

function createFakeClient() {
  const state = emptyState();
  state.cards["t-perf"] = {
    ...thread_card__example,
    id: "t-perf",
    title: "Live view perf",
    status: "running",
    activeRunId: "r1",
    archivedAt: null,
    fenced: null,
    machine: null,
  } as never;
  state.threads["t-perf"] = { ...emptyThread("t-perf", null), lines: [] } as never;
  const snapshot = { state, connection: "open", fromCache: false, outbox: [], demo: null };
  const previewSubs: PreviewSub[] = [];
  const controlListeners = new Set<(control: LiveViewControlState) => void>();
  const inputCalls: Array<LiveViewInputEvent> = [];

  const emitControl = (control: LiveViewControlState) => {
    for (const cb of [...controlListeners]) cb(control);
  };

  const controlReply = (controller: "you" | "agent", generation: number, viewport?: [number, number]) => {
    const control: LiveViewControlState = {
      threadId: "t-perf", surface: "browser", tabId: "tab-1", controller, canOperate: true, generation,
      ...(viewport ? { viewportWidth: viewport[0], viewportHeight: viewport[1] } : {}),
    };
    emitControl(control);
    return { ok: true, value: { liveViewControl: control } };
  };

  const base: Record<string, unknown> = {
    getSnapshot: () => snapshot,
    subscribe: () => () => undefined,
    getPreviewDisconnectEpoch: () => 0,
    watchHostStatus: (cb: (status: unknown) => void) => {
      cb({ type: "host_status", remotePreview: true });
      return () => undefined;
    },
    subscribePreviewFrames: (input: Record<string, unknown>, cb: (event: PreviewFrameEvent) => void) => {
      const sub: PreviewSub = { input, cb, closed: false };
      previewSubs.push(sub);
      return () => {
        sub.closed = true;
      };
    },
    subscribeLiveViewControl: (cb: (control: LiveViewControlState) => void) => {
      controlListeners.add(cb);
      return () => controlListeners.delete(cb);
    },
    liveViewTakeControl: async () => controlReply("you", 1, [1440, 810]),
    liveViewReleaseControl: async () => controlReply("agent", 2),
    liveViewInput: vi.fn(async (req: { readonly event: LiveViewInputEvent }) => {
      inputCalls.push(req.event);
      return { ok: true, value: { liveViewInput: {} } };
    }),
  };

  const client = new Proxy(base, {
    get: (target, prop) =>
      typeof prop !== "string" || prop === "then" ? undefined : prop in target ? target[prop] : () => () => undefined,
  });

  return { client, previewSubs, inputCalls, emitControl, controlReply };
}

const rafQueue = new Map<number, FrameRequestCallback>();
let origDpr: PropertyDescriptor | undefined;
const imagePrototype = HTMLImageElement.prototype;
const originalDecode = imagePrototype.decode;
const originalBox = imagePrototype.getBoundingClientRect;

function flushRaf() {
  const pending = [...rafQueue.values()];
  rafQueue.clear();
  for (const callback of pending) callback(16);
}

function setDpr(dpr: number) {
  Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: dpr });
}

let cleanup: (() => Promise<void>) | undefined;

beforeEach(() => {
  HTMLImageElement.prototype.decode = async () => {};
  let nextId = 0;
  origDpr = Object.getOwnPropertyDescriptor(window, "devicePixelRatio");
  setDpr(1);
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    rafQueue.set(++nextId, cb);
    return nextId;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => rafQueue.delete(id));
});

afterEach(async () => {
  await cleanup?.();
  cleanup = undefined;
  imagePrototype.decode = originalDecode;
  imagePrototype.getBoundingClientRect = originalBox;
  rafQueue.clear();
  vi.unstubAllGlobals();
  if (origDpr) {
    Object.defineProperty(window, "devicePixelRatio", origDpr);
  } else {
    setDpr(1);
  }
  useRightPanelStore.setState({ byThreadKey: {}, closeRevisionByThreadKey: {} });
  useRemoteBrowserTabLabels.setState({ byTab: {} });
  useRemoteBrowserTabUrls.setState({ byTab: {} });
});

async function mountInteractive(dpr = 1) {
  setDpr(dpr);
  const fake = createFakeClient();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  let commits = 0;
  await act(async () => {
    root.render(
      <HostProvider value={{ client: fake.client, now: () => new Date(), desktop: false, build: null } as never}>
        <Profiler id="live" onRender={() => commits++}>
          <V1BrowserTab threadRef={HOST_REF} tabId="tab-1" visible surfaces={[]} />
        </Profiler>
      </HostProvider>,
    );
  });
  const unmount = async () => {
    await act(async () => root.unmount());
    container.remove();
  };
  cleanup = unmount;

  const send = (seq: number, width = 960) => fake.previewSubs[0]!.cb({
    type: "frame", seq, width, height: 540, mime: "image/jpeg", data: btoa(String(seq)),
  });
  await act(async () => send(1));
  await act(async () => flushRaf());
  const take = () => container.querySelector<HTMLButtonElement>("[data-remote-browser-take-control]")?.click();
  await act(async () => take());

  const image = () => container.querySelector<HTMLImageElement>("img[data-remote-browser-frame]");
  HTMLImageElement.prototype.getBoundingClientRect = () => new DOMRect(0, 0, 800, 800);
  const stage = container.querySelector<HTMLDivElement>("[data-remote-browser-stage]")!;
  return { fake, container, stage, unmount, image, send, take, commits: () => commits };
}

describe("G2-LVW-4 RemoteBrowserLiveView rAF coalescing, drag recovery, and DPR frameCap", () => {
  it("presents decoded frames in order, dropping only superseded waiting frames and stale completions", async () => {
    const pending: Array<PromiseWithResolvers<void>> = [];
    HTMLImageElement.prototype.decode = () => {
      const deferred = Promise.withResolvers<void>();
      pending.push(deferred);
      return deferred.promise;
    };
    const { fake, container, image, send, take, commits } = await mountInteractive();
    expect(container.querySelector("[data-remote-browser-stage]")).toBeNull();
    container.querySelector<HTMLButtonElement>("[data-remote-browser-back]")!.click();
    expect(fake.inputCalls).toEqual([]);
    expect(pending).toHaveLength(1);
    await act(async () => pending.shift()!.resolve());
    await act(async () => take());
    const count = commits();
    const source = (seq: number) => "data:image/jpeg;base64," + btoa(String(seq));
    await act(async () => {
      send(2);
      send(3);
      send(4, 540);
    });
    expect(image()?.src).toBe(source(1));
    expect(pending).toHaveLength(1);
    await act(async () => pending.shift()!.resolve());
    expect(image()?.src).toBe(source(2));
    expect(commits()).toBe(count);
    const stage = container.querySelector("[data-remote-browser-stage]")!;
    await act(async () => { fake.controlReply("you", 2, [800, 800]); });
    const click = () => stage.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, clientX: 400, clientY: 400 }));
    await act(async () => { click(); });
    expect(fake.inputCalls[0]).toMatchObject({ x: 720, y: 405 });
    await act(async () => pending.shift()!.resolve());
    expect(image()?.src).toBe(source(4));
    expect(image()?.width).toBe(540);
    await act(async () => { click(); });
    expect(fake.inputCalls[1]).toMatchObject({ x: 400, y: 400 });
    await act(async () => send(5));
    await act(async () => pending.shift()!.reject(new Error("decode")));
    expect(image()?.src).toBe(source(4));
    await act(async () => send(6));
    await act(async () => fake.previewSubs[0]!.cb({ type: "unavailable", reason: "private" }));
    await act(async () => pending.shift()!.resolve());
    expect(image()).toBeNull();
  });

  it("coalesces same-coord/same-sign/same-modifier wheel deltas into one RPC per rAF and flushes before click/key/unmount", async () => {
    const { fake, stage, unmount } = await mountInteractive(1);

    // 3 raw wheel events at center (400, 400) -> 0 synchronous RPCs before rAF!
    await act(async () => {
      stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, deltaX: 0, deltaY: 30 }));
      stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, deltaX: 0, deltaY: 45 }));
      stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, deltaX: 0, deltaY: 25 }));
    });
    expect(fake.inputCalls).toHaveLength(0);

    await act(async () => flushRaf());
    expect(fake.inputCalls).toEqual([
      { type: "wheel", x: 720, y: 405, deltaX: 0, deltaY: 100, modifiers: 0 },
    ]);

    // Opposite sign flushes prior delta immediately, then queues new sign for rAF.
    await act(async () => {
      stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, deltaX: 0, deltaY: 50 }));
      stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, deltaX: 0, deltaY: -20 }));
    });
    expect(fake.inputCalls).toHaveLength(2);
    expect(fake.inputCalls[1]).toEqual({ type: "wheel", x: 720, y: 405, deltaX: 0, deltaY: 50, modifiers: 0 });
    await act(async () => flushRaf());
    expect(fake.inputCalls[2]).toEqual({ type: "wheel", x: 720, y: 405, deltaX: 0, deltaY: -20, modifiers: 0 });

    // Pending wheel flushes BEFORE keydown.
    await act(async () => {
      stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, deltaX: 0, deltaY: 60 }));
      stage.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: "Enter", code: "Enter", keyCode: 13 }));
    });
    expect(fake.inputCalls.slice(3)).toEqual([
      { type: "wheel", x: 720, y: 405, deltaX: 0, deltaY: 60, modifiers: 0 },
      { type: "key", action: "down", key: "Enter", code: "Enter", keyCode: 13, modifiers: 0 },
    ]);

    // Pending wheel flushes BEFORE pointerdown (click).
    await act(async () => {
      stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, deltaX: 0, deltaY: 40 }));
      stage.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, clientX: 400, clientY: 400, button: 0, buttons: 1, detail: 1 }));
      stage.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, clientX: 400, clientY: 400, button: 0, buttons: 0, detail: 1 }));
    });
    expect(fake.inputCalls.slice(5, 8)).toEqual([
      { type: "wheel", x: 720, y: 405, deltaX: 0, deltaY: 40, modifiers: 0 },
      { type: "mouse", action: "down", x: 720, y: 405, button: "left", buttons: 1, clickCount: 1, modifiers: 0 },
      { type: "mouse", action: "up", x: 720, y: 405, button: "left", buttons: 0, clickCount: 1, modifiers: 0 },
    ]);

    // Pending wheel flushes on unmount.
    await act(async () => {
      stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, deltaX: 15, deltaY: 35 }));
    });
    expect(fake.inputCalls).toHaveLength(8);
    await unmount();
    cleanup = undefined;
    expect(fake.inputCalls[8]).toEqual({ type: "wheel", x: 720, y: 405, deltaX: 15, deltaY: 35, modifiers: 0 });
  });

  it("coalesces non-drag pointermove bursts into one rAF RPC with latest coordinates", async () => {
    const { fake, stage } = await mountInteractive(1);

    await act(async () => {
      stage.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: 200, clientY: 400, buttons: 0 }));
      stage.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: 300, clientY: 400, buttons: 0 }));
      stage.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: 400, clientY: 400, buttons: 0 }));
    });
    expect(fake.inputCalls).toHaveLength(0);

    await act(async () => flushRaf());
    expect(fake.inputCalls).toEqual([
      { type: "mouse", action: "move", x: 720, y: 405, button: "none", buttons: 0, clickCount: 0, modifiers: 0 },
    ]);
  });

  it("releases a drag once on cancellation, blur, lost buttons or capture failure", async () => {
    const { fake, container, send } = await mountInteractive();
    const mouse = { type: "mouse", x: 720, y: 405, button: "left", clickCount: 1, modifiers: 0 };
    const center = { bubbles: true, clientX: 400, clientY: 400, button: 0 };
    const failCapture = () => fake.previewSubs[0]!.cb({ type: "unavailable", reason: "captureFailed" });
    const drag = async (end: (stage: HTMLElement) => void, x = mouse.x) => {
      const stage = container.querySelector<HTMLElement>("[data-remote-browser-stage]")!;
      fake.inputCalls.length = 0;
      await act(async () => {
        stage.dispatchEvent(new MouseEvent("pointerdown", { ...center, buttons: 1, detail: 1 }));
        end(stage);
      });
      expect(fake.inputCalls).toEqual([
        { ...mouse, action: "down", buttons: 1 },
        { ...mouse, action: "up", buttons: 0, x },
      ]);
    };

    expect(fake.inputCalls).toEqual([]);
    await drag((stage) => stage.dispatchEvent(new MouseEvent("pointercancel", { ...center, buttons: 0 })));
    await drag(() => {
      window.dispatchEvent(new Event("blur"));
      window.dispatchEvent(new Event("blur"));
    });
    await drag((stage) => {
      stage.dispatchEvent(new MouseEvent("pointermove", { ...center, clientX: 600, buttons: 0 }));
    }, 1080);
    await act(async () => flushRaf());
    expect(fake.inputCalls[2]).toEqual({
      ...mouse, action: "move", x: 1080, button: "none", buttons: 0, clickCount: 0,
    });

    await drag((stage) => {
      stage.dispatchEvent(new WheelEvent("wheel", { ...center, cancelable: true, deltaY: 30 }));
      failCapture();
    });
    await act(async () => flushRaf());
    expect(fake.inputCalls).toHaveLength(2);
    expect(fake.client.liveViewInput).toHaveBeenLastCalledWith({
      threadId: "t-perf", surface: "browser", tabId: "tab-1", event: { ...mouse, action: "up", buttons: 0 },
    });
    await act(async () => send(2));
    await drag((stage) => {
      failCapture();
      stage.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Enter", code: "Enter", keyCode: 13 }));
      stage.dispatchEvent(new MouseEvent("pointerup", { ...center, clientX: 600, buttons: 0 }));
    });
  });

  it("negotiates DPR-aware HD frameCap on Retina displays while keeping 1x backward-compatible defaults", async () => {
    for (const [dpr, maxWidth, frameIntervalMs] of [[2, 1920, 167], [1, 960, 125]] as const) {
      const { fake, unmount } = await mountInteractive(dpr);
      expect(fake.previewSubs[0]?.input).toMatchObject({
        threadId: "t-perf", surface: "browser", tabId: "tab-1", maxWidth, frameIntervalMs,
        frameCap: { dpr, maxWidth, maxBytes: 256 * 1024, maxFps: 45 },
      });
      await unmount();
      cleanup = undefined;
    }
  });

  it("drops queued rAF wheel/move input when inControl flips false before animation frame fires", async () => {
    const { fake, stage } = await mountInteractive(1);

    await act(async () => {
      stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, deltaX: 0, deltaY: 90 }));
    });
    expect(fake.inputCalls).toHaveLength(0);

    // Control is revoked while stage stays mounted before rAF runs.
    await act(async () => {
      fake.emitControl({
        threadId: "t-perf", surface: "browser", tabId: "tab-1",
        controller: "anotherViewer", canOperate: false, generation: 99,
      });
    });

    await act(async () => flushRaf());
    expect(fake.inputCalls).toHaveLength(0);
  });

  it("re-arms DPR matchMedia listener across consecutive DPR transitions without resize", async () => {
    const mediaListeners = new Map<string, Set<() => void>>();
    const origMatchMedia = window.matchMedia;
    window.matchMedia = ((query: string) => {
      const set = mediaListeners.get(query) ?? new Set<() => void>();
      mediaListeners.set(query, set);
      return {
        matches: true,
        media: query,
        addEventListener: (_type: string, fn: () => void) => set.add(fn),
        removeEventListener: (_type: string, fn: () => void) => set.delete(fn),
      } as unknown as MediaQueryList;
    }) as typeof window.matchMedia;

    try {
      const { fake } = await mountInteractive(1);
      expect(fake.previewSubs.at(-1)?.input).toMatchObject({ maxWidth: 960, frameIntervalMs: 125 });

      for (const [from, to, maxWidth, frameIntervalMs] of [[1, 1.5, 1440, 125], [1.5, 2, 1920, 167]] as const) {
        await act(async () => {
          setDpr(to);
          for (const fn of [...(mediaListeners.get(`(resolution: ${from}dppx)`) ?? [])]) fn();
        });
        expect(fake.previewSubs.at(-1)?.input).toMatchObject({ maxWidth, frameIntervalMs });
      }
    } finally {
      window.matchMedia = origMatchMedia;
    }
  });
});
