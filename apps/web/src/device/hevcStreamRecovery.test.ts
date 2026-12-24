import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createHevcStreamClient, nalusToAnnexBAu, type HevcErrorDecision } from "./hevcStreamClient";

const PARAMS = [Uint8Array.of(64, 1, 7), Uint8Array.of(66, 1, 1), Uint8Array.of(68, 1, 9)];
const KEY = nalusToAnnexBAu([...PARAMS, Uint8Array.of(38, 1, 8)]);

class FakeSocket {
  static all: FakeSocket[] = [];
  binaryType = "";
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;
  constructor() {
    FakeSocket.all.push(this);
  }
  close() {}
  refuse(code: string) {
    this.onmessage?.({ data: JSON.stringify({ ok: false, code, message: "m" }) });
  }
}

/** Emits one frame for each chunk. */
class FakeDecoder {
  static isConfigSupported = async (config: VideoDecoderConfig) => ({ supported: true, config });
  state = "unconfigured";
  decodeQueueSize = 0;
  readonly init: VideoDecoderInit;
  constructor(init: VideoDecoderInit) {
    this.init = init;
  }
  configure() {
    this.state = "configured";
  }
  decode() {
    this.init.output({ close() {}, displayWidth: 10, displayHeight: 20 } as VideoFrame);
  }
  close() {
    this.state = "closed";
  }
}

function setup(decision: HevcErrorDecision = "retry") {
  const onDegraded = vi.fn();
  const onReconnecting = vi.fn();
  const onFallback = vi.fn();
  const present = vi.fn(() => true);
  const client = createHevcStreamClient({
    url: "ws://test",
    sink: { present },
    onFallback,
    onReconnecting,
    onDegraded,
    onStreamError: () => decision,
    WebSocket: FakeSocket as unknown as typeof WebSocket,
    VideoDecoder: FakeDecoder as unknown as typeof VideoDecoder,
    EncodedVideoChunk: class {} as unknown as typeof EncodedVideoChunk,
    requestAnimationFrame: (run) => (run(0), 1),
    cancelAnimationFrame: () => {},
  });
  client.start();
  return { client, onDegraded, onReconnecting, onFallback, present };
}

const socket = () => FakeSocket.all.at(-1)!;
const frame = async () => {
  socket().onopen?.();
  socket().onmessage?.({ data: KEY.slice().buffer });
  await vi.advanceTimersByTimeAsync(0);
};

describe("HEVC stream recovery", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    FakeSocket.all = [];
  });
  afterEach(() => vi.useRealTimers());

  it("retries a stopped stream after 0.5, 1 and 2 s, then degrades once and goes on at 15, 30 and 60 s", async () => {
    const t = setup();
    await frame();
    expect(t.present).toHaveBeenCalledTimes(1);
    for (const delay of [500, 1_000, 2_000]) {
      const before = FakeSocket.all.length;
      socket().refuse("video_stream_stopped");
      await vi.advanceTimersByTimeAsync(delay - 1);
      expect(FakeSocket.all).toHaveLength(before);
      await vi.advanceTimersByTimeAsync(1);
      expect(FakeSocket.all).toHaveLength(before + 1);
    }
    expect(t.onDegraded).not.toHaveBeenCalled();
    for (const delay of [15_000, 30_000, 60_000, 60_000]) {
      const before = FakeSocket.all.length;
      socket().refuse("video_stream_stopped");
      await vi.advanceTimersByTimeAsync(delay - 1);
      expect(FakeSocket.all).toHaveLength(before);
      await vi.advanceTimersByTimeAsync(1);
      expect(FakeSocket.all).toHaveLength(before + 1);
    }
    expect(t.onDegraded).toHaveBeenCalledTimes(1);
    expect(t.onFallback).not.toHaveBeenCalled();
    t.client.stop();
  });

  it("does not start the budget over for one frame per connection, but does after 30 s of video", async () => {
    const t = setup();
    for (const delay of [500, 1_000, 2_000]) {
      await frame();
      socket().refuse("video_stream_stopped");
      await vi.advanceTimersByTimeAsync(delay);
    }
    await frame();
    socket().refuse("video_stream_stopped");
    expect(t.onDegraded).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(15_000);
    await frame();
    // A static screen sends nothing more, and still counts as healthy video.
    await vi.advanceTimersByTimeAsync(30_000);
    const before = FakeSocket.all.length;
    socket().refuse("video_stream_stopped");
    await vi.advanceTimersByTimeAsync(500);
    expect(FakeSocket.all).toHaveLength(before + 1);
    expect(t.onDegraded).toHaveBeenCalledTimes(1);
    t.client.stop();
  });

  it("degrades after 5 s without a first picture and keeps the open attempt", async () => {
    const t = setup();
    socket().onopen?.();
    await vi.advanceTimersByTimeAsync(4_999);
    expect(t.onDegraded).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(t.onDegraded).toHaveBeenCalledTimes(1);
    expect(FakeSocket.all).toHaveLength(1);
    await frame();
    expect(t.present).toHaveBeenCalledTimes(1);
    t.client.stop();
  });

  it("degrades 15 s after losing the picture, across reconnects", async () => {
    const t = setup();
    await frame();
    for (let elapsed = 0; elapsed < 14_000; elapsed += 1_000) {
      socket().onclose?.({});
      await vi.advanceTimersByTimeAsync(1_000);
    }
    expect(t.onDegraded).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(t.onDegraded).toHaveBeenCalledTimes(1);
    t.client.stop();
  });

  it("says whether the lost socket had opened", async () => {
    const t = setup();
    socket().onclose?.({});
    expect(t.onReconnecting).toHaveBeenLastCalledWith(1, expect.anything(), false);
    await vi.advanceTimersByTimeAsync(500);
    socket().onopen?.();
    socket().onclose?.({});
    expect(t.onReconnecting).toHaveBeenLastCalledWith(2, expect.anything(), true);
    t.client.stop();
  });

  it.each(["stop", "slow"] as const)("leaves no timer behind after an error answered with %s and a stop", async (decision) => {
    const t = setup(decision);
    socket().refuse("any");
    expect(t.onDegraded).toHaveBeenCalledTimes(decision === "slow" ? 1 : 0);
    if (decision === "stop") expect(vi.getTimerCount()).toBe(0);
    t.client.stop();
    expect(vi.getTimerCount()).toBe(0);
  });
});
