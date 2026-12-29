import { describe, it, expect, vi } from 'vitest';
import {
  parseDisplayServiceFrame,
  parseHevcAnnexBNalus,
  parseHevcLengthPrefixedNalus,
  parseGhevFrame,
  unwrapPfwsFrame,
  extractHevcNalus,
  PFWS_HEADER_BYTES,
  GHEV_FLAG_KEYFRAME,
  GHEV_FLAG_HAS_PARAM_SETS,
  GHEV_FLAG_DISCONTINUITY,
  GHEV_FLAG_HVCC_LENGTH_PREFIXED,
  removeEmulationPreventionBytes,
  parseHevcSpsProfileTierLevel,
  formatHevcCodecString,
  buildHevcDecoderConfigurationRecord,
  nalusToLengthPrefixedAu,
  nalusToAnnexBAu,
  createHevcStreamClient,
} from './hevcStreamClient';

function encodePfws(payload: Uint8Array, version = 1, flags = 0, controlEpoch = 1n): ArrayBuffer {
  const out = new Uint8Array(PFWS_HEADER_BYTES + payload.length);
  out.set([0x50, 0x46, 0x57, 0x53, version, flags, 0, 0], 0);
  new DataView(out.buffer).setBigUint64(8, controlEpoch, false);
  out.set(payload, PFWS_HEADER_BYTES);
  return out.buffer;
}

function encodeGhev(payload: Uint8Array, flags: number, timestampUs = 1000): ArrayBuffer {
  const out = new Uint8Array(16 + payload.length);
  out.set([0x47, 0x48, 0x45, 0x56, 1, flags, 0, 0], 0);
  const view = new DataView(out.buffer);
  view.setUint32(8, Math.floor(timestampUs / 2 ** 32));
  view.setUint32(12, timestampUs >>> 0);
  out.set(payload, 16);
  return out.buffer;
}

const vps = Uint8Array.of(64, 1, 7), sps = Uint8Array.of(66, 1, 1), pps = Uint8Array.of(68, 1, 9), key = Uint8Array.of(38, 1, 8), delta = Uint8Array.of(2, 1, 8);
const GHEV_KEY_HVCC = GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS | GHEV_FLAG_HVCC_LENGTH_PREFIXED;
const au = (...n: Uint8Array[]) => nalusToAnnexBAu(n).buffer;
const naluTypes = (nalus: Uint8Array[]) => nalus.map((n) => ((n[0] ?? 0) >> 1) & 63);
const chunkData = (call: unknown) => (call as { init: EncodedVideoChunkInit }).init.data as Uint8Array;
const tick = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };

function mockVisibility() {
  const originalDocument = globalThis.document;
  let state: DocumentVisibilityState = 'visible';
  const listeners = new Set<() => void>();
  Object.defineProperty(globalThis, 'document', {
    configurable: true,
    value: {
      get visibilityState() { return state; },
      addEventListener: (_: string, fn: () => void) => listeners.add(fn),
      removeEventListener: (_: string, fn: () => void) => listeners.delete(fn),
    },
  });
  return {
    listeners,
    set(next: DocumentVisibilityState) { state = next; for (const fn of [...listeners]) fn(); },
    restore() { Object.defineProperty(globalThis, 'document', { configurable: true, value: originalDocument }); },
  };
}

