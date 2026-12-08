import { afterEach, describe, expect, it, vi } from "vitest";
import { createDeviceStreamClient, raiseWebRtcH264OfferLevel } from "./stream.ts";

function packAvcc(chunks: ReadonlyArray<{ type: 1 | 2 | 3; payload: Uint8Array }>): Uint8Array {
  const total = chunks.reduce((sum, c) => sum + 5 + c.payload.byteLength, 0);
  const out = new Uint8Array(total);
  const view = new DataView(out.buffer);
  let offset = 0;
  for (const chunk of chunks) {
    view.setUint32(offset, 1 + chunk.payload.byteLength, false);
    out[offset + 4] = chunk.type;
    out.set(chunk.payload, offset + 5);
    offset += 5 + chunk.payload.byteLength;
  }
  return out;
}

function avccStreamResponse(payloads: ReadonlyArray<Uint8Array>, hangAfter = true): Response {
  let index = 0;
  const body = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (index < payloads.length) {
        controller.enqueue(payloads[index++]!);
        return;
      }
      if (!hangAfter) controller.close();
    },
  });
  return new Response(body, { status: 200 });
}

describe("raiseWebRtcH264OfferLevel", () => {
  it("raises only H264 levels below 5.2 while preserving profile prefix and non-H264 lines", () => {
    const sdp =
      "m=video 9 UDP/TLS/RTP/SAVPF 96 97 98\r\n" +
      "a=rtpmap:96 H264/90000\r\n" +
      "a=fmtp:96 packetization-mode=1;profile-level-id=42e01f;foo=1\r\n" +
      "a=rtpmap:97 VP8/90000\r\n" +
      "a=fmtp:97 profile-level-id=42e01f\r\n" +
      "a=rtpmap:98 H264/90000\r\n" +
      "a=fmtp:98 profile-level-id=640c35\r\n";
    expect(raiseWebRtcH264OfferLevel(sdp)).toBe(sdp.replace("42e01f;foo", "42e034;foo"));
  });
});

