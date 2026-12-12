// @vitest-environment jsdom
import { act, createElement, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { presentCanvasRgbaSnapshot } from "~/runtime-overrides/client-runtime/device/frame.ts";
import { DevicePhoneViewport } from "./DevicePhoneViewport";

const mocks = vi.hoisted(() => ({
  begin: vi.fn(() => true),
  move: vi.fn(),
  end: vi.fn(),
  cancel: vi.fn(),
  useRealMount: false,
  createPhoneViewer: vi.fn((_options: Record<string, unknown>) => {
    const viewer: Record<string | symbol, unknown> = {};
    // Any viewer method the viewport calls is a no-op; "then" stays undefined so the viewer is not a thenable.
    return new Proxy(viewer, { get: (target, key) => (key === "then" ? undefined : (target[key] ??= vi.fn())) });
  }),
}));
// The viewer chunk the phone feature barrel loads lazily (loadPhoneViewer); jsdom has no WebGL.
vi.mock("~/features/phone/viewer/phoneViewer.ts", () => ({ createPhoneViewer: mocks.createPhoneViewer, preloadDeviceModel: vi.fn() }));
vi.mock("./mountDeviceViewer", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./mountDeviceViewer")>();
  return {
    mountDeviceViewer: (canvas: HTMLCanvasElement, host: HTMLElement, options: Parameters<typeof actual.mountDeviceViewer>[2]) => {
      if (mocks.useRealMount) {
        return actual.mountDeviceViewer(canvas, host, options);
      }
      options.interactionRef.current = mocks as unknown as NonNullable<typeof options.interactionRef.current>;
      return () => {
        options.interactionRef.current = null;
      };
    },
  };
});

it("maps pointer movement using the current bounds after layout moves", async () => {
  mocks.useRealMount = false;
  mocks.begin.mockClear(); mocks.move.mockClear(); mocks.end.mockClear(); mocks.cancel.mockClear();
  const host = document.createElement("div");
  const root = createRoot(host);
  const props = {
    profile: {}, model: null, accessory: null, source: document.createElement("canvas"),
    screen: null, foldAngle: null, client: {}, onFrameListener: vi.fn(), onResetReady: vi.fn(),
    onInputCancel: vi.fn(), onUnavailable: vi.fn(),
  } as unknown as ComponentProps<typeof DevicePhoneViewport>;
  await act(async () => root.render(createElement(DevicePhoneViewport, props)));
  const canvas = host.querySelector("canvas");
  expect(canvas).not.toBeNull();
  if (!canvas) return;
  canvas.setPointerCapture = vi.fn();
  let left = 0;
  vi.spyOn(canvas, "getBoundingClientRect").mockImplementation(() =>
    ({ left, top: 0, width: 100, height: 100 }) as DOMRect,
  );
  const dispatch = (type: string, x: number) => {
    const event = new MouseEvent(type, { bubbles: true, button: 0, clientX: x, clientY: 50 });
    Object.defineProperty(event, "pointerId", { value: 1 });
    canvas.dispatchEvent(event);
  };
  await act(async () => dispatch("pointerdown", 50));
  left = 25;
  await act(async () => dispatch("pointermove", 75));
  expect(mocks.move).toHaveBeenCalledWith(1, { x: 0.5, y: 0.5 });

  mocks.cancel.mockClear();
  mocks.end.mockClear();
  await act(async () => dispatch("pointercancel", 75));
  await act(async () => dispatch("lostpointercapture", 75));
  expect(mocks.cancel).toHaveBeenNthCalledWith(1, 1);
  expect(mocks.cancel).toHaveBeenNthCalledWith(2, 1);
  expect(mocks.end).not.toHaveBeenCalled();
  await act(async () => root.unmount());
});

it("passes the web frame renderer's GPU snapshot upload to the 3D viewer", async () => {
  // Part 13 P13-2: the phone viewer is an L3 feature and no longer imports the shell's frame.ts; the viewport injects it.
  mocks.useRealMount = true;
  mocks.createPhoneViewer.mockClear();
  const host = document.createElement("div");
  const root = createRoot(host);
  const props = {
    profile: {}, model: null, accessory: null, source: document.createElement("canvas"),
    screen: null, foldAngle: null, client: { sendTouch: vi.fn() }, onFrameListener: vi.fn(), onResetReady: vi.fn(),
    onInputCancel: vi.fn(), onUnavailable: vi.fn(),
  } as unknown as ComponentProps<typeof DevicePhoneViewport>;
  try {
    await act(async () => root.render(createElement(DevicePhoneViewport, props)));
    await vi.waitFor(() => expect(mocks.createPhoneViewer).toHaveBeenCalledTimes(1));
    expect(mocks.createPhoneViewer.mock.calls[0]?.[0].presentRgbaSnapshot).toBe(presentCanvasRgbaSnapshot);
  } finally {
    await act(async () => root.unmount());
    mocks.useRealMount = false;
  }
});

it("cancels active touch via onInputCancel cleanup callback instead of ending it", async () => {
  const { mountDeviceViewer } = await vi.importActual<typeof import("./mountDeviceViewer")>("./mountDeviceViewer");
  const host = document.createElement("div");
  const canvas = document.createElement("canvas");
  host.append(canvas);
  const touch = vi.fn();
  let cancelCallback: (() => void) | null = null;
  const viewerRef: { current: null } = { current: null };
  const interactionRef: { current: ReturnType<typeof import("~/features/phone/viewer/phoneInteraction.ts").createPhoneInteraction> | null } = {
    current: null,
  };
  const viewer = {
    resize: vi.fn(),
    screenPoint: (x: number, y: number) => ({ x, y }),
    orbit: vi.fn(),
    setInteractionActive: vi.fn(),
    resetPose: vi.fn(),
    dispose: vi.fn(),
  };
  const teardown = mountDeviceViewer(canvas, host, {
    load: async () => () => viewer,
    touch,
    viewerRef: viewerRef as unknown as { current: typeof viewer | null },
    interactionRef,
    onInputCancel: (cb) => {
      cancelCallback = cb;
    },
    onResetReady: vi.fn(),
    onFrameListener: vi.fn(),
    onUnavailable: vi.fn(),
    ready: () => ({ frame: vi.fn() }),
  });

  await vi.waitFor(() => {
    expect(interactionRef.current).not.toBeNull();
  });
  interactionRef.current?.begin(4, { x: 0.3, y: 0.4 });
  expect(cancelCallback).not.toBeNull();
  (cancelCallback as (() => void) | null)?.();
  expect(touch).toHaveBeenNthCalledWith(1, "begin", { x: 0.3, y: 0.4 });
  expect(touch).toHaveBeenNthCalledWith(2, "cancel", { x: 0.3, y: 0.4 });
  teardown();
});
