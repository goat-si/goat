// @vitest-environment jsdom
import { act, createElement, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { DeviceDuoViewport } from "./DeviceDuoViewport";

const mocks = vi.hoisted(() => ({ sinks: [] as Array<{ dispose: ReturnType<typeof vi.fn> }> }));
vi.mock("~/runtime-overrides/client-runtime/device/frame.ts", () => ({
  createCanvasFrameSink: () => {
    const sink = { present: vi.fn(), dispose: vi.fn() };
    mocks.sinks.push(sink);
    return sink;
  },
}));
vi.mock("./mountDeviceViewer", () => ({
  mountDeviceViewer: (_canvas: unknown, _host: unknown, options: any) => {
    const viewer = {
      sources: { 1: document.createElement("canvas"), 3: document.createElement("canvas") },
      setScreen: vi.fn(), setHingePreview: vi.fn(), frameUpdated: vi.fn(),
    };
    const ready = options.ready({ viewer, cancelTrackpad: vi.fn() });
    return () => ready.dispose();
  },
}));

it("disposes both panel sinks once on unmount and creates fresh sinks on remount", async () => {
  mocks.sinks.length = 0;
  const host = document.createElement("div");
  const root = createRoot(host);
  const props = {
    model: {}, source: document.createElement("canvas"), screen: null, hingePreview: null,
    client: { setDuoPanels: vi.fn() }, onFrameListener: vi.fn(), onResetReady: vi.fn(),
    onInputCancel: vi.fn(), onControlRejectedListener: vi.fn(), onUnavailable: vi.fn(),
  } as unknown as ComponentProps<typeof DeviceDuoViewport>;
  await act(async () => root.render(createElement(DeviceDuoViewport, props)));
  const first = mocks.sinks.slice();
  expect(first).toHaveLength(2);
  await act(async () => root.render(null));
  for (const sink of first) expect(sink.dispose).toHaveBeenCalledTimes(1);
  await act(async () => root.render(createElement(DeviceDuoViewport, props)));
  expect(mocks.sinks).toHaveLength(4);
  expect(mocks.sinks[2]).not.toBe(first[0]);
  expect(mocks.sinks[3]).not.toBe(first[1]);
  await act(async () => root.unmount());
  for (const sink of mocks.sinks) expect(sink.dispose).toHaveBeenCalledTimes(1);
});
