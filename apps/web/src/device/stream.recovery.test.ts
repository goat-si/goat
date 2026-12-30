import { afterEach, describe, expect, it, vi } from "vitest";
import { createDeviceStreamClient } from "./stream.ts";
import { avccStreamResponse, packAvcc } from "./stream.testkit.ts";

const HUB_ACCESS = {
  httpBase: "http://127.0.0.1:49201/api/device-hub",
  wsBase: "ws://127.0.0.1:49201/api/device-hub",
  query: {},
  credentials: false,
};
const AVCC_DESC = packAvcc([{ type: 1, payload: Uint8Array.of(0x01, 0x64, 0x00, 0x28) }]);
const AVCC_DESC_KEY = packAvcc([
  { type: 1, payload: Uint8Array.of(0x01, 0x64, 0x00, 0x33) },
  { type: 2, payload: Uint8Array.of(0x01) },
]);
const SPS_IDR = Uint8Array.of(0, 0, 0, 1, 0x67, 0x42, 0xe0, 0x1e, 0, 0, 0, 1, 0x65, 0x88, 0x84).buffer;
const DELTA_BUF = Uint8Array.of(0, 0, 0, 1, 0x41, 0x9a, 0x01).buffer;

function taggedJson(tag: number, body: Record<string, unknown>): ArrayBuffer {
  const bytes = new TextEncoder().encode(JSON.stringify(body));
  const out = new Uint8Array(1 + bytes.length);
  out[0] = tag;
  out.set(bytes, 1);
  return out.buffer;
}

async function flushMicrotasks(turns = 6): Promise<void> {
  for (let i = 0; i < turns; i++) await Promise.resolve();
}

class FakeChunk {
  readonly init: { type: string; timestamp: number; data: Uint8Array };
  readonly type: string;
  readonly timestamp: number;
  readonly data: Uint8Array;
  constructor(init: { type: string; timestamp: number; data: Uint8Array }) {
    this.init = init;
    this.type = init.type;
    this.timestamp = init.timestamp;
    this.data = init.data;
  }
}

interface FakeDecoderInstance {
  state: string;
  decodeQueueSize: number;
  readonly outputCb?: (frame: VideoFrame) => void;
  readonly errorCb?: () => void;
  configure: ReturnType<typeof vi.fn>;
  decode: ReturnType<typeof vi.fn>;
  close: ReturnType<typeof vi.fn>;
}

function installWebCodecs(
  opts: {
    getQueueSize?: () => number;
    onDecode?: (decoder: FakeDecoderInstance, chunk: FakeChunk) => void;
    onCreate?: (decoder: FakeDecoderInstance) => void;
  } = {},
) {
  const decoders: FakeDecoderInstance[] = [];
  class FakeDecoder implements FakeDecoderInstance {
    static isConfigSupported = vi.fn(async () => ({ supported: true }));
    state = "unconfigured";
    private _queueSize = 0;
    readonly outputCb?: (frame: VideoFrame) => void;
    readonly errorCb?: () => void;
    get decodeQueueSize() {
      return opts.getQueueSize ? opts.getQueueSize() : this._queueSize;
    }
    set decodeQueueSize(v: number) {
      this._queueSize = v;
    }
    configure = vi.fn(() => {
      this.state = "configured";
    });
    decode = vi.fn((chunk: FakeChunk) => {
      opts.onDecode?.(this, chunk);
    });
    close = vi.fn(() => {
      this.state = "closed";
    });
    constructor(init: { output?: (frame: VideoFrame) => void; error?: () => void }) {
      if (init.output) this.outputCb = init.output;
      if (init.error) this.errorCb = init.error;
      decoders.push(this);
      opts.onCreate?.(this);
    }
  }
  globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
  globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
  return { decoders };
}

interface FakeWsInstance {
  readyState: number;
  binaryType: string;
  onopen: (() => void) | null;
  onmessage: ((e: { data: unknown }) => void) | null;
  onclose: ((e: { code: number; reason: string }) => void) | null;
  onerror: (() => void) | null;
  send: ReturnType<typeof vi.fn>;
  close: ReturnType<typeof vi.fn>;
}