describe('HEVC framing', () => {
  it('interprets outer length including the message type', () => {
    expect(parseDisplayServiceFrame(Uint8Array.of(0, 0, 0, 3, 7, 8, 9))).toEqual({ messageType: 7, payload: Uint8Array.of(8, 9) });
    expect(parseDisplayServiceFrame(Uint8Array.of(0, 0, 0, 1, 7))?.payload.length).toBe(0);
    expect(parseDisplayServiceFrame(Uint8Array.of(0, 0, 0, 0, 7))).toBeNull();
    expect(parseDisplayServiceFrame(Uint8Array.of(0, 0, 0, 4, 7, 8))).toBeNull();
  });

  it('scans both start codes and ignores trailing padding and empty NALs', () => {
    const input = Uint8Array.of(0,0,1,64,1,7,0,0,0,1,66,1,1,0,0,1,68,1,9,0,0,1,38,1,8,0,0,1,42,1,8,0,0,1,2,1,8,0,0);
    expect(naluTypes(parseHevcAnnexBNalus(input))).toEqual([32, 33, 34, 19, 21, 1]);
  });

  it('parses profile data and builds exact hvcC arrays', () => {
    expect(Array.from(removeEmulationPreventionBytes(Uint8Array.of(0, 0, 3, 1, 0, 0, 3, 4)))).toEqual([0, 0, 1, 0, 0, 3, 4]);
    const full = Uint8Array.of(66, 1, 1, 1, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 120);
    expect(formatHevcCodecString(parseHevcSpsProfileTierLevel(full))).toBe('hev1.1.6.L120.90');
    const record = buildHevcDecoderConfigurationRecord({ vps, sps, pps });
    expect(record[0]).toBe(1); expect(record[21]! & 3).toBe(3); expect(record[22]).toBe(3);
    expect(Array.from(record.subarray(23))).toEqual([32, 0, 1, 0, 3, ...vps, 33, 0, 1, 0, 3, ...sps, 34, 0, 1, 0, 3, ...pps]);
    expect(Array.from(nalusToLengthPrefixedAu([key]))).toEqual([0, 0, 0, 3, ...key]);
  });

  it('unwraps 16-byte GHEV frames in both hvcc length-prefixed and Annex-B formats', () => {
    const hvccBuf = encodeGhev(nalusToLengthPrefixedAu([vps, sps, pps, key]), GHEV_KEY_HVCC, 42_000);
    const parsed = parseGhevFrame(new Uint8Array(hvccBuf));
    expect(parsed).not.toBeNull();
    expect(parsed!.timestampUs).toBe(42_000);
    expect(parsed!.hvccLengthPrefixed).toBe(true);
    expect(naluTypes(parseHevcLengthPrefixedNalus(parsed!.payload))).toEqual([32, 33, 34, 19]);

    const annexbBuf = encodeGhev(nalusToAnnexBAu([vps, sps, pps, key]), GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS, 84_000);
    expect(naluTypes(extractHevcNalus(new Uint8Array(annexbBuf)).nalus)).toEqual([32, 33, 34, 19]);

    expect(extractHevcNalus(Uint8Array.of(0x47, 0x48, 0x45, 0x56, 1, 0)).nalus).toEqual([]);
    const badVer = new Uint8Array(hvccBuf.slice(0));
    badVer[4] = 99;
    expect(extractHevcNalus(badVer).nalus).toEqual([]);
  });

  it('unpacks bridge_script.py leading hvcC configuration record in GHEV hvcc frames without leaking raw hvcC as a NALU', () => {
    const hvccRecord = buildHevcDecoderConfigurationRecord({ vps, sps, pps });
    const extracted = extractHevcNalus(new Uint8Array(encodeGhev(nalusToLengthPrefixedAu([hvccRecord, key]), GHEV_KEY_HVCC, 55_000)));
    expect(extracted.timestampUs).toBe(55_000);
    expect(naluTypes(extracted.nalus)).toEqual([32, 33, 34, 19]);
    expect(extracted.nalus.map((n) => Array.from(n))).toEqual([vps, sps, pps, key].map((n) => Array.from(n)));

    for (const [nalus, ts] of [[[vps, sps, pps, key], 56_000], [[hvccRecord, vps, sps, pps, key], 57_000]] as const) {
      expect(naluTypes(extractHevcNalus(new Uint8Array(encodeGhev(nalusToLengthPrefixedAu([...nalus]), GHEV_KEY_HVCC, ts))).nalus)).toEqual([32, 33, 34, 19]);
    }
  });

  it('unwraps 16-byte PFWS v1 envelopes carrying GHEV or Annex-B payloads and drops malformed/unsupported PFWS frames', () => {
    const ghevPayload = new Uint8Array(encodeGhev(nalusToLengthPrefixedAu([vps, sps, pps, key]), GHEV_KEY_HVCC, 77_000));
    const pfwsGhev = new Uint8Array(encodePfws(ghevPayload, 1, 0, 42n));
    expect(unwrapPfwsFrame(pfwsGhev)?.byteLength).toBe(ghevPayload.byteLength);
    const extractedGhev = extractHevcNalus(pfwsGhev);
    expect(extractedGhev.timestampUs).toBe(77_000);
    expect(naluTypes(extractedGhev.nalus)).toEqual([32, 33, 34, 19]);

    const pfwsAnnexB = new Uint8Array(encodePfws(nalusToAnnexBAu([vps, sps, pps, key]), 1, 0, 43n));
    expect(naluTypes(extractHevcNalus(pfwsAnnexB).nalus)).toEqual([32, 33, 34, 19]);

    for (const bad of [Uint8Array.of(0x50, 0x46, 0x57, 0x53, 1, 0, 0, 0, 0, 0), new Uint8Array(encodePfws(new Uint8Array(0), 1)), new Uint8Array(encodePfws(ghevPayload, 2))]) {
      expect(unwrapPfwsFrame(bad)).toBeNull();
      expect(extractHevcNalus(bad).nalus).toEqual([]);
    }
  });
});

