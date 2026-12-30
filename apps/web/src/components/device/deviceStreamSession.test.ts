// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { AtomRegistry } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DeviceFrameSink } from "~/device/frame.ts";
import type { HevcStreamOptions } from "~/device/hevcStreamClient";
import type { DeviceStreamEvents } from "~/device/stream.ts";

const streamMock = vi.hoisted(() => ({
  start: vi.fn(),
  stop: vi.fn(),
  sink: null as DeviceFrameSink | null,
  hevcStart: vi.fn(),
  hevcStop: vi.fn(),
  hevcOptions: null as HevcStreamOptions | null,
  physicalAct: vi.fn<(_input: unknown) => Promise<{ ok: boolean }>>(async () => ({ ok: true })),
  physicalInputTicket: vi.fn<(_udid?: string, _signal?: AbortSignal) => Promise<{ ticket: string; expiresAtMs: number; expiresInSecs: number }>>(),
  refreshDeviceHubAccess: vi.fn(),
  canvasDispose: vi.fn(),
  drawImage: vi.fn(),
  callbacks: null as { onInputConnected?: (connected: boolean, detail?: string) => void } | null,
}));

vi.mock("~/device/frame.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("~/device/frame.ts")>();
  return {
    ...actual,
    createCanvasFrameSink: (canvas: HTMLCanvasElement, onFrame?: (w: number, h: number) => void) => {
      const real = actual.createCanvasFrameSink(canvas, onFrame);
      return {
        ...real,
        dispose: () => {
          streamMock.canvasDispose();
          real.dispose?.();
        },
      };
    },
  };
});

vi.mock("~/device/hevcStreamClient", () => ({
  createHevcStreamClient: (options: HevcStreamOptions) => {
    streamMock.hevcOptions = options;
    return { start: streamMock.hevcStart, stop: streamMock.hevcStop, dispose: streamMock.hevcStop };
  },
}));

vi.mock("~/state/device", async (importOriginal) => {
  const actual = await importOriginal<typeof import("~/state/device")>();
  return {
    ...actual,
    devicePhysicalAct: (input: unknown) => streamMock.physicalAct(input),
    devicePhysicalInputTicket: (udid: string, signal?: AbortSignal) =>
      streamMock.physicalInputTicket(udid, signal),
    refreshDeviceHubAccess: (envId: unknown) => streamMock.refreshDeviceHubAccess(envId),
  };
});

vi.mock("~/device/stream.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("~/device/stream.ts")>();
  return {
    ...actual,
    createDeviceStreamClient: (
      _target: unknown,
      sink: DeviceFrameSink,
      callbacks: { onInputConnected?: (connected: boolean, detail?: string) => void },
    ) => {
      streamMock.sink = sink;
      streamMock.callbacks = callbacks;
      return {
        start: streamMock.start,
        stop: streamMock.stop,
        setMjpegImage: vi.fn(),
        sendTouch: vi.fn(),
        sendKey: vi.fn(),
        sendText: vi.fn(),
        pressButton: vi.fn(),
        rotate: vi.fn(),
        setOrientation: vi.fn(),
        controlDuo: vi.fn(),
        setDuoPanels: vi.fn(),
        sendRawTouch: vi.fn(),
      };
    },
  };
});

import {
  buildPhysicalIosHevcUrl,
  buildPhysicalIosInputUrl,
  buildPhysicalIosScreenshotUrl,
  deviceStreamScreenAtom,
  deviceStreamSessionAtom,
  TICKET_REFRESH_COOLDOWN_MS,
} from "./deviceStreamSession";

const ENV_ID = EnvironmentId.make("goat2-local");
const HUB_BASE = "127.0.0.1:49201/api/device-hub";
const makeAccess = (wsTicket?: string) => ({
  httpBase: `http://${HUB_BASE}`,
  wsBase: `ws://${HUB_BASE}`,
  query: wsTicket ? { wsTicket, hostId: "local" } : {},
  credentials: false,
});
const pngResponse = (status = 200) =>
  new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
    status,
    headers: { "content-type": "image/png" },
  });

const restorers: Array<() => void> = [];
const activeUnsubs: Array<() => void> = [];

function stubProp(target: object, key: PropertyKey, descriptor: PropertyDescriptor) {
  const orig = Object.getOwnPropertyDescriptor(target, key);
  restorers.push(() => {
    if (orig) Object.defineProperty(target, key, orig);
    else delete (target as Record<PropertyKey, unknown>)[key];
  });
  Object.defineProperty(target, key, { configurable: true, ...descriptor });
}

function stubGlobal(key: PropertyKey, value: unknown) {
  stubProp(globalThis, key, { writable: true, value });
}

