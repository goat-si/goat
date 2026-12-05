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
});
