import { afterEach, describe, expect, it, vi } from "vitest";
import { createDeviceStreamClient } from "./stream.ts";
import { avccStreamResponse, packAvcc } from "./stream.testkit.ts";

describe("device stream resilience (AND-11a, SIM-12a, SIM-12b)", () => {
  const savedFetch = globalThis.fetch;
  const savedWebSocket = globalThis.WebSocket;
  const savedVideoDecoder = globalThis.VideoDecoder;
  const savedEncodedVideoChunk = globalThis.EncodedVideoChunk;
  const savedRaf = globalThis.requestAnimationFrame;

  afterEach(() => {
    globalThis.fetch = savedFetch;
    globalThis.WebSocket = savedWebSocket;
    globalThis.VideoDecoder = savedVideoDecoder;
    globalThis.EncodedVideoChunk = savedEncodedVideoChunk;
    globalThis.requestAnimationFrame = savedRaf;
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("caches lastAndroidCodecConfig so an IDR without inline SPS reconfigures and decodes after clearGopBuffer, and clears on teardown (AND-11a)", async () => {
    vi.useFakeTimers();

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
      public readonly init: { type: string; timestamp: number; data: Uint8Array };

      constructor(init: { type: string; timestamp: number; data: Uint8Array }) {
        this.init = init;
      }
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
    }
  });

  it("caps GOP replay burst to SOFT_DECODE_QUEUE and arms keyframe wait / requests keyframe instead of flooding WebCodecs (SIM-12a)", async () => {
    vi.useFakeTimers();
    const decoders: FakeDecoder[] = [];

    class FakeChunk {
      public readonly init: { type: string; timestamp: number; data: Uint8Array };

      constructor(init: { type: string; timestamp: number; data: Uint8Array }) {
        this.init = init;
      }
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
      public readonly init: { type: string; timestamp: number; data: Uint8Array };

      constructor(init: { type: string; timestamp: number; data: Uint8Array }) {
        this.init = init;
      }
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
    }
  });
});