interface SetupOptions {
  support?: (config: VideoDecoderConfig) => boolean | Promise<{ supported: boolean; config: VideoDecoderConfig }>;
  onConfigure?: (config: VideoDecoderConfig) => void;
  onDecode?: (decoder: FakeDecoder, chunk: { init: EncodedVideoChunkInit }) => void;
  present?: () => boolean;
  clientOpts?: Partial<Parameters<typeof createHevcStreamClient>[0]>;
  autoStart?: boolean;
  includeDecoder?: boolean;
  trackReconnect?: boolean;
}

class FakeSocket {
  binaryType = '';
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: ((e: unknown) => void) | null = null;
  onclose: ((e: unknown) => void) | null = null;
  onopen: (() => void) | null = null;
  close = vi.fn();
  send(data: ArrayBuffer | Blob | string) { this.onmessage?.({ data }); }
}

class FakeDecoder {
  public init: VideoDecoderInit;
  state = 'unconfigured';
  decodeQueueSize = 0;
  configure = vi.fn((config: VideoDecoderConfig) => { void config; this.state = 'configured'; });
  decode = vi.fn((chunk: { init: EncodedVideoChunkInit }) => { void chunk; });
  close = vi.fn(() => { this.state = 'closed'; });
  reset?: ReturnType<typeof vi.fn>;
  constructor(init: VideoDecoderInit) { this.init = init; }
}

function setup(opts: SetupOptions | ((config: VideoDecoderConfig) => boolean) = {}) {
  const cfg: SetupOptions = typeof opts === 'function' ? { support: opts } : opts;
  const sockets: FakeSocket[] = [], decoders: FakeDecoder[] = [];
  let callback: FrameRequestCallback | undefined;
  const fallback = vi.fn(), onStreamError = vi.fn(), onReconnecting = vi.fn();
  const present = vi.fn(cfg.present ?? (() => true));
  const cancel = vi.fn(() => { callback = undefined; });

  class TrackedSocket extends FakeSocket { constructor() { super(); sockets.push(this); } }
  class TrackedDecoder extends FakeDecoder {
    static isConfigSupported = vi.fn((config: VideoDecoderConfig) => {
      const res = cfg.support ? cfg.support(config) : true;
      return typeof res === 'boolean' ? Promise.resolve({ supported: res, config }) : res;
    });
    constructor(init: VideoDecoderInit) {
      super(init);
      this.configure = vi.fn((config: VideoDecoderConfig) => { cfg.onConfigure?.(config); this.state = 'configured'; });
      this.decode = vi.fn((chunk: { init: EncodedVideoChunkInit }) => { cfg.onDecode?.(this, chunk); });
      decoders.push(this);
    }
  }
  class FakeChunk { public init: EncodedVideoChunkInit; constructor(init: EncodedVideoChunkInit) { this.init = init; } }

  const makeClient = (extra?: Partial<Parameters<typeof createHevcStreamClient>[0]>) =>
    createHevcStreamClient({
      url: 'ws://test', sink: { present }, onFallback: fallback, onStreamError,
      ...(cfg.trackReconnect ? { onReconnecting } : {}),
      WebSocket: TrackedSocket as unknown as typeof WebSocket,
      ...(cfg.includeDecoder !== false ? { VideoDecoder: TrackedDecoder as unknown as typeof VideoDecoder, EncodedVideoChunk: FakeChunk as unknown as typeof EncodedVideoChunk } : {}),
      requestAnimationFrame: (cb) => { callback = cb; return 1; },
      cancelAnimationFrame: cancel,
      ...cfg.clientOpts, ...extra,
    });

  const client = makeClient();
  if (cfg.autoStart !== false) client.start();
  return {
    client, makeClient, sockets, decoders, fallback, onStreamError, onReconnecting, present, cancel,
    get socket() { return sockets.at(-1)!; },
    get decoder() { return decoders.at(-1)!; },
    get hasFrame() { return Boolean(callback); },
    runFrame: (ts = 0) => { const cb = callback; callback = undefined; cb?.(ts); },
  };
}

