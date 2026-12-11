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

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const card: PreviewCard = { id: "device-test", target: "Phone", thread: "Task", kind: "device", status: "working", deviceId: "device" };
const container = document.createElement("div");
const root = createRoot(container);
const render = async (c = card, stopped = false) => { await act(async () => root.render(<PreviewSessionPicture card={c} stopped={stopped} />)); };
afterEach(() => { act(() => root.render(null)); source.frame = null; source.visible = true; source.epoch = "1:0"; vi.useRealTimers(); });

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
