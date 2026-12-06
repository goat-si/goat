// @vitest-environment jsdom
import { act, createElement, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { DevicePhoneViewport } from "./DevicePhoneViewport";

const mocks = vi.hoisted(() => ({ begin: vi.fn(() => true), move: vi.fn(), end: vi.fn() }));
vi.mock("./mountDeviceViewer", () => ({
  mountDeviceViewer: (_canvas: unknown, _host: unknown, options: any) => {
    options.interactionRef.current = mocks;
    return () => { options.interactionRef.current = null; };
  },
}));

it("maps pointer movement using the current bounds after layout moves", async () => {
  mocks.begin.mockClear(); mocks.move.mockClear();
  const host = document.createElement("div");
  const root = createRoot(host);
  const props = {
    profile: {}, model: null, accessory: null, source: document.createElement("canvas"),
    screen: null, foldAngle: null, client: {}, onFrameListener: vi.fn(), onResetReady: vi.fn(),
    onInputCancel: vi.fn(), onUnavailable: vi.fn(),
  } as unknown as ComponentProps<typeof DevicePhoneViewport>;
  await act(async () => root.render(createElement(DevicePhoneViewport, props)));
  const canvas = host.querySelector("canvas")!;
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
  await act(async () => root.unmount());
});
