// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";

const source = vi.hoisted(() => ({ frame: null as {src:string; capturedAt:number} | null, visible: true, epoch: "1:0", watching: false }));
vi.mock("./livePictureSource.ts", async (importOriginal) => ({
  ...await importOriginal<typeof import("./livePictureSource.ts")>(),
  useLiveDeviceFrame: (_target: unknown, watching: boolean) => { source.watching = watching; return watching ? source.frame : null; },
  useHostConnectionEpoch: () => source.epoch,
  useDocumentVisible: () => source.visible,
}));
import { PreviewSessionPicture } from "./PreviewSessionPicture.tsx";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import { applyAgentCursorFrame, resetAgentCursorStoreForTests } from "../browser/agentCursorStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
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
if (typeof Element.prototype.animate !== "function") {
  Element.prototype.animate = (() => ({ cancel: () => undefined })) as unknown as Element["animate"];
}
const card: PreviewCard = { id: "device-test", target: "Phone", thread: "Task", kind: "device", status: "working", deviceId: "device", threadId: "thr-device" };
const container = document.createElement("div");
const root = createRoot(container);
const render = async (c = card, stopped = false, agentCursor = false) => {
  await act(async () =>
    root.render(<PreviewSessionPicture card={c} stopped={stopped} agentCursor={agentCursor} />),
  );
};
afterEach(() => { act(() => root.render(null)); resetAgentCursorStoreForTests(); source.frame = null; source.visible = true; source.epoch = "1:0"; vi.useRealTimers(); });

it("wipes a cleared device frame and on stop, hidden, disconnect, and true stop", async () => {
  source.frame = { src: "data:image/png;base64,aGVsbG8=", capturedAt: Date.now() };
  await render();
  expect(container.querySelector("[data-device-live-frame]")).not.toBeNull();
  source.frame = null;
  await render();
  expect(container.querySelector("[data-device-live-frame]")).toBeNull();
  await render(card, true);
  expect(container.querySelector("[data-device-live-frame]")).toBeNull();
  expect(source.watching).toBe(false);
  source.frame = { src: "data:image/png;base64,aGVsbG8=", capturedAt: Date.now() };
  await render();
  source.visible = false;
  await render();
  expect(container.querySelector("[data-device-live-frame]")).toBeNull();
  expect(source.watching).toBe(false);
  source.visible = true;
  await render();
  source.epoch = "0:1";
  await render();
  expect(container.querySelector("[data-device-live-frame]")).toBeNull();
  source.epoch = "1:1";
  await render();
  await render({ ...card, status: "stopped" });
  expect(container.querySelector("[data-device-live-frame]")).toBeNull();
  expect(source.watching).toBe(false);
});

it("shows stale device frames and preserves their natural aspect ratio", async () => {
  vi.useFakeTimers();
  source.frame = { src: "data:image/png;base64,aGVsbG8=", capturedAt: Date.now() - 4000 };
  await render({ ...card, id: "device-stale-test" });
  const img = container.querySelector<HTMLImageElement>("[data-device-live-frame]")!;
  Object.defineProperty(img, "naturalWidth", { configurable: true, value: 1600 });
  Object.defineProperty(img, "naturalHeight", { configurable: true, value: 1200 });
  await act(async () => img.dispatchEvent(new Event("load", { bubbles: true })));
  expect(parseFloat(container.querySelector<HTMLElement>('[data-fitted-screen="true"]')?.style.aspectRatio ?? "0")).toBeCloseTo(4 / 3);
  expect(container.querySelector('[data-live-frame-stale="true"]')).not.toBeNull();
});

it("renders the live phone agent cursor inside FittedScreen and hides when stopped", async () => {
  source.frame = { src: "data:image/png;base64,aGVsbG8=", capturedAt: Date.now() };
  applyAgentCursorFrame("thr-device", {
    identity: {
      environmentId: "env-local",
      runId: "run-1",
      turnId: "turn-1",
      targetId: "phone:DEVICE",
      generation: 1,
      sequence: 1,
    },
    phase: "acting",
    action: "clicking",
    point: { fx: 0.45, fy: 0.6 },
    targetBounds: { fx: 0.35, fy: 0.55, fw: 0.2, fh: 0.1 },
  });
  await render({ ...card, id: "device-cursor-test" }, false, true);
  const fitted = container.querySelector<HTMLElement>('[data-fitted-screen="true"]');
  expect(fitted).not.toBeNull();
  expect(fitted?.querySelector("[data-phone-live-mirror-cursor]")).not.toBeNull();

  await render({ ...card, id: "device-cursor-test" }, true, true);
  expect(container.querySelector("[data-phone-live-mirror-cursor]")).toBeNull();
});
