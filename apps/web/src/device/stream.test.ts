import { afterEach, describe, expect, it, vi } from "vitest";
import { createDeviceStreamClient, raiseWebRtcH264OfferLevel, type DeviceStreamTarget } from "./stream.ts";
import { avccStreamResponse, packAvcc } from "./stream.testkit.ts";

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

type FrameOutput = (frame: { displayWidth: number; displayHeight: number; close: () => void }) => void;
type ChunkInit = { type: string; timestamp: number; data: Uint8Array };

function installDecoder(options: {
  probe?: () => Promise<{ supported: boolean }>;
  decode?: (output: FrameOutput, index: number) => void;
} = {}) {
  const decoders: FakeDecoder[] = [];
  class FakeChunk {
    readonly init: ChunkInit;
    constructor(init: ChunkInit) { this.init = init; }
  }
  class FakeDecoder {
    static isConfigSupported = vi.fn(options.probe ?? (async () => ({ supported: true })));
    state = "unconfigured";
    decodeQueueSize = 0;
    chunks: FakeChunk[] = [];
    readonly error: (error: DOMException) => void;
    readonly output: FrameOutput;
    constructor(init: { error: (error: DOMException) => void; output: FrameOutput }) {
      this.error = init.error;
      this.output = init.output;
      decoders.push(this);
    }
    configure() { this.state = "configured"; }
    decode(chunk: FakeChunk) {
      if (options.decode) options.decode(this.output, decoders.indexOf(this));
      else this.chunks.push(chunk);
    }
    close() { this.state = "closed"; }
  }
  globalThis.VideoDecoder = FakeDecoder as unknown as typeof VideoDecoder;
  globalThis.EncodedVideoChunk = FakeChunk as unknown as typeof EncodedVideoChunk;
  return decoders;
}

function outputPortrait(output: FrameOutput) {
  output({ displayWidth: 390, displayHeight: 844, close: () => {} });
}

function streamEvents(onMjpegFallback = () => {}) {
  return {
    onStatus: () => {},
    onScreen: () => {},
    onUnauthorized: () => {},
    onMjpegFallback,
    onInputConnected: () => {},
  };
}

function localClient(
  target: Pick<DeviceStreamTarget, "platform" | "deviceId" | "videoOnly">,
  onMjpegFallback?: () => void,
) {
  const access = { httpBase: "http://localhost", wsBase: "ws://localhost", query: {}, credentials: false };
  return createDeviceStreamClient({ ...target, access }, { present: () => true }, streamEvents(onMjpegFallback));
}

const iosVideo = (deviceId: string, fallback?: () => void) =>
  localClient({ platform: "ios", deviceId, videoOnly: true }, fallback);

type Packet = Parameters<typeof packAvcc>[0][number];
function descriptionAndKey(key = 1, level = 51): Packet[] {
  return [
    { type: 1, payload: new Uint8Array([1, 100, 0, level]) },
    { type: 2, payload: new Uint8Array([key]) },
  ];
}

function serveAvcc(frames: () => Packet[] = descriptionAndKey) {
  const fetchMock = vi.fn(async () => avccStreamResponse([packAvcc(frames())]));
  globalThis.fetch = fetchMock;
  return fetchMock;
}

function controlledFeed() {
  let streamController!: ReadableStreamDefaultController<Uint8Array>;
  const body = new ReadableStream<Uint8Array>({ start(c) { streamController = c; } });
  const fetchMock = vi.fn(async () => new Response(body, { status: 200 }));
  globalThis.fetch = fetchMock;
  return { streamController, fetchMock };
}

