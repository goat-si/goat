// @vitest-environment jsdom
import { EnvironmentId } from "@goat/contracts";
import { AtomRegistry } from "effect/reactivity";
import { describe, expect, it, vi } from "vitest";
import type { DeviceFrameSink } from "@goat/client-runtime/device/frame";
import type { HevcStreamOptions } from "~/seam/goat2/device/hevcStreamClient";

const streamMock = vi.hoisted(() => ({
  start: vi.fn(),
  stop: vi.fn(),
  sink: null as DeviceFrameSink | null,
  hevcStart: vi.fn(),
  hevcStop: vi.fn(),
  hevcOptions: null as HevcStreamOptions | null,
  physicalAct: vi.fn(async () => ({ ok: true })),
  refreshDeviceHubAccess: vi.fn(),
  canvasDispose: vi.fn(),
}));

vi.mock("@goat/client-runtime/device/frame", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@goat/client-runtime/device/frame")>();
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

vi.mock("~/seam/goat2/device/hevcStreamClient", () => ({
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
  const actual = await importOriginal<typeof import("~/seam/state/device")>();
  return {
    ...actual,
    devicePhysicalAct: (input: unknown) => streamMock.physicalAct(input),
    refreshDeviceHubAccess: (envId: unknown) => streamMock.refreshDeviceHubAccess(envId),
  };
});

vi.mock("@goat/client-runtime/device/stream", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@goat/client-runtime/device/stream")>();
  return {
    ...actual,
    createDeviceStreamClient: (_target: unknown, sink: DeviceFrameSink) => {
      streamMock.sink = sink;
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
  deviceStreamScreenAtom,
  deviceStreamSessionAtom,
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
      .mockReturnValue({ drawImage } as unknown as CanvasRenderingContext2D);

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
    expect(streamMock.sink?.present(fakeFrame, 390, 844)).toBe(true);
    expect(drawImage).toHaveBeenCalledTimes(1);
    expect(session.canvas.width).toBe(390);
    expect(session.canvas.height).toBe(844);

    // With direct GPU sink returning true: 2D canvas drawImage is bypassed.
    const directPresent = vi.fn(() => true);
    session.setDirectFrameSink({ present: directPresent });
    expect(streamMock.sink?.present(fakeFrame, 390, 844)).toBe(true);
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
      .mockReturnValue({ drawImage: vi.fn() } as unknown as CanvasRenderingContext2D);

    const access = {
      httpBase: "http://127.0.0.1:49201/api/device-hub",
      wsBase: "ws://127.0.0.1:49201/api/device-hub",
      query: { wsTicket: "media-tok-1", hostId: "local" },
      credentials: false,
    };
    expect(buildPhysicalIosHevcUrl(access, "00008130-ABCD")).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-ABCD/stream.hevc?format=annexb&wsTicket=media-tok-1",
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
    expect(streamMock.hevcOptions?.url).toBe(
      "ws://127.0.0.1:49201/api/device/physical-ios/00008130-ABCD/stream.hevc?format=annexb&wsTicket=media-tok-1",
    );

    // Presenting an HEVC frame updates screen size and transitions status to streaming.
    const fakeFrame = document.createElement("canvas");
    expect(streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556)).toBe(true);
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
    expect(streamMock.physicalAct).toHaveBeenCalledWith({udid:"00008130-ABCD", command:{type:"button",name:"lock"}});
    expect(streamMock.physicalAct).toHaveBeenCalledWith({udid:"00008130-ABCD", command:{type:"button",name:"volume-up"}});
    expect(streamMock.physicalAct).toHaveBeenCalledWith({udid:"00008130-ABCD", command:{type:"button",name:"volume-down"}});
    streamMock.hevcOptions?.onStreamError?.({code:"sensor_conflict_9022",message:"busy"});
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
      .mockReturnValue({ drawImage: vi.fn() } as unknown as CanvasRenderingContext2D);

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
    streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556);
    expect(registry.get(atom).state.status).toBe("streaming");
    const updatesAfterFirstFrame = updates;
    expect(updatesAfterFirstFrame).toBeGreaterThan(0);

    streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556);
    streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556);
    streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556);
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
    streamMock.hevcOptions?.sink.present(fakeFrame, 1179, 2556);
    expect(registry.get(atom).state.input).toEqual({
      connected: false,
      detail: "Device is paused",
    });

    // Transient HEVC reconnect keeps status "connecting" (retaining frame) and refreshes wsTicket even after hadFrame=true.
    streamMock.refreshDeviceHubAccess.mockClear();
    streamMock.hevcOptions?.onReconnecting?.(1, new Event("close"));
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
});
