import { afterEach, describe, expect, it, vi } from "vitest";
import { createDeviceStreamClient } from "./stream.ts";
import { avccStreamResponse, packAvcc } from "./stream.testkit.ts";

// Second half of stream.test.ts (split to keep test files under the 1000-line budget): decoder error recovery,
// iOS text input, screen sizing and keyframe watchdogs.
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

  it("recovers quickly from up to 2 transient iOS VideoDecoder errors before falling back to MJPEG", async () => {
    vi.useFakeTimers();
    const decoders: FakeVideoDecoder[] = [];

    class FakeEncodedVideoChunk {
      public readonly init: { type: string; timestamp: number; data: Uint8Array };

      constructor(init: { type: string; timestamp: number; data: Uint8Array }) {
        this.init = init;
      }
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
      public readonly init: { type: string; timestamp: number; data: Uint8Array };

      constructor(init: { type: string; timestamp: number; data: Uint8Array }) {
        this.init = init;
      }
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
      public readonly init: { type: string; timestamp: number; data: Uint8Array };

      constructor(init: { type: string; timestamp: number; data: Uint8Array }) {
        this.init = init;
      }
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
      public init: EncodedVideoChunkInit;

      constructor(init: EncodedVideoChunkInit) {
        this.init = init;
      }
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
      private init: { output: (frame: { displayWidth: number; displayHeight: number; close: () => void }) => void };
      static isConfigSupported = vi.fn(async () => ({ supported: true }));
      state: "unconfigured" | "configured" | "closed" = "unconfigured";
      decodeQueueSize = 0;
      constructor(init: { output: (frame: { displayWidth: number; displayHeight: number; close: () => void }) => void }) {
        this.init = init;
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
      public init: EncodedVideoChunkInit;

      constructor(init: EncodedVideoChunkInit) {
        this.init = init;
      }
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
      public init: EncodedVideoChunkInit;

      constructor(init: EncodedVideoChunkInit) {
        this.init = init;
      }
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
      (activeWs as { onmessage: ((e: { data: unknown }) => void) | null } | null)?.onmessage?.({ data: deltaBuf });
      (activeWs as { onmessage: ((e: { data: unknown }) => void) | null } | null)?.onmessage?.({ data: deltaBuf });
      expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(1);

      // Before 5s elapses, no spam.
      await vi.advanceTimersByTimeAsync(4_000);
      expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(1);

      // After 5s with no IDR, automatically retries reset-video.
      await vi.advanceTimersByTimeAsync(1_100);
      expect(sentMessages.filter((m) => m.includes("reset-video"))).toHaveLength(2);

      // Once SPS+IDR arrives, retry timer is cleared and no further reset-video fires.
      (activeWs as { onmessage: ((e: { data: unknown }) => void) | null } | null)?.onmessage?.({ data: spsIdr });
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
});