function installWs(opts: { autoOpen?: boolean; onOpen?: (ws: FakeWsInstance) => void } = {}) {
  let activeWs: FakeWsInstance | null = null;
  const sentMessages: string[] = [];
  const sentFrames: Array<{ tag: number; body: Record<string, unknown> }> = [];
  class FakeWs implements FakeWsInstance {
    static readonly OPEN = 1;
    readyState = 1;
    binaryType = "arraybuffer";
    onopen: (() => void) | null = null;
    onmessage: ((e: { data: unknown }) => void) | null = null;
    onclose: ((e: { code: number; reason: string }) => void) | null = null;
    onerror: (() => void) | null = null;
    send = vi.fn((data: Uint8Array | ArrayBuffer | string) => {
      if (typeof data === "string") {
        sentMessages.push(data);
      } else if (data instanceof Uint8Array && data.byteLength > 1) {
        sentFrames.push({
          tag: data[0]!,
          body: JSON.parse(new TextDecoder().decode(data.subarray(1))) as Record<string, unknown>,
        });
      }
    });
    close = vi.fn(() => {
      this.readyState = 3;
    });
    constructor() {
      activeWs = this;
      if (opts.autoOpen ?? true) {
        queueMicrotask(() => {
          this.onopen?.();
          opts.onOpen?.(this);
        });
      }
    }
  }
  globalThis.WebSocket = FakeWs as unknown as typeof WebSocket;
  return {
    get activeWs() {
      return activeWs;
    },
    sentMessages,
    sentFrames,
  };
}

function makeClient(
  opts: Partial<Parameters<typeof createDeviceStreamClient>[0]> & { platform: "ios" | "android"; deviceId: string },
  sink: Parameters<typeof createDeviceStreamClient>[1] = { present: () => true },
  callbacks: Partial<Parameters<typeof createDeviceStreamClient>[2]> = {},
) {
  return createDeviceStreamClient(
    { access: HUB_ACCESS, ...opts },
    sink,
    {
      onStatus: () => {},
      onScreen: () => {},
      onUnauthorized: () => {},
      onMjpegFallback: () => {},
      onInputConnected: () => {},
      ...callbacks,
    },
  );
}

