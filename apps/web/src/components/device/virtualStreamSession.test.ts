// @vitest-environment jsdom
// The real stream client inside the real session: what the panel is told while an emulator stops answering.
import { EnvironmentId } from "@goat2/contracts";
import { AtomRegistry } from "effect/reactivity";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { deviceStreamSessionAtom } from "./deviceStreamSession";

class OpenSocket {
  static readonly OPEN = 1;
  readyState = 1;
  binaryType = "";
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  constructor() {
    queueMicrotask(() => this.onopen?.());
  }
  send() {}
  close() {
    this.readyState = 3;
  }
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage: vi.fn() } as unknown as RenderingContext);
  vi.stubGlobal("WebSocket", OpenSocket);
  vi.stubGlobal("createImageBitmap", async () => ({ width: 1080, height: 2400, close: () => {} }));
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("does not keep an emulator's old picture once snapshots stop answering, though input stays connected", async () => {
  let answers = true;
  vi.stubGlobal("fetch", (url: string, init?: RequestInit) =>
    url.includes("/api/screenshot") && !answers
      ? new Promise((_resolve, reject) => init?.signal?.addEventListener("abort", () => reject(new Error("aborted"))))
      : Promise.resolve(new Response(url.includes("/api/screenshot") ? "png" : "{}")),
  );
  const registry = AtomRegistry.make();
  const atom = deviceStreamSessionAtom({
    environmentId: EnvironmentId.make("goat2-local"),
    hostId: "local",
    platform: "android",
    deviceId: "emulator-5554",
    access: { httpBase: "http://hub.test", wsBase: "ws://hub.test", query: {}, credentials: false },
    viewId: "view-virtual",
  });
  const close = registry.subscribe(atom, () => {});
  const state = () => registry.get(atom).state;
  registry.get(atom);
  // jsdom has no video decoder, so snapshots start at once.
  await vi.advanceTimersByTimeAsync(1_100);
  expect(state()).toMatchObject({ status: "streaming", hasFrame: true, snapshotFallback: true, input: { connected: true } });
  expect(registry.get(atom).canvas.width).toBe(1080);

  answers = false;
  await vi.advanceTimersByTimeAsync(30_000);
  expect(state()).toMatchObject({ status: "connecting", hasFrame: false, input: { connected: true } });
  expect(registry.get(atom).canvas.width).toBe(0);

  answers = true;
  await vi.advanceTimersByTimeAsync(20_000);
  expect(state()).toMatchObject({ status: "streaming", hasFrame: true });
  close();
});
