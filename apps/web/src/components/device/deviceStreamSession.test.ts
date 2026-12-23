// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { AtomRegistry } from "effect/reactivity";
import { describe, expect, it, vi } from "vitest";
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
  physicalInputTicket: vi.fn(async (_udid?: string, _signal?: AbortSignal): Promise<{ ticket: string; expiresAtMs: number; expiresInSecs: number }> => {
    throw new Error("input ticket unavailable");
  }),
  refreshDeviceHubAccess: vi.fn(),
  canvasDispose: vi.fn(),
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
    return {
      start: streamMock.hevcStart,
      stop: streamMock.hevcStop,
      dispose: streamMock.hevcStop,
    };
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

describe("deviceStreamSessionAtom direct GPU sink and idle reclamation", () => {
  it("bypasses 2D canvas drawImage when direct GPU sink handles the frame, and reclaims + disposes canvasSink on unsubscribe", async () => {
    streamMock.start.mockClear();
    streamMock.stop.mockClear();
    streamMock.canvasDispose.mockClear();
    streamMock.sink = null;

    const drawImage = vi.fn();
    const getContextSpy = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ drawImage } as unknown as RenderingContext);

    const registry = AtomRegistry.make();
    const viewId = "view-reclaim-test";
    const atom = deviceStreamSessionAtom({
      environmentId: EnvironmentId.make("goat2-local"),
      hostId: "local",
      platform: "ios",
      deviceId: "SIM-RECLAIM",
      access: {
        httpBase: "http://127.0.0.1:49201/api/device-hub",
        wsBase: "ws://127.0.0.1:49201/api/device-hub",
        query: {},
        credentials: false,
      },
      viewId,
    });

    const unsub = registry.subscribe(atom, () => {});
    const session = registry.get(atom);
    expect(streamMock.start).toHaveBeenCalledTimes(1);

    const fakeFrame = document.createElement("canvas");
    // Without direct sink: draws onto 2D canvas.
    expect((streamMock.sink as DeviceFrameSink | null)?.present(fakeFrame, 390, 844)).toBe(true);
    expect(drawImage).toHaveBeenCalledTimes(1);
    expect(session.canvas.width).toBe(390);
    expect(session.canvas.height).toBe(844);

    // With direct GPU sink returning true: 2D canvas drawImage is bypassed.
    const directPresent = vi.fn(() => true);
    session.setDirectFrameSink({ present: directPresent });
    expect((streamMock.sink as DeviceFrameSink | null)?.present(fakeFrame, 390, 844)).toBe(true);
    expect(directPresent).toHaveBeenCalledTimes(1);
    expect(drawImage).toHaveBeenCalledTimes(1);

    // Unsubscribe: finalizer stops client, disposes canvasSink, zeroes canvas dimensions, and clears screen atom.
    unsub();
    await vi.waitFor(() => {
      expect(streamMock.stop).toHaveBeenCalledTimes(1);
    });
    expect(streamMock.canvasDispose).toHaveBeenCalledTimes(1);
    expect(session.canvas.width).toBe(0);
    expect(session.canvas.height).toBe(0);
    expect(registry.get(deviceStreamScreenAtom(viewId))).toBeNull();

    getContextSpy.mockRestore();
  });

  it("routes physical iOS sessions to HEVC stream.hevc and forwards tap, swipe, Unicode typeText, and buttons via devicePhysicalAct (PD-202)", async () => {
    streamMock.start.mockClear();
    streamMock.hevcStart.mockClear();
    streamMock.hevcStop.mockClear();
    streamMock.physicalAct.mockClear();
    streamMock.hevcOptions = null;

    const getContextSpy = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ drawImage: vi.fn() } as unknown as RenderingContext);

    const access = {
      httpBase: "http://127.0.0.1:49201/api/device-hub",
      wsBase: "ws://127.0.0.1:49201/api/device-hub",
      query: { wsTicket: "media-tok-1", hostId: "local" },
      credentials: false,
    };
    expect(buildPhysicalIosHevcUrl(access, "00008130-ABCD")).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-ABCD/stream.hevc?format=annexb&refusals=frame&wsTicket=media-tok-1",
    );
    expect(buildPhysicalIosInputUrl(access, "00008130-ABCD")).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-ABCD/input",
    );
    expect(buildPhysicalIosInputUrl(access, "00008130-ABCD", "in-tok-1")).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-ABCD/input?inputTicket=in-tok-1",
    );

    const registry = AtomRegistry.make();
    const viewId = "view-physical-ios";
    const atom = deviceStreamSessionAtom({
      environmentId: EnvironmentId.make("goat2-local"),
      hostId: "local",
      platform: "ios",
      deviceId: "00008130-ABCD",
      physical: true,
      access,
      viewId,
    });

    const unsub = registry.subscribe(atom, () => {});
    const session = registry.get(atom);

    // Must use HEVC client, NOT simulator createDeviceStreamClient.
    expect(streamMock.start).not.toHaveBeenCalled();
    expect(streamMock.hevcStart).toHaveBeenCalledTimes(1);
    expect((streamMock.hevcOptions as HevcStreamOptions | null)?.url).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-ABCD/stream.hevc?format=annexb&refusals=frame&wsTicket=media-tok-1",
    );

    // Presenting an HEVC frame updates screen size and transitions status to streaming.
    const fakeFrame = document.createElement("canvas");
    expect((streamMock.hevcOptions as HevcStreamOptions | null)?.sink.present(fakeFrame, 1179, 2556)).toBe(true);
    expect(registry.get(atom).state.status).toBe("streaming");
    expect(registry.get(atom).state.screen).toEqual({
      width: 1179,
      height: 2556,
      orientation: "portrait",
    });

    // Tap, swipe, Korean Unicode text, and hardware button forward cleanly.
    session.stream.sendTouch("begin", 0.5, 0.5);
    session.stream.sendTouch("end", 0.5, 0.5);
    session.stream.sendTouch("begin", 0.5, 0.8);
    session.stream.sendTouch("move", 0.5, 0.5);
    session.stream.sendTouch("end", 0.5, 0.2);
    session.stream.sendText("안녕하세요");
    session.stream.pressButton("home");
    session.stream.pressButton("power");
    session.stream.pressButton("volumeUp");
    session.stream.pressButton("volumeDown");
    session.stream.pressButton("appSwitcher");
    session.stream.pressButton("controlCenter");
    session.stream.pressButton("notificationCenter");
    expect(streamMock.physicalAct).toHaveBeenCalledWith({udid:"00008130-ABCD", command:{type:"button",name:"lock"}});
    expect(streamMock.physicalAct).toHaveBeenCalledWith({udid:"00008130-ABCD", command:{type:"button",name:"volume-up"}});
    expect(streamMock.physicalAct).toHaveBeenCalledWith({udid:"00008130-ABCD", command:{type:"button",name:"volume-down"}});
    expect(streamMock.physicalAct).toHaveBeenCalledWith({udid:"00008130-ABCD", command:{type:"button",name:"app-switcher"}});
    expect(streamMock.physicalAct).toHaveBeenCalledWith({udid:"00008130-ABCD", command:{type:"button",name:"control-center"}});
    expect(streamMock.physicalAct).toHaveBeenCalledWith({udid:"00008130-ABCD", command:{type:"button",name:"notification-center"}});
    (streamMock.hevcOptions as HevcStreamOptions | null)?.onStreamError?.({code:"sensor_conflict_9022",message:"busy"});
    expect(registry.get(atom).state.streamError).toEqual({code:"sensor_conflict_9022",message:"busy"});
    await Promise.resolve();
    streamMock.physicalAct.mockRejectedValueOnce(new Error("403 control_disabled"));
    session.stream.sendText("test");
    await vi.waitFor(() => expect(registry.get(atom).state.input).toEqual({connected:true, detail:"control_disabled"}));
    streamMock.physicalAct.mockRejectedValueOnce(new Error("Control is disabled"));
    session.stream.sendText("test again");
    await Promise.resolve(); await Promise.resolve();
    expect(registry.get(atom).state.input).toEqual({connected:true, detail:"control_disabled"});

    expect(streamMock.physicalAct).toHaveBeenCalledWith({
      udid: "00008130-ABCD",
      command: { type: "tap", x: 0.5, y: 0.5 },
      orientation: "portrait",
    });
    expect(streamMock.physicalAct).toHaveBeenCalledWith({
      udid: "00008130-ABCD",
      command: expect.objectContaining({
        type: "swipe",
        x1: 0.5,
        y1: 0.8,
        x2: 0.5,
        y2: 0.2,
      }),
      orientation: "portrait",
    });
    expect(streamMock.physicalAct).toHaveBeenCalledWith({
      udid: "00008130-ABCD",
      command: { type: "typeText", text: "안녕하세요" },
    });
    expect(streamMock.physicalAct).toHaveBeenCalledWith({
      udid: "00008130-ABCD",
      command: { type: "button", name: "home" },
    });

    unsub();
    await vi.waitFor(() => {
      expect(streamMock.hevcStop).toHaveBeenCalledTimes(1);
    });
    getContextSpy.mockRestore();
  });

  it("emits streaming status once per HEVC session, preserves input errors across frames, and refreshes wsTicket on physical iOS reconnect", async () => {
    streamMock.hevcStart.mockClear();
    streamMock.hevcStop.mockClear();
    streamMock.physicalAct.mockReset();
    streamMock.refreshDeviceHubAccess.mockClear();
    streamMock.hevcOptions = null;

    const getContextSpy = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ drawImage: vi.fn() } as unknown as RenderingContext);

    const envId = EnvironmentId.make("goat2-local");
    const registry = AtomRegistry.make();
    const atom = deviceStreamSessionAtom({
      environmentId: envId,
      hostId: "local",
      platform: "ios",
      deviceId: "00008130-STABLE",
      physical: true,
      access: {
        httpBase: "http://127.0.0.1:49201/api/device-hub",
        wsBase: "ws://127.0.0.1:49201/api/device-hub",
        query: { wsTicket: "expiring-ticket", hostId: "local" },
        credentials: false,
      },
      viewId: "view-physical-stable",
    });

    let updates = 0;
    const unsub = registry.subscribe(atom, () => {
      updates++;
    });
    const session = registry.get(atom);
    const fakeFrame = document.createElement("canvas");

    // First frame transitions to streaming & updates screen; repeated same-size frames must NOT re-emit state updates.
    updates = 0;
    (streamMock.hevcOptions as HevcStreamOptions | null)?.sink.present(fakeFrame, 1179, 2556);
    expect(registry.get(atom).state.status).toBe("streaming");
    const updatesAfterFirstFrame = updates;
    expect(updatesAfterFirstFrame).toBeGreaterThan(0);

    (streamMock.hevcOptions as HevcStreamOptions | null)?.sink.present(fakeFrame, 1179, 2556);
    (streamMock.hevcOptions as HevcStreamOptions | null)?.sink.present(fakeFrame, 1179, 2556);
    (streamMock.hevcOptions as HevcStreamOptions | null)?.sink.present(fakeFrame, 1179, 2556);
    expect(updates).toBe(updatesAfterFirstFrame);

    // Failed physical input sets input.connected=false + detail; subsequent video frames must NOT clear it.
    streamMock.physicalAct.mockRejectedValueOnce(new Error("Device is paused"));
    session.stream.sendText("테스트");
    await vi.waitFor(() => {
      expect(registry.get(atom).state.input).toEqual({
        connected: false,
        detail: "Device is paused",
      });
    });
    (streamMock.hevcOptions as HevcStreamOptions | null)?.sink.present(fakeFrame, 1179, 2556);
    expect(registry.get(atom).state.input).toEqual({
      connected: false,
      detail: "Device is paused",
    });

    // Transient HEVC reconnect keeps status "connecting" (retaining frame) and refreshes wsTicket even after hadFrame=true.
    streamMock.refreshDeviceHubAccess.mockClear();
    (streamMock.hevcOptions as HevcStreamOptions | null)?.onReconnecting?.(1, new Event("close"));
    expect(registry.get(atom).state.status).toBe("connecting");
    expect(registry.get(atom).state.hasFrame).toBe(true);
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledWith(envId);

    // Reconnecting physical iOS refreshes device hub access so an expired wsTicket is replaced.
    streamMock.refreshDeviceHubAccess.mockClear();
    session.reconnect();
    expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledWith(envId);

    unsub();
    await vi.waitFor(() => {
      expect(streamMock.hevcStop).toHaveBeenCalled();
    });
    // Calling reconnect() on a finalized session must NOT restart a zombie HEVC stream.
    const startsBeforeLateReconnect = streamMock.hevcStart.mock.calls.length;
    session.reconnect();
    expect(streamMock.hevcStart.mock.calls.length).toBe(startsBeforeLateReconnect);
    getContextSpy.mockRestore();
  });

  it("streams 60Hz physical iOS touchBegin/rAF touchMove/touchEnd/touchCancel and commands over /input WS with HTTP fallback on close", async () => {
    streamMock.hevcStart.mockClear();
    streamMock.hevcStop.mockClear();
    streamMock.physicalAct.mockClear();
    streamMock.physicalInputTicket.mockReset();
    streamMock.physicalInputTicket.mockResolvedValue({
      ticket: "input-tok-60hz",
      expiresAtMs: 9_999_999_999,
      expiresInSecs: 60,
    });
    streamMock.hevcOptions = null;

    const sockets: MockInputWebSocket[] = [];
    class MockInputWebSocket {
      static readonly CONNECTING = 0;
      static readonly OPEN = 1;
      static readonly CLOSING = 2;
      static readonly CLOSED = 3;
      readonly url: string;
      readyState = MockInputWebSocket.CONNECTING;
      sent: string[] = [];
      closed = false;
      onopen: ((event: Event) => void) | null = null;
      onmessage: ((event: MessageEvent) => void) | null = null;
      onerror: ((event: Event) => void) | null = null;
      onclose: ((event: CloseEvent) => void) | null = null;

      constructor(url: string) {
        this.url = url;
        sockets.push(this);
      }
      send(data: string) {
        this.sent.push(data);
      }
      close() {
        this.closed = true;
        this.readyState = MockInputWebSocket.CLOSED;
      }
      open() {
        this.readyState = MockInputWebSocket.OPEN;
        this.onopen?.(new Event("open"));
      }
      receiveJson(payload: unknown) {
        this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(payload) }));
      }
      closeFromServer() {
        this.readyState = MockInputWebSocket.CLOSED;
        this.onclose?.(new CloseEvent("close"));
      }
    }

    const originalWebSocket = globalThis.WebSocket;
    const originalRaf = globalThis.requestAnimationFrame;
    const originalCancelRaf = globalThis.cancelAnimationFrame;
    let nextRafId = 1;
    const rafQueue = new Map<number, FrameRequestCallback>();
    const flushRaf = () => {
      const entries = [...rafQueue.entries()];
      rafQueue.clear();
      for (const [, cb] of entries) cb(16);
    };

    Object.defineProperty(globalThis, "WebSocket", {
      configurable: true,
      writable: true,
      value: MockInputWebSocket,
    });
    Object.defineProperty(globalThis, "requestAnimationFrame", {
      configurable: true,
      writable: true,
      value: (cb: FrameRequestCallback) => {
        const id = nextRafId++;
        rafQueue.set(id, cb);
        return id;
      },
    });
    Object.defineProperty(globalThis, "cancelAnimationFrame", {
      configurable: true,
      writable: true,
      value: (id: number) => {
        rafQueue.delete(id);
      },
    });

    const getContextSpy = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ drawImage: vi.fn() } as unknown as RenderingContext);

    try {
      const registry = AtomRegistry.make();
      const atom = deviceStreamSessionAtom({
        environmentId: EnvironmentId.make("goat2-local"),
        hostId: "local",
        platform: "ios",
        deviceId: "00008130-LIVEWS",
        physical: true,
        access: {
          httpBase: "http://127.0.0.1:49201/api/device-hub",
          wsBase: "ws://127.0.0.1:49201/api/device-hub",
          query: { wsTicket: "media-tok-2", hostId: "local" },
          credentials: false,
        },
        viewId: "view-physical-ws-60hz",
      });

      const unsub = registry.subscribe(atom, () => {});
      const session = registry.get(atom);

      await vi.waitFor(() => {
        expect(sockets).toHaveLength(1);
      });
      const ws = sockets[0];
      expect(ws?.url).toBe(
        "ws://127.0.0.1:49201/api/device/physical-ios/00008130-LIVEWS/input?inputTicket=input-tok-60hz",
      );

      // Present landscape frame so orientation updates to landscape_left.
      const fakeFrame = document.createElement("canvas");
      expect((streamMock.hevcOptions as HevcStreamOptions | null)?.sink.present(fakeFrame, 2556, 1179)).toBe(true);
      expect(registry.get(atom).state.screen?.orientation).toBe("landscape_left");

      // Open WS and verify live 60Hz touchBegin -> rAF-coalesced touchMove -> touchEnd without HTTP POST /act.
      ws?.open();
      session.stream.sendTouch("begin", 0.2, 0.3);
      expect(ws?.sent.map((m) => JSON.parse(m))).toEqual([
        { type: "touchBegin", contactId: 0, x: 0.2, y: 0.3, orientation: "landscape_left" },
      ]);

      session.stream.sendTouch("move", 0.35, 0.45);
      session.stream.sendTouch("move", 0.5, 0.6);
      expect(rafQueue.size).toBe(1);
      expect(ws?.sent).toHaveLength(1);

      flushRaf();
      expect(ws?.sent.map((m) => JSON.parse(m))).toEqual([
        { type: "touchBegin", contactId: 0, x: 0.2, y: 0.3, orientation: "landscape_left" },
        { type: "touchMove", contactId: 0, x: 0.5, y: 0.6, orientation: "landscape_left" },
      ]);

      // touchEnd cancels pending rAF move and sends touchEnd immediately.
      session.stream.sendTouch("move", 0.65, 0.75);
      expect(rafQueue.size).toBe(1);
      session.stream.sendTouch("end", 0.8, 0.9);
      expect(rafQueue.size).toBe(0);
      flushRaf();
      expect(ws?.sent.map((m) => JSON.parse(m)).slice(-1)).toEqual([
        { type: "touchEnd", contactId: 0, x: 0.8, y: 0.9, orientation: "landscape_left" },
      ]);

      // touchCancel cancels pending rAF move and sends touchCancel immediately.
      session.stream.sendTouch("begin", 0.1, 0.1);
      session.stream.sendTouch("move", 0.15, 0.15);
      expect(rafQueue.size).toBe(1);
      session.stream.sendTouch("cancel", 0.15, 0.15);
      expect(rafQueue.size).toBe(0);
      expect(ws?.sent.map((m) => JSON.parse(m)).slice(-2)).toEqual([
        { type: "touchBegin", contactId: 0, x: 0.1, y: 0.1, orientation: "landscape_left" },
        { type: "touchCancel", contactId: 0 },
      ]);

      // Edge buttons, text, and keys flow over /input WS.
      session.stream.pressButton("home");
      session.stream.pressButton("appSwitcher");
      session.stream.pressButton("controlCenter");
      session.stream.pressButton("notificationCenter");
      session.stream.sendText("안녕");
      session.stream.sendKey(new KeyboardEvent("keydown", { key: "Enter" }), "down");
      expect(ws?.sent.map((m) => JSON.parse(m)).slice(-6)).toEqual([
        { type: "button", name: "home" },
        { type: "button", name: "app-switcher" },
        { type: "button", name: "control-center" },
        { type: "button", name: "notification-center" },
        { type: "typeText", text: "안녕" },
        { type: "keyPress", key: "Enter", modifiers: [] },
      ]);
      expect(streamMock.physicalAct).not.toHaveBeenCalled();

      // WS JSON responses update input connection status without permanently bricking transient refusals.
      ws?.receiveJson({ ok: false, code: "control_disabled", message: "Control is disabled" });
      expect(registry.get(atom).state.input).toEqual({ connected: true, detail: "control_disabled" });
      ws?.receiveJson({ ok: false, code: "device_locked", message: "Device is locked" });
      expect(registry.get(atom).state.input).toEqual({ connected: true, detail: "device_locked" });
      // M13: the lock latches until the device accepts input; a reconnect or another refusal does not reveal it.
      expect(registry.get(atom).state.secureScreen).toBe(true);
      ws?.open();
      expect(registry.get(atom).state.secureScreen).toBe(true);
      ws?.receiveJson({ ok: false, code: "control_lock_held", message: "Another session holds control" });
      expect(registry.get(atom).state.secureScreen).toBe(true);
      ws?.receiveJson({ ok: false, code: "secure_screen_active", message: "A protected screen is showing" });
      expect(registry.get(atom).state.input).toEqual({ connected: true, detail: "secure_screen_active" });
      expect(registry.get(atom).state.secureScreen).toBe(true);
      ws?.receiveJson({ ok: true });
      expect(registry.get(atom).state.input).toEqual({ connected: true });
      expect(registry.get(atom).state.secureScreen).toBe(false);

      // Closing WS gracefully falls back to HTTP POST /act with current orientation, and cancel does not fire HTTP.
      ws?.closeFromServer();
      session.stream.sendTouch("begin", 0.3, 0.3);
      session.stream.sendTouch("cancel", 0.3, 0.3);
      expect(streamMock.physicalAct).not.toHaveBeenCalled();

      // The HTTP fallback: deviceHttpRequest throws the server's message only ("Device is locked", the host's
      // DeviceLocked wording). An act sent before that refusal and answered after it does not clear the latch;
      // an act sent after it does.
      let releaseEarly: (value: { ok: true }) => void = () => {};
      streamMock.physicalAct.mockImplementationOnce(
        () => new Promise<{ ok: true }>((resolve) => { releaseEarly = resolve; }),
      );
      streamMock.physicalAct.mockRejectedValueOnce(new Error("Device is locked"));
      session.stream.pressButton("home");
      session.stream.pressButton("home");
      await vi.waitFor(() => expect(registry.get(atom).state.secureScreen).toBe(true));
      expect(registry.get(atom).state.input).toEqual({ connected: true, detail: "device_locked" });
      releaseEarly({ ok: true });
      await Promise.resolve();
      await Promise.resolve();
      expect(registry.get(atom).state.secureScreen).toBe(true);
      session.stream.pressButton("home");
      await vi.waitFor(() => expect(registry.get(atom).state.secureScreen).toBe(false));

      session.stream.sendTouch("begin", 0.4, 0.4);
      session.stream.sendTouch("end", 0.4, 0.4);
      expect(streamMock.physicalAct).toHaveBeenCalledWith({
        udid: "00008130-LIVEWS",
        command: { type: "tap", x: 0.4, y: 0.4 },
        orientation: "landscape_left",
      });

      unsub();
      await vi.waitFor(() => {
        expect(streamMock.hevcStop).toHaveBeenCalledTimes(1);
      });
    } finally {
      Object.defineProperty(globalThis, "WebSocket", {
        configurable: true,
        writable: true,
        value: originalWebSocket,
      });
      Object.defineProperty(globalThis, "requestAnimationFrame", {
        configurable: true,
        writable: true,
        value: originalRaf,
      });
      Object.defineProperty(globalThis, "cancelAnimationFrame", {
        configurable: true,
        writable: true,
        value: originalCancelRaf,
      });
      getContextSpy.mockRestore();
    }
  });

  it("passes udid to devicePhysicalInputTicket, reconnects /input WS with bounded backoff, upgrades immediately after HTTP POST /act, and keeps transient WS refusals interactive", async () => {
    vi.useFakeTimers();
    streamMock.hevcStart.mockClear();
    streamMock.hevcStop.mockClear();
    streamMock.physicalAct.mockReset();
    streamMock.physicalAct.mockResolvedValue({ ok: true });
    streamMock.physicalInputTicket.mockReset();
    let ticketSeq = 0;
    streamMock.physicalInputTicket.mockImplementation(async (udid?: string) => ({
      ticket: `tok-${++ticketSeq}-${udid ?? "missing"}`,
      expiresAtMs: 9_999_999_999,
      expiresInSecs: 60,
    }));

    const sockets: ReconnectMockWs[] = [];
    class ReconnectMockWs {
      static readonly CONNECTING = 0;
      static readonly OPEN = 1;
      static readonly CLOSING = 2;
      static readonly CLOSED = 3;
      readonly url: string;
      readyState = ReconnectMockWs.CONNECTING;
      sent: string[] = [];
      onopen: ((event: Event) => void) | null = null;
      onmessage: ((event: MessageEvent) => void) | null = null;
      onerror: ((event: Event) => void) | null = null;
      onclose: ((event: CloseEvent) => void) | null = null;

      constructor(url: string) {
        this.url = url;
        sockets.push(this);
      }
      send(data: string) {
        this.sent.push(data);
      }
      close() {
        this.readyState = ReconnectMockWs.CLOSED;
      }
      open() {
        this.readyState = ReconnectMockWs.OPEN;
        this.onopen?.(new Event("open"));
      }
      receiveJson(payload: unknown) {
        this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(payload) }));
      }
      closeFromServer() {
        this.readyState = ReconnectMockWs.CLOSED;
        this.onclose?.(new CloseEvent("close"));
      }
    }

    const originalWebSocket = globalThis.WebSocket;
    Object.defineProperty(globalThis, "WebSocket", {
      configurable: true,
      writable: true,
      value: ReconnectMockWs,
    });
    const getContextSpy = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ drawImage: vi.fn() } as unknown as RenderingContext);

    try {
      const registry = AtomRegistry.make();
      const atom = deviceStreamSessionAtom({
        environmentId: EnvironmentId.make("goat2-local"),
        hostId: "local",
        platform: "ios",
        deviceId: "00008130-RECONN",
        physical: true,
        access: {
          httpBase: "http://127.0.0.1:49201/api/device-hub",
          wsBase: "ws://127.0.0.1:49201/api/device-hub",
          query: { wsTicket: "media-tok-3", hostId: "local" },
          credentials: false,
        },
        viewId: "view-physical-ws-reconnect",
      });

      const unsub = registry.subscribe(atom, () => {});
      const session = registry.get(atom);

      await Promise.resolve();
      expect(streamMock.physicalInputTicket).toHaveBeenCalledWith(
        "00008130-RECONN",
        expect.anything(),
      );
      expect(sockets).toHaveLength(1);

      // Initial WS rejected (e.g. default read-only 403) -> reconnects after 500ms, then 1000ms.
      sockets[0]?.closeFromServer();
      await vi.advanceTimersByTimeAsync(499);
      expect(sockets).toHaveLength(1);
      await vi.advanceTimersByTimeAsync(1);
      expect(sockets).toHaveLength(2);

      // Second WS closes -> 1000ms backoff pending; HTTP POST /act succeeds -> immediately upgrades to WS.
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

      // Opening WS resets backoff and keeps transient refusals connected=true with detail.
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
        expect(registry.get(atom).state.input).toEqual({ connected: true, detail: code });
      }
      sockets[2]?.receiveJson({ ok: false, code: "fatal_transport", message: "Fatal error" });
      expect(registry.get(atom).state.input).toEqual({ connected: false, detail: "Fatal error" });

      // After open reset backoff, a subsequent close waits 500ms again (and stop cancels pending timer).
      sockets[2]?.closeFromServer();
      unsub();
      await vi.advanceTimersByTimeAsync(10_000);
      expect(sockets).toHaveLength(3);
    } finally {
      vi.useRealTimers();
      Object.defineProperty(globalThis, "WebSocket", {
        configurable: true,
        writable: true,
        value: originalWebSocket,
      });
      getContextSpy.mockRestore();
    }
  });

  it("throttles 0-frame wsTicket refreshes within the per-device cooldown and resets cooldown on frame presentation or explicit reconnect", async () => {
    vi.useFakeTimers();
    streamMock.hevcStart.mockClear();
    streamMock.hevcStop.mockClear();
    streamMock.refreshDeviceHubAccess.mockClear();
    streamMock.hevcOptions = null;

    const getContextSpy = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ drawImage: vi.fn() } as unknown as RenderingContext);

    try {
      const envId = EnvironmentId.make("goat2-local");
      const registry = AtomRegistry.make();
      const makeAtom = (wsTicket: string) =>
        deviceStreamSessionAtom({
          environmentId: envId,
          hostId: "local",
          platform: "ios",
          deviceId: "00008130-COOLDOWN",
          physical: true,
          access: {
            httpBase: "http://127.0.0.1:49201/api/device-hub",
            wsBase: "ws://127.0.0.1:49201/api/device-hub",
            query: { wsTicket, hostId: "local" },
            credentials: false,
          },
          viewId: "view-physical-cooldown",
        });

      const atom1 = makeAtom("ticket-1");
      const unsub1 = registry.subscribe(atom1, () => {});
      const session1 = registry.get(atom1);

      // 1st 0-frame reconnect refreshes once.
      (streamMock.hevcOptions as HevcStreamOptions | null)?.onReconnecting?.(1, new Error("handshake timeout"));
      expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(1);
      expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledWith(envId);

      // Repeated 0-frame reconnects on the same session within cooldown must NOT spam refreshDeviceHubAccess.
      vi.advanceTimersByTime(5_000);
      (streamMock.hevcOptions as HevcStreamOptions | null)?.onReconnecting?.(2, new Error("still 0 frames"));
      (streamMock.hevcOptions as HevcStreamOptions | null)?.onReconnecting?.(3, new Error("still 0 frames"));
      expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(1);

      // Even if a new wsTicket re-instantiates the session for the same device with 0 frames,
      // per-device cooldown still suppresses an infinite refresh storm.
      unsub1();
      const atom2 = makeAtom("ticket-2");
      const unsub2 = registry.subscribe(atom2, () => {});
      const session2 = registry.get(atom2);
      vi.advanceTimersByTime(5_000); // 10s since first refresh (< 30s)
      (streamMock.hevcOptions as HevcStreamOptions | null)?.onReconnecting?.(1, new Error("0 frames on new ticket"));
      expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(1);

      // Once the full cooldown elapses, a 0-frame reconnect may refresh again.
      vi.advanceTimersByTime(TICKET_REFRESH_COOLDOWN_MS);
      (streamMock.hevcOptions as HevcStreamOptions | null)?.onReconnecting?.(2, new Error("cooldown expired"));
      expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(2);

      // Delivering a real frame immediately resets the cooldown so the next post-frame reconnect refreshes.
      const fakeFrame = document.createElement("canvas");
      vi.advanceTimersByTime(1_000);
      expect((streamMock.hevcOptions as HevcStreamOptions | null)?.sink.present(fakeFrame, 1179, 2556)).toBe(true);
      expect(registry.get(atom2).state.hasFrame).toBe(true);

      (streamMock.hevcOptions as HevcStreamOptions | null)?.onReconnecting?.(1, new Event("close"));
      expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(3);

      // A second immediate 0-frame reconnect after that post-frame refresh is suppressed again.
      (streamMock.hevcOptions as HevcStreamOptions | null)?.onReconnecting?.(2, new Event("close"));
      expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(3);

      // Explicit session.reconnect() resets the cooldown and refreshes immediately.
      void session1;
      session2.reconnect();
      expect(streamMock.refreshDeviceHubAccess).toHaveBeenCalledTimes(4);

      unsub2();
    } finally {
      vi.useRealTimers();
      getContextSpy.mockRestore();
    }
  });
});

