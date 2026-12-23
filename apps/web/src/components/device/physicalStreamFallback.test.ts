// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { AtomRegistry } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { HevcStreamOptions } from "~/device/hevcStreamClient";
import { deviceStreamSessionAtom } from "./deviceStreamSession";
import { physicalStreamReaction } from "~/device/physicalStreamErrors";

const mock = vi.hoisted(() => ({
  hevc: null as HevcStreamOptions | null,
  start: vi.fn(),
  stop: vi.fn(),
  refresh: vi.fn(),
}));
vi.mock("~/device/hevcStreamClient", () => ({
  createHevcStreamClient: (options: HevcStreamOptions) => {
    mock.hevc = options;
    return { start: mock.start, stop: mock.stop, dispose: mock.stop };
  },
}));
vi.mock("~/state/device", async (importOriginal) => ({
  ...(await importOriginal<typeof import("~/state/device")>()),
  devicePhysicalInputTicket: () => new Promise(() => {}),
  refreshDeviceHubAccess: mock.refresh,
}));

const frame = document.createElement("canvas");
const png = () => new Response(Uint8Array.of(1), { headers: { "content-type": "image/png" } });
const refusal = (status: number, code: string) =>
  new Response(JSON.stringify({ ok: false, code, message: "host words" }), { status });

type Pending = { readonly answer: (response: Response) => Promise<void>; readonly signal: AbortSignal | undefined };
let requests: Pending[] = [];
let device = 0;

function open() {
  const registry = AtomRegistry.make();
  const atom = deviceStreamSessionAtom({
    environmentId: EnvironmentId.make("goat2-local"),
    hostId: "local",
    platform: "ios",
    deviceId: "00008130-F" + String(++device),
    physical: true,
    access: { httpBase: "http://h/api/device-hub", wsBase: "ws://h/api/device-hub", query: { wsTicket: "t" }, credentials: false },
    viewId: "view-" + String(device),
  });
  const close = registry.subscribe(atom, () => {});
  return { close, session: () => registry.get(atom), state: () => registry.get(atom).state };
}
const hevc = () => mock.hevc!;
const error = (code: string) => hevc().onStreamError?.({ code, message: "host words" });
const live = () => hevc().sink.present(frame, 100, 200);
const last = () => requests.at(-1)!;