describe("iOS WebCodecs latency, transient recovery, and backpressure", () => {
  const originalFetch = globalThis.fetch;
  const originalVideoDecoder = globalThis.VideoDecoder;
  const originalEncodedVideoChunk = globalThis.EncodedVideoChunk;

  afterEach(() => {
    vi.useRealTimers();
    globalThis.fetch = originalFetch;
    globalThis.VideoDecoder = originalVideoDecoder;
    globalThis.EncodedVideoChunk = originalEncodedVideoChunk;
  });

  it("replays the current GOP when hardware is reclaimed", async () => {
    vi.useFakeTimers();
    const decoders: FakeDecoder[] = [];
    class FakeChunk {
      constructor(public init: { type: string; timestamp: number; data: Uint8Array }) {}
    }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      decodeQueueSize = 0;
      chunks: FakeChunk[] = [];
      error: (error: DOMException) => void;
      constructor(init: { error: (error: DOMException) => void }) { this.error = init.error; decoders.push(this); }
      configure() { this.state = "configured"; }
      decode(chunk: FakeChunk) { this.chunks.push(chunk); }
      close() { this.state = "closed"; }
    }
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
    const fetchMock = vi.fn(async () => avccStreamResponse([packAvcc([
      { type: 1, payload: new Uint8Array([1, 100, 0, 51]) },
      { type: 2, payload: new Uint8Array([7]) },
      { type: 3, payload: new Uint8Array([8]) },
    ])]));
    globalThis.fetch = fetchMock as typeof fetch;
    const fallback = vi.fn();
    const client = createDeviceStreamClient(
      { platform: "ios", deviceId: "replay", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false }, videoOnly: true },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: fallback, onInputConnected: () => {} },
    );
    try {
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders[0]!.chunks).toHaveLength(2);
      decoders[0]!.error(new DOMException("reclaimed", "QuotaExceededError"));
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(2);
      expect(decoders[1]!.chunks.map((chunk) => [chunk.init.type, chunk.init.timestamp, chunk.init.data[0]])).toEqual(
        decoders[0]!.chunks.map((chunk) => [chunk.init.type, chunk.init.timestamp, chunk.init.data[0]]),
      );
      expect(fetchMock).toHaveBeenCalledTimes(1);
      expect(fallback).not.toHaveBeenCalled();
    } finally { client.stop(); }
  });

  it.each([121, 0])("does not replay an overflowed GOP (chunk count %s)", async (count) => {
    vi.useFakeTimers();
    const decoders: FakeDecoder[] = [];
    class FakeChunk { constructor(public init: unknown) {} }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      decodeQueueSize = 0;
      error: (err: DOMException) => void;
      constructor(init: { error: (err: DOMException) => void }) { this.error = init.error; decoders.push(this); }
      configure() { this.state = "configured"; }
      decode() {}
      close() { this.state = "closed"; }
    }
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
    const frames: Array<{ type: 1 | 2 | 3; payload: Uint8Array }> = [
      { type: 1, payload: new Uint8Array([1, 100, 0, 51]) },
      { type: 2, payload: new Uint8Array([1]) },
    ];
    if (count) for (let i = 1; i < count; i++) frames.push({ type: 3, payload: new Uint8Array([2]) });
    else frames.push({ type: 3, payload: new Uint8Array(8 * 1024 * 1024) });
    const fetchMock = vi.fn(async () => avccStreamResponse([packAvcc(frames)]));
    globalThis.fetch = fetchMock as typeof fetch;
    const client = createDeviceStreamClient(
      { platform: "ios", deviceId: "cap", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false }, videoOnly: true },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );
    try {
      client.start(); await vi.advanceTimersByTimeAsync(10);
      decoders[0]!.error(new DOMException("reclaimed", "QuotaExceededError"));
      await vi.advanceTimersByTimeAsync(120);
      expect(fetchMock).toHaveBeenCalledTimes(2);
    } finally { client.stop(); }
  });

  it("closes hidden frames, cancels the mailbox, and replays on visibility resume", async () => {
    vi.useFakeTimers();
    let hidden = false;
    const listeners = new Set<() => void>();
    vi.stubGlobal("document", {
      get hidden() { return hidden; },
      addEventListener: (_name: string, cb: () => void) => listeners.add(cb),
      removeEventListener: (_name: string, cb: () => void) => listeners.delete(cb),
    });
    const cancel = vi.fn();
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", cancel);
    const decoders: FakeDecoder[] = [];
    const closed = vi.fn();
    class FakeChunk { constructor(public init: unknown) {} }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured"; decodeQueueSize = 0;
      output: (frame: unknown) => void;
      constructor(init: { output: (frame: unknown) => void }) { this.output = init.output; decoders.push(this); }
      configure() { this.state = "configured"; }
      decode() { this.output({ displayWidth: 1, displayHeight: 1, close: closed }); }
      close() { this.state = "closed"; }
    }
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
    globalThis.fetch = vi.fn(async () => avccStreamResponse([packAvcc([
      { type: 1, payload: new Uint8Array([1, 100, 0, 51]) },
      { type: 2, payload: new Uint8Array([1]) },
    ])])) as typeof fetch;
    const client = createDeviceStreamClient(
      { platform: "ios", deviceId: "hidden", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false }, videoOnly: true },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );
    try {
      client.start(); await vi.advanceTimersByTimeAsync(10);
      hidden = true; listeners.forEach((cb) => cb());
      expect(cancel).toHaveBeenCalledWith(1);
      expect(closed).toHaveBeenCalledTimes(1);
      decoders[0]!.output({ displayWidth: 1, displayHeight: 1, close: closed });
      expect(closed).toHaveBeenCalledTimes(2);
      decoders[0]!.state = "closed";
      hidden = false; listeners.forEach((cb) => cb());
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(2);
      client.stop();
      expect(listeners.size).toBe(0);
      expect(vi.getTimerCount()).toBe(0);
    } finally { client.stop(); vi.unstubAllGlobals(); }
  });

  it("falls back to normal reconnect if replay decoding throws", async () => {
    vi.useFakeTimers();
    const decoders: FakeDecoder[] = [];
    class FakeChunk { constructor(public init: unknown) {} }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured"; decodeQueueSize = 0;
      error: (error: DOMException) => void;
      constructor(init: { error: (error: DOMException) => void }) { this.error = init.error; decoders.push(this); }
      configure() { this.state = "configured"; }
      decode() { if (decoders[1] === this) throw new Error("replay failed"); }
      close() { this.state = "closed"; }
    }
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
    const fetchMock = vi.fn(async () => avccStreamResponse([packAvcc([
      { type: 1, payload: new Uint8Array([1, 100, 0, 51]) },
      { type: 2, payload: new Uint8Array([1]) },
    ])]));
    globalThis.fetch = fetchMock as typeof fetch;
    const client = createDeviceStreamClient(
      { platform: "ios", deviceId: "failed-replay", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false }, videoOnly: true },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );
    try {
      client.start(); await vi.advanceTimersByTimeAsync(10);
      decoders[0]!.error(new DOMException("reclaimed", "QuotaExceededError"));
      await vi.advanceTimersByTimeAsync(120);
      expect(fetchMock).toHaveBeenCalledTimes(2);
      expect(decoders).toHaveLength(3);
    } finally { client.stop(); }
  });

  it("replays GOP when decoder is closed on an incoming delta and skips stale GOP if a new keyframe arrives during async replay", async () => {
    vi.useFakeTimers();
    const decoders: FakeDecoder[] = [];
    let releaseSecondProbe: (() => void) | null = null;
    let probeCalls = 0;

    class FakeChunk {
      constructor(public readonly init: { type: string; timestamp: number; data: Uint8Array }) {}
    }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => {
        probeCalls++;
        if (probeCalls === 2) {
          await new Promise<void>((resolve) => { releaseSecondProbe = resolve; });
        }
        return { supported: true };
      });
      state = "unconfigured";
      decodeQueueSize = 0;
      chunks: FakeChunk[] = [];
      configure() { this.state = "configured"; }
      decode(chunk: FakeChunk) { this.chunks.push(chunk); }
      close() { this.state = "closed"; }
      constructor() { decoders.push(this); }
    }
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;

    let streamController!: ReadableStreamDefaultController<Uint8Array>;
    const body = new ReadableStream<Uint8Array>({
      start(c) { streamController = c; },
    });
    globalThis.fetch = vi.fn(async () => new Response(body, { status: 200 })) as typeof fetch;

    const client = createDeviceStreamClient(
      { platform: "ios", deviceId: "closed-race", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false }, videoOnly: true },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );
    try {
      client.start();
      streamController.enqueue(packAvcc([
        { type: 1, payload: new Uint8Array([1, 100, 0, 51]) },
        { type: 2, payload: new Uint8Array([0x10]) },
        { type: 3, payload: new Uint8Array([0x11]) },
      ]));
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(1);
      expect(decoders[0]!.chunks).toHaveLength(2);

      // Hardware reclaims decoder silently (state === "closed"), then a delta arrives -> triggers async replay
      decoders[0]!.state = "closed";
      streamController.enqueue(packAvcc([{ type: 3, payload: new Uint8Array([0x12]) }]));
      await vi.advanceTimersByTimeAsync(5);
      expect(releaseSecondProbe).not.toBeNull();

      // Before replay configure resolves, a fresh keyframe (0x20) + delta (0x21) arrive!
      streamController.enqueue(packAvcc([
        { type: 2, payload: new Uint8Array([0x20]) },
        { type: 3, payload: new Uint8Array([0x21]) },
      ]));
      await vi.advanceTimersByTimeAsync(5);
      releaseSecondProbe!();
      await vi.advanceTimersByTimeAsync(10);

      expect(decoders).toHaveLength(2);
      // Should decode ONLY the fresh keyframe + delta, skipping stale 0x10/0x11/0x12
      expect(decoders[1]!.chunks.map((c) => [c.init.type, c.init.data[0]])).toEqual([
        ["key", 0x20],
        ["delta", 0x21],
      ]);
    } finally {
      client.stop();
    }
  });

  it("ignores stale replay continuation when a new description clears and starts a newer replay", async () => {
    vi.useFakeTimers();
    const decoders: FakeDecoder[] = [];
    const deferredProbes: Array<() => void> = [];
    let probeCall = 0;

    class FakeChunk {
      constructor(public readonly init: { type: string; timestamp: number; data: Uint8Array }) {}
    }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => {
        probeCall++;
        if (probeCall === 2 || probeCall === 4) {
          await new Promise<void>((resolve) => { deferredProbes.push(resolve); });
        }
        return { supported: true };
      });
      state = "unconfigured";
      decodeQueueSize = 0;
      chunks: FakeChunk[] = [];
      readonly errorCb: (err: DOMException) => void;
      constructor(init: { error: (err: DOMException) => void }) {
        this.errorCb = init.error;
        decoders.push(this);
      }
      configure() { this.state = "configured"; }
      decode(chunk: FakeChunk) { this.chunks.push(chunk); }
      close() { this.state = "closed"; }
    }
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;

    let streamController!: ReadableStreamDefaultController<Uint8Array>;
    const body = new ReadableStream<Uint8Array>({ start(c) { streamController = c; } });
    const fetchMock = vi.fn(async () => new Response(body, { status: 200 }));
    globalThis.fetch = fetchMock as typeof fetch;

    const client = createDeviceStreamClient(
      { platform: "ios", deviceId: "stale-replay-token", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false }, videoOnly: true },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );
    try {
      client.start();
      // Feed 1: description + keyframe (probe #1 resolves immediately)
      streamController.enqueue(packAvcc([
        { type: 1, payload: new Uint8Array([1, 100, 0, 51]) },
        { type: 2, payload: new Uint8Array([0x01]) },
      ]));
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(1);

      // Trigger Replay #1 (probe #2 deferred!)
      decoders[0]!.errorCb(new DOMException("reclaimed", "QuotaExceededError"));
      await vi.advanceTimersByTimeAsync(5);
      expect(deferredProbes).toHaveLength(1);

      // New description arrives (probe #3 resolves immediately) + new keyframe (0x09)
      streamController.enqueue(packAvcc([
        { type: 1, payload: new Uint8Array([1, 100, 0, 52]) },
        { type: 2, payload: new Uint8Array([0x09]) },
      ]));
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(2);

      // Trigger Replay #2 (probe #4 deferred!) while Replay #1 is STILL pending
      decoders[1]!.errorCb(new DOMException("reclaimed", "QuotaExceededError"));
      await vi.advanceTimersByTimeAsync(5);
      expect(deferredProbes).toHaveLength(2);

      // Resolve stale Replay #1 first: MUST NOT call recoverDecoder or disrupt Replay #2
      deferredProbes[0]!();
      await vi.advanceTimersByTimeAsync(10);
      expect(fetchMock).toHaveBeenCalledTimes(1);

      // Resolve Replay #2: completes cleanly with keyframe 0x09
      deferredProbes[1]!();
      await vi.advanceTimersByTimeAsync(10);
      expect(fetchMock).toHaveBeenCalledTimes(1);
      expect(decoders).toHaveLength(3);
      expect(decoders[2]!.chunks.map((c) => [c.init.type, c.init.data[0]])).toEqual([["key", 0x09]]);
    } finally {
      client.stop();
    }
  });

  it("pauses iOS AVCC read watchdog while hidden and rearms bounded reconnect on visibility resume", async () => {
    vi.useFakeTimers();
    let hidden = false;
    const listeners = new Set<() => void>();
    vi.stubGlobal("document", {
      get hidden() { return hidden; },
      addEventListener: (_n: string, cb: () => void) => listeners.add(cb),
      removeEventListener: (_n: string, cb: () => void) => listeners.delete(cb),
    });
    class FakeChunk { constructor(public init: unknown) {} }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured"; decodeQueueSize = 0;
      private readonly output: (frame: { displayWidth: number; displayHeight: number; close: () => void }) => void;
      constructor(init: { output: (frame: { displayWidth: number; displayHeight: number; close: () => void }) => void }) {
        this.output = init.output;
      }
      configure() { this.state = "configured"; }
      decode() { this.output({ displayWidth: 390, displayHeight: 844, close: () => {} }); }
      close() { this.state = "closed"; }
    }
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
    const fetchMock = vi.fn(async () => avccStreamResponse([packAvcc([
      { type: 1, payload: new Uint8Array([1, 100, 0, 51]) },
      { type: 2, payload: new Uint8Array([1]) },
    ])]));
    globalThis.fetch = fetchMock as typeof fetch;

    const client = createDeviceStreamClient(
      { platform: "ios", deviceId: "hidden-quiet", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false }, videoOnly: true },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );
    try {
      // Establish streaming (firstFrame = true)
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(fetchMock).toHaveBeenCalledTimes(1);

      // Hide past FIRST_FRAME_TIMEOUT_MS (15s) with no further bytes — must NOT abort/refetch
      hidden = true;
      listeners.forEach((cb) => cb());
      await vi.advanceTimersByTimeAsync(20_000);
      expect(fetchMock).toHaveBeenCalledTimes(1);

      // Resume visible while helper stays silent — watchdog rearms and triggers bounded reconnect
      hidden = false;
      listeners.forEach((cb) => cb());
      await vi.advanceTimersByTimeAsync(16_500);
      expect(fetchMock).toHaveBeenCalledTimes(2);
    } finally {
      client.stop();
      vi.unstubAllGlobals();
    }
  });

  it("does not let a delayed old AVCC reader finally clear a replacement feed read watchdog", async () => {
    vi.useFakeTimers();
    class FakeChunk { constructor(public init: unknown) {} }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured"; decodeQueueSize = 0;
      private readonly output: (frame: { displayWidth: number; displayHeight: number; close: () => void }) => void;
      constructor(init: { output: (frame: { displayWidth: number; displayHeight: number; close: () => void }) => void }) {
        this.output = init.output;
      }
      configure() { this.state = "configured"; }
      decode() { this.output({ displayWidth: 390, displayHeight: 844, close: () => {} }); }
      close() { this.state = "closed"; }
    }
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;

    let releaseOldRead: (() => void) | null = null;
    let callCount = 0;
    const descAndKey = packAvcc([
      { type: 1, payload: new Uint8Array([1, 100, 0, 51]) },
      { type: 2, payload: new Uint8Array([1]) },
    ]);
    const fetchMock = vi.fn(async () => {
      callCount++;
      if (callCount === 1) {
        // First response has a reader whose pending read() settles ONLY when releaseOldRead() is invoked
        let delivered = false;
        const fakeBody = {
          getReader: () => ({
            read: () => {
              if (!delivered) {
                delivered = true;
                return Promise.resolve({ done: false, value: descAndKey });
              }
              return new Promise<{ done: true; value: undefined }>((resolve) => {
                releaseOldRead = () => resolve({ done: true, value: undefined });
              });
            },
            cancel: () => Promise.resolve(),
          }),
          cancel: () => Promise.resolve(),
        };
        return { ok: true, status: 200, body: fakeBody } as unknown as Response;
      }
      return avccStreamResponse([descAndKey]);
    });
    globalThis.fetch = fetchMock as typeof fetch;

    const client = createDeviceStreamClient(
      { platform: "ios", deviceId: "stale-read-finally", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false }, videoOnly: true },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );
    try {
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(fetchMock).toHaveBeenCalledTimes(1);
      expect(releaseOldRead).not.toBeNull();

      // Immediately restart so feed #2 arms its own read watchdog BEFORE feed #1's read() settles
      client.stop();
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(fetchMock).toHaveBeenCalledTimes(2);

      // Now settle feed #1's stale read() -> its finally MUST NOT cancel feed #2's watchdog
      releaseOldRead!();
      await vi.advanceTimersByTimeAsync(10);

      // Feed #2 stays silent -> its watchdog MUST still fire and trigger a bounded reconnect (#3)
      await vi.advanceTimersByTimeAsync(16_500);
      expect(fetchMock).toHaveBeenCalledTimes(3);
    } finally {
      client.stop();
    }
  });

  it("replays Android Annex-B GOP on hardware VideoDecoder reclamation", async () => {
    vi.useFakeTimers();
    const origWs = globalThis.WebSocket;
    const decoders: FakeDecoder[] = [];
    const sockets: FakeWs[] = [];

    class FakeChunk {
      constructor(public readonly init: { type: string; timestamp: number; data: Uint8Array }) {}
    }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      decodeQueueSize = 0;
      chunks: FakeChunk[] = [];
      readonly errorCb: (err: DOMException) => void;
      constructor(init: { error: (err: DOMException) => void }) {
        this.errorCb = init.error;
        decoders.push(this);
      }
      configure() { this.state = "configured"; }
      decode(chunk: FakeChunk) { this.chunks.push(chunk); }
      close() { this.state = "closed"; }
    }
    class FakeWs {
      static OPEN = 1;
      readyState = 1;
      binaryType = "arraybuffer";
      onopen: (() => void) | null = null;
      onmessage: ((event: { data: unknown }) => void) | null = null;
      onclose: ((event: { code: number; reason: string }) => void) | null = null;
      onerror: (() => void) | null = null;
      sent: unknown[] = [];
      constructor() { sockets.push(this); }
      send(data: unknown) { this.sent.push(data); }
      close() { this.readyState = 3; }
    }

    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
    globalThis.WebSocket = FakeWs as unknown as typeof WebSocket;
    // Probe returns non-WebRTC so Android uses SEMU WebCodecs path
    globalThis.fetch = vi.fn(async () => new Response(JSON.stringify({ stream: { transport: "ws" } }), { status: 200 })) as typeof fetch;

    const client = createDeviceStreamClient(
      { platform: "android", deviceId: "EMU-1", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false } },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );
    try {
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(sockets).toHaveLength(1);
      const ws = sockets[0]!;
      ws.onopen?.();

      // Annex-B SPS (NAL type 7) + IDR (NAL type 5)
      const spsIdr = new Uint8Array([0, 0, 0, 1, 0x67, 0x64, 0x00, 0x33, 0, 0, 0, 1, 0x65, 0xaa]);
      ws.onmessage?.({ data: spsIdr.buffer });
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(1);

      // Deliver keyframe + delta once configured (initial spsIdr was also decoded immediately on configure)
      const key = new Uint8Array([0, 0, 0, 1, 0x65, 0xbb]);
      const delta = new Uint8Array([0, 0, 0, 1, 0x41, 0xcc]);
      ws.onmessage?.({ data: key.buffer });
      ws.onmessage?.({ data: delta.buffer });
      expect(decoders[0]!.chunks).toHaveLength(3);

      // Reclaim hardware decoder
      decoders[0]!.errorCb(new DOMException("reclaimed", "QuotaExceededError"));
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(2);
      expect(decoders[1]!.chunks.map((c) => [c.init.type, c.init.data[5]])).toEqual([
        ["key", 0xbb],
        ["delta", 0xcc],
      ]);
    } finally {
      client.stop();
      globalThis.WebSocket = origWs;
    }
  });

  it("aborts in-flight transport probe and clears ICE gathering timer on stop()", async () => {
    vi.useFakeTimers();
    let probeSignal: AbortSignal | undefined;
    globalThis.fetch = vi.fn((_url: string, init?: RequestInit) => {
      probeSignal = init?.signal ?? undefined;
      return new Promise<Response>(() => {});
    }) as typeof fetch;

    const client = createDeviceStreamClient(
      { platform: "android", deviceId: "EMU-PROBE", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false } },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );
    client.start();
    await vi.advanceTimersByTimeAsync(0);
    expect(probeSignal?.aborted).toBe(false);
    client.stop();
    expect(probeSignal?.aborted).toBe(true);
    expect(vi.getTimerCount()).toBe(0);

    // Also verify WebRTC ICE gathering timer + listener cleanup on stop()
    const origRtc = globalThis.RTCPeerConnection;
    const origReceiver = globalThis.RTCRtpReceiver;
    const origDocument = globalThis.document;
    const iceListeners = new Set<EventListener>();
    const fakeVideo = {
      muted: false, playsInline: false, style: { cssText: "" }, srcObject: null,
      setAttribute: vi.fn(), remove: vi.fn(), play: vi.fn(async () => {}),
      requestVideoFrameCallback: vi.fn(() => 1), cancelVideoFrameCallback: vi.fn(),
    };
    vi.stubGlobal("document", {
      hidden: false,
      addEventListener: vi.fn(), removeEventListener: vi.fn(),
      createElement: vi.fn(() => fakeVideo),
      body: { append: vi.fn() },
    });
    class FakeRtc {
      iceGatheringState = "gathering";
      localDescription = { sdp: "v=0\r\n" };
      addTransceiver() { return { setCodecPreferences: vi.fn() }; }
      async createOffer() { return { type: "offer", sdp: "v=0\r\n" }; }
      async setLocalDescription() {}
      addEventListener(name: string, fn: EventListener) { if (name === "icegatheringstatechange") iceListeners.add(fn); }
      removeEventListener(name: string, fn: EventListener) { if (name === "icegatheringstatechange") iceListeners.delete(fn); }
      close = vi.fn();
    }
    globalThis.RTCPeerConnection = FakeRtc as unknown as typeof RTCPeerConnection;
    globalThis.RTCRtpReceiver = { getCapabilities: () => ({ codecs: [] }) } as unknown as typeof RTCRtpReceiver;
    globalThis.fetch = vi.fn(async () => new Response(JSON.stringify({ stream: { transport: "webrtc" } }), { status: 200 })) as typeof fetch;

    const rtcClient = createDeviceStreamClient(
      { platform: "android", deviceId: "EMU-RTC", access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false }, videoOnly: true },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );
    try {
      rtcClient.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(iceListeners.size).toBe(1);
      rtcClient.stop();
      expect(iceListeners.size).toBe(0);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      rtcClient.stop();
      globalThis.RTCPeerConnection = origRtc;
      globalThis.RTCRtpReceiver = origReceiver;
      if (origDocument === undefined) vi.unstubAllGlobals();
    }
  });

  it("probes prefer-hardware first, falls back to software, and skips stale pre-keyframe deltas in a burst", async () => {
    const configsProbed: VideoDecoderConfig[] = [];
    const configured: VideoDecoderConfig[] = [];
    const decodedChunks: Array<{ type: string; data: Uint8Array }> = [];

    class FakeEncodedVideoChunk {
      readonly type: string;
      readonly timestamp: number;
      readonly data: Uint8Array;
      constructor(init: { type: string; timestamp: number; data: Uint8Array }) {
        this.type = init.type;
        this.timestamp = init.timestamp;
        this.data = new Uint8Array(init.data);
      }
    }

    class FakeVideoDecoder {
      static isConfigSupported = vi.fn(async (cfg: VideoDecoderConfig) => {
        configsProbed.push(cfg);
        return { supported: cfg.hardwareAcceleration !== "prefer-hardware" };
      });
      state = "unconfigured";
      decodeQueueSize = 0;
      private readonly output: (frame: { displayWidth: number; displayHeight: number; close: () => void }) => void;
      constructor(init: {
        output: (frame: { displayWidth: number; displayHeight: number; close: () => void }) => void;
      }) {
        this.output = init.output;
      }
      configure(cfg: VideoDecoderConfig) {
        configured.push(cfg);
        this.state = "configured";
      }
      decode(chunk: FakeEncodedVideoChunk) {
        decodedChunks.push({ type: chunk.type, data: chunk.data });
        this.output({ displayWidth: 390, displayHeight: 844, close: () => {} });
      }
      close() {
        this.state = "closed";
      }
    }

    globalThis.EncodedVideoChunk = FakeEncodedVideoChunk as unknown as typeof EncodedVideoChunk;
    globalThis.VideoDecoder = FakeVideoDecoder as unknown as typeof VideoDecoder;

    const avccBurst = packAvcc([
      { type: 1, payload: new Uint8Array([0x01, 0x64, 0x00, 0x33]) },
      { type: 2, payload: new Uint8Array([0xaa]) },
      { type: 3, payload: new Uint8Array([0xbb]) },
      { type: 2, payload: new Uint8Array([0xcc]) },
      { type: 3, payload: new Uint8Array([0xdd]) },
    ]);

    globalThis.fetch = vi.fn(async () => avccStreamResponse([avccBurst])) as typeof fetch;

    const presented: Array<{ width: number; height: number }> = [];
    const client = createDeviceStreamClient(
      {
        platform: "ios",
        deviceId: "SIM-1",
        access: { httpBase: "http://127.0.0.1:49201/api/device-hub", wsBase: "ws://127.0.0.1:49201/api/device-hub", query: {}, credentials: false },
        videoOnly: true,
      },
      {
        present(_source, width, height) {
          presented.push({ width, height });
          return true;
        },
      },
      {
        onStatus: () => {},
        onScreen: () => {},
        onUnauthorized: () => {},
        onMjpegFallback: () => {},
        onInputConnected: () => {},
      },
    );

    client.start();
    await vi.waitFor(() => {
      expect(decodedChunks).toHaveLength(2);
    });
    client.stop();

    expect(configsProbed[0]?.hardwareAcceleration).toBe("prefer-hardware");
    expect(configsProbed[0]?.optimizeForLatency).toBe(true);
    expect(configsProbed[1]?.hardwareAcceleration).toBeUndefined();
    expect(configured[0]?.optimizeForLatency).toBe(true);
    // Earlier keyframe (0xaa) and delta (0xbb) were skipped in favor of latest keyframe (0xcc) + delta (0xdd).
    expect(decodedChunks.map((c) => [c.type, c.data[0]])).toEqual([
      ["key", 0xcc],
      ["delta", 0xdd],
    ]);
    expect(presented).toHaveLength(2);
  });

  it("recovers quickly from up to 2 transient iOS VideoDecoder errors before falling back to MJPEG", async () => {
    vi.useFakeTimers();
    const decoders: FakeVideoDecoder[] = [];

    class FakeEncodedVideoChunk {
      constructor(public readonly init: { type: string; timestamp: number; data: Uint8Array }) {}
    }

    class FakeVideoDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      decodeQueueSize = 0;
      readonly errorCb: () => void;
      constructor(init: { error: () => void }) {
        this.errorCb = init.error;
        decoders.push(this);
      }
      configure() {
        this.state = "configured";
      }
      decode() {}
      close() {
        this.state = "closed";
      }
    }

    globalThis.EncodedVideoChunk = FakeEncodedVideoChunk as unknown as typeof EncodedVideoChunk;
    globalThis.VideoDecoder = FakeVideoDecoder as unknown as typeof VideoDecoder;

    const descAndKey = packAvcc([
      { type: 1, payload: new Uint8Array([0x01, 0x64, 0x00, 0x33]) },
      { type: 2, payload: new Uint8Array([0x01]) },
    ]);
    const fetchMock = vi.fn(async () => avccStreamResponse([descAndKey]));
    globalThis.fetch = fetchMock as typeof fetch;

    const onMjpegFallback = vi.fn();
    const client = createDeviceStreamClient(
      {
        platform: "ios",
        deviceId: "SIM-2",
        access: { httpBase: "http://127.0.0.1:49201/api/device-hub", wsBase: "ws://127.0.0.1:49201/api/device-hub", query: {}, credentials: false },
        videoOnly: true,
      },
      { present: () => true },
      {
        onStatus: () => {},
        onScreen: () => {},
        onUnauthorized: () => {},
        onMjpegFallback,
        onInputConnected: () => {},
      },
    );

    client.start();
    await vi.advanceTimersByTimeAsync(10);
    expect(decoders).toHaveLength(1);

    // 1st transient error: fast 100ms recovery, NO MJPEG fallback.
    decoders[0]!.errorCb();
    await vi.advanceTimersByTimeAsync(120);
    expect(onMjpegFallback).not.toHaveBeenCalled();
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(decoders).toHaveLength(2);

    // 2nd transient error: still recovers quickly, NO MJPEG fallback.
    decoders[1]!.errorCb();
    await vi.advanceTimersByTimeAsync(120);
    expect(onMjpegFallback).not.toHaveBeenCalled();
    expect(fetchMock).toHaveBeenCalledTimes(3);
    expect(decoders).toHaveLength(3);

    // 3rd consecutive transient error: falls back to MJPEG.
    decoders[2]!.errorCb();
    expect(onMjpegFallback).toHaveBeenCalledTimes(1);
    client.stop();
  });

  it("uses fast 100ms recovery on iOS decode queue backpressure instead of 1000ms stall", async () => {
    vi.useFakeTimers();
    let triggerBackpressure = true;

    class FakeEncodedVideoChunk {
      constructor(public readonly init: { type: string; timestamp: number; data: Uint8Array }) {}
    }

    class FakeVideoDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      get decodeQueueSize() {
        return triggerBackpressure ? 9 : 0;
      }
      configure() {
        this.state = "configured";
      }
      decode() {}
      close() {
        this.state = "closed";
      }
    }

    globalThis.EncodedVideoChunk = FakeEncodedVideoChunk as unknown as typeof EncodedVideoChunk;
    globalThis.VideoDecoder = FakeVideoDecoder as unknown as typeof VideoDecoder;

    const descAndKey = packAvcc([
      { type: 1, payload: new Uint8Array([0x01, 0x64, 0x00, 0x33]) },
      { type: 2, payload: new Uint8Array([0x01]) },
    ]);
    const fetchMock = vi.fn(async () => avccStreamResponse([descAndKey]));
    globalThis.fetch = fetchMock as typeof fetch;

    const onMjpegFallback = vi.fn();
    const client = createDeviceStreamClient(
      {
        platform: "ios",
        deviceId: "SIM-3",
        access: { httpBase: "http://127.0.0.1:49201/api/device-hub", wsBase: "ws://127.0.0.1:49201/api/device-hub", query: {}, credentials: false },
        videoOnly: true,
      },
      { present: () => true },
      {
        onStatus: () => {},
        onScreen: () => {},
        onUnauthorized: () => {},
        onMjpegFallback,
        onInputConnected: () => {},
      },
    );

    client.start();
    await vi.advanceTimersByTimeAsync(10);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    triggerBackpressure = false;
    await vi.advanceTimersByTimeAsync(150);
    // Reconnected within 150ms (well under the old 1000ms RETRY_DELAY_MS).
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(onMjpegFallback).not.toHaveBeenCalled();
    client.stop();
  });

  it("emits onCanvasVideo on WebCodecs iOS start and uses a 1-slot VideoFrame mailbox when rAF is present", async () => {
    const rafQueue: FrameRequestCallback[] = [];
    const origRaf = globalThis.requestAnimationFrame;
    const origCancelRaf = globalThis.cancelAnimationFrame;
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      rafQueue.push(cb);
      return rafQueue.length;
    }) as typeof requestAnimationFrame;
    globalThis.cancelAnimationFrame = vi.fn();

    const closedFrames: number[] = [];
    const paintedFrames: number[] = [];

    class FakeEncodedVideoChunk {
      constructor(public readonly init: { type: string; timestamp: number; data: Uint8Array }) {}
    }

    class FakeVideoDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      decodeQueueSize = 0;
      private readonly output: (frame: { id: number; displayWidth: number; displayHeight: number; close: () => void }) => void;
      private nextId = 1;
      constructor(init: { output: (frame: { id: number; displayWidth: number; displayHeight: number; close: () => void }) => void }) {
        this.output = init.output;
      }
      configure() {
        this.state = "configured";
      }
      decode() {
        const id = this.nextId++;
        this.output({ id, displayWidth: 390, displayHeight: 844, close: () => closedFrames.push(id) });
      }
      close() {
        this.state = "closed";
      }
    }

    globalThis.EncodedVideoChunk = FakeEncodedVideoChunk as unknown as typeof EncodedVideoChunk;
    globalThis.VideoDecoder = FakeVideoDecoder as unknown as typeof VideoDecoder;

    const burst = packAvcc([
      { type: 1, payload: new Uint8Array([0x01, 0x64, 0x00, 0x33]) },
      { type: 2, payload: new Uint8Array([0x01]) },
      { type: 3, payload: new Uint8Array([0x02]) },
      { type: 3, payload: new Uint8Array([0x03]) },
    ]);
    globalThis.fetch = vi.fn(async () => avccStreamResponse([burst])) as typeof fetch;

    const onCanvasVideo = vi.fn();
    const client = createDeviceStreamClient(
      {
        platform: "ios",
        deviceId: "SIM-MAILBOX",
        access: { httpBase: "http://127.0.0.1:49201/api/device-hub", wsBase: "ws://127.0.0.1:49201/api/device-hub", query: {}, credentials: false },
        videoOnly: true,
      },
      {
        present(source) {
          paintedFrames.push((source as unknown as { id: number }).id);
          return true;
        },
      },
      {
        onStatus: () => {},
        onScreen: () => {},
        onUnauthorized: () => {},
        onMjpegFallback: () => {},
        onCanvasVideo,
        onInputConnected: () => {},
      },
    );

    try {
      client.start();
      expect(onCanvasVideo).toHaveBeenCalledTimes(1);
      await vi.waitFor(() => {
        expect(rafQueue).toHaveLength(1);
      });
      // Frames 1 and 2 were closed immediately in the mailbox before paint; only frame 3 paints on rAF.
      expect(closedFrames).toEqual([1, 2]);
      rafQueue[0]!(16);
      expect(paintedFrames).toEqual([3]);
      expect(closedFrames).toEqual([1, 2, 3]);
      client.stop();
    } finally {
      globalThis.requestAnimationFrame = origRaf;
      globalThis.cancelAnimationFrame = origCancelRaf;
    }
  });

  it("sends ASCII HID key sequences and non-ASCII clipboard Cmd+V via sendText on iOS (PD-203)", async () => {
    const origWebSocket = globalThis.WebSocket;
    const origNavigator = globalThis.navigator;
    const sentFrames: Array<{ tag: number; body: Record<string, unknown> }> = [];
    const writeText = vi.fn(async (_text: string) => {});
    let inputConnected = false;

    class FakeInputWebSocket {
      static readonly OPEN = 1;
      readyState = 1;
      binaryType = "arraybuffer";
      onopen: (() => void) | null = null;
      onmessage: ((e: MessageEvent) => void) | null = null;
      onclose: ((e: CloseEvent) => void) | null = null;
      onerror: (() => void) | null = null;
      constructor(_url: string) {
        queueMicrotask(() => {
          this.onopen?.();
          this.onmessage?.({ data: Uint8Array.of(0x83).buffer } as MessageEvent);
        });
      }
      send(data: Uint8Array | ArrayBuffer | string) {
        if (data instanceof Uint8Array && data.byteLength > 1) {
          const tag = data[0]!;
          const body = JSON.parse(new TextDecoder().decode(data.subarray(1))) as Record<string, unknown>;
          sentFrames.push({ tag, body });
        }
      }
      close() {}
    }

    globalThis.WebSocket = FakeInputWebSocket as unknown as typeof WebSocket;
    globalThis.fetch = vi.fn(async () => new Response(null, { status: 500 })) as typeof fetch;
    Object.defineProperty(globalThis, "navigator", {
      configurable: true,
      value: { clipboard: { writeText } },
    });

    const client = createDeviceStreamClient(
      {
        platform: "ios",
        deviceId: "SIM-TEXT-IOS",
        access: {
          httpBase: "http://127.0.0.1:49201/api/device-hub",
          wsBase: "ws://127.0.0.1:49201/api/device-hub",
          query: {},
          credentials: false,
        },
      },
      { present: () => true },
      {
        onStatus: () => {},
        onScreen: () => {},
        onUnauthorized: () => {},
        onMjpegFallback: () => {},
        onInputConnected: (connected) => {
          inputConnected = connected;
        },
      },
    );

    try {
      client.start();
      await vi.waitFor(() => {
        expect(inputConnected).toBe(true);
      });

      // ASCII text emits HID key down/up frames (including Shift 0xe1 for uppercase "A").
      client.sendText("Ab");
      expect(sentFrames).toEqual([
        { tag: 0x06, body: { type: "down", usage: 0xe1 } },
        { tag: 0x06, body: { type: "down", usage: 0x04 } },
        { tag: 0x06, body: { type: "up", usage: 0x04 } },
        { tag: 0x06, body: { type: "up", usage: 0xe1 } },
        { tag: 0x06, body: { type: "down", usage: 0x05 } },
        { tag: 0x06, body: { type: "up", usage: 0x05 } },
      ]);

      // Non-ASCII Korean text writes clipboard and sends MetaLeft + KeyV paste shortcut.
      sentFrames.length = 0;
      client.sendText("안녕하세요");
      await vi.waitFor(() => {
        expect(writeText).toHaveBeenCalledWith("안녕하세요");
        expect(sentFrames).toEqual([
          { tag: 0x06, body: { type: "down", usage: 0xe3 } },
          { tag: 0x06, body: { type: "down", usage: 0x19 } },
          { tag: 0x06, body: { type: "up", usage: 0x19 } },
          { tag: 0x06, body: { type: "up", usage: 0xe3 } },
        ]);
      });
    } finally {
      client.stop();
      globalThis.WebSocket = origWebSocket;
      Object.defineProperty(globalThis, "navigator", { configurable: true, value: origNavigator });
    }
  });

  it("Android WebCodecs decodes initial SPS+IDR immediately and clears GOP buffer on backpressure without reset-video spam", async () => {
    const origFetch = globalThis.fetch;
    const origWebSocket = globalThis.WebSocket;
    const origVideoDecoder = globalThis.VideoDecoder;
    const origEncodedVideoChunk = globalThis.EncodedVideoChunk;

    const sentMessages: string[] = [];
    let activeWs: { onopen: (() => void) | null; onmessage: ((e: { data: unknown }) => void) | null } | null = null;
    const decoders: Array<{
      state: string;
      decodeQueueSize: number;
      configure: ReturnType<typeof vi.fn>;
      decode: ReturnType<typeof vi.fn>;
      close: ReturnType<typeof vi.fn>;
    }> = [];

    class FakeWs {
      static OPEN = 1;
      readyState = 1;
      binaryType = "";
      onopen: (() => void) | null = null;
      onmessage: ((e: { data: unknown }) => void) | null = null;
      onclose: (() => void) | null = null;
      onerror: (() => void) | null = null;
      send = vi.fn((payload: string) => {
        sentMessages.push(payload);
      });
      close = vi.fn();
      constructor() {
        activeWs = this;
        queueMicrotask(() => this.onopen?.());
      }
    }

    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      decodeQueueSize = 0;
      configure = vi.fn(() => {
        this.state = "configured";
      });
      decode = vi.fn();
      close = vi.fn(() => {
        this.state = "closed";
      });
      constructor() {
        decoders.push(this);
      }
    }

    class FakeChunk {
      constructor(public init: EncodedVideoChunkInit) {}
    }

    globalThis.fetch = vi.fn(async () => new Response(JSON.stringify({}), { status: 200 })) as unknown as typeof fetch;
    globalThis.WebSocket = FakeWs as unknown as typeof WebSocket;
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;

    const client = createDeviceStreamClient(
      {
        platform: "android",
        deviceId: "emu-5554",
        access: {
          httpBase: "http://127.0.0.1:49201/api/device-hub",
          wsBase: "ws://127.0.0.1:49201/api/device-hub",
          query: {},
          credentials: false,
        },
      },
      { present: () => true },
      {
        onStatus: () => {},
        onScreen: () => {},
        onUnauthorized: () => {},
        onMjpegFallback: () => {},
        onInputConnected: () => {},
      },
    );

    const spsIdr = Uint8Array.of(0, 0, 0, 1, 0x67, 0x42, 0xe0, 0x1e, 0, 0, 0, 1, 0x65, 0x88, 0x84).buffer;
    const deltaBuf = Uint8Array.of(0, 0, 0, 1, 0x41, 0x9a, 0x01).buffer;

    try {
      client.start();
      await vi.waitFor(() => expect(activeWs).not.toBeNull());
      // Send initial SPS+IDR -> must configure and immediately decode without requesting another keyframe!
      activeWs!.onmessage?.({ data: spsIdr });
      await vi.waitFor(() => expect(decoders.length).toBe(1));
      await vi.waitFor(() => expect(decoders[0]!.decode).toHaveBeenCalledTimes(1));
      expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(0);

      // Push 5 deltas, then simulate decodeQueueSize congestion (> 8) and 3 more deltas.
      for (let i = 0; i < 5; i++) activeWs!.onmessage?.({ data: deltaBuf });
      decoders[0]!.decodeQueueSize = 9;
      activeWs!.onmessage?.({ data: deltaBuf });
      activeWs!.onmessage?.({ data: deltaBuf });
      activeWs!.onmessage?.({ data: deltaBuf });
      await vi.waitFor(() => expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(1));
      await Promise.resolve();

      // Backpressure must NOT spam reset-video per delta and must NOT replay stale GOP deltas into a new decoder!
      expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(1);
      expect(decoders.length).toBe(1);

      // P2: WS close/reopen resets androidKeyframeRequested so a delta on the new socket requests a keyframe.
      (activeWs as unknown as { onopen: (() => void) | null }).onopen?.();
      activeWs!.onmessage?.({ data: deltaBuf });
      expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(2);
    } finally {
      client.stop();
      globalThis.fetch = origFetch;
      globalThis.WebSocket = origWebSocket;
      globalThis.VideoDecoder = origVideoDecoder;
      globalThis.EncodedVideoChunk = origEncodedVideoChunk;
    }
  });

  it("seeds iOS screen size before 0x82 arrives and syncs portrait/landscape frame aspect flips without clobbering portrait-native rotated screens", async () => {
    const origFetch = globalThis.fetch;
    const origWebSocket = globalThis.WebSocket;
    const origVideoDecoder = globalThis.VideoDecoder;
    const origEncodedVideoChunk = globalThis.EncodedVideoChunk;
    const origRaf = globalThis.requestAnimationFrame;

    const screens: Array<{ width: number; height: number; orientation: string }> = [];
    let emitFrame: ((w: number, h: number) => void) | null = null;
    let activeWs: { onmessage: ((e: { data: unknown }) => void) | null; close: () => void } | null = null;
    let pushChunk: ((bytes: Uint8Array) => void) | null = null;

    class FakeWs {
      static OPEN = 1;
      readyState = 1;
      binaryType = "arraybuffer";
      onmessage: ((e: { data: unknown }) => void) | null = null;
      onclose: ((e: { code: number; reason: string }) => void) | null = null;
      onerror: (() => void) | null = null;
      constructor() {
        activeWs = this;
      }
      send() {}
      close() {
        this.readyState = 3;
      }
    }

    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state: "unconfigured" | "configured" | "closed" = "unconfigured";
      decodeQueueSize = 0;
      constructor(private init: { output: (frame: { displayWidth: number; displayHeight: number; close: () => void }) => void }) {
        emitFrame = (w: number, h: number) => {
          this.init.output({ displayWidth: w, displayHeight: h, close: () => {} });
        };
      }
      configure() {
        this.state = "configured";
      }
      decode() {}
      close() {
        this.state = "closed";
      }
    }

    class FakeChunk {
      constructor(public init: EncodedVideoChunkInit) {}
    }

    const avccStream = new ReadableStream<Uint8Array>({
      start(controller) {
        pushChunk = (bytes) => controller.enqueue(bytes);
      },
    });
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes("/stream.avcc")) return new Response(avccStream, { status: 200 });
      return new Response(new Uint8Array(), { status: 200 });
    }) as unknown as typeof fetch;
    globalThis.WebSocket = FakeWs as unknown as typeof WebSocket;
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
    // Run paint synchronously inside decoder output in this unit test.
    (globalThis as { requestAnimationFrame?: typeof requestAnimationFrame }).requestAnimationFrame = undefined as unknown as typeof requestAnimationFrame;

    const client = createDeviceStreamClient(
      {
        platform: "ios",
        deviceId: "sim-17e",
        access: {
          httpBase: "http://127.0.0.1:49201/api/device-hub",
          wsBase: "ws://127.0.0.1:49201/api/device-hub",
          query: {},
          credentials: false,
        },
      },
      { present: () => true },
      {
        onStatus: () => {},
        onScreen: (s) => screens.push({ width: s.width, height: s.height, orientation: s.orientation }),
        onUnauthorized: () => {},
        onMjpegFallback: () => {},
        onInputConnected: () => {},
      },
    );

    try {
      client.start();
      await vi.waitFor(() => expect(pushChunk).not.toBeNull());
      // Push AVCC description (type 1) so FakeDecoder is created.
      pushChunk!(packAvcc([{ type: 1, payload: Uint8Array.of(0x01, 0x64, 0x00, 0x28) }]));
      await vi.waitFor(() => expect(emitFrame).not.toBeNull());

      // Frame 1 arrives before any 0x82 config: landscape 2532x1170 seeds landscape screen.
      emitFrame!(2532, 1170);
      expect(screens.at(-1)).toEqual({ width: 2532, height: 1170, orientation: "landscape_left" });

      // Simulator switches back to portrait 1170x2532: orientation flips back to portrait.
      emitFrame!(1170, 2532);
      expect(screens.at(-1)).toEqual({ width: 1170, height: 2532, orientation: "portrait" });

      // 0x82 sets portrait-native framebuffer with HID rotation landscape_left.
      await vi.waitFor(() => expect(activeWs).not.toBeNull());
      const cfg = new TextEncoder().encode(
        JSON.stringify({ width: 1170, height: 2532, orientation: "landscape_left" }),
      );
      const tagged = new Uint8Array(1 + cfg.length);
      tagged[0] = 0x82;
      tagged.set(cfg, 1);
      activeWs!.onmessage?.({ data: tagged.buffer });
      expect(screens.at(-1)).toEqual({ width: 1170, height: 2532, orientation: "landscape_left" });

      // Subsequent portrait-native scaled frame (585x1266) must NOT clobber 0x82's landscape_left or native size.
      const countBefore = screens.length;
      emitFrame!(585, 1266);
      expect(screens.length).toBe(countBefore);

      // Trailing portrait frame draining after 0x82 sets landscape_right (2532x1170) must NOT clobber landscape_right.
      const lrCfg = new TextEncoder().encode(
        JSON.stringify({ width: 2532, height: 1170, orientation: "landscape_right" }),
      );
      const lrTagged = new Uint8Array(1 + lrCfg.length);
      lrTagged[0] = 0x82;
      lrTagged.set(lrCfg, 1);
      activeWs!.onmessage?.({ data: lrTagged.buffer });
      expect(screens.at(-1)).toEqual({ width: 2532, height: 1170, orientation: "landscape_right" });

      const countAfterLr = screens.length;
      emitFrame!(1170, 2532); // trailing portrait frame (same aspect as previous frame)
      emitFrame!(2532, 1170); // new landscape frame matches 0x82 aspect
      expect(screens.length).toBe(countAfterLr);
      expect(screens.at(-1)).toEqual({ width: 2532, height: 1170, orientation: "landscape_right" });
    } finally {
      client.stop();
      globalThis.fetch = origFetch;
      globalThis.WebSocket = origWebSocket;
      globalThis.VideoDecoder = origVideoDecoder;
      globalThis.EncodedVideoChunk = origEncodedVideoChunk;
      globalThis.requestAnimationFrame = origRaf;
    }
  });

  it("aborts and resubscribes iOS AVCC when awaitingKeyframe delta-only chunks or decoder stalls keep resetting read timer (SIM-12)", async () => {
    vi.useFakeTimers();
    const origFetch = globalThis.fetch;
    const origWebSocket = globalThis.WebSocket;
    const origVideoDecoder = globalThis.VideoDecoder;
    const origEncodedVideoChunk = globalThis.EncodedVideoChunk;
    const origRaf = globalThis.requestAnimationFrame;

    const controllers: ReadableStreamDefaultController<Uint8Array>[] = [];
    const aborts: boolean[] = [];
    let decodedKeys = 0;
    let emitOutput = false;
    const statuses: string[] = [];

    class FakeWs {
      static readonly OPEN = 1;
      readyState = 1;
      binaryType = "arraybuffer";
      onopen: (() => void) | null = null;
      onmessage: ((e: { data: unknown }) => void) | null = null;
      onclose: (() => void) | null = null;
      onerror: (() => void) | null = null;
      constructor() {
        queueMicrotask(() => this.onopen?.());
      }
      send() {}
      close() {
        this.readyState = 3;
      }
    }

    class FakeChunk {
      readonly type: string;
      readonly timestamp: number;
      readonly data: Uint8Array;
      constructor(init: { type: string; timestamp: number; data: Uint8Array }) {
        this.type = init.type;
        this.timestamp = init.timestamp;
        this.data = init.data;
      }
    }

    class FakeDecoder {
      state = "unconfigured";
      decodeQueueSize = 0;
      private readonly outputCb: (frame: VideoFrame) => void;
      static async isConfigSupported() {
        return { supported: true };
      }
      constructor(init: { output: (frame: VideoFrame) => void }) {
        this.outputCb = init.output;
      }
      configure() {
        this.state = "configured";
      }
      decode(chunk: FakeChunk) {
        if (chunk.type === "key") decodedKeys += 1;
        if (emitOutput) {
          this.outputCb({
            displayWidth: 390,
            displayHeight: 844,
            close: () => {},
          } as unknown as VideoFrame);
        }
      }
      close() {
        this.state = "closed";
      }
    }

    let avccFetches = 0;
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.includes("/stream.avcc")) {
        const idx = avccFetches++;
        aborts[idx] = false;
        init?.signal?.addEventListener("abort", () => {
          aborts[idx] = true;
        });
        const stream = new ReadableStream<Uint8Array>({
          start(ctrl) {
            controllers[idx] = ctrl;
          },
        });
        return new Response(stream, { status: 200 });
      }
      return new Response(new Uint8Array(), { status: 200 });
    }) as unknown as typeof fetch;
    globalThis.WebSocket = FakeWs as unknown as typeof WebSocket;
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
    (globalThis as { requestAnimationFrame?: typeof requestAnimationFrame }).requestAnimationFrame =
      undefined as unknown as typeof requestAnimationFrame;

    const flushMicrotasks = async () => {
      for (let i = 0; i < 6; i++) await Promise.resolve();
    };

    const client = createDeviceStreamClient(
      {
        platform: "ios",
        deviceId: "sim-freeze",
        access: {
          httpBase: "http://127.0.0.1:49201/api/device-hub",
          wsBase: "ws://127.0.0.1:49201/api/device-hub",
          query: {},
          credentials: false,
        },
      },
      { present: () => true },
      {
        onStatus: (status) => statuses.push(status),
        onScreen: () => {},
        onUnauthorized: () => {},
        onMjpegFallback: () => {},
        onInputConnected: () => {},
      },
    );

    try {
      client.start();
      await flushMicrotasks();
      expect(avccFetches).toBe(1);

      // 1) Feed description + continuous delta-only chunks every 1s (would reset 15s read timer forever).
      controllers[0]?.enqueue(packAvcc([{ type: 1, payload: Uint8Array.of(0x01, 0x64, 0x00, 0x28) }]));
      await flushMicrotasks();
      for (let sec = 0; sec < 5; sec++) {
        if (!aborts[0]) {
          controllers[0]?.enqueue(packAvcc([{ type: 3, payload: Uint8Array.of(0x00, 0x00, 0x00, 0x01, 0x41) }]));
        }
        await vi.advanceTimersByTimeAsync(1_000);
      }

      // Keyframe wait watchdog (4s) must abort stream 0 and resubscribe stream 1.
      expect(aborts[0]).toBe(true);
      expect(avccFetches).toBe(2);
      expect(decodedKeys).toBe(0);

      // 2) On stream 1, send description + keyframe, but simulate a silently stalled decoder (no output).
      controllers[1]?.enqueue(
        packAvcc([
          { type: 1, payload: Uint8Array.of(0x01, 0x64, 0x00, 0x28) },
          { type: 2, payload: Uint8Array.of(0x00, 0x00, 0x00, 0x01, 0x65) },
        ]),
      );
      await flushMicrotasks();
      expect(decodedKeys).toBe(1);
      for (let sec = 0; sec < 9; sec++) {
        if (!aborts[1]) {
          controllers[1]?.enqueue(packAvcc([{ type: 3, payload: Uint8Array.of(0x00, 0x00, 0x00, 0x01, 0x41) }]));
        }
        await vi.advanceTimersByTimeAsync(1_000);
      }

      // Decoder stall watchdog (8s) must abort stream 1 and resubscribe stream 2.
      expect(aborts[1]).toBe(true);
      expect(avccFetches).toBe(3);

      // 3) On stream 2, decoder outputs normally -> enters streaming and stays healthy.
      emitOutput = true;
      controllers[2]?.enqueue(
        packAvcc([
          { type: 1, payload: Uint8Array.of(0x01, 0x64, 0x00, 0x28) },
          { type: 2, payload: Uint8Array.of(0x00, 0x00, 0x00, 0x01, 0x65) },
        ]),
      );
      await flushMicrotasks();
      expect(statuses.at(-1)).toBe("streaming");
      expect(aborts[2]).toBe(false);
    } finally {
      client.stop();
      globalThis.fetch = origFetch;
      globalThis.WebSocket = origWebSocket;
      globalThis.VideoDecoder = origVideoDecoder;
      globalThis.EncodedVideoChunk = origEncodedVideoChunk;
      globalThis.requestAnimationFrame = origRaf;
      vi.useRealTimers();
    }
  });

  it("retries Android reset-video after 5s when androidKeyframeRequested stays stuck without an IDR", async () => {
    vi.useFakeTimers();
    const origFetch = globalThis.fetch;
    const origWebSocket = globalThis.WebSocket;
    const origVideoDecoder = globalThis.VideoDecoder;
    const origEncodedVideoChunk = globalThis.EncodedVideoChunk;

    const sentMessages: string[] = [];
    let activeWs: { onopen: (() => void) | null; onmessage: ((e: { data: unknown }) => void) | null } | null = null;
    class FakeWs {
      static readonly OPEN = 1;
      readyState = 1;
      binaryType = "";
      onopen: (() => void) | null = null;
      onmessage: ((e: { data: unknown }) => void) | null = null;
      onclose: (() => void) | null = null;
      onerror: (() => void) | null = null;
      send = vi.fn((payload: string) => {
        sentMessages.push(payload);
      });
      close = vi.fn();
      constructor() {
        activeWs = this;
        queueMicrotask(() => this.onopen?.());
      }
    }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      decodeQueueSize = 0;
      configure = vi.fn(() => {
        this.state = "configured";
      });
      decode = vi.fn();
      close = vi.fn(() => {
        this.state = "closed";
      });
    }
    class FakeChunk {
      constructor(public init: EncodedVideoChunkInit) {}
    }

    globalThis.fetch = vi.fn(async () => new Response(JSON.stringify({}), { status: 200 })) as unknown as typeof fetch;
    globalThis.WebSocket = FakeWs as unknown as typeof WebSocket;
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;

    const client = createDeviceStreamClient(
      {
        platform: "android",
        deviceId: "emulator-5554",
        access: { httpBase: "http://127.0.0.1:49201", wsBase: "ws://127.0.0.1:49201", query: {}, credentials: false },
      },
      { present: () => true },
      {
        onStatus: () => {},
        onScreen: () => {},
        onUnauthorized: () => {},
        onMjpegFallback: () => {},
        onInputConnected: () => {},
      },
    );

    const deltaBuf = Uint8Array.of(0, 0, 0, 1, 0x41, 0x9a, 0x01).buffer;
    const spsIdr = Uint8Array.of(0, 0, 0, 1, 0x67, 0x42, 0xe0, 0x1e, 0, 0, 0, 1, 0x65, 0x88, 0x84).buffer;

    try {
      client.start();
      for (let i = 0; i < 12; i++) await Promise.resolve();
      expect(activeWs).not.toBeNull();

      // Send delta while unconfigured -> triggers 1 reset-video and arms 5s retry timer.
      activeWs?.onmessage?.({ data: deltaBuf });
      activeWs?.onmessage?.({ data: deltaBuf });
      expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(1);

      // Before 5s elapses, no spam.
      await vi.advanceTimersByTimeAsync(4_000);
      expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(1);

      // After 5s with no IDR, automatically retries reset-video.
      await vi.advanceTimersByTimeAsync(1_100);
      expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(2);

      // Once SPS+IDR arrives, retry timer is cleared and no further reset-video fires.
      activeWs?.onmessage?.({ data: spsIdr });
      for (let i = 0; i < 6; i++) await Promise.resolve();
      await vi.advanceTimersByTimeAsync(10_000);
      expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(2);
    } finally {
      client.stop();
      globalThis.fetch = origFetch;
      globalThis.WebSocket = origWebSocket;
      globalThis.VideoDecoder = origVideoDecoder;
      globalThis.EncodedVideoChunk = origEncodedVideoChunk;
      vi.useRealTimers();
    }
  });

  it("caches lastAndroidCodecConfig so an IDR without inline SPS reconfigures and decodes after clearGopBuffer, and clears on teardown (AND-11a)", async () => {
    vi.useFakeTimers();
    const origFetch = globalThis.fetch;
    const origWebSocket = globalThis.WebSocket;
    const origVideoDecoder = globalThis.VideoDecoder;
    const origEncodedVideoChunk = globalThis.EncodedVideoChunk;

    const sockets: FakeWs[] = [];
    const decoders: FakeDecoder[] = [];

    class FakeWs {
      static readonly OPEN = 1;
      readyState = 1;
      binaryType = "arraybuffer";
      onopen: (() => void) | null = null;
      onmessage: ((e: { data: unknown }) => void) | null = null;
      onclose: ((e: { code: number; reason: string }) => void) | null = null;
      onerror: (() => void) | null = null;
      sent: string[] = [];
      constructor() {
        sockets.push(this);
        queueMicrotask(() => this.onopen?.());
      }
      send(data: string) {
        this.sent.push(data);
      }
      close() {
        this.readyState = 3;
      }
    }

    class FakeChunk {
      constructor(public readonly init: { type: string; timestamp: number; data: Uint8Array }) {}
    }

    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      decodeQueueSize = 0;
      configured: VideoDecoderConfig[] = [];
      chunks: FakeChunk[] = [];
      configure(cfg: VideoDecoderConfig) {
        this.configured.push(cfg);
        this.state = "configured";
      }
      decode(chunk: FakeChunk) {
        this.chunks.push(chunk);
      }
      close() {
        this.state = "closed";
      }
      constructor() {
        decoders.push(this);
      }
    }

    globalThis.fetch = vi.fn(async () => new Response(JSON.stringify({}), { status: 200 })) as typeof fetch;
    globalThis.WebSocket = FakeWs as unknown as typeof WebSocket;
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;

    const client = createDeviceStreamClient(
      {
        platform: "android",
        deviceId: "emu-and11a",
        access: { httpBase: "http://127.0.0.1:49201", wsBase: "ws://127.0.0.1:49201", query: {}, credentials: false },
      },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );

    const spsIdr = Uint8Array.of(0, 0, 0, 1, 0x67, 0x64, 0x00, 0x33, 0, 0, 0, 1, 0x65, 0xaa).buffer;
    const idrOnly = Uint8Array.of(0, 0, 0, 1, 0x65, 0xbb).buffer;
    const deltaBuf = Uint8Array.of(0, 0, 0, 1, 0x41, 0xcc).buffer;

    try {
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(sockets).toHaveLength(1);
      const ws = sockets[0]!;

      // Initial SPS + IDR configures decoder #1 with avc1.640033 and decodes immediately.
      ws.onmessage?.({ data: spsIdr });
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(1);
      expect(decoders[0]!.configured[0]?.codec).toBe("avc1.640033");
      expect(decoders[0]!.chunks).toHaveLength(1);

      // Trigger backpressure (> SOFT_DECODE_QUEUE) which runs clearGopBuffer() + closeDecoder().
      decoders[0]!.decodeQueueSize = 9;
      ws.onmessage?.({ data: deltaBuf });
      expect(decoders[0]!.state).toBe("closed");

      // Next IDR arrives WITHOUT inline SPS: must configure decoder #2 from cached lastAndroidCodecConfig and decode!
      ws.onmessage?.({ data: idrOnly });
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(2);
      expect(decoders[1]!.configured[0]?.codec).toBe("avc1.640033");
      expect(decoders[1]!.chunks.map((c) => [c.init.type, c.init.data[5]])).toEqual([["key", 0xbb]]);

      // Full session teardown (stop -> start) clears lastAndroidCodecConfig so an IDR without SPS does not reuse old config.
      client.stop();
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(sockets).toHaveLength(2);
      sockets[1]!.onmessage?.({ data: idrOnly });
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(2);
    } finally {
      client.stop();
      globalThis.fetch = origFetch;
      globalThis.WebSocket = origWebSocket;
      globalThis.VideoDecoder = origVideoDecoder;
      globalThis.EncodedVideoChunk = origEncodedVideoChunk;
      vi.useRealTimers();
    }
  });

  it("caps GOP replay burst to SOFT_DECODE_QUEUE and arms keyframe wait / requests keyframe instead of flooding WebCodecs (SIM-12a)", async () => {
    vi.useFakeTimers();
    const decoders: FakeDecoder[] = [];

    class FakeChunk {
      constructor(public readonly init: { type: string; timestamp: number; data: Uint8Array }) {}
    }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      decodeQueueSize = 0;
      chunks: FakeChunk[] = [];
      readonly errorCb: (err: DOMException) => void;
      constructor(init: { error: (err: DOMException) => void }) {
        this.errorCb = init.error;
        decoders.push(this);
      }
      configure() {
        this.state = "configured";
      }
      decode(chunk: FakeChunk) {
        this.chunks.push(chunk);
      }
      close() {
        this.state = "closed";
      }
    }

    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;

    // 1 keyframe + 10 deltas = 11 chunks (> SOFT_DECODE_QUEUE = 8, < MAX_GOP_CHUNKS = 120).
    const frames: Array<{ type: 1 | 2 | 3; payload: Uint8Array }> = [
      { type: 1, payload: new Uint8Array([1, 100, 0, 51]) },
      { type: 2, payload: new Uint8Array([0x01]) },
    ];
    for (let i = 0; i < 10; i++) {
      frames.push({ type: 3, payload: new Uint8Array([0x10 + i]) });
    }
    const fetchMock = vi.fn(async () => avccStreamResponse([packAvcc(frames)]));
    globalThis.fetch = fetchMock as typeof fetch;

    const client = createDeviceStreamClient(
      {
        platform: "ios",
        deviceId: "sim-12a-cap",
        access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false },
        videoOnly: true,
      },
      { present: () => true },
      { onStatus: () => {}, onScreen: () => {}, onUnauthorized: () => {}, onMjpegFallback: () => {}, onInputConnected: () => {} },
    );

    try {
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(1);
      expect(decoders[0]!.chunks).toHaveLength(11);

      // Reclaim decoder: GOP has 11 chunks (> SOFT_DECODE_QUEUE = 8), so replay MUST NOT flood decoder #2.
      decoders[0]!.errorCb(new DOMException("reclaimed", "QuotaExceededError"));
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(2);
      expect(decoders[1]!.chunks).toHaveLength(0);
      expect(fetchMock).toHaveBeenCalledTimes(1);

      // Keyframe wait watchdog (4s) fires and resubscribes for a fresh IDR.
      await vi.advanceTimersByTimeAsync(4_200);
      expect(fetchMock).toHaveBeenCalledTimes(2);
    } finally {
      client.stop();
    }
  });

  it("resets frameTimer on fastIosRetry after firstFrame and arms keyframe wait when AVCC chunks arrive without gopConfig (SIM-12b)", async () => {
    vi.useFakeTimers();
    const controllers: ReadableStreamDefaultController<Uint8Array>[] = [];
    const statuses: string[] = [];
    let emitOutput = true;

    class FakeChunk {
      constructor(public readonly init: { type: string; timestamp: number; data: Uint8Array }) {}
    }
    class FakeDecoder {
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state = "unconfigured";
      decodeQueueSize = 0;
      private readonly outputCb: (frame: VideoFrame) => void;
      constructor(init: { output: (frame: VideoFrame) => void }) {
        this.outputCb = init.output;
      }
      configure() {
        this.state = "configured";
      }
      decode() {
        if (emitOutput) {
          this.outputCb({ displayWidth: 390, displayHeight: 844, close: () => {} } as unknown as VideoFrame);
        }
      }
      close() {
        this.state = "closed";
      }
    }

    let fetchCount = 0;
    globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
    globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
    globalThis.fetch = vi.fn(async () => {
      const idx = fetchCount++;
      const stream = new ReadableStream<Uint8Array>({
        start(ctrl) {
          controllers[idx] = ctrl;
        },
      });
      return new Response(stream, { status: 200 });
    }) as typeof fetch;

    const origRaf = globalThis.requestAnimationFrame;
    (globalThis as { requestAnimationFrame?: typeof requestAnimationFrame }).requestAnimationFrame =
      undefined as unknown as typeof requestAnimationFrame;

    const client = createDeviceStreamClient(
      {
        platform: "ios",
        deviceId: "sim-12b",
        access: { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false },
        videoOnly: true,
      },
      { present: () => true },
      {
        onStatus: (status) => statuses.push(status),
        onScreen: () => {},
        onUnauthorized: () => {},
        onMjpegFallback: () => {},
        onInputConnected: () => {},
      },
    );

    try {
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(fetchCount).toBe(1);

      // 1) Initial stream receives chunks WITHOUT description (!gopConfig) -> keyframe wait watchdog (4s) must abort & resubscribe!
      controllers[0]!.enqueue(packAvcc([{ type: 2, payload: new Uint8Array([0x01]) }]));
      await vi.advanceTimersByTimeAsync(4_200);
      expect(fetchCount).toBe(2);

      // 2) Stream 2 delivers a real firstFrame -> enters "streaming".
      controllers[1]!.enqueue(
        packAvcc([
          { type: 1, payload: new Uint8Array([0x01, 0x64, 0x00, 0x33]) },
          { type: 2, payload: new Uint8Array([0x02]) },
        ]),
      );
      await vi.advanceTimersByTimeAsync(10);
      expect(statuses.at(-1)).toBe("streaming");

      // 3) After firstFrame, simulate chained fastIosRetry recoveries spanning > 15s total (FIRST_FRAME_TIMEOUT_MS):
      //    Stream 2 stalls decoder (8s) -> Stream 3 gets chunks without description (4s) -> Stream 4 stalls decoder (8s) -> Stream 5 recovers!
      //    Because frameTimer resets cleanly on fastIosRetry after firstFrame, status must never fail with "error".
      emitOutput = false;
      controllers[1]!.enqueue(packAvcc([{ type: 3, payload: new Uint8Array([0x03]) }]));
      await vi.advanceTimersByTimeAsync(8_200); // decoderStall -> fastIosRetry -> Stream 3
      expect(fetchCount).toBe(3);

      controllers[2]!.enqueue(packAvcc([{ type: 3, payload: new Uint8Array([0x04]) }]));
      await vi.advanceTimersByTimeAsync(4_200); // !gopConfig keyframeWait -> fastIosRetry -> Stream 4
      expect(fetchCount).toBe(4);

      controllers[3]!.enqueue(
        packAvcc([
          { type: 1, payload: new Uint8Array([0x01, 0x64, 0x00, 0x33]) },
          { type: 2, payload: new Uint8Array([0x05]) },
        ]),
      );
      await vi.advanceTimersByTimeAsync(8_200); // decoderStall -> fastIosRetry -> Stream 5 (20.6s after first retry > 15s!)
      expect(fetchCount).toBe(5);
      expect(statuses).not.toContain("error");

      // Stream 5 emits a frame -> back to streaming cleanly.
      emitOutput = true;
      controllers[4]!.enqueue(
        packAvcc([
          { type: 1, payload: new Uint8Array([0x01, 0x64, 0x00, 0x33]) },
          { type: 2, payload: new Uint8Array([0x06]) },
        ]),
      );
      await vi.advanceTimersByTimeAsync(10);
      expect(statuses.at(-1)).toBe("streaming");
      expect(statuses).not.toContain("error");
    } finally {
      client.stop();
      globalThis.requestAnimationFrame = origRaf;
    }
  });
});
