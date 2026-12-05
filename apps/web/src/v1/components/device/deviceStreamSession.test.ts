// @vitest-environment jsdom
import { EnvironmentId } from "@goat/contracts";
import { AtomRegistry } from "effect/reactivity";
import { describe, expect, it, vi } from "vitest";
import type { DeviceFrameSink } from "@goat/client-runtime/device/frame";

const streamMock = vi.hoisted(() => ({
  start: vi.fn(),
  stop: vi.fn(),
  sink: null as DeviceFrameSink | null,
}));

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

import { deviceStreamScreenAtom, deviceStreamSessionAtom } from "./deviceStreamSession";

describe("deviceStreamSessionAtom direct GPU sink and idle reclamation", () => {
  it("bypasses 2D canvas drawImage when direct GPU sink handles the frame, and reclaims resources on unsubscribe", async () => {
    streamMock.start.mockClear();
    streamMock.stop.mockClear();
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

    // Unsubscribe: finalizer stops client, zeroes canvas dimensions, and clears screen atom.
    unsub();
    await vi.waitFor(() => {
      expect(streamMock.stop).toHaveBeenCalledTimes(1);
    });
    expect(session.canvas.width).toBe(0);
    expect(session.canvas.height).toBe(0);
    expect(registry.get(deviceStreamScreenAtom(viewId))).toBeNull();

    getContextSpy.mockRestore();
  });
});