describe("iOS WebCodecs latency, transient recovery, and backpressure", () => {
  const originalFetch = globalThis.fetch;
  const originalVideoDecoder = globalThis.VideoDecoder;
  const originalEncodedVideoChunk = globalThis.EncodedVideoChunk;
  const originalWebSocket = globalThis.WebSocket;
  const originalRaf = globalThis.requestAnimationFrame;
  const originalCancelRaf = globalThis.cancelAnimationFrame;
  const originalNavigator = globalThis.navigator;

  afterEach(() => {
    vi.useRealTimers();
    globalThis.fetch = originalFetch;
    globalThis.VideoDecoder = originalVideoDecoder;
    globalThis.EncodedVideoChunk = originalEncodedVideoChunk;
    globalThis.WebSocket = originalWebSocket;
    globalThis.requestAnimationFrame = originalRaf;
    globalThis.cancelAnimationFrame = originalCancelRaf;
    Object.defineProperty(globalThis, "navigator", { configurable: true, value: originalNavigator });
  });

  it("recovers quickly from up to 2 transient iOS VideoDecoder errors before falling back to MJPEG", async () => {
    vi.useFakeTimers();
    const { decoders } = installWebCodecs();
    const fetchMock = vi.fn(async () => avccStreamResponse([AVCC_DESC_KEY]));
    globalThis.fetch = fetchMock as typeof fetch;

    const onMjpegFallback = vi.fn();
    const client = makeClient({ platform: "ios", deviceId: "SIM-2", videoOnly: true }, undefined, { onMjpegFallback });
    client.start();
    await vi.advanceTimersByTimeAsync(10);
    expect(decoders).toHaveLength(1);

    // 1st & 2nd transient errors: fast 100ms recovery without MJPEG fallback.
    decoders[0]!.errorCb!();
    await vi.advanceTimersByTimeAsync(120);
    expect(onMjpegFallback).not.toHaveBeenCalled();
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(decoders).toHaveLength(2);

    decoders[1]!.errorCb!();
    await vi.advanceTimersByTimeAsync(120);
    expect(onMjpegFallback).not.toHaveBeenCalled();
    expect(fetchMock).toHaveBeenCalledTimes(3);
    expect(decoders).toHaveLength(3);

    // 3rd consecutive transient error falls back to MJPEG.
    decoders[2]!.errorCb!();
    expect(onMjpegFallback).toHaveBeenCalledTimes(1);
    client.stop();
  });

  it("uses fast 100ms recovery on iOS decode queue backpressure instead of 1000ms stall", async () => {
    vi.useFakeTimers();
    let triggerBackpressure = true;
    installWebCodecs({ getQueueSize: () => (triggerBackpressure ? 9 : 0) });
    const fetchMock = vi.fn(async () => avccStreamResponse([AVCC_DESC_KEY]));
    globalThis.fetch = fetchMock as typeof fetch;

    const onMjpegFallback = vi.fn();
    const client = makeClient({ platform: "ios", deviceId: "SIM-3", videoOnly: true }, undefined, { onMjpegFallback });
    client.start();
    await vi.advanceTimersByTimeAsync(10);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    triggerBackpressure = false;
    await vi.advanceTimersByTimeAsync(150);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(onMjpegFallback).not.toHaveBeenCalled();
    client.stop();
  });

  it("emits onCanvasVideo on WebCodecs iOS start and uses a 1-slot VideoFrame mailbox when rAF is present", async () => {
    const rafQueue: FrameRequestCallback[] = [];
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => rafQueue.push(cb)) as typeof requestAnimationFrame;
    globalThis.cancelAnimationFrame = vi.fn();

    const closedFrames: number[] = [];
    const paintedFrames: number[] = [];
    let nextId = 1;
    installWebCodecs({
      onDecode: (decoder) => {
        const id = nextId++;
        decoder.outputCb?.({
          id,
          displayWidth: 390,
          displayHeight: 844,
          close: () => closedFrames.push(id),
        } as unknown as VideoFrame);
      },
    });

    const burst = packAvcc([
      { type: 1, payload: Uint8Array.of(0x01, 0x64, 0x00, 0x33) },
      { type: 2, payload: Uint8Array.of(0x01) },
      { type: 3, payload: Uint8Array.of(0x02) },
      { type: 3, payload: Uint8Array.of(0x03) },
    ]);
    globalThis.fetch = vi.fn(async () => avccStreamResponse([burst])) as typeof fetch;

    const onCanvasVideo = vi.fn();
    const client = makeClient(
      { platform: "ios", deviceId: "SIM-MAILBOX", videoOnly: true },
      {
        present(source) {
          paintedFrames.push((source as unknown as { id: number }).id);
          return true;
        },
      },
      { onCanvasVideo },
    );

    client.start();
    expect(onCanvasVideo).toHaveBeenCalledTimes(1);
    await vi.waitFor(() => expect(rafQueue).toHaveLength(1));
    expect(closedFrames).toEqual([1, 2]);
    rafQueue[0]!(16);
    expect(paintedFrames).toEqual([3]);
    expect(closedFrames).toEqual([1, 2, 3]);
    client.stop();
  });

  it("sends ASCII HID key sequences and non-ASCII clipboard Cmd+V via sendText on iOS (PD-203)", async () => {
    const writeText = vi.fn(async (_text: string) => {});
    let inputConnected = false;
    const ws = installWs({
      onOpen: (sock) => sock.onmessage?.({ data: Uint8Array.of(0x83).buffer }),
    });
    globalThis.fetch = vi.fn(async () => new Response(null, { status: 500 })) as typeof fetch;
    Object.defineProperty(globalThis, "navigator", { configurable: true, value: { clipboard: { writeText } } });

    const client = makeClient({ platform: "ios", deviceId: "SIM-TEXT-IOS" }, undefined, {
      onInputConnected: (connected) => {
        inputConnected = connected;
      },
    });
    try {
      client.start();
      await vi.waitFor(() => expect(inputConnected).toBe(true));

      client.sendText("Ab");
      expect(ws.sentFrames).toEqual([
        { tag: 0x06, body: { type: "down", usage: 0xe1 } },
        { tag: 0x06, body: { type: "down", usage: 0x04 } },
        { tag: 0x06, body: { type: "up", usage: 0x04 } },
        { tag: 0x06, body: { type: "up", usage: 0xe1 } },
        { tag: 0x06, body: { type: "down", usage: 0x05 } },
        { tag: 0x06, body: { type: "up", usage: 0x05 } },
      ]);

      ws.sentFrames.length = 0;
      client.sendText("안녕하세요");
      await vi.waitFor(() => {
        expect(writeText).toHaveBeenCalledWith("안녕하세요");
        expect(ws.sentFrames).toEqual([
          { tag: 0x06, body: { type: "down", usage: 0xe3 } },
          { tag: 0x06, body: { type: "down", usage: 0x19 } },
          { tag: 0x06, body: { type: "up", usage: 0x19 } },
          { tag: 0x06, body: { type: "up", usage: 0xe3 } },
        ]);
      });
    } finally {
      client.stop();
    }
  });

  it("Android WebCodecs decodes initial SPS+IDR immediately and clears GOP buffer on backpressure without reset-video spam", async () => {
    const ws = installWs();
    const { decoders } = installWebCodecs();
    globalThis.fetch = vi.fn(async () => new Response(JSON.stringify({}), { status: 200 })) as unknown as typeof fetch;

    const client = makeClient({ platform: "android", deviceId: "emu-5554" });
    const resetCount = () => ws.sentMessages.filter((m) => m.includes("reset-video")).length;
    try {
      client.start();
      await vi.waitFor(() => expect(ws.activeWs).not.toBeNull());
      ws.activeWs!.onmessage?.({ data: SPS_IDR });
      await vi.waitFor(() => expect(decoders).toHaveLength(1));
      await vi.waitFor(() => expect(decoders[0]!.decode).toHaveBeenCalledTimes(1));
      expect(resetCount()).toBe(0);

      for (let i = 0; i < 5; i++) ws.activeWs!.onmessage?.({ data: DELTA_BUF });
      decoders[0]!.decodeQueueSize = 9;
      for (let i = 0; i < 3; i++) ws.activeWs!.onmessage?.({ data: DELTA_BUF });
      await vi.waitFor(() => expect(resetCount()).toBe(1));
      await Promise.resolve();
      expect(resetCount()).toBe(1);
      expect(decoders).toHaveLength(1);

      // Reopen resets androidKeyframeRequested so a delta on the new socket requests a keyframe.
      ws.activeWs!.onopen?.();
      ws.activeWs!.onmessage?.({ data: DELTA_BUF });
      expect(resetCount()).toBe(2);
    } finally {
      client.stop();
    }
  });

  it("seeds iOS screen size before 0x82 arrives and syncs portrait/landscape frame aspect flips without clobbering portrait-native rotated screens", async () => {
    const screens: Array<{ width: number; height: number; orientation: string }> = [];
    let emitFrame: ((w: number, h: number) => void) | null = null;
    let pushChunk: ((bytes: Uint8Array) => void) | null = null;

    const ws = installWs({ autoOpen: false });
    installWebCodecs({
      onCreate: (decoder) => {
        emitFrame = (w, h) =>
          decoder.outputCb?.({ displayWidth: w, displayHeight: h, close: () => {} } as unknown as VideoFrame);
      },
    });
    const avccStream = new ReadableStream<Uint8Array>({
      start(controller) {
        pushChunk = (bytes) => controller.enqueue(bytes);
      },
    });
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) =>
      new Response(String(input).includes("/stream.avcc") ? avccStream : new Uint8Array(), { status: 200 }),
    ) as unknown as typeof fetch;
    (globalThis as { requestAnimationFrame?: typeof requestAnimationFrame }).requestAnimationFrame =
      undefined as unknown as typeof requestAnimationFrame;

    const client = makeClient({ platform: "ios", deviceId: "sim-17e" }, undefined, {
      onScreen: (s) => screens.push({ width: s.width, height: s.height, orientation: s.orientation }),
    });
    try {
      client.start();
      await vi.waitFor(() => expect(pushChunk).not.toBeNull());
      pushChunk!(AVCC_DESC);
      await vi.waitFor(() => expect(emitFrame).not.toBeNull());

      emitFrame!(2532, 1170);
      expect(screens.at(-1)).toEqual({ width: 2532, height: 1170, orientation: "landscape_left" });

      emitFrame!(1170, 2532);
      expect(screens.at(-1)).toEqual({ width: 1170, height: 2532, orientation: "portrait" });

      await vi.waitFor(() => expect(ws.activeWs).not.toBeNull());
      ws.activeWs!.onmessage?.({
        data: taggedJson(0x82, { width: 1170, height: 2532, orientation: "landscape_left" }),
      });
      expect(screens.at(-1)).toEqual({ width: 1170, height: 2532, orientation: "landscape_left" });

      const countBefore = screens.length;
      emitFrame!(585, 1266);
      expect(screens.length).toBe(countBefore);

      ws.activeWs!.onmessage?.({
        data: taggedJson(0x82, { width: 2532, height: 1170, orientation: "landscape_right" }),
      });
      expect(screens.at(-1)).toEqual({ width: 2532, height: 1170, orientation: "landscape_right" });

      const countAfterLr = screens.length;
      emitFrame!(1170, 2532);
      emitFrame!(2532, 1170);
      expect(screens.length).toBe(countAfterLr);
      expect(screens.at(-1)).toEqual({ width: 2532, height: 1170, orientation: "landscape_right" });
    } finally {
      client.stop();
    }
  });

  it("aborts and resubscribes iOS AVCC when awaitingKeyframe delta-only chunks or decoder stalls keep resetting read timer (SIM-12)", async () => {
    vi.useFakeTimers();
    const controllers: ReadableStreamDefaultController<Uint8Array>[] = [];
    const aborts: boolean[] = [];
    const statuses: string[] = [];
    let decodedKeys = 0;
    let emitOutput = false;
    let avccFetches = 0;

    installWs();
    installWebCodecs({
      onDecode: (decoder, chunk) => {
        if (chunk.type === "key") decodedKeys += 1;
        if (emitOutput) {
          decoder.outputCb?.({ displayWidth: 390, displayHeight: 844, close: () => {} } as unknown as VideoFrame);
        }
      },
    });
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input).includes("/stream.avcc")) {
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
    (globalThis as { requestAnimationFrame?: typeof requestAnimationFrame }).requestAnimationFrame =
      undefined as unknown as typeof requestAnimationFrame;

    const deltaChunk = packAvcc([{ type: 3, payload: Uint8Array.of(0x00, 0x00, 0x00, 0x01, 0x41) }]);
    const descAndIdr = packAvcc([
      { type: 1, payload: Uint8Array.of(0x01, 0x64, 0x00, 0x28) },
      { type: 2, payload: Uint8Array.of(0x00, 0x00, 0x00, 0x01, 0x65) },
    ]);

    const client = makeClient({ platform: "ios", deviceId: "sim-freeze" }, undefined, {
      onStatus: (status) => statuses.push(status),
    });
    try {
      client.start();
      await flushMicrotasks();
      expect(avccFetches).toBe(1);

      // 1) Delta-only chunks trigger 4s keyframe wait watchdog and resubscribe.
      controllers[0]?.enqueue(AVCC_DESC);
      await flushMicrotasks();
      for (let sec = 0; sec < 5; sec++) {
        if (!aborts[0]) controllers[0]?.enqueue(deltaChunk);
        await vi.advanceTimersByTimeAsync(1_000);
      }
      expect(aborts[0]).toBe(true);
      expect(avccFetches).toBe(2);
      expect(decodedKeys).toBe(0);

      // 2) Stalled decoder (keyframe decoded, 0 output) triggers 8s stall watchdog and resubscribes.
      controllers[1]?.enqueue(descAndIdr);
      await flushMicrotasks();
      expect(decodedKeys).toBe(1);
      for (let sec = 0; sec < 9; sec++) {
        if (!aborts[1]) controllers[1]?.enqueue(deltaChunk);
        await vi.advanceTimersByTimeAsync(1_000);
      }
      expect(aborts[1]).toBe(true);
      expect(avccFetches).toBe(3);

      // 3) Healthy decoder enters streaming without aborting.
      emitOutput = true;
      controllers[2]?.enqueue(descAndIdr);
      await flushMicrotasks();
      expect(statuses.at(-1)).toBe("streaming");
      expect(aborts[2]).toBe(false);
    } finally {
      client.stop();
    }
  });

  it("retries Android reset-video after 5s when androidKeyframeRequested stays stuck without an IDR", async () => {
    vi.useFakeTimers();
    const ws = installWs();
    installWebCodecs();
    globalThis.fetch = vi.fn(async () => new Response(JSON.stringify({}), { status: 200 })) as unknown as typeof fetch;

    const client = makeClient({
      platform: "android",
      deviceId: "emulator-5554",
      access: { httpBase: "http://127.0.0.1:49201", wsBase: "ws://127.0.0.1:49201", query: {}, credentials: false },
    });
    const resetCount = () => ws.sentMessages.filter((m) => m.includes("reset-video")).length;
    try {
      client.start();
      await flushMicrotasks(12);
      expect(ws.activeWs).not.toBeNull();

      ws.activeWs!.onmessage?.({ data: DELTA_BUF });
      ws.activeWs!.onmessage?.({ data: DELTA_BUF });
      expect(resetCount()).toBe(1);

      await vi.advanceTimersByTimeAsync(4_000);
      expect(resetCount()).toBe(1);

      await vi.advanceTimersByTimeAsync(1_100);
      expect(resetCount()).toBe(2);

      ws.activeWs!.onmessage?.({ data: SPS_IDR });
      await flushMicrotasks();
      await vi.advanceTimersByTimeAsync(10_000);
      expect(resetCount()).toBe(2);
    } finally {
      client.stop();
    }
  });
});