function setVisibility(state: "visible" | "hidden") {
  stubProp(document, "visibilityState", { get: () => state });
  document.dispatchEvent(new Event("visibilitychange"));
}

class MockWs {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  readonly url: string;
  readyState = MockWs.CONNECTING;
  sent: string[] = [];
  closed = false;
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;

  constructor(url: string) {
    this.url = url;
    MockWs.instances.push(this);
  }
  static instances: MockWs[] = [];
  send(data: string) { this.sent.push(data); }
  close() { this.closed = true; this.readyState = MockWs.CLOSED; }
  open() { this.readyState = MockWs.OPEN; this.onopen?.(new Event("open")); }
  receiveJson(payload: unknown) {
    this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(payload) }));
  }
  closeFromServer() {
    this.readyState = MockWs.CLOSED;
    this.onclose?.(new CloseEvent("close"));
  }
}

function installMockWs() {
  MockWs.instances = [];
  stubGlobal("WebSocket", MockWs);
  return MockWs.instances;
}

function installMockRaf() {
  let nextId = 1;
  const queue = new Map<number, FrameRequestCallback>();
  stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    const id = nextId++;
    queue.set(id, cb);
    return id;
  });
  stubGlobal("cancelAnimationFrame", (id: number) => { queue.delete(id); });
  return {
    queue,
    flush: () => {
      const entries = [...queue.entries()];
      queue.clear();
      for (const [, cb] of entries) cb(16);
    },
  };
}

function installDeferredFetch() {
  let inFlight = 0;
  let maxConcurrent = 0;
  const pending: Array<(res: Response) => void> = [];
  const calls: Array<{ url: string; signal?: AbortSignal | null }> = [];
  const fetchMock = vi.fn((url: string | URL | Request, init?: RequestInit) => {
    inFlight++;
    maxConcurrent = Math.max(maxConcurrent, inFlight);
    calls.push({ url: String(url), signal: init?.signal ?? null });
    return new Promise<Response>((resolve, reject) => {
      const resolver = (res: Response) => {
        inFlight = Math.max(0, inFlight - 1);
        resolve(res);
      };
      pending.push(resolver);
      init?.signal?.addEventListener("abort", () => {
        const idx = pending.indexOf(resolver);
        if (idx >= 0) pending.splice(idx, 1);
        inFlight = Math.max(0, inFlight - 1);
        reject(new DOMException("Aborted", "AbortError"));
      });
    });
  });
  stubGlobal("fetch", fetchMock);
  return { fetchMock, pending, calls, getMaxConcurrent: () => maxConcurrent };
}

function openSession(opts: {
  deviceId: string;
  viewId: string;
  platform?: "ios" | "android";
  physical?: boolean;
  wsTicket?: string;
  access?: ReturnType<typeof makeAccess>;
  registry?: AtomRegistry.AtomRegistry;
  onUpdate?: () => void;
}) {
  const registry = opts.registry ?? AtomRegistry.make();
  const atom = deviceStreamSessionAtom({
    environmentId: ENV_ID,
    hostId: "local",
    platform: opts.platform ?? "ios",
    deviceId: opts.deviceId,
    ...(opts.physical ? { physical: true } : {}),
    access: opts.access ?? makeAccess(opts.wsTicket),
    viewId: opts.viewId,
  });
  const rawUnsub = registry.subscribe(atom, opts.onUpdate ?? (() => {}));
  let disposed = false;
  const unsub = () => {
    if (disposed) return;
    disposed = true;
    rawUnsub();
  };
  activeUnsubs.push(unsub);
  return { registry, atom, session: registry.get(atom), unsub, state: () => registry.get(atom).state };
}

beforeEach(() => {
  streamMock.start.mockClear();
  streamMock.stop.mockClear();
  streamMock.hevcStart.mockClear();
  streamMock.hevcStop.mockClear();
  streamMock.physicalAct.mockReset().mockResolvedValue({ ok: true });
  streamMock.physicalInputTicket.mockReset().mockRejectedValue(new Error("input ticket unavailable"));
  streamMock.refreshDeviceHubAccess.mockClear();
  streamMock.canvasDispose.mockClear();
  streamMock.drawImage.mockClear();
  streamMock.sink = null;
  streamMock.hevcOptions = null;
  streamMock.callbacks = null;
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    drawImage: streamMock.drawImage,
  } as unknown as RenderingContext);
});