describe('HEVC stream client', () => {
  it('rejects a GHEV frame with an unsupported version in the decoder path without decoding it', async () => {
    const t = setup();
    t.socket.send(Uint8Array.of(71, 72, 69, 86, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, ...new Uint8Array(au(vps, sps, pps, key))).buffer);
    await tick();
    expect(parseGhevFrame(Uint8Array.of(71, 72, 69, 86, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1))).toBeNull();
    expect(t.decoder).toBeUndefined();
    t.client.stop();
  });

  it('waits for a keyframe after a GHEV discontinuity', async () => {
    const t = setup();
    const config = buildHevcDecoderConfigurationRecord({ vps, sps, pps });
    const packet = (flags: number, n: Uint8Array, desc?: Uint8Array) => encodeGhev(nalusToLengthPrefixedAu(desc ? [desc, n] : [n]), flags, 42);
    t.socket.send(packet(11, key, config)); await tick();
    t.socket.send(packet(12, delta)); await tick();
    t.socket.send(packet(8, delta)); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    t.socket.send(packet(9, key)); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    t.client.stop();
  });

  it('retries disconnected sockets with bounded backoff and stops retrying when stopped', () => {
    vi.useFakeTimers();
    try {
      const t = setup({ includeDecoder: false });
      t.sockets[0]!.onclose?.({}); vi.advanceTimersByTime(499); expect(t.sockets).toHaveLength(1);
      vi.advanceTimersByTime(1); expect(t.sockets).toHaveLength(2);
      t.sockets[1]!.onclose?.({}); vi.advanceTimersByTime(999); expect(t.sockets).toHaveLength(2);
      vi.advanceTimersByTime(1); expect(t.sockets).toHaveLength(3);
      t.sockets[2]!.onclose?.({}); t.client.stop(); vi.advanceTimersByTime(30000); expect(t.sockets).toHaveLength(3);
    } finally { vi.useRealTimers(); }
  });

  it('caps retries and recovers on visibility after exhaustion', () => {
    vi.useFakeTimers();
    const vis = mockVisibility();
    try {
      const t = setup({ includeDecoder: false });
      for (let i = 0; i < 9; i++) { t.sockets[i]!.onclose?.({}); vi.advanceTimersByTime(8000); }
      expect(t.sockets).toHaveLength(9); expect(vis.listeners.size).toBe(1);
      t.client.stop(); t.client.start(); t.sockets[9]!.onclose?.({}); vi.advanceTimersByTime(500); expect(t.sockets).toHaveLength(11);
      t.sockets[10]!.onclose?.({}); vis.set('hidden'); vis.set('visible'); expect(t.sockets).toHaveLength(12);
      t.client.stop(); expect(vis.listeners.size).toBe(0);
      t.client.start(); t.sockets[12]!.onclose?.({}); vi.advanceTimersByTime(500); expect(t.sockets).toHaveLength(14);
      t.client.stop();
    } finally { vis.restore(); vi.useRealTimers(); }
  });

  it('surfaces structured websocket errors', () => {
    const t = setup();
    t.socket.send(JSON.stringify({ ok: false, code: 'sensor_conflict_9022', message: 'busy' }));
    expect(t.onStreamError).toHaveBeenCalledWith({ code: 'sensor_conflict_9022', message: 'busy' });
    t.client.stop();
  });

  it('configures the inline GHEV hvcC and decodes subsequent length-prefixed frames', async () => {
    const t = setup();
    const config = buildHevcDecoderConfigurationRecord({ vps, sps, pps });
    t.socket.send(encodeGhev(nalusToLengthPrefixedAu([config, key]), 11, 42)); await tick();
    expect(t.decoder.configure.mock.calls[0]![0].description).toEqual(config);
    t.socket.send(encodeGhev(nalusToLengthPrefixedAu([delta]), 8, 42)); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    t.client.stop();
  });

  it('decodes GHEV annexb frames from the physical device bridge', async () => {
    const t = setup();
    t.socket.send(encodeGhev(new Uint8Array(au(vps, sps, pps, key)), 3, 42)); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    t.client.stop();
  });

  it('configures hvcC, decodes length prefixes, caps queue and cleans up', async () => {
    const t = setup(); t.socket.send(au(vps, sps, pps, key)); await tick();
    expect(t.decoder.configure.mock.calls[0]![0]).toMatchObject({ codec: 'hev1.1.6.L120.90', hardwareAcceleration: 'prefer-hardware', description: expect.any(Uint8Array) });
    expect(Array.from(chunkData(t.decoder.decode.mock.calls[0]![0]).slice(0, 4))).toEqual([0, 0, 0, 3]);
    t.decoder.decodeQueueSize = 2; t.socket.send(au(delta)); await tick(); expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    t.decoder.decodeQueueSize = 8; t.socket.send(au(delta)); await tick(); t.decoder.decodeQueueSize = 0; t.socket.send(au(delta)); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2); t.socket.send(au(key)); await tick(); expect(t.decoder.decode).toHaveBeenCalledTimes(3);

    const frame = () => ({ close: vi.fn(), displayWidth: 2, displayHeight: 3 }) as unknown as VideoFrame;
    const one = frame(), two = frame(), three = frame();
    t.decoder.init.output(one); t.decoder.init.output(two); expect(one.close).toHaveBeenCalledOnce();
    t.present.mockImplementation(() => { throw new Error('paint'); }); expect(() => t.runFrame()).toThrow('paint'); expect(two.close).toHaveBeenCalledOnce();
    t.decoder.init.output(three);
    const { decoder, socket } = t; t.client.stop();
    expect(three.close).toHaveBeenCalledOnce(); expect(t.cancel).toHaveBeenCalledOnce(); expect(decoder.close).toHaveBeenCalledOnce(); expect(socket.close).toHaveBeenCalledOnce();
  });

  it('falls back to Annex-B and prepends cached sets', async () => {
    const t = setup((config) => !config.description);
    t.socket.send(au(vps, sps, pps)); await tick(); t.socket.send(au(key)); await tick();
    expect(t.decoder.configure.mock.calls[0]![0].description).toBeUndefined();
    expect(naluTypes(parseHevcAnnexBNalus(chunkData(t.decoder.decode.mock.calls[0]![0])))).toEqual([32, 33, 34, 19]);
    t.client.stop();
  });

  it('reports unsupported and decoder errors', async () => {
    const a = setup(() => false); a.socket.send(au(vps, sps, pps, key)); await tick(); expect(a.fallback).toHaveBeenCalledWith('unsupported', undefined);
    const b = setup(); b.socket.send(au(vps, sps, pps, key)); await tick(); b.decoder.init.error(new DOMException('bad'));
    expect(b.fallback).toHaveBeenCalledWith('decoder-error', expect.any(DOMException));
  });

  it('ignores an asynchronous probe after stop', async () => {
    const t = setup(); t.socket.send(au(vps, sps, pps, key)); t.client.stop(); await tick();
    expect(t.fallback).not.toHaveBeenCalled();
  });

  it('replays contiguous deltas received during async probe and discards stale chain on overflow', async () => {
    let resolveProbe!: (v: { supported: boolean; config: VideoDecoderConfig }) => void;
    const t = setup({ autoStart: false, clientOpts: { maxDecodeQueueSize: 2 }, support: () => new Promise((r) => { resolveProbe = r; }) });

    const c1 = t.makeClient(); c1.start();
    t.socket.send(au(vps, sps, pps, key)); t.socket.send(au(delta));
    resolveProbe({ supported: true, config: { codec: 'hev1.1.6.L120.90' } }); await tick();
    expect(t.decoder.decode.mock.calls.map((c) => (c[0] as { init: EncodedVideoChunkInit }).init.type)).toEqual(['key', 'delta']);
    c1.stop();

    const c2 = t.makeClient(); c2.start();
    t.socket.send(au(vps, sps, pps, key)); t.socket.send(au(delta)); t.socket.send(au(delta)); t.socket.send(au(delta));
    resolveProbe({ supported: true, config: { codec: 'hev1.1.6.L120.90' } }); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(0);
    t.socket.send(au(delta)); await tick(); expect(t.decoder.decode).toHaveBeenCalledTimes(0);
    t.socket.send(au(key)); await tick(); expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    t.socket.onclose?.({ code: 1000 }); expect(t.fallback).toHaveBeenCalledWith('decoder-error', { code: 1000 });
  });

  it('ignores an asynchronous blob after stop', async () => {
    const t = setup(); let resolve!: (b: ArrayBuffer) => void;
    const blob = new Blob(); blob.arrayBuffer = () => new Promise((r) => { resolve = r; });
    t.socket.send(blob); t.client.stop(); resolve(au(vps, sps, pps, key)); await tick(); expect(t.fallback).not.toHaveBeenCalled();
  });

  it('suspends on visibility hidden and automatically resumes when visible again until explicitly stopped (PD-215)', async () => {
    const vis = mockVisibility();
    try {
      const t = setup({ clientOpts: { url: 'ws://test/stream.hevc' } });
      expect(t.sockets).toHaveLength(1); t.sockets[0]!.send(au(vps, sps, pps, key)); await tick(); expect(t.decoders).toHaveLength(1);
      vis.set('hidden');
      expect(t.sockets[0]!.close).toHaveBeenCalledOnce(); expect(t.decoders[0]!.close).toHaveBeenCalledOnce();
      expect(t.fallback).not.toHaveBeenCalled(); expect(vis.listeners.size).toBe(1);
      vis.set('visible');
      expect(t.sockets).toHaveLength(2); t.sockets[1]!.send(au(vps, sps, pps, key)); await tick();
      expect(t.decoders).toHaveLength(2); expect(t.decoders[1]!.decode).toHaveBeenCalledTimes(1);
      t.client.stop(); expect(vis.listeners.size).toBe(0);
      vis.set('hidden'); vis.set('visible'); expect(t.sockets).toHaveLength(2);
    } finally { vis.restore(); }
  });

  it('decodes 16-byte GHEV hvcc and Annex-B frames and resets to keyframe on discontinuity', async () => {
    const t = setup();
    t.socket.send(encodeGhev(nalusToLengthPrefixedAu([vps, sps, pps, key]), GHEV_KEY_HVCC, 10_000)); await tick(); expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    t.socket.send(encodeGhev(nalusToAnnexBAu([delta]), 0, 20_000)); await tick(); expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    t.socket.send(encodeGhev(nalusToLengthPrefixedAu([delta]), GHEV_FLAG_DISCONTINUITY | GHEV_FLAG_HVCC_LENGTH_PREFIXED, 30_000)); await tick(); expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    t.socket.send(encodeGhev(nalusToLengthPrefixedAu([key]), GHEV_FLAG_KEYFRAME | GHEV_FLAG_HVCC_LENGTH_PREFIXED, 40_000)); await tick(); expect(t.decoder.decode).toHaveBeenCalledTimes(3);
    t.client.stop();
  });

  it('configures VideoDecoder and decodes clean AU from bridge_script.py GHEV [u32 len(hvcc)][hvcc][length-prefixed key] frame', async () => {
    const t = setup();
    t.socket.send(encodeGhev(nalusToLengthPrefixedAu([buildHevcDecoderConfigurationRecord({ vps, sps, pps }), key]), GHEV_KEY_HVCC, 12_345));
    await tick();
    expect(t.fallback).not.toHaveBeenCalled();
    expect(t.decoder.configure).toHaveBeenCalledTimes(1);
    expect(t.decoder.configure.mock.calls[0]?.[0]).toMatchObject({ description: expect.any(Uint8Array) });
    expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    expect(naluTypes(parseHevcLengthPrefixedNalus(chunkData(t.decoder.decode.mock.calls[0]?.[0])))).toEqual([32, 33, 34, 19]);
    t.client.stop();
  });

  it('configures optimizeForLatency: true, treats IRAP 22/23 as keyframes, and resets congested decoder on keyframe', async () => {
    const t = setup();
    t.socket.send(au(vps, sps, pps, Uint8Array.of(22 << 1, 1, 8))); await tick();
    expect(t.decoder.configure.mock.calls[0]?.[0]).toMatchObject({ optimizeForLatency: true });
    expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    const reset = vi.fn(() => { t.decoder.decodeQueueSize = 0; t.decoder.state = 'unconfigured'; });
    t.decoder.reset = reset; t.decoder.decodeQueueSize = 8;
    t.socket.send(au(key)); await tick();
    expect(reset).toHaveBeenCalledTimes(1); expect(t.decoder.configure).toHaveBeenCalledTimes(2); expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    t.client.stop();
  });

  it('handles sink.present returning false without leaking VideoFrame and closes socket even if decoder.close throws', async () => {
    const t = setup(); t.socket.send(au(vps, sps, pps, key)); await tick();
    const frame = { close: vi.fn(), displayWidth: 100, displayHeight: 200 } as unknown as VideoFrame;
    t.present.mockReturnValue(false);
    t.decoder.close.mockImplementation(() => { throw new Error('decoder close failed'); });
    const sock = t.socket; t.decoder.init.output(frame); t.runFrame();
    expect(frame.close).toHaveBeenCalledOnce();
    expect(t.fallback).toHaveBeenCalledWith('decoder-error', expect.any(Error));
    expect(sock.close).toHaveBeenCalledOnce();
  });

  it('re-probes and decodes newer keyframe when SPS changes mid-probe instead of black-screening', async () => {
    const resolvers: Array<(v: { supported: boolean; config: VideoDecoderConfig }) => void> = [];
    const t = setup({ clientOpts: { maxDecodeQueueSize: 2 }, support: () => new Promise((r) => { resolvers.push(r); }), onDecode: (d) => { d.decodeQueueSize++; } });
    t.socket.send(au(vps, sps, pps, key));
    t.socket.send(au(vps, Uint8Array.of(66, 1, 2, 3), pps, key));
    while (resolvers.length > 0) {
      resolvers.shift()!({ supported: true, config: { codec: 'hev1.1.6.L120.90', optimizeForLatency: true } });
      await tick();
    }
    expect(t.decoder).toBeDefined(); expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    t.client.stop();
  });

  it('recovers from keyframe-wait stall, decoder stall, and 320+ frame stress with zero leaked VideoFrames', async () => {
    vi.useFakeTimers();
    try {
      let openFrames = 0, closedFrames = 0, presentedFrames = 0;
      const t = setup({
        trackReconnect: true,
        clientOpts: { url: 'ws://test/stream.hevc', keyframeWaitTimeoutMs: 1_000, decoderStallTimeoutMs: 1_000 },
        present: () => { presentedFrames++; return true; },
        onDecode: (decoder) => {
          openFrames++;
          decoder.init.output({ displayWidth: 390, displayHeight: 844, close: () => { openFrames--; closedFrames++; } } as unknown as VideoFrame);
        },
      });
      const feedBurst = async (sock: FakeSocket, flushEvery: number, endTs: number) => {
        sock.send(au(vps, sps, pps, key)); await tick();
        for (let i = 0; i < 159; i++) { sock.send(au(delta)); if (i % flushEvery === 0 && t.hasFrame) t.runFrame(i * 16); }
        await tick(); if (t.hasFrame) t.runFrame(endTs);
      };

      expect(t.sockets).toHaveLength(1);
      await feedBurst(t.sockets[0]!, 3, 9999);
      expect(openFrames).toBe(0); expect(closedFrames).toBe(160); expect(presentedFrames).toBeGreaterThan(40);

      t.sockets[0]!.send(encodeGhev(nalusToAnnexBAu([delta]), GHEV_FLAG_DISCONTINUITY, 500_000)); await tick();
      vi.advanceTimersByTime(1_000); expect(t.onReconnecting).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(500); expect(t.sockets).toHaveLength(2); expect(t.fallback).not.toHaveBeenCalled();

      t.sockets[1]!.send(au(vps, sps, pps, key)); await tick();
      t.decoder.init.error(new DOMException('transient hardware decode error'));
      expect(t.onReconnecting).toHaveBeenCalledTimes(2);
      vi.advanceTimersByTime(1000); expect(t.sockets).toHaveLength(3);

      await feedBurst(t.sockets[2]!, 2, 19999);
      expect(closedFrames).toBe(321); expect(openFrames).toBe(0);

      t.decoder.decode.mockImplementationOnce(() => {});
      t.sockets[2]!.send(au(delta)); await tick();
      vi.advanceTimersByTime(1_000); expect(t.onReconnecting).toHaveBeenCalledTimes(3);
      vi.advanceTimersByTime(2000); expect(t.sockets).toHaveLength(4);
      t.client.stop(); expect(openFrames).toBe(0);
    } finally { vi.useRealTimers(); }
  });

  it('decodes PFWS v1 + GHEV frames end-to-end and ignores malformed PFWS packets without configuring decoder', async () => {
    const t = setup();
    t.socket.send(encodePfws(new Uint8Array(au(vps, sps, pps, key)), 2)); await tick(); expect(t.decoder).toBeUndefined();
    const ghevKey = new Uint8Array(encodeGhev(nalusToLengthPrefixedAu([vps, sps, pps, key]), GHEV_KEY_HVCC, 12_000));
    t.socket.send(encodePfws(ghevKey, 1, 0, 9n)); await tick();
    expect(t.decoder.configure).toHaveBeenCalledTimes(1); expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    t.client.stop();
  });

  it('serializes ArrayBuffer frames behind queued Blob frames so ArrayBuffers cannot overtake Blobs', async () => {
    const t = setup(); let resolveBlob!: (buf: ArrayBuffer) => void;
    const keyBlob = new Blob(); keyBlob.arrayBuffer = () => new Promise<ArrayBuffer>((r) => { resolveBlob = r; });
    t.socket.send(keyBlob); t.socket.send(au(delta)); await tick(); expect(t.decoder).toBeUndefined();
    resolveBlob(au(vps, sps, pps, key)); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    expect(t.decoder.decode.mock.calls.map((c) => (c[0] as { init: EncodedVideoChunkInit }).init.type)).toEqual(['key', 'delta']);
    t.client.stop();
  });

  it('arms firstFrameTimer on connect() handshake stall and keyframeWaitTimer when VCL arrives before SPS/PPS', async () => {
    vi.useFakeTimers();
    try {
      const t = setup({ trackReconnect: true, clientOpts: { url: 'ws://test/stream.hevc', firstFrameTimeoutMs: 2_000, keyframeWaitTimeoutMs: 1_000 } });
      expect(t.sockets).toHaveLength(1);
      vi.advanceTimersByTime(1_999); expect(t.onReconnecting).toHaveBeenCalledTimes(0);
      vi.advanceTimersByTime(1); expect(t.onReconnecting).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(500); expect(t.sockets).toHaveLength(2);
      t.sockets[1]!.send(au(delta)); await tick();
      vi.advanceTimersByTime(999); expect(t.onReconnecting).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(1); expect(t.onReconnecting).toHaveBeenCalledTimes(2);
      t.client.stop(); vi.advanceTimersByTime(30_000); expect(t.sockets).toHaveLength(2);
    } finally { vi.useRealTimers(); }
  });

  it('toggles preferAnnexB across reconnect attempts when hvcc decoder stalls with 0 decoded frames', async () => {
    vi.useFakeTimers();
    try {
      const configuredConfigs: VideoDecoderConfig[] = [], decodedPayloads: Uint8Array[] = [];
      const t = setup({
        trackReconnect: true,
        clientOpts: { url: 'ws://test/stream.hevc', decoderStallTimeoutMs: 1_000, firstFrameTimeoutMs: 2_500 },
        onConfigure: (config) => configuredConfigs.push(config),
        onDecode: (_d, chunk) => decodedPayloads.push(chunk.init.data as Uint8Array),
      });

      t.sockets[0]!.send(au(vps, sps, pps, key)); await tick();
      expect(configuredConfigs).toHaveLength(1);
      expect(configuredConfigs[0]!.description).toBeInstanceOf(Uint8Array);
      expect(Array.from(decodedPayloads[0]!.slice(0, 4))).toEqual([0, 0, 0, 3]);

      vi.advanceTimersByTime(1_000); expect(t.onReconnecting).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(500); expect(t.sockets).toHaveLength(2);
      t.sockets[1]!.send(au(vps, sps, pps, key)); await tick();
      expect(configuredConfigs).toHaveLength(2);
      expect(configuredConfigs[1]!.description).toBeUndefined();
      expect(Array.from(decodedPayloads[1]!.slice(0, 4))).toEqual([0, 0, 0, 1]);

      t.client.stop(); t.sockets.length = 0; configuredConfigs.length = 0;
      const client2 = t.makeClient({ decoderStallTimeoutMs: 0, firstFrameTimeoutMs: 1_500 });
      client2.start();
      t.sockets[0]!.send(au(vps, sps, pps, key)); await tick();
      expect(configuredConfigs[0]!.description).toBeInstanceOf(Uint8Array);
      vi.advanceTimersByTime(2_000);
      t.sockets[1]!.send(au(vps, sps, pps, key)); await tick();
      expect(configuredConfigs[1]!.description).toBeUndefined();
      client2.stop();
    } finally { vi.useRealTimers(); }
  });
});