describe("deviceStreamSessionAtom secure screen (M13)", () => {
  it("keeps drawing owner frames through secure-screen reports and reconnects", () => {
    streamMock.sink = null;
    streamMock.callbacks = null;
    const drawImage = vi.fn();
    const getContextSpy = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ drawImage } as unknown as RenderingContext);
    try {
      const registry = AtomRegistry.make();
      const atom = deviceStreamSessionAtom({
        environmentId: EnvironmentId.make("goat2-local"),
        hostId: "local",
        platform: "android",
        deviceId: "R5CT-SECURE",
        access: {
          httpBase: "http://127.0.0.1:49201/api/device-hub",
          wsBase: "ws://127.0.0.1:49201/api/device-hub",
          query: {},
          credentials: false,
        },
        viewId: "view-secure-test",
      });
      const unsub = registry.subscribe(atom, () => {});
      const session = registry.get(atom);
      const frameListener = vi.fn();
      session.setFrameListener(frameListener);
      const fakeFrame = document.createElement("canvas");
      expect((streamMock.sink as DeviceFrameSink | null)?.present(fakeFrame, 1080, 2400)).toBe(true);
      expect(drawImage).toHaveBeenCalledTimes(1);
      expect(registry.get(atom).state.secureScreen).toBe(false);

      // An input refusal must not reset the canvas.
      const widthSet = vi.spyOn(session.canvas, "width", "set");
      (streamMock.callbacks as { onInputConnected?: (connected: boolean, detail?: string) => void } | null)?.onInputConnected?.(true, "secure_screen_active");
      expect(widthSet).not.toHaveBeenCalled();
      expect(registry.get(atom).state.secureScreen).toBe(true);

      // Frames continue to reach the canvas and its listeners.
      expect((streamMock.sink as DeviceFrameSink | null)?.present(fakeFrame, 1080, 2400)).toBe(true);
      expect(drawImage).toHaveBeenCalledTimes(2);
      expect(frameListener).toHaveBeenCalledTimes(2);

      // The status survives a reconnect without interrupting video.
      (streamMock.callbacks as { onInputConnected?: (connected: boolean, detail?: string) => void } | null)?.onInputConnected?.(false);
      expect(registry.get(atom).state.secureScreen).toBe(true);
      (streamMock.callbacks as { onInputConnected?: (connected: boolean, detail?: string) => void } | null)?.onInputConnected?.(true, "device_locked");
      expect(registry.get(atom).state.secureScreen).toBe(true);
      (streamMock.callbacks as { onInputConnected?: (connected: boolean, detail?: string) => void } | null)?.onInputConnected?.(true);
      expect(registry.get(atom).state.secureScreen).toBe(true);
      expect((streamMock.sink as DeviceFrameSink | null)?.present(fakeFrame, 1080, 2400)).toBe(true);
      expect(drawImage).toHaveBeenCalledTimes(3);
      unsub();
    } finally {
      getContextSpy.mockRestore();
    }
  });

  it.each(["ios", "android"] as const)("reports snapshots and a held back screen of a virtual %s device", (platform) => {
    streamMock.callbacks = null;
    const registry = AtomRegistry.make();
    const atom = deviceStreamSessionAtom({
      environmentId: EnvironmentId.make("goat2-local"),
      hostId: "local",
      platform,
      deviceId: "VIRTUAL-SNAPSHOTS",
      access: { httpBase: "http://hub.test", wsBase: "ws://hub.test", query: {}, credentials: false },
      viewId: "view-virtual-snapshots",
    });
    const unsub = registry.subscribe(atom, () => {});
    registry.get(atom);
    const events = streamMock.callbacks as unknown as DeviceStreamEvents;
    const state = () => registry.get(atom).state;
    events.onSnapshotFallback?.(true);
    events.onStatus("streaming");
    expect(state()).toMatchObject({ snapshotFallback: true, hasFrame: true, curtain: null });
    events.onStatus("connecting");
    events.onCurtain?.("locked");
    // No old picture may stay under the explanation.
    expect(state()).toMatchObject({ curtain: "locked", hasFrame: false, status: "connecting" });
    events.onCurtain?.(null);
    events.onStatus("streaming");
    // Snapshots stopped answering: the view must not count the old picture as one to keep.
    events.onPictureCleared?.();
    events.onStatus("connecting", "gone");
    expect(state()).toMatchObject({ hasFrame: false, status: "connecting" });
    events.onStatus("streaming");
    events.onSnapshotFallback?.(false);
    expect(state()).toMatchObject({ curtain: null, hasFrame: true, snapshotFallback: false });
    unsub();
  });

  it("falls back to bounded single-in-flight adaptive snapshots on video_stream_unavailable and stops cleanly on dispose", async () => {
    vi.useFakeTimers();
    streamMock.hevcStart.mockClear();
    streamMock.hevcStop.mockClear();
    streamMock.physicalAct.mockClear();
    streamMock.hevcOptions = null;

    const drawImage = vi.fn();
    const getContextSpy = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ drawImage } as unknown as RenderingContext);

    const origFetch = globalThis.fetch;
    const origCreateImageBitmap = (globalThis as { createImageBitmap?: unknown }).createImageBitmap;
    const closeBitmap = vi.fn();
    let inFlight = 0;
    let maxConcurrent = 0;
    const pendingResolvers: Array<(res: Response) => void> = [];
    const fetchCalls: Array<{ url: string; signal?: AbortSignal | null | undefined }> = [];
    let nextStatus = 200;

    const fetchMock = vi.fn((url: string | URL | Request, init?: RequestInit) => {
      inFlight++;
      maxConcurrent = Math.max(maxConcurrent, inFlight);
      fetchCalls.push({ url: String(url), signal: init?.signal });
      return new Promise<Response>((resolve, reject) => {
        const resolver = (res: Response) => {
          inFlight = Math.max(0, inFlight - 1);
          resolve(res);
        };
        pendingResolvers.push(resolver);
        init?.signal?.addEventListener("abort", () => {
          const idx = pendingResolvers.indexOf(resolver);
          if (idx >= 0) pendingResolvers.splice(idx, 1);
          inFlight = Math.max(0, inFlight - 1);
          reject(new DOMException("Aborted", "AbortError"));
        });
      });
    });

    Object.defineProperty(globalThis, "fetch", { configurable: true, value: fetchMock });
    Object.defineProperty(globalThis, "createImageBitmap", {
      configurable: true,
      value: vi.fn(async () => ({
        width: 834,
        height: 1194,
        close: closeBitmap,
      })),
    });

    const access = {
      httpBase: "http://127.0.0.1:49201/api/device-hub",
      wsBase: "ws://127.0.0.1:49201/api/device-hub",
      query: { wsTicket: "media-tok-fallback", hostId: "local" },
      credentials: false,
    };

    try {
      expect(buildPhysicalIosScreenshotUrl(access, "00008027-IPAD18")).toBe(
        "http://127.0.0.1:49201/api/device/physical-ios/00008027-IPAD18/screenshot?wsTicket=media-tok-fallback",
      );

      const registry = AtomRegistry.make();
      const atom = deviceStreamSessionAtom({
        environmentId: EnvironmentId.make("goat2-local"),
        hostId: "local",
        platform: "ios",
        deviceId: "00008027-IPAD18",
        physical: true,
        access,
        viewId: "view-snapshot-fallback",
      });
      const unsub = registry.subscribe(atom, () => {});
      const session = registry.get(atom);

      // Trigger `video_stream_unavailable` from HEVC stream -> stops HEVC WS and starts snapshot fallback.
      (streamMock.hevcOptions as HevcStreamOptions | null)?.onStreamError?.({
        code: "video_stream_unavailable",
        message: "HEVC streaming requires iOS >= 27.0",
      });
      expect(streamMock.hevcStop).toHaveBeenCalledTimes(1);
      expect(registry.get(atom).state.snapshotFallback).toBe(true);
      expect(registry.get(atom).state.streamError).toBeNull();
      expect(fetchCalls.length).toBe(1);
      expect(fetchCalls[0]?.url).toContain("/api/device/physical-ios/00008027-IPAD18/screenshot");

      // Single in-flight backpressure: advancing timers while 1st fetch is pending MUST NOT launch a 2nd fetch.
      await vi.advanceTimersByTimeAsync(5_000);
      expect(fetchCalls.length).toBe(1);
      expect(maxConcurrent).toBe(1);

      // Complete 1st screenshot -> transitions to streaming, presents bitmap, and closes bitmap.
      pendingResolvers.shift()?.(
        new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
          status: nextStatus,
          headers: { "content-type": "image/png" },
        }),
      );
      await vi.advanceTimersByTimeAsync(0);
      expect(registry.get(atom).state.status).toBe("streaming");
      expect(registry.get(atom).state.snapshotFallback).toBe(true);
      expect(registry.get(atom).state.screen).toEqual({
        width: 834,
        height: 1194,
        orientation: "portrait",
      });
      expect(closeBitmap).toHaveBeenCalledTimes(1);

      // Adaptive idle backoff starts at 1.5s for the 1st idle poll, then backs off to 2.5s.
      await vi.advanceTimersByTimeAsync(1_400);
      expect(fetchCalls.length).toBe(1);
      await vi.advanceTimersByTimeAsync(150);
      expect(fetchCalls.length).toBe(2);
      pendingResolvers.shift()?.(
        new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
          status: 200,
          headers: { "content-type": "image/png" },
        }),
      );
      await vi.advanceTimersByTimeAsync(0);
      await vi.advanceTimersByTimeAsync(2_400);
      expect(fetchCalls.length).toBe(2);
      await vi.advanceTimersByTimeAsync(150);
      expect(fetchCalls.length).toBe(3);

      // Visibility hide MUST abort an in-flight snapshot fetch immediately and pause polling;
      // returning visible MUST resume polling cleanly (never permanently frozen).
      const origVisibilityDesc = Object.getOwnPropertyDescriptor(document, "visibilityState");
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        get: () => "hidden",
      });
      document.dispatchEvent(new Event("visibilitychange"));
      expect(fetchCalls[2]?.signal?.aborted).toBe(true);
      await vi.advanceTimersByTimeAsync(10_000);
      expect(fetchCalls.length).toBe(3);

      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        get: () => "visible",
      });
      document.dispatchEvent(new Event("visibilitychange"));
      expect(fetchCalls.length).toBe(4);
      if (origVisibilityDesc) {
        Object.defineProperty(document, "visibilityState", origVisibilityDesc);
      } else {
        Object.defineProperty(document, "visibilityState", {
          configurable: true,
          get: () => "visible",
        });
      }
      pendingResolvers.shift()?.(
        new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
          status: 200,
          headers: { "content-type": "image/png" },
        }),
      );
      await vi.advanceTimersByTimeAsync(0);

      // User input resets idle backoff and triggers a fast 250ms refresh.
      // Also stage an older in-flight HTTP input that resolves ok AFTER a 423 screenshot refusal;
      // the refusal advances secureRefusalFloor so the older input completion MUST NOT clear secureScreen.
      let resolveOlderInput!: (res: { ok: boolean }) => void;
      streamMock.physicalAct.mockImplementationOnce(
        () =>
          new Promise<{ ok: boolean }>((resolve) => {
            resolveOlderInput = resolve;
          }),
      );
      session.stream.pressButton("home");
      await vi.advanceTimersByTimeAsync(260);
      expect(fetchCalls.length).toBe(5);

      // Fail closed on 423 BEFORE response.text() even resolves: canvas is cleared & secureScreen latches immediately.
      let resolveBody!: (text: string) => void;
      const slow423 = {
        status: 423,
        ok: false,
        headers: new Headers(),
        text: () =>
          new Promise<string>((resolve) => {
            resolveBody = resolve;
          }),
      } as unknown as Response;
      pendingResolvers.shift()?.(slow423);
      await vi.advanceTimersByTimeAsync(0);
      expect(registry.get(atom).state.secureScreen).toBe(true);
      expect(registry.get(atom).state.input).toEqual({ connected: true, detail: "device_locked" });
      expect(session.canvas.width).toBe(0);
      expect(session.canvas.height).toBe(0);

      // Older in-flight input succeeding now MUST NOT clear secureScreen!
      resolveOlderInput({ ok: true });
      await vi.advanceTimersByTimeAsync(0);
      expect(registry.get(atom).state.secureScreen).toBe(true);

      resolveBody("secure_screen_active");
      await vi.advanceTimersByTimeAsync(0);
      expect(registry.get(atom).state.secureScreen).toBe(true);
      expect(registry.get(atom).state.input).toEqual({
        connected: true,
        detail: "secure_screen_active",
      });

      // Disposing/unmounting aborts scheduled polling cleanly with zero further fetches.
      unsub();
      await vi.advanceTimersByTimeAsync(10_000);
      expect(fetchCalls.length).toBe(5);
    } finally {
      vi.useRealTimers();
      Object.defineProperty(globalThis, "fetch", { configurable: true, value: origFetch });
      Object.defineProperty(globalThis, "createImageBitmap", {
        configurable: true,
        value: origCreateImageBitmap,
      });
      getContextSpy.mockRestore();
    }
  });

  it("gates pending createImageBitmap across hide/resume and fences prior in-flight input WS ok after 423 refusal", async () => {
    vi.useFakeTimers();
    streamMock.hevcStart.mockClear();
    streamMock.hevcStop.mockClear();
    streamMock.physicalAct.mockClear();
    streamMock.physicalInputTicket.mockReset();
    streamMock.physicalInputTicket.mockResolvedValue({
      ticket: "input-tok-ws-fence",
      expiresAtMs: Date.now() + 60_000,
      expiresInSecs: 60,
    });
    streamMock.hevcOptions = null;

    const drawImage = vi.fn();
    const getContextSpy = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ drawImage } as unknown as RenderingContext);

    const origFetch = globalThis.fetch;
    const origCreateImageBitmap = (globalThis as { createImageBitmap?: unknown }).createImageBitmap;
    const origWebSocket = globalThis.WebSocket;
    const origVisibilityDesc = Object.getOwnPropertyDescriptor(document, "visibilityState");
    const closeBitmap = vi.fn();
    const pendingFetches: Array<(res: Response) => void> = [];
    const pendingBitmaps: Array<(bmp: { width: number; height: number; close: () => void }) => void> = [];
    const wsInstances: FakeWs[] = [];

    class FakeWs {
      static readonly OPEN = 1;
      readonly url: string;
      readyState = 0;
      sent: string[] = [];
      onopen: (() => void) | null = null;
      onmessage: ((event: MessageEvent) => void) | null = null;
      onerror: (() => void) | null = null;
      onclose: (() => void) | null = null;
      constructor(url: string) {
        this.url = url;
        wsInstances.push(this);
      }
      open() {
        this.readyState = FakeWs.OPEN;
        this.onopen?.();
      }
      send(data: string) {
        this.sent.push(data);
      }
      receiveJson(payload: unknown) {
        this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(payload) }));
      }
      close() {
        this.readyState = 3;
      }
    }

    const fetchMock = vi.fn((_url: string | URL | Request, init?: RequestInit) => {
      return new Promise<Response>((resolve, reject) => {
        const resolver = (res: Response) => resolve(res);
        pendingFetches.push(resolver);
        init?.signal?.addEventListener("abort", () => {
          const idx = pendingFetches.indexOf(resolver);
          if (idx >= 0) pendingFetches.splice(idx, 1);
          reject(new DOMException("Aborted", "AbortError"));
        });
      });
    });

    Object.defineProperty(globalThis, "fetch", { configurable: true, value: fetchMock });
    Object.defineProperty(globalThis, "WebSocket", { configurable: true, value: FakeWs });
    Object.defineProperty(globalThis, "createImageBitmap", {
      configurable: true,
      value: vi.fn(
        () =>
          new Promise<{ width: number; height: number; close: () => void }>((resolve) => {
            pendingBitmaps.push(resolve);
          }),
      ),
    });

    const setVisibility = (state: "visible" | "hidden") => {
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        get: () => state,
      });
      document.dispatchEvent(new Event("visibilitychange"));
    };

    try {
      const registry = AtomRegistry.make();
      const atom = deviceStreamSessionAtom({
        environmentId: EnvironmentId.make("goat2-local"),
        hostId: "local",
        platform: "ios",
        deviceId: "00008027-DECODE-FENCE",
        physical: true,
        access: {
          httpBase: "http://127.0.0.1:49201/api/device-hub",
          wsBase: "ws://127.0.0.1:49201/api/device-hub",
          query: { wsTicket: "media-tok-decode", hostId: "local" },
          credentials: false,
        },
        viewId: "view-snapshot-decode-ws-fence",
      });
      const unsub = registry.subscribe(atom, () => {});
      const session = registry.get(atom);
      await vi.advanceTimersByTimeAsync(0);
      const ws = wsInstances[wsInstances.length - 1];
      expect(ws).toBeDefined();
      ws?.open();

      // Enter snapshot fallback -> fetch #1 returns PNG -> decode starts and stays pending.
      (streamMock.hevcOptions as HevcStreamOptions | null)?.onStreamError?.({
        code: "video_stream_unavailable",
        message: "HEVC unavailable",
      });
      expect(fetchMock).toHaveBeenCalledTimes(1);
      pendingFetches.shift()?.(
        new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
          status: 200,
          headers: { "content-type": "image/png" },
        }),
      );
      await vi.advanceTimersByTimeAsync(0);
      expect(pendingBitmaps.length).toBe(1);

      // 1) Hiding while createImageBitmap is pending invalidates the decode: resolving it while
      //    hidden MUST NOT draw and MUST still close the bitmap.
      setVisibility("hidden");
      pendingBitmaps.shift()?.({ width: 834, height: 1194, close: closeBitmap });
      await vi.advanceTimersByTimeAsync(0);
      expect(drawImage).not.toHaveBeenCalled();
      expect(closeBitmap).toHaveBeenCalledTimes(1);

      // 2) Becoming visible starts fetch #2 -> decode #2 stays pending -> hide -> return visible
      //    BEFORE decode #2 resolves: fetch #3 MUST start immediately without waiting for decode #2,
      //    and decode #2 resolving later MUST NOT draw or break fetch #3!
      setVisibility("visible");
      expect(fetchMock).toHaveBeenCalledTimes(2);
      pendingFetches.shift()?.(
        new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
          status: 200,
          headers: { "content-type": "image/png" },
        }),
      );
      await vi.advanceTimersByTimeAsync(0);
      expect(pendingBitmaps.length).toBe(1);

      setVisibility("hidden");
      setVisibility("visible");
      expect(fetchMock).toHaveBeenCalledTimes(3);
      // Stale decode #2 resolves now -> suppressed and closed.
      pendingBitmaps.shift()?.({ width: 834, height: 1194, close: closeBitmap });
      await vi.advanceTimersByTimeAsync(0);
      expect(drawImage).not.toHaveBeenCalled();
      expect(closeBitmap).toHaveBeenCalledTimes(2);

      // 3) Send an input command over the live WS BEFORE fetch #3 answers 423.
      session.stream.pressButton("home");
      expect(ws?.sent.length).toBe(1);

      // Fetch #3 returns 423 -> latches secureScreen and advances WS refusal floor.
      pendingFetches.shift()?.(new Response("device_locked", { status: 423 }));
      await vi.advanceTimersByTimeAsync(0);
      expect(registry.get(atom).state.secureScreen).toBe(true);

      // Late { ok: true } on the input WS for the command sent BEFORE 423 MUST NOT clear secureScreen!
      ws?.receiveJson({ ok: true });
      expect(registry.get(atom).state.secureScreen).toBe(true);

      // A NEW input command sent AFTER 423 resolving { ok: true } DOES clear secureScreen.
      session.stream.pressButton("home");
      expect(ws?.sent.length).toBe(2);
      ws?.receiveJson({ ok: true });
      expect(registry.get(atom).state.secureScreen).toBe(false);

      unsub();
    } finally {
      vi.useRealTimers();
      if (origVisibilityDesc) {
        Object.defineProperty(document, "visibilityState", origVisibilityDesc);
      } else {
        Object.defineProperty(document, "visibilityState", {
          configurable: true,
          get: () => "visible",
        });
      }
      Object.defineProperty(globalThis, "fetch", { configurable: true, value: origFetch });
      Object.defineProperty(globalThis, "WebSocket", { configurable: true, value: origWebSocket });
      Object.defineProperty(globalThis, "createImageBitmap", {
        configurable: true,
        value: origCreateImageBitmap,
      });
      getContextSpy.mockRestore();
    }
  });
});