afterEach(() => {
  while (activeUnsubs.length) activeUnsubs.pop()?.();
  while (restorers.length) restorers.pop()?.();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("deviceStreamSessionAtom direct GPU sink and idle reclamation", () => {
  it("bypasses 2D canvas drawImage when direct GPU sink handles the frame, and reclaims + disposes canvasSink on unsubscribe", async () => {
    const viewId = "view-reclaim-test";
    const { registry, session, unsub } = openSession({ deviceId: "SIM-RECLAIM", viewId });
    expect(streamMock.start).toHaveBeenCalledTimes(1);

    const fakeFrame = document.createElement("canvas");
    expect(streamMock.sink?.present(fakeFrame, 390, 844)).toBe(true);
    expect(streamMock.drawImage).toHaveBeenCalledTimes(1);
    expect(session.canvas.width).toBe(390);
    expect(session.canvas.height).toBe(844);

    // Direct GPU sink bypasses 2D canvas drawImage.
    const directPresent = vi.fn(() => true);
    session.setDirectFrameSink({ present: directPresent });
    expect(streamMock.sink?.present(fakeFrame, 390, 844)).toBe(true);
    expect(directPresent).toHaveBeenCalledTimes(1);
    expect(streamMock.drawImage).toHaveBeenCalledTimes(1);

    unsub();
    await vi.waitFor(() => expect(streamMock.stop).toHaveBeenCalledTimes(1));
    expect(streamMock.canvasDispose).toHaveBeenCalledTimes(1);
    expect(session.canvas.width).toBe(0);
    expect(session.canvas.height).toBe(0);
    expect(registry.get(deviceStreamScreenAtom(viewId))).toBeNull();
  });

  it("routes physical iOS sessions to HEVC stream.hevc and forwards tap, swipe, Unicode typeText, and buttons via devicePhysicalAct (PD-202)", async () => {
    const access = makeAccess("media-tok-1");
    expect(buildPhysicalIosHevcUrl(access, "00008130-ABCD")).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-ABCD/stream.hevc?format=annexb&refusals=frame&wsTicket=media-tok-1",
    );
    expect(buildPhysicalIosInputUrl(access, "00008130-ABCD")).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-ABCD/input",
    );
    expect(buildPhysicalIosInputUrl(access, "00008130-ABCD", "in-tok-1")).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-ABCD/input?inputTicket=in-tok-1",
    );

    const { session, unsub, state } = openSession({
      deviceId: "00008130-ABCD",
      physical: true,
      access,
      viewId: "view-physical-ios",
    });

    expect(streamMock.start).not.toHaveBeenCalled();
    expect(streamMock.hevcStart).toHaveBeenCalledTimes(1);
    expect(streamMock.hevcOptions?.url).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-ABCD/stream.hevc?format=annexb&refusals=frame&wsTicket=media-tok-1",
    );

    const fakeFrame = document.createElement("canvas");
    expect(streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556)).toBe(true);
    expect(state().status).toBe("streaming");
    expect(state().screen).toEqual({ width: 1179, height: 2556, orientation: "portrait" });

    session.stream.sendTouch("begin", 0.5, 0.5);
    session.stream.sendTouch("end", 0.5, 0.5);
    session.stream.sendTouch("begin", 0.5, 0.8);
    session.stream.sendTouch("move", 0.5, 0.5);
    session.stream.sendTouch("end", 0.5, 0.2);
    session.stream.sendText("안녕하세요");

    const buttons = [
      ["home", "home"],
      ["power", "lock"],
      ["volumeUp", "volume-up"],
      ["volumeDown", "volume-down"],
      ["appSwitcher", "app-switcher"],
      ["controlCenter", "control-center"],
      ["notificationCenter", "notification-center"],
    ] as const;
    for (const [btn, wireName] of buttons) {
      session.stream.pressButton(btn);
      expect(streamMock.physicalAct).toHaveBeenCalledWith({
        udid: "00008130-ABCD",
        command: { type: "button", name: wireName },
      });
    }

    streamMock.hevcOptions?.onStreamError?.({ code: "sensor_conflict_9022", message: "busy" });
    expect(state().streamError).toEqual({ code: "sensor_conflict_9022", message: "busy" });
    await Promise.resolve();

    streamMock.physicalAct.mockRejectedValueOnce(new Error("403 control_disabled"));
    session.stream.sendText("test");
    await vi.waitFor(() => expect(state().input).toEqual({ connected: true, detail: "control_disabled" }));

    streamMock.physicalAct.mockRejectedValueOnce(new Error("Control is disabled"));
    session.stream.sendText("test again");
    await Promise.resolve();
    await Promise.resolve();
    expect(state().input).toEqual({ connected: true, detail: "control_disabled" });

    expect(streamMock.physicalAct).toHaveBeenCalledWith({
      udid: "00008130-ABCD",
      command: { type: "tap", x: 0.5, y: 0.5 },
      orientation: "portrait",
    });
    expect(streamMock.physicalAct).toHaveBeenCalledWith({
      udid: "00008130-ABCD",
      command: expect.objectContaining({ type: "swipe", x1: 0.5, y1: 0.8, x2: 0.5, y2: 0.2 }),
      orientation: "portrait",
    });
    expect(streamMock.physicalAct).toHaveBeenCalledWith({
      udid: "00008130-ABCD",
      command: { type: "typeText", text: "안녕하세요" },
    });

    unsub();
    await vi.waitFor(() => expect(streamMock.hevcStop).toHaveBeenCalledTimes(1));
  });

  it("emits streaming status once per HEVC session, preserves input errors across frames, and refreshes wsTicket on physical iOS reconnect", async () => {
    let updates = 0;
    const { session, unsub, state } = openSession({
      deviceId: "00008130-STABLE",
      physical: true,
      wsTicket: "expiring-ticket",
      viewId: "view-physical-stable",
      onUpdate: () => { updates++; },
    });
    const fakeFrame = document.createElement("canvas");

    updates = 0;
    streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556);
    expect(state().status).toBe("streaming");
    const updatesAfterFirstFrame = updates;
    expect(updatesAfterFirstFrame).toBeGreaterThan(0);

    streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556);
    streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556);
    streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556);
    expect(updates).toBe(updatesAfterFirstFrame);

    streamMock.physicalAct.mockRejectedValueOnce(new Error("Device is paused"));
    session.stream.sendText("테스트");
    await vi.waitFor(() => expect(state().input).toEqual({ connected: false, detail: "Device is paused" }));
    streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556);
    expect(state().input).toEqual({ connected: false, detail: "Device is paused" });

    // Transient HEVC reconnect keeps status "connecting" (retaining frame) and refreshes wsTicket.
    streamMock.refreshDeviceHubAccess.mockClear();
    streamMock.hevcOptions?.onReconnecting?.(1, new Event("close"));
    expect(state().status).toBe("connecting");
    expect(state().hasFrame).toBe(true);
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledWith(ENV_ID);

    streamMock.refreshDeviceHubAccess.mockClear();
    session.reconnect();
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledWith(ENV_ID);

    unsub();
    await vi.waitFor(() => expect(streamMock.hevcStop).toHaveBeenCalled());
    const startsBeforeLateReconnect = streamMock.hevcStart.mock.calls.length;
    session.reconnect();
    expect(streamMock.hevcStart.mock.calls.length).toBe(startsBeforeLateReconnect);
  });

  it("streams 60Hz physical iOS touchBegin/rAF touchMove/touchEnd/touchCancel and commands over /input WS with HTTP fallback on close", async () => {
    streamMock.physicalInputTicket.mockResolvedValue({
      ticket: "input-tok-60hz",
      expiresAtMs: 9_999_999_999,
      expiresInSecs: 60,
    });
    const sockets = installMockWs();
    const raf = installMockRaf();

    const { session, unsub, state } = openSession({
      deviceId: "00008130-LIVEWS",
      physical: true,
      wsTicket: "media-tok-2",
      viewId: "view-physical-ws-60hz",
    });

    await vi.waitFor(() => expect(sockets).toHaveLength(1));
    const ws = sockets[0]!;
    expect(ws.url).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-LIVEWS/input?inputTicket=input-tok-60hz",
    );

    const fakeFrame = document.createElement("canvas");
    expect(streamMock.hevcOptions?.sink.present(fakeFrame, 2556, 1179)).toBe(true);
    expect(state().screen?.orientation).toBe("landscape_left");

    const parsedSent = () => ws.sent.map((m) => JSON.parse(m));
    ws.open();
    session.stream.sendTouch("begin", 0.2, 0.3);
    expect(parsedSent()).toEqual([
      { type: "touchBegin", contactId: 0, x: 0.2, y: 0.3, orientation: "landscape_left" },
    ]);

    session.stream.sendTouch("move", 0.35, 0.45);
    session.stream.sendTouch("move", 0.5, 0.6);
    expect(raf.queue.size).toBe(1);
    expect(ws.sent).toHaveLength(1);

    raf.flush();
    expect(parsedSent()).toEqual([
      { type: "touchBegin", contactId: 0, x: 0.2, y: 0.3, orientation: "landscape_left" },
      { type: "touchMove", contactId: 0, x: 0.5, y: 0.6, orientation: "landscape_left" },
    ]);

    // touchEnd & touchCancel cancel pending rAF moves and send immediately.
    session.stream.sendTouch("move", 0.65, 0.75);
    expect(raf.queue.size).toBe(1);
    session.stream.sendTouch("end", 0.8, 0.9);
    expect(raf.queue.size).toBe(0);
    raf.flush();
    expect(parsedSent().slice(-1)).toEqual([
      { type: "touchEnd", contactId: 0, x: 0.8, y: 0.9, orientation: "landscape_left" },
    ]);

    session.stream.sendTouch("begin", 0.1, 0.1);
    session.stream.sendTouch("move", 0.15, 0.15);
    expect(raf.queue.size).toBe(1);
    session.stream.sendTouch("cancel", 0.15, 0.15);
    expect(raf.queue.size).toBe(0);
    expect(parsedSent().slice(-2)).toEqual([
      { type: "touchBegin", contactId: 0, x: 0.1, y: 0.1, orientation: "landscape_left" },
      { type: "touchCancel", contactId: 0 },
    ]);

    session.stream.pressButton("home");
    session.stream.pressButton("appSwitcher");
    session.stream.pressButton("controlCenter");
    session.stream.pressButton("notificationCenter");
    session.stream.sendText("안녕");
    session.stream.sendKey(new KeyboardEvent("keydown", { key: "Enter" }), "down");
    expect(parsedSent().slice(-6)).toEqual([
      { type: "button", name: "home" },
      { type: "button", name: "app-switcher" },
      { type: "button", name: "control-center" },
      { type: "button", name: "notification-center" },
      { type: "typeText", text: "안녕" },
      { type: "keyPress", key: "Enter", modifiers: [] },
    ]);
    expect(streamMock.physicalAct).not.toHaveBeenCalled();

    // WS JSON responses update input status and latch secureScreen until accepted input.
    ws.receiveJson({ ok: false, code: "control_disabled", message: "Control is disabled" });
    expect(state().input).toEqual({ connected: true, detail: "control_disabled" });
    ws.receiveJson({ ok: false, code: "device_locked", message: "Device is locked" });
    expect(state().input).toEqual({ connected: true, detail: "device_locked" });
    expect(state().secureScreen).toBe(true);
    ws.open();
    expect(state().secureScreen).toBe(true);
    ws.receiveJson({ ok: false, code: "control_lock_held", message: "Another session holds control" });
    expect(state().secureScreen).toBe(true);
    ws.receiveJson({ ok: false, code: "secure_screen_active", message: "A protected screen is showing" });
    expect(state().input).toEqual({ connected: true, detail: "secure_screen_active" });
    expect(state().secureScreen).toBe(true);
    ws.receiveJson({ ok: true });
    expect(state().input).toEqual({ connected: true });
    expect(state().secureScreen).toBe(false);

    // Closing WS falls back to HTTP POST /act; cancel does not fire HTTP.
    ws.closeFromServer();
    session.stream.sendTouch("begin", 0.3, 0.3);
    session.stream.sendTouch("cancel", 0.3, 0.3);
    expect(streamMock.physicalAct).not.toHaveBeenCalled();

    // Older in-flight HTTP act resolving after a DeviceLocked refusal must not clear secureScreen.
    let releaseEarly: (value: { ok: true }) => void = () => {};
    streamMock.physicalAct.mockImplementationOnce(
      () => new Promise<{ ok: true }>((resolve) => { releaseEarly = resolve; }),
    );
    streamMock.physicalAct.mockRejectedValueOnce(new Error("Device is locked"));
    session.stream.pressButton("home");
    session.stream.pressButton("home");
    await vi.waitFor(() => expect(state().secureScreen).toBe(true));
    expect(state().input).toEqual({ connected: true, detail: "device_locked" });
    releaseEarly({ ok: true });
    await Promise.resolve();
    await Promise.resolve();
    expect(state().secureScreen).toBe(true);
    session.stream.pressButton("home");
    await vi.waitFor(() => expect(state().secureScreen).toBe(false));

    session.stream.sendTouch("begin", 0.4, 0.4);
    session.stream.sendTouch("end", 0.4, 0.4);
    expect(streamMock.physicalAct).toHaveBeenCalledWith({
      udid: "00008130-LIVEWS",
      command: { type: "tap", x: 0.4, y: 0.4 },
      orientation: "landscape_left",
    });

    unsub();
    await vi.waitFor(() => expect(streamMock.hevcStop).toHaveBeenCalledTimes(1));
  });

  it("passes udid to devicePhysicalInputTicket, reconnects /input WS with bounded backoff, upgrades immediately after HTTP POST /act, and keeps transient WS refusals interactive", async () => {
    vi.useFakeTimers();
    let ticketSeq = 0;
    streamMock.physicalInputTicket.mockImplementation(async (udid?: string) => ({
      ticket: `tok-${++ticketSeq}-${udid ?? "missing"}`,
      expiresAtMs: 9_999_999_999,
      expiresInSecs: 60,
    }));
    const sockets = installMockWs();

    const { session, unsub, state } = openSession({
      deviceId: "00008130-RECONN",
      physical: true,
      wsTicket: "media-tok-3",
      viewId: "view-physical-ws-reconnect",
    });

    await Promise.resolve();
    expect(streamMock.physicalInputTicket).toHaveBeenCalledWith("00008130-RECONN", expect.anything());
    expect(sockets).toHaveLength(1);

    // 500ms backoff after first close.
    sockets[0]?.closeFromServer();
    await vi.advanceTimersByTimeAsync(499);
    expect(sockets).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(sockets).toHaveLength(2);

    // 1000ms backoff interrupted immediately by successful HTTP POST /act.
    sockets[1]?.closeFromServer();
    await vi.advanceTimersByTimeAsync(200);
    expect(sockets).toHaveLength(2);

    session.stream.pressButton("home");
    await Promise.resolve();
    await Promise.resolve();
    expect(streamMock.physicalAct).toHaveBeenCalledWith({
      udid: "00008130-RECONN",
      command: { type: "button", name: "home" },
    });
    expect(sockets).toHaveLength(3);

    sockets[2]?.open();
    for (const code of [
      "control_disabled",
      "device_locked",
      "incoming_call_active",
      "blocked_bundle",
      "device_paused",
      "control_lock_held",
      "stale_screen",
    ]) {
      sockets[2]?.receiveJson({ ok: false, code, message: `Transient ${code}` });
      expect(state().input).toEqual({ connected: true, detail: code });
    }
    sockets[2]?.receiveJson({ ok: false, code: "fatal_transport", message: "Fatal error" });
    expect(state().input).toEqual({ connected: false, detail: "Fatal error" });

    // Unsub cancels pending reconnect timer.
    sockets[2]?.closeFromServer();
    unsub();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(sockets).toHaveLength(3);
  });

  it("throttles 0-frame wsTicket refreshes within the per-device cooldown and resets cooldown on frame presentation or explicit reconnect", () => {
    vi.useFakeTimers();
    const registry = AtomRegistry.make();
    const mount = (wsTicket: string) =>
      openSession({
        registry,
        deviceId: "00008130-COOLDOWN",
        physical: true,
        wsTicket,
        viewId: "view-physical-cooldown",
      });

    const s1 = mount("ticket-1");
    streamMock.hevcOptions?.onReconnecting?.(1, new Error("handshake timeout"));
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(1);
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledWith(ENV_ID);

    vi.advanceTimersByTime(5_000);
    streamMock.hevcOptions?.onReconnecting?.(2, new Error("still 0 frames"));
    streamMock.hevcOptions?.onReconnecting?.(3, new Error("still 0 frames"));
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(1);

    // Re-instantiating with a new ticket still respects per-device cooldown.
    s1.unsub();
    const s2 = mount("ticket-2");
    vi.advanceTimersByTime(5_000);
    streamMock.hevcOptions?.onReconnecting?.(1, new Error("0 frames on new ticket"));
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(1);

    vi.advanceTimersByTime(TICKET_REFRESH_COOLDOWN_MS);
    streamMock.hevcOptions?.onReconnecting?.(2, new Error("cooldown expired"));
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(2);

    // Real frame resets cooldown so the next post-frame reconnect refreshes once.
    const fakeFrame = document.createElement("canvas");
    vi.advanceTimersByTime(1_000);
    expect(streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556)).toBe(true);
    expect(s2.state().hasFrame).toBe(true);

    streamMock.hevcOptions?.onReconnecting?.(1, new Event("close"));
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(3);
    streamMock.hevcOptions?.onReconnecting?.(2, new Event("close"));
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(3);

    s2.session.reconnect();
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(4);
    s2.unsub();
  });
});