function stubVisibility() {
  let hidden = false;
  const listeners = new Set<() => void>();
  vi.stubGlobal("document", {
    get hidden() { return hidden; },
    addEventListener: (_name: string, cb: () => void) => listeners.add(cb),
    removeEventListener: (_name: string, cb: () => void) => listeners.delete(cb),
  });
  return {
    listeners,
    setHidden(value: boolean) {
      hidden = value;
      listeners.forEach((cb) => cb());
    },
  };
}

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
    const decoders = installDecoder();
    const fetchMock = serveAvcc(() => [
      ...descriptionAndKey(7),
      { type: 3, payload: new Uint8Array([8]) },
    ]);
    const fallback = vi.fn();
    const client = iosVideo("replay", fallback);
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
    const decoders = installDecoder({ decode: () => {} });
    const frames = descriptionAndKey();
    if (count) for (let i = 1; i < count; i++) frames.push({ type: 3, payload: new Uint8Array([2]) });
    else frames.push({ type: 3, payload: new Uint8Array(8 * 1024 * 1024) });
    const fetchMock = serveAvcc(() => frames);
    const client = iosVideo("cap");
    try {
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      decoders[0]!.error(new DOMException("reclaimed", "QuotaExceededError"));
      await vi.advanceTimersByTimeAsync(120);
      expect(fetchMock).toHaveBeenCalledTimes(2);
    } finally { client.stop(); }
  });

  it("closes hidden frames, cancels the mailbox, and replays on visibility resume", async () => {
    vi.useFakeTimers();
    const { listeners, setHidden } = stubVisibility();
    const cancel = vi.fn();
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", cancel);
    const closed = vi.fn();
    const decoders = installDecoder({
      decode: (output) => output({ displayWidth: 1, displayHeight: 1, close: closed }),
    });
    serveAvcc();
    const client = iosVideo("hidden");
    try {
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      setHidden(true);
      expect(cancel).toHaveBeenCalledWith(1);
      expect(closed).toHaveBeenCalledTimes(1);
      decoders[0]!.output({ displayWidth: 1, displayHeight: 1, close: closed });
      expect(closed).toHaveBeenCalledTimes(2);
      decoders[0]!.state = "closed";
      setHidden(false);
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(2);
      client.stop();
      expect(listeners.size).toBe(0);
      expect(vi.getTimerCount()).toBe(0);
    } finally { client.stop(); vi.unstubAllGlobals(); }
  });

  it("falls back to normal reconnect if replay decoding throws", async () => {
    vi.useFakeTimers();
    const decoders = installDecoder({
      decode(_output, index) {
        if (index === 1) throw new Error("replay failed");
      },
    });
    const fetchMock = serveAvcc();
    const client = iosVideo("failed-replay");
    try {
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      decoders[0]!.error(new DOMException("reclaimed", "QuotaExceededError"));
      await vi.advanceTimersByTimeAsync(120);
      expect(fetchMock).toHaveBeenCalledTimes(2);
      expect(decoders).toHaveLength(3);
    } finally { client.stop(); }
  });

  it("replays GOP when decoder is closed on an incoming delta and skips stale GOP if a new keyframe arrives during async replay", async () => {
    vi.useFakeTimers();
    let releaseSecondProbe: (() => void) | null = null;
    let probeCalls = 0;

    const decoders = installDecoder({
      async probe() {
        probeCalls++;
        if (probeCalls === 2) {
          await new Promise<void>((resolve) => { releaseSecondProbe = resolve; });
        }
        return { supported: true };
      },
    });
    const { streamController } = controlledFeed();
    const client = iosVideo("closed-race");
    try {
      client.start();
      streamController.enqueue(packAvcc([
        ...descriptionAndKey(0x10),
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
    const deferredProbes: Array<() => void> = [];
    let probeCall = 0;

    const decoders = installDecoder({
      async probe() {
        probeCall++;
        if (probeCall === 2 || probeCall === 4) {
          await new Promise<void>((resolve) => { deferredProbes.push(resolve); });
        }
        return { supported: true };
      },
    });
    const { streamController, fetchMock } = controlledFeed();

    const client = iosVideo("stale-replay-token");
    try {
      client.start();
      // Feed 1: description + keyframe (probe #1 resolves immediately)
      streamController.enqueue(packAvcc(descriptionAndKey(0x01)));
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(1);

      // Trigger Replay #1 (probe #2 deferred!)
      decoders[0]!.error(new DOMException("reclaimed", "QuotaExceededError"));
      await vi.advanceTimersByTimeAsync(5);
      expect(deferredProbes).toHaveLength(1);

      // New description arrives (probe #3 resolves immediately) + new keyframe (0x09)
      streamController.enqueue(packAvcc(descriptionAndKey(0x09, 52)));
      await vi.advanceTimersByTimeAsync(10);
      expect(decoders).toHaveLength(2);

      // Trigger Replay #2 (probe #4 deferred!) while Replay #1 is STILL pending
      decoders[1]!.error(new DOMException("reclaimed", "QuotaExceededError"));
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
    const { setHidden } = stubVisibility();
    installDecoder({ decode: outputPortrait });
    const fetchMock = serveAvcc();
    const client = iosVideo("hidden-quiet");
    try {
      // Establish streaming (firstFrame = true)
      client.start();
      await vi.advanceTimersByTimeAsync(10);
      expect(fetchMock).toHaveBeenCalledTimes(1);

      // Hide past FIRST_FRAME_TIMEOUT_MS (15s) with no further bytes — must NOT abort/refetch
      setHidden(true);
      await vi.advanceTimersByTimeAsync(20_000);
      expect(fetchMock).toHaveBeenCalledTimes(1);

      // Resume visible while helper stays silent — watchdog rearms and triggers bounded reconnect
      setHidden(false);
      await vi.advanceTimersByTimeAsync(16_500);
      expect(fetchMock).toHaveBeenCalledTimes(2);
    } finally {
      client.stop();
      vi.unstubAllGlobals();
    }
  });

  it("does not let a delayed old AVCC reader finally clear a replacement feed read watchdog", async () => {
    vi.useFakeTimers();
    installDecoder({ decode: outputPortrait });

    let releaseOldRead: (() => void) | null = null;
    let callCount = 0;
    const descAndKey = packAvcc(descriptionAndKey());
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

    const client = iosVideo("stale-read-finally");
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
    const decoders = installDecoder();
    const sockets: FakeWs[] = [];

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

    globalThis.WebSocket = FakeWs as unknown as typeof WebSocket;
    // Probe returns non-WebRTC so Android uses SEMU WebCodecs path
    globalThis.fetch = vi.fn(async () => new Response(JSON.stringify({ stream: { transport: "ws" } }), { status: 200 })) as typeof fetch;

    const client = localClient({ platform: "android", deviceId: "EMU-1" });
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
      decoders[0]!.error(new DOMException("reclaimed", "QuotaExceededError"));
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

    const client = localClient({ platform: "android", deviceId: "EMU-PROBE" });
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

    const rtcClient = localClient({ platform: "android", deviceId: "EMU-RTC", videoOnly: true });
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
      constructor(init: ChunkInit) {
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
      private readonly output: FrameOutput;
      constructor(init: { output: FrameOutput }) {
        this.output = init.output;
      }
      configure(cfg: VideoDecoderConfig) {
        configured.push(cfg);
        this.state = "configured";
      }
      decode(chunk: FakeEncodedVideoChunk) {
        decodedChunks.push({ type: chunk.type, data: chunk.data });
        outputPortrait(this.output);
      }
      close() {
        this.state = "closed";
      }
    }

    globalThis.EncodedVideoChunk = FakeEncodedVideoChunk as unknown as typeof EncodedVideoChunk;
    globalThis.VideoDecoder = FakeVideoDecoder as unknown as typeof VideoDecoder;

    const avccBurst = packAvcc([
      ...descriptionAndKey(0xaa),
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
      streamEvents(),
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

});