describe("physical iOS video fallback", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.clearAllMocks();
    requests = [];
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage: vi.fn() } as unknown as RenderingContext);
    vi.stubGlobal("createImageBitmap", async () => ({ width: 100, height: 200, close() {} }));
    vi.stubGlobal("fetch", (_url: string, init?: RequestInit) =>
      new Promise<Response>((resolve, reject) => {
        init?.signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")));
        requests.push({
          signal: init?.signal ?? undefined,
          answer: async (response) => {
            resolve(response);
            await vi.advanceTimersByTimeAsync(0);
          },
        });
      }),
    );
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("retries a stopped stream first, then shows snapshots until live video returns", async () => {
    const t = open();
    live();
    expect(error("video_stream_stopped")).toBe("retry");
    expect(t.state().snapshotFallback).toBe(false);
    expect(t.state().streamError ?? null).toBeNull();

    hevc().onDegraded?.();
    expect(t.state()).toMatchObject({ snapshotFallback: true, hasFrame: false, status: "connecting" });
    expect(t.session().canvas.width).toBe(0);
    await last().answer(png());
    expect(t.state().status).toBe("streaming");
    // Live video tries again behind the snapshots without touching them.
    hevc().onReconnecting?.(1, new Event("close"), true);
    expect(t.state().status).toBe("streaming");

    live();
    expect(t.state()).toMatchObject({ snapshotFallback: false, status: "streaming" });
    const sent = requests.length;
    await vi.advanceTimersByTimeAsync(60_000);
    expect(requests).toHaveLength(sent);
    t.close();
  });

  it("asks for a new ticket only when the lost socket never opened", () => {
    const t = open();
    live();
    hevc().onReconnecting?.(1, new Event("close"), true);
    expect(mock.refresh).not.toHaveBeenCalled();
    hevc().onReconnecting?.(2, new Event("close"), false);
    expect(mock.refresh).toHaveBeenCalledTimes(1);
    t.close();
  });

  it.each([
    [503, "privacy_curtain_active", "privacy"],
    [503, "lock_state_unknown", "lock_unknown"],
    [409, "device_locked", "locked"],
    [409, "device_paused", "paused"],
  ] as const)("shows %i %s as a curtain, clears the picture and recovers by itself", async (status, code, curtain) => {
    const t = open();
    live();
    hevc().onDegraded?.();
    await last().answer(png());
    await vi.advanceTimersByTimeAsync(1_500);
    await last().answer(refusal(status, code));
    expect(t.state()).toMatchObject({ curtain, hasFrame: false, status: "connecting", streamError: null });
    expect(t.session().canvas.width).toBe(0);

    await vi.advanceTimersByTimeAsync(3_000);
    await last().answer(png());
    expect(t.state()).toMatchObject({ curtain: null, status: "streaming" });
    t.close();
  });

  it("takes a curtain from the stream, keeps live video trying and stays calm", () => {
    const t = open();
    live();
    expect(error("privacy_curtain_active")).toBe("slow");
    expect(t.state()).toMatchObject({ curtain: "privacy", status: "connecting", streamError: null });
    expect(t.session().canvas.width).toBe(0);
    live();
    expect(t.state()).toMatchObject({ curtain: null, status: "streaming", snapshotFallback: false });
    t.close();
  });

  it.each(["device_locked", "privacy_curtain_active"])("drops a picture that was asked for before the stream said %s", async (code) => {
    const t = open();
    hevc().onDegraded?.();
    await last().answer(png());
    await vi.advanceTimersByTimeAsync(1_500);
    const early = last();
    for (let again = 0; again < 2; again++) {
      // The second time the same curtain is already up, and the picture was asked for under it.
      const pending = last();
      expect(error(code)).toBe("slow");
      expect(pending.signal?.aborted).toBe(true);
      await pending.answer(png());
      expect(t.state()).toMatchObject({ hasFrame: false, status: "connecting" });
      expect(t.state().curtain).not.toBeNull();
      expect(t.session().canvas.width).toBe(0);
      await vi.advanceTimersByTimeAsync(3_000);
    }
    expect(last()).not.toBe(early);
    await last().answer(png());
    expect(t.state()).toMatchObject({ curtain: null, status: "streaming" });
    t.close();
  });

  it.each(["not_found", "sensor_conflict_9022", "pairing_required"])("shows the final error %s in place of a curtain", async (code) => {
    const t = open();
    hevc().onDegraded?.();
    await last().answer(refusal(409, "device_locked"));
    expect(t.state().curtain).toBe("locked");
    expect(error(code)).toBe("stop");
    expect(t.state()).toMatchObject({ status: "error", curtain: null, streamError: { code } });
    t.close();

    const other = open();
    hevc().onDegraded?.();
    await last().answer(refusal(409, "device_locked"));
    await vi.advanceTimersByTimeAsync(3_000);
    await last().answer(refusal(409, code));
    expect(other.state()).toMatchObject({ status: "error", curtain: null, streamError: { code } });
    other.close();
  });

  it("restarts live video under a new curtain, so frames of the old socket cannot show", async () => {
    const t = open();
    hevc().onDegraded?.();
    mock.start.mockClear();
    mock.stop.mockClear();
    await last().answer(refusal(409, "device_locked"));
    expect(mock.stop).toHaveBeenCalledTimes(1);
    expect(mock.start).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(3_000);
    await last().answer(refusal(409, "device_locked"));
    expect(mock.start).toHaveBeenCalledTimes(1);
    t.close();
  });

  it("never leaves the last picture up when snapshots fail without a reason", async () => {
    const t = open();
    hevc().onDegraded?.();
    await last().answer(png());
    expect(t.session().canvas.width).toBe(100);
    await vi.advanceTimersByTimeAsync(1_500);
    await last().answer(new Response("", { status: 502 }));
    await vi.advanceTimersByTimeAsync(3_000);
    // The second one never answers.
    await vi.advanceTimersByTimeAsync(10_000);
    expect(t.session().canvas.width).toBe(0);
    expect(t.state()).toMatchObject({ hasFrame: false, status: "connecting" });
    t.close();
  });

  it("reports the host's code after five failures, keeps polling and recovers", async () => {
    const t = open();
    hevc().onDegraded?.();
    for (let i = 0; i < 5; i++) {
      expect(t.state().status).toBe("connecting");
      await last().answer(refusal(502, "upstream_error"));
      await vi.advanceTimersByTimeAsync(3_000);
    }
    expect(t.state()).toMatchObject({ status: "error", streamError: { code: "upstream_error", message: "host words" } });
    await last().answer(png());
    expect(t.state()).toMatchObject({ status: "streaming", snapshotFallback: true, streamError: null });
    t.close();
  });

  it("shows an error the person must fix at once, and snapshots for a browser that cannot decode", async () => {
    const t = open();
    expect(error("pairing_required")).toBe("stop");
    expect(t.state()).toMatchObject({ status: "error", snapshotFallback: false, streamError: { code: "pairing_required" } });
    t.close();

    const other = open();
    hevc().onFallback("unsupported");
    await last().answer(png());
    expect(other.state()).toMatchObject({ status: "streaming", snapshotFallback: true });
    mock.start.mockClear();
    other.session().retryLiveVideo?.();
    expect(mock.start).toHaveBeenCalledTimes(1);
    expect(other.state().snapshotFallback).toBe(true);
    other.close();
  });

  it("aborts the request and leaves no timer when the view closes", async () => {
    const t = open();
    hevc().onDegraded?.();
    t.close();
    await vi.advanceTimersByTimeAsync(0);
    expect(last().signal?.aborted).toBe(true);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(requests).toHaveLength(1);
  });

  it("does not treat an unknown code as fatal", () => {
    expect(physicalStreamReaction("a_code_from_a_newer_host")).toEqual({ kind: "snapshots", live: true });
  });
});