describe("deviceStreamSessionAtom secure screen (M13)", () => {
  it("keeps drawing owner frames through secure-screen reports and reconnects", () => {
    const { session, state } = openSession({
      platform: "android",
      deviceId: "R5CT-SECURE",
      viewId: "view-secure-test",
    });
    const frameListener = vi.fn();
    session.setFrameListener(frameListener);
    const fakeFrame = document.createElement("canvas");
    expect(streamMock.sink?.present(fakeFrame, 1080, 2400)).toBe(true);
    expect(streamMock.drawImage).toHaveBeenCalledTimes(1);
    expect(state().secureScreen).toBe(false);

    const widthSet = vi.spyOn(session.canvas, "width", "set");
    streamMock.callbacks?.onInputConnected?.(true, "secure_screen_active");
    expect(widthSet).not.toHaveBeenCalled();
    expect(state().secureScreen).toBe(true);

    expect(streamMock.sink?.present(fakeFrame, 1080, 2400)).toBe(true);
    expect(streamMock.drawImage).toHaveBeenCalledTimes(2);
    expect(frameListener).toHaveBeenCalledTimes(2);

    streamMock.callbacks?.onInputConnected?.(false);
    expect(state().secureScreen).toBe(true);
    streamMock.callbacks?.onInputConnected?.(true, "device_locked");
    expect(state().secureScreen).toBe(true);
    streamMock.callbacks?.onInputConnected?.(true);
    expect(state().secureScreen).toBe(true);
    expect(streamMock.sink?.present(fakeFrame, 1080, 2400)).toBe(true);
    expect(streamMock.drawImage).toHaveBeenCalledTimes(3);
  });

  it.each(["ios", "android"] as const)("reports snapshots and a held back screen of a virtual %s device", (platform) => {
    const { state } = openSession({
      platform,
      deviceId: "VIRTUAL-SNAPSHOTS",
      access: { httpBase: "http://hub.test", wsBase: "ws://hub.test", query: {}, credentials: false },
      viewId: "view-virtual-snapshots",
    });
    const events = streamMock.callbacks as unknown as DeviceStreamEvents;
    events.onSnapshotFallback?.(true);
    events.onStatus("streaming");
    expect(state()).toMatchObject({ snapshotFallback: true, hasFrame: true, curtain: null });
    events.onStatus("connecting");
    events.onCurtain?.("locked");
    expect(state()).toMatchObject({ curtain: "locked", hasFrame: false, status: "connecting" });
    events.onCurtain?.(null);
    events.onStatus("streaming");
    events.onPictureCleared?.();
    events.onStatus("connecting", "gone");
    expect(state()).toMatchObject({ hasFrame: false, status: "connecting" });
    events.onStatus("streaming");
    events.onSnapshotFallback?.(false);
    expect(state()).toMatchObject({ curtain: null, hasFrame: true, snapshotFallback: false });
  });

  it("falls back to bounded single-in-flight adaptive snapshots on video_stream_unavailable and stops cleanly on dispose", async () => {
    vi.useFakeTimers();
    const closeBitmap = vi.fn();
    const { pending, calls, getMaxConcurrent } = installDeferredFetch();
    stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 834, height: 1194, close: closeBitmap })));

    const access = makeAccess("media-tok-fallback");
    expect(buildPhysicalIosScreenshotUrl(access, "00008027-IPAD18")).toBe(
      "http://127.0.0.1:49201/api/device/physical-ios/00008027-IPAD18/screenshot?wsTicket=media-tok-fallback",
    );

    const { session, unsub, state } = openSession({
      deviceId: "00008027-IPAD18",
      physical: true,
      access,
      viewId: "view-snapshot-fallback",
    });

    streamMock.hevcOptions?.onStreamError?.({
      code: "video_stream_unavailable",
      message: "HEVC streaming requires iOS >= 27.0",
    });
    expect(streamMock.hevcStop).toHaveBeenCalledTimes(1);
    expect(state().snapshotFallback).toBe(true);
    expect(state().streamError).toBeNull();
    expect(calls).toHaveLength(1);
    expect(calls[0]?.url).toContain("/api/device/physical-ios/00008027-IPAD18/screenshot");

    // Single in-flight backpressure.
    await vi.advanceTimersByTimeAsync(5_000);
    expect(calls).toHaveLength(1);
    expect(getMaxConcurrent()).toBe(1);

    pending.shift()?.(pngResponse());
    await vi.advanceTimersByTimeAsync(0);
    expect(state().status).toBe("streaming");
    expect(state().snapshotFallback).toBe(true);
    expect(state().screen).toEqual({ width: 834, height: 1194, orientation: "portrait" });
    expect(closeBitmap).toHaveBeenCalledTimes(1);

    // Adaptive idle backoff: 1.5s then 2.5s.
    await vi.advanceTimersByTimeAsync(1_400);
    expect(calls).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(150);
    expect(calls).toHaveLength(2);
    pending.shift()?.(pngResponse());
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(2_400);
    expect(calls).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(150);
    expect(calls).toHaveLength(3);

    // Visibility hide aborts in-flight fetch & pauses; visible resumes cleanly.
    setVisibility("hidden");
    expect(calls[2]?.signal?.aborted).toBe(true);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(calls).toHaveLength(3);

    setVisibility("visible");
    expect(calls).toHaveLength(4);
    pending.shift()?.(pngResponse());
    await vi.advanceTimersByTimeAsync(0);

    // User input triggers fast 250ms refresh; older HTTP input must not clear 423 secureScreen latch.
    let resolveOlderInput!: (res: { ok: boolean }) => void;
    streamMock.physicalAct.mockImplementationOnce(
      () => new Promise<{ ok: boolean }>((resolve) => { resolveOlderInput = resolve; }),
    );
    session.stream.pressButton("home");
    await vi.advanceTimersByTimeAsync(260);
    expect(calls).toHaveLength(5);

    // Fail closed on 423 before response.text() resolves.
    let resolveBody!: (text: string) => void;
    pending.shift()?.({
      status: 423,
      ok: false,
      headers: new Headers(),
      text: () => new Promise<string>((resolve) => { resolveBody = resolve; }),
    } as unknown as Response);
    await vi.advanceTimersByTimeAsync(0);
    expect(state().secureScreen).toBe(true);
    expect(state().input).toEqual({ connected: true, detail: "device_locked" });
    expect(session.canvas.width).toBe(0);
    expect(session.canvas.height).toBe(0);

    resolveOlderInput({ ok: true });
    await vi.advanceTimersByTimeAsync(0);
    expect(state().secureScreen).toBe(true);

    resolveBody("secure_screen_active");
    await vi.advanceTimersByTimeAsync(0);
    expect(state().secureScreen).toBe(true);
    expect(state().input).toEqual({ connected: true, detail: "secure_screen_active" });

    unsub();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(calls).toHaveLength(5);
  });

  it("gates pending createImageBitmap across hide/resume and fences prior in-flight input WS ok after 423 refusal", async () => {
    vi.useFakeTimers();
    streamMock.physicalInputTicket.mockResolvedValue({
      ticket: "input-tok-ws-fence",
      expiresAtMs: 9_999_999_999,
      expiresInSecs: 60,
    });
    const closeBitmap = vi.fn();
    const pendingBitmaps: Array<(bmp: { width: number; height: number; close: () => void }) => void> = [];
    const { fetchMock, pending } = installDeferredFetch();
    const sockets = installMockWs();
    stubGlobal(
      "createImageBitmap",
      vi.fn(() => new Promise<{ width: number; height: number; close: () => void }>((r) => { pendingBitmaps.push(r); })),
    );

    const { session, state } = openSession({
      deviceId: "00008027-DECODE-FENCE",
      physical: true,
      wsTicket: "media-tok-decode",
      viewId: "view-snapshot-decode-ws-fence",
    });
    await vi.advanceTimersByTimeAsync(0);
    const ws = sockets[sockets.length - 1];
    expect(ws).toBeDefined();
    ws?.open();

    streamMock.hevcOptions?.onStreamError?.({ code: "video_stream_unavailable", message: "HEVC unavailable" });
    expect(fetchMock).toHaveBeenCalledTimes(1);
    pending.shift()?.(pngResponse());
    await vi.advanceTimersByTimeAsync(0);
    expect(pendingBitmaps).toHaveLength(1);

    // 1) Hiding while decode is pending suppresses draw and still closes bitmap.
    setVisibility("hidden");
    pendingBitmaps.shift()?.({ width: 834, height: 1194, close: closeBitmap });
    await vi.advanceTimersByTimeAsync(0);
    expect(streamMock.drawImage).not.toHaveBeenCalled();
    expect(closeBitmap).toHaveBeenCalledTimes(1);

    // 2) Hide+resume before decode #2 resolves starts fetch #3 immediately and drops stale decode #2.
    setVisibility("visible");
    expect(fetchMock).toHaveBeenCalledTimes(2);
    pending.shift()?.(pngResponse());
    await vi.advanceTimersByTimeAsync(0);
    expect(pendingBitmaps).toHaveLength(1);

    setVisibility("hidden");
    setVisibility("visible");
    expect(fetchMock).toHaveBeenCalledTimes(3);
    pendingBitmaps.shift()?.({ width: 834, height: 1194, close: closeBitmap });
    await vi.advanceTimersByTimeAsync(0);
    expect(streamMock.drawImage).not.toHaveBeenCalled();
    expect(closeBitmap).toHaveBeenCalledTimes(2);

    // 3) Input WS ok for a command sent before 423 must not clear secureScreen; a later one does.
    session.stream.pressButton("home");
    expect(ws?.sent).toHaveLength(1);
    pending.shift()?.(new Response("device_locked", { status: 423 }));
    await vi.advanceTimersByTimeAsync(0);
    expect(state().secureScreen).toBe(true);

    ws?.receiveJson({ ok: true });
    expect(state().secureScreen).toBe(true);

    session.stream.pressButton("home");
    expect(ws?.sent).toHaveLength(2);
    ws?.receiveJson({ ok: true });
    expect(state().secureScreen).toBe(false);
  });
});
