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
  const view = new DataView(out.buffer);
  view.setBigUint64(8, controlEpoch, false);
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
const au = (...n: Uint8Array[]) => nalusToAnnexBAu(n).buffer;
const tick = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };

describe('HEVC framing', () => {
  it('interprets outer length including the message type', () => {
    expect(parseDisplayServiceFrame(Uint8Array.of(0,0,0,3,7,8,9))).toEqual({ messageType: 7, payload: Uint8Array.of(8,9) });
    expect(parseDisplayServiceFrame(Uint8Array.of(0,0,0,1,7))?.payload.length).toBe(0);
    expect(parseDisplayServiceFrame(Uint8Array.of(0,0,0,0,7))).toBeNull();
    expect(parseDisplayServiceFrame(Uint8Array.of(0,0,0,4,7,8))).toBeNull();
  });
  it('scans both start codes and ignores trailing padding and empty NALs', () => {
    const input = Uint8Array.of(0,0,1,64,1,7,0,0,0,1,66,1,1,0,0,1,68,1,9,0,0,1,38,1,8,0,0,1,42,1,8,0,0,1,2,1,8,0,0);
    expect(parseHevcAnnexBNalus(input).map(n => (n[0]! >> 1) & 63)).toEqual([32,33,34,19,21,1]);
  });
  it('parses profile data and builds exact hvcC arrays', () => {
    expect(Array.from(removeEmulationPreventionBytes(Uint8Array.of(0,0,3,1,0,0,3,4)))).toEqual([0,0,1,0,0,3,4]);
    const full = Uint8Array.of(66,1,1,1,0x60,0,0,0,0x90,0,0,0,0,0,120);
    expect(formatHevcCodecString(parseHevcSpsProfileTierLevel(full))).toBe('hev1.1.6.L120.90');
    const record = buildHevcDecoderConfigurationRecord({vps,sps,pps});
    expect(record[0]).toBe(1); expect(record[21]! & 3).toBe(3); expect(record[22]).toBe(3);
    expect(Array.from(record.subarray(23))).toEqual([32,0,1,0,3,...vps,33,0,1,0,3,...sps,34,0,1,0,3,...pps]);
    expect(Array.from(nalusToLengthPrefixedAu([key]))).toEqual([0,0,0,3,...key]);
  });
  it('unwraps 16-byte GHEV frames in both hvcc length-prefixed and Annex-B formats', () => {
    const hvccPayload = nalusToLengthPrefixedAu([vps, sps, pps, key]);
    const hvccBuf = encodeGhev(
      hvccPayload,
      GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS | GHEV_FLAG_HVCC_LENGTH_PREFIXED,
      42_000,
    );
    const parsed = parseGhevFrame(new Uint8Array(hvccBuf));
    expect(parsed).not.toBeNull();
    expect(parsed!.timestampUs).toBe(42_000);
    expect(parsed!.hvccLengthPrefixed).toBe(true);
    expect(parseHevcLengthPrefixedNalus(parsed!.payload).map((n) => (n[0]! >> 1) & 63)).toEqual([32, 33, 34, 19]);

    const annexbPayload = nalusToAnnexBAu([vps, sps, pps, key]);
    const annexbBuf = encodeGhev(annexbPayload, GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS, 84_000);
    expect(extractHevcNalus(new Uint8Array(annexbBuf)).nalus.map((n) => (n[0]! >> 1) & 63)).toEqual([32, 33, 34, 19]);

    // Truncated or unsupported GHEV version safely yields empty NALUs.
    expect(extractHevcNalus(Uint8Array.of(0x47, 0x48, 0x45, 0x56, 1, 0)).nalus).toEqual([]);
    const badVer = new Uint8Array(hvccBuf.slice(0));
    badVer[4] = 99;
    expect(extractHevcNalus(badVer).nalus).toEqual([]);
  });

  it('unpacks bridge_script.py leading hvcC configuration record in GHEV hvcc frames without leaking raw hvcC as a NALU', () => {
    const hvccRecord = buildHevcDecoderConfigurationRecord({ vps, sps, pps });
    const bridgePayload = nalusToLengthPrefixedAu([hvccRecord, key]);
    const bridgeBuf = encodeGhev(
      bridgePayload,
      GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS | GHEV_FLAG_HVCC_LENGTH_PREFIXED,
      55_000,
    );
    const extracted = extractHevcNalus(new Uint8Array(bridgeBuf));
    expect(extracted.timestampUs).toBe(55_000);
    expect(extracted.nalus.map((n) => ((n[0] ?? 0) >> 1) & 63)).toEqual([32, 33, 34, 19]);
    expect(Array.from(extracted.nalus[0] ?? [])).toEqual(Array.from(vps));
    expect(Array.from(extracted.nalus[1] ?? [])).toEqual(Array.from(sps));
    expect(Array.from(extracted.nalus[2] ?? [])).toEqual(Array.from(pps));
    expect(Array.from(extracted.nalus[3] ?? [])).toEqual(Array.from(key));

    // Plain length-prefixed NALUs (without leading hvcC record) remain unchanged.
    const plainBuf = encodeGhev(
      nalusToLengthPrefixedAu([vps, sps, pps, key]),
      GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS | GHEV_FLAG_HVCC_LENGTH_PREFIXED,
      56_000,
    );
    expect(extractHevcNalus(new Uint8Array(plainBuf)).nalus.map((n) => ((n[0] ?? 0) >> 1) & 63)).toEqual([
      32, 33, 34, 19,
    ]);

    // When inline param sets also follow the leading hvcC record, raw hvcC is stripped without duplicating VPS/SPS/PPS.
    const inlineDupBuf = encodeGhev(
      nalusToLengthPrefixedAu([hvccRecord, vps, sps, pps, key]),
      GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS | GHEV_FLAG_HVCC_LENGTH_PREFIXED,
      57_000,
    );
    expect(extractHevcNalus(new Uint8Array(inlineDupBuf)).nalus.map((n) => ((n[0] ?? 0) >> 1) & 63)).toEqual([
      32, 33, 34, 19,
    ]);
  });

  it('unwraps 16-byte PFWS v1 envelopes carrying GHEV or Annex-B payloads and drops malformed/unsupported PFWS frames', () => {
    const ghevPayload = new Uint8Array(
      encodeGhev(
        nalusToLengthPrefixedAu([vps, sps, pps, key]),
        GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS | GHEV_FLAG_HVCC_LENGTH_PREFIXED,
        77_000,
      ),
    );
    const pfwsGhev = new Uint8Array(encodePfws(ghevPayload, 1, 0, 42n));
    expect(unwrapPfwsFrame(pfwsGhev)?.byteLength).toBe(ghevPayload.byteLength);
    const extractedGhev = extractHevcNalus(pfwsGhev);
    expect(extractedGhev.timestampUs).toBe(77_000);
    expect(extractedGhev.nalus.map((n) => ((n[0] ?? 0) >> 1) & 63)).toEqual([32, 33, 34, 19]);

    const annexbPayload = nalusToAnnexBAu([vps, sps, pps, key]);
    const pfwsAnnexB = new Uint8Array(encodePfws(annexbPayload, 1, 0, 43n));
    expect(extractHevcNalus(pfwsAnnexB).nalus.map((n) => ((n[0] ?? 0) >> 1) & 63)).toEqual([32, 33, 34, 19]);

    // Truncated (< 16 bytes), empty payload (=== 16 bytes), or unsupported version (!== 1) drop cleanly.
    const truncated = Uint8Array.of(0x50, 0x46, 0x57, 0x53, 1, 0, 0, 0, 0, 0);
    const emptyPayload = new Uint8Array(encodePfws(new Uint8Array(0), 1));
    const badVersion = new Uint8Array(encodePfws(ghevPayload, 2));
    expect(unwrapPfwsFrame(truncated)).toBeNull();
    expect(unwrapPfwsFrame(emptyPayload)).toBeNull();
    expect(unwrapPfwsFrame(badVersion)).toBeNull();
    expect(extractHevcNalus(truncated).nalus).toEqual([]);
    expect(extractHevcNalus(emptyPayload).nalus).toEqual([]);
    expect(extractHevcNalus(badVersion).nalus).toEqual([]);
  });
});

function setup(support: (config: VideoDecoderConfig) => boolean = () => true) {
  let socket!: FakeSocket, decoder!: FakeDecoder, callback: FrameRequestCallback | undefined;
  const fallback = vi.fn(), onStreamError = vi.fn(), present = vi.fn(() => true), cancel = vi.fn();
  class FakeSocket {
    binaryType = ''; onmessage: ((e: {data: unknown}) => void) | null = null; onerror = null; onclose = null; onopen = null; close = vi.fn();
    constructor() { socket = this; }
    send(data: ArrayBuffer | Blob | string) { this.onmessage?.({ data }); }
  }
  class FakeDecoder {
    public init: VideoDecoderInit;
    static isConfigSupported = vi.fn(async (config: VideoDecoderConfig) => ({ supported: support(config), config }));
    state = 'unconfigured'; decodeQueueSize = 0; configure = vi.fn((config: VideoDecoderConfig) => { void config; this.state = 'configured'; });
    decode = vi.fn(); close = vi.fn(() => { this.state = 'closed'; });
    constructor(init: VideoDecoderInit) { this.init = init; decoder = this; }
  }
  class FakeChunk { public init: EncodedVideoChunkInit; constructor(init: EncodedVideoChunkInit) { this.init = init; } }
  const client = createHevcStreamClient({url: 'ws://test', sink: {present}, onFallback: fallback, onStreamError,
    WebSocket: FakeSocket as unknown as typeof WebSocket, VideoDecoder: FakeDecoder as unknown as typeof VideoDecoder,
    EncodedVideoChunk: FakeChunk as unknown as typeof EncodedVideoChunk,
    requestAnimationFrame: (cb) => { callback = cb; return 1; }, cancelAnimationFrame: cancel });
  client.start();
  return { client, get socket() { return socket; }, get decoder() { return decoder; }, fallback, onStreamError, present, cancel, runFrame: () => callback?.(0) };
}

describe('HEVC stream client', () => {
  it('rejects a GHEV frame with an unsupported version in the decoder path without decoding it', async () => {
    const t = setup();
    t.socket.send(Uint8Array.of(71,72,69,86,2,0,0,0,0,0,0,0,0,0,0,1,...new Uint8Array(au(vps,sps,pps,key))).buffer);
    await tick();
    expect(parseGhevFrame(Uint8Array.of(71,72,69,86,2,0,0,0,0,0,0,0,0,0,0,1))).toBeNull();
    expect(t.decoder).toBeUndefined();
    t.client.stop();
  });
  it('waits for a keyframe after a GHEV discontinuity', async () => {
    const t = setup();
    const config = buildHevcDecoderConfigurationRecord({vps,sps,pps});
    const packet = (flags: number, n: Uint8Array, description?: Uint8Array) => Uint8Array.of(71,72,69,86,1,flags,0,0,0,0,0,0,0,0,0,42,...(description ? [0,0,0,description.length,...description] : []),0,0,0,n.length,...n).buffer;
    t.socket.send(packet(11,key,config)); await tick();
    t.socket.send(packet(12,delta)); await tick();
    t.socket.send(packet(8,delta)); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    t.socket.send(packet(9,key)); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    t.client.stop();
  });
  it('retries disconnected sockets with bounded backoff and stops retrying when stopped', () => {
    vi.useFakeTimers();
    try {
      const sockets: Array<{onclose: ((e: unknown) => void) | null; close: () => void}> = [];
      class Socket { binaryType = ''; onmessage = null; onerror = null; onclose: ((e: unknown) => void) | null = null; onopen = null; close() {} constructor() { sockets.push(this); } }
      const client = createHevcStreamClient({url:'ws://test',sink:{present:()=>true},onFallback:vi.fn(),WebSocket:Socket as unknown as typeof WebSocket,requestAnimationFrame:()=>1,cancelAnimationFrame:()=>{}});
      client.start(); sockets[0]!.onclose?.({});
      vi.advanceTimersByTime(499); expect(sockets).toHaveLength(1);
      vi.advanceTimersByTime(1); expect(sockets).toHaveLength(2);
      sockets[1]!.onclose?.({}); vi.advanceTimersByTime(999); expect(sockets).toHaveLength(2);
      vi.advanceTimersByTime(1); expect(sockets).toHaveLength(3);
      sockets[2]!.onclose?.({}); client.stop(); vi.advanceTimersByTime(30000); expect(sockets).toHaveLength(3);
    } finally { vi.useRealTimers(); }
  });
  it('caps retries and recovers on visibility after exhaustion', () => {
    vi.useFakeTimers();
    const originalDocument = globalThis.document;
    let visible = 'visible'; const listeners = new Set<() => void>();
    Object.defineProperty(globalThis,'document',{configurable:true,value:{get visibilityState(){return visible;},addEventListener:(_:string,fn:()=>void)=>listeners.add(fn),removeEventListener:(_:string,fn:()=>void)=>listeners.delete(fn)}});
    const sockets: Array<{onclose: ((e: unknown) => void) | null}> = [];
    class Socket { binaryType=''; onmessage=null; onerror=null; onclose: ((e:unknown)=>void)|null=null; onopen=null; close(){} constructor(){sockets.push(this);} }
    try {
      const client=createHevcStreamClient({url:'ws://test',sink:{present:()=>true},onFallback:vi.fn(),WebSocket:Socket as unknown as typeof WebSocket,requestAnimationFrame:()=>1,cancelAnimationFrame:()=>{}});
      client.start();
      for(let i=0;i<9;i++){ sockets[i]!.onclose?.({}); vi.advanceTimersByTime(8000); }
      expect(sockets).toHaveLength(9); expect(listeners.size).toBe(1);
      client.stop(); client.start(); sockets[9]!.onclose?.({}); vi.advanceTimersByTime(500); expect(sockets).toHaveLength(11);
      sockets[10]!.onclose?.({});
      visible='hidden'; for(const fn of listeners)fn(); visible='visible'; for(const fn of listeners)fn();
      expect(sockets).toHaveLength(12);
      client.stop(); expect(listeners.size).toBe(0);
      client.start(); sockets[12]!.onclose?.({}); vi.advanceTimersByTime(500); expect(sockets).toHaveLength(14);
      client.stop();
    } finally {Object.defineProperty(globalThis,'document',{configurable:true,value:originalDocument});vi.useRealTimers();}
  });
  it('surfaces structured websocket errors', () => {
    const t = setup();
    t.socket.send(JSON.stringify({ok: false, code: 'sensor_conflict_9022', message: 'busy'}));
    expect(t.onStreamError).toHaveBeenCalledWith({code: 'sensor_conflict_9022', message: 'busy'});
    t.client.stop();
  });
  it('configures the inline GHEV hvcC and decodes subsequent length-prefixed frames', async () => {
    const t = setup();
    const config = buildHevcDecoderConfigurationRecord({vps,sps,pps});
    const header = (flags: number) => [71,72,69,86,1,flags,0,0,0,0,0,0,0,0,0,42];
    const prefix = (data: Uint8Array) => [0,0,0,data.length,...data];
    t.socket.send(Uint8Array.of(...header(11), ...prefix(config), ...prefix(key)).buffer);
    await tick();
    expect(t.decoder.configure.mock.calls[0]![0].description).toEqual(config);
    t.socket.send(Uint8Array.of(...header(8), ...prefix(delta)).buffer);
    await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    t.client.stop();
  });
  it('decodes GHEV annexb frames from the physical device bridge', async () => {
    const t = setup();
    const header = Uint8Array.of(71,72,69,86,1,3,0,0,0,0,0,0,0,0,0,42);
    t.socket.send(Uint8Array.of(...header, ...new Uint8Array(au(vps,sps,pps,key))).buffer);
    await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    t.client.stop();
  });
  it('configures hvcC, decodes length prefixes, caps queue and cleans up', async () => {
    const t = setup(); t.socket.send(au(vps,sps,pps,key)); await tick();
    expect(t.decoder.configure.mock.calls[0]![0]).toMatchObject({codec: 'hev1.1.6.L120.90', hardwareAcceleration: 'prefer-hardware', description: expect.any(Uint8Array)});
    expect(Array.from((t.decoder.decode.mock.calls[0]![0] as unknown as {init: EncodedVideoChunkInit}).init.data as Uint8Array).slice(0,4)).toEqual([0,0,0,3]);
    // Normal 60fps pipeline depth (2..7) must NOT falsely trip backpressure.
    t.decoder.decodeQueueSize = 2; t.socket.send(au(delta)); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    // Hitting the default cap (8) drops stale deltas until the next keyframe.
    t.decoder.decodeQueueSize = 8; t.socket.send(au(delta)); await tick(); t.decoder.decodeQueueSize = 0; t.socket.send(au(delta)); await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2); t.socket.send(au(key)); await tick(); expect(t.decoder.decode).toHaveBeenCalledTimes(3);
    const one = { close: vi.fn(), displayWidth: 2, displayHeight: 3 } as unknown as VideoFrame;
    const two = { close: vi.fn(), displayWidth: 2, displayHeight: 3 } as unknown as VideoFrame;
    t.decoder.init.output(one); t.decoder.init.output(two); expect(one.close).toHaveBeenCalledOnce();
    t.present.mockImplementation(() => { throw new Error('paint'); }); expect(() => t.runFrame()).toThrow('paint'); expect(two.close).toHaveBeenCalledOnce();
    const three = { close: vi.fn(), displayWidth: 2, displayHeight: 3 } as unknown as VideoFrame; t.decoder.init.output(three);
    const decoder = t.decoder, socket = t.socket; t.client.stop(); expect(three.close).toHaveBeenCalledOnce(); expect(t.cancel).toHaveBeenCalledOnce(); expect(decoder.close).toHaveBeenCalledOnce(); expect(socket.close).toHaveBeenCalledOnce();
  });
  it('falls back to Annex-B and prepends cached sets', async () => {
    const t = setup(config => !config.description); t.socket.send(au(vps,sps,pps)); await tick(); t.socket.send(au(key)); await tick();
    expect(t.decoder.configure.mock.calls[0]![0].description).toBeUndefined();
    const data = (t.decoder.decode.mock.calls[0]![0] as unknown as {init: EncodedVideoChunkInit}).init.data as Uint8Array;
    expect(parseHevcAnnexBNalus(data).map(x => (x[0]! >> 1) & 63)).toEqual([32,33,34,19]); t.client.stop();
  });
  it('reports unsupported and decoder errors', async () => {
    const a = setup(() => false); a.socket.send(au(vps,sps,pps,key)); await tick(); expect(a.fallback).toHaveBeenCalledWith('unsupported', undefined);
    const b = setup(); b.socket.send(au(vps,sps,pps,key)); await tick(); b.decoder.init.error(new DOMException('bad')); expect(b.fallback).toHaveBeenCalledWith('decoder-error', expect.any(DOMException));
  });
  it('ignores an asynchronous probe after stop', async () => {
    const t = setup();
    t.socket.send(au(vps,sps,pps,key)); t.client.stop(); await tick();
    expect(t.fallback).not.toHaveBeenCalled();
  });
  it('replays contiguous deltas received during async probe and discards stale chain on overflow', async () => {
    let resolveProbe!: (v: { supported: boolean; config: VideoDecoderConfig }) => void;
    let socket!: { onmessage: ((e: { data: unknown }) => void) | null; onclose: ((e: unknown) => void) | null; close: ReturnType<typeof vi.fn> };
    let decoder!: { decode: ReturnType<typeof vi.fn>; decodeQueueSize: number; state: string; close: ReturnType<typeof vi.fn> };
    const fallback = vi.fn();
    class FakeSocket {
      binaryType = ''; onmessage: ((e: { data: unknown }) => void) | null = null; onerror = null; onclose: ((e: unknown) => void) | null = null; onopen = null; close = vi.fn();
      constructor() { socket = this; }
    }
    class FakeDecoder {
      static isConfigSupported = vi.fn((config: VideoDecoderConfig) => new Promise<{ supported: boolean; config: VideoDecoderConfig }>((r) => { resolveProbe = r; void config; }));
      state = 'unconfigured'; decodeQueueSize = 0; configure = vi.fn(() => { this.state = 'configured'; }); decode = vi.fn(); close = vi.fn(() => { this.state = 'closed'; });
      constructor() { decoder = this; }
    }
    class FakeChunk { public init: EncodedVideoChunkInit; constructor(init: EncodedVideoChunkInit) { this.init = init; } }
    const make = () => createHevcStreamClient({
      url: 'ws://test', sink: { present: () => true }, onFallback: fallback, maxDecodeQueueSize: 2,
      WebSocket: FakeSocket as unknown as typeof WebSocket, VideoDecoder: FakeDecoder as unknown as typeof VideoDecoder,
      EncodedVideoChunk: FakeChunk as unknown as typeof EncodedVideoChunk,
      requestAnimationFrame: () => 1, cancelAnimationFrame: () => {},
    });
    // Contiguous delta within cap replays in order after keyframe.
    const c1 = make(); c1.start();
    socket.onmessage?.({ data: au(vps, sps, pps, key) });
    socket.onmessage?.({ data: au(delta) });
    resolveProbe({ supported: true, config: { codec: 'hev1.1.6.L120.90' } });
    await tick();
    expect(decoder.decode.mock.calls.map((c) => (c[0] as { init: EncodedVideoChunkInit }).init.type)).toEqual(['key', 'delta']);
    c1.stop();

    // Overflow (> maxDecodeQueueSize deltas) during probe drops stale keyframe and waits for next fresh keyframe.
    const c2 = make(); c2.start();
    socket.onmessage?.({ data: au(vps, sps, pps, key) });
    socket.onmessage?.({ data: au(delta) });
    socket.onmessage?.({ data: au(delta) });
    socket.onmessage?.({ data: au(delta) });
    resolveProbe({ supported: true, config: { codec: 'hev1.1.6.L120.90' } });
    await tick();
    expect(decoder.decode).toHaveBeenCalledTimes(0);
    // Subsequent delta without a fresh keyframe is ignored.
    socket.onmessage?.({ data: au(delta) }); await tick();
    expect(decoder.decode).toHaveBeenCalledTimes(0);
    // Fresh keyframe resumes decoding cleanly.
    socket.onmessage?.({ data: au(key) }); await tick();
    expect(decoder.decode).toHaveBeenCalledTimes(1);
    // Clean remote closure triggers fallback instead of stalling.
    socket.onclose?.({ code: 1000 });
    expect(fallback).toHaveBeenCalledWith('decoder-error', { code: 1000 });
  });

  it('ignores an asynchronous blob after stop', async () => {
    const t = setup(); let resolve!: (b: ArrayBuffer) => void;
    const blob = new Blob(); blob.arrayBuffer = () => new Promise(r => { resolve = r; });
    t.socket.send(blob); t.client.stop(); resolve(au(vps,sps,pps,key)); await tick(); expect(t.fallback).not.toHaveBeenCalled();
  });

  it('suspends on visibility hidden and automatically resumes when visible again until explicitly stopped (PD-215)', async () => {
    const sockets: FakeSocket[] = [];
    const decoders: FakeDecoder[] = [];
    const fallback = vi.fn();
    let visibilityState: DocumentVisibilityState = 'visible';
    const listeners = new Set<() => void>();
    const originalDocument = globalThis.document;
    Object.defineProperty(globalThis, 'document', {
      configurable: true,
      value: {
        get visibilityState() { return visibilityState; },
        addEventListener: (_type: string, fn: () => void) => listeners.add(fn),
        removeEventListener: (_type: string, fn: () => void) => listeners.delete(fn),
      },
    });

    class FakeSocket {
      binaryType = ''; onmessage: ((e: { data: unknown }) => void) | null = null; onerror = null; onclose = null; onopen = null; close = vi.fn();
      constructor() { sockets.push(this); }
      send(data: ArrayBuffer | Blob) { this.onmessage?.({ data }); }
    }
    class FakeDecoder {
      public init: VideoDecoderInit;
      static isConfigSupported = vi.fn(async (config: VideoDecoderConfig) => ({ supported: true, config }));
      state = 'unconfigured'; decodeQueueSize = 0; configure = vi.fn(() => { this.state = 'configured'; });
      decode = vi.fn(); close = vi.fn(() => { this.state = 'closed'; });
      constructor(init: VideoDecoderInit) { this.init = init; decoders.push(this); }
    }
    class FakeChunk { public init: EncodedVideoChunkInit; constructor(init: EncodedVideoChunkInit) { this.init = init; } }

    try {
      const client = createHevcStreamClient({
        url: 'ws://test/stream.hevc',
        sink: { present: () => true },
        onFallback: fallback,
        WebSocket: FakeSocket as unknown as typeof WebSocket,
        VideoDecoder: FakeDecoder as unknown as typeof VideoDecoder,
        EncodedVideoChunk: FakeChunk as unknown as typeof EncodedVideoChunk,
        requestAnimationFrame: () => 1,
        cancelAnimationFrame: () => {},
      });
      client.start();
      expect(sockets).toHaveLength(1);
      sockets[0]!.send(au(vps, sps, pps, key));
      await tick();
      expect(decoders).toHaveLength(1);

      // Tab goes hidden: tears down socket & decoder, keeps listener attached, does NOT trigger fallback.
      visibilityState = 'hidden';
      for (const fn of [...listeners]) fn();
      expect(sockets[0]!.close).toHaveBeenCalledOnce();
      expect(decoders[0]!.close).toHaveBeenCalledOnce();
      expect(fallback).not.toHaveBeenCalled();
      expect(listeners.size).toBe(1);

      // Tab becomes visible again: automatically opens a fresh socket and decodes.
      visibilityState = 'visible';
      for (const fn of [...listeners]) fn();
      expect(sockets).toHaveLength(2);
      sockets[1]!.send(au(vps, sps, pps, key));
      await tick();
      expect(decoders).toHaveLength(2);
      expect(decoders[1]!.decode).toHaveBeenCalledTimes(1);

      // Explicit stop removes listener; subsequent visibility visible does NOT reconnect.
      client.stop();
      expect(listeners.size).toBe(0);
      visibilityState = 'hidden';
      for (const fn of [...listeners]) fn();
      visibilityState = 'visible';
      for (const fn of [...listeners]) fn();
      expect(sockets).toHaveLength(2);
    } finally {
      Object.defineProperty(globalThis, 'document', { configurable: true, value: originalDocument });
    }
  });

  it('decodes 16-byte GHEV hvcc and Annex-B frames and resets to keyframe on discontinuity', async () => {
    const t = setup();
    t.socket.send(
      encodeGhev(
        nalusToLengthPrefixedAu([vps, sps, pps, key]),
        GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS | GHEV_FLAG_HVCC_LENGTH_PREFIXED,
        10_000,
      ),
    );
    await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(1);

    // Normal GHEV Annex-B delta decodes cleanly.
    t.socket.send(encodeGhev(nalusToAnnexBAu([delta]), 0, 20_000));
    await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2);

    // GHEV discontinuity flag forces waiting for a keyframe (delta is dropped, next keyframe decodes).
    t.socket.send(encodeGhev(nalusToLengthPrefixedAu([delta]), GHEV_FLAG_DISCONTINUITY | GHEV_FLAG_HVCC_LENGTH_PREFIXED, 30_000));
    await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2);

    t.socket.send(encodeGhev(nalusToLengthPrefixedAu([key]), GHEV_FLAG_KEYFRAME | GHEV_FLAG_HVCC_LENGTH_PREFIXED, 40_000));
    await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(3);
    t.client.stop();
  });

  it('configures VideoDecoder and decodes clean AU from bridge_script.py GHEV [u32 len(hvcc)][hvcc][length-prefixed key] frame', async () => {
    const t = setup();
    const hvccRecord = buildHevcDecoderConfigurationRecord({ vps, sps, pps });
    const bridgePayload = nalusToLengthPrefixedAu([hvccRecord, key]);
    t.socket.send(
      encodeGhev(
        bridgePayload,
        GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS | GHEV_FLAG_HVCC_LENGTH_PREFIXED,
        12_345,
      ),
    );
    await tick();
    expect(t.fallback).not.toHaveBeenCalled();
    expect(t.decoder.configure).toHaveBeenCalledTimes(1);
    const firstConfig = t.decoder.configure.mock.calls[0]?.[0];
    expect(firstConfig).toMatchObject({
      description: expect.any(Uint8Array),
    });
    expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    const decodedCall = t.decoder.decode.mock.calls[0]?.[0] as unknown as { init: EncodedVideoChunkInit };
    const decodedData = decodedCall.init.data as Uint8Array;
    // Must contain only valid HEVC NALUs [VPS, SPS, PPS, IDR], never raw hvcC bytes (type 0).
    expect(parseHevcLengthPrefixedNalus(decodedData).map((n) => ((n[0] ?? 0) >> 1) & 63)).toEqual([32, 33, 34, 19]);
    t.client.stop();
  });

  it('configures optimizeForLatency: true, treats IRAP 22/23 as keyframes, and resets congested decoder on keyframe', async () => {
    const t = setup();
    const irap22 = Uint8Array.of(22 << 1, 1, 8);
    t.socket.send(au(vps, sps, pps, irap22));
    await tick();
    expect(t.decoder.configure.mock.calls[0]?.[0]).toMatchObject({ optimizeForLatency: true });
    expect(t.decoder.decode).toHaveBeenCalledTimes(1);

    // Congested queue when a fresh keyframe arrives: decoder must reset+reconfigure before decoding keyframe.
    const reset = vi.fn(() => {
      t.decoder.decodeQueueSize = 0;
      t.decoder.state = 'unconfigured';
    });
    (t.decoder as unknown as { reset: ReturnType<typeof vi.fn> }).reset = reset;
    t.decoder.decodeQueueSize = 8;
    t.socket.send(au(key));
    await tick();
    expect(reset).toHaveBeenCalledTimes(1);
    expect(t.decoder.configure).toHaveBeenCalledTimes(2);
    expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    t.client.stop();
  });

  it('handles sink.present returning false without leaking VideoFrame and closes socket even if decoder.close throws', async () => {
    const t = setup();
    t.socket.send(au(vps, sps, pps, key));
    await tick();
    const frame = { close: vi.fn(), displayWidth: 100, displayHeight: 200 } as unknown as VideoFrame;
    t.present.mockReturnValue(false);
    t.decoder.close.mockImplementation(() => {
      throw new Error('decoder close failed');
    });
    const sock = t.socket;
    t.decoder.init.output(frame);
    t.runFrame();
    expect(frame.close).toHaveBeenCalledOnce();
    expect(t.fallback).toHaveBeenCalledWith('decoder-error', expect.any(Error));
    expect(sock.close).toHaveBeenCalledOnce();
  });

  it('re-probes and decodes newer keyframe when SPS changes mid-probe instead of black-screening', async () => {
    const resolvers: Array<(v: { supported: boolean; config: VideoDecoderConfig }) => void> = [];
    let socket!: { onmessage: ((e: { data: unknown }) => void) | null; close: ReturnType<typeof vi.fn> };
    let decoder!: { decode: ReturnType<typeof vi.fn>; configure: ReturnType<typeof vi.fn>; decodeQueueSize: number; state: string; close: ReturnType<typeof vi.fn> };
    class FakeSocket {
      binaryType = ''; onmessage: ((e: { data: unknown }) => void) | null = null; onerror = null; onclose = null; onopen = null; close = vi.fn();
      constructor() { socket = this; }
    }
    class FakeDecoder {
      static isConfigSupported = vi.fn((config: VideoDecoderConfig) => new Promise<{ supported: boolean; config: VideoDecoderConfig }>((r) => { resolvers.push(r); void config; }));
      state = 'unconfigured'; decodeQueueSize = 0;
      configure = vi.fn(() => { this.state = 'configured'; });
      decode = vi.fn(() => { this.decodeQueueSize++; });
      close = vi.fn(() => { this.state = 'closed'; });
      constructor() { decoder = this; }
    }
    class FakeChunk { public init: EncodedVideoChunkInit; constructor(init: EncodedVideoChunkInit) { this.init = init; } }
    const client = createHevcStreamClient({
      url: 'ws://test', sink: { present: () => true }, onFallback: vi.fn(), maxDecodeQueueSize: 2,
      WebSocket: FakeSocket as unknown as typeof WebSocket, VideoDecoder: FakeDecoder as unknown as typeof VideoDecoder,
      EncodedVideoChunk: FakeChunk as unknown as typeof EncodedVideoChunk,
      requestAnimationFrame: () => 1, cancelAnimationFrame: () => {},
    });
    client.start();
    const sps2 = Uint8Array.of(66, 1, 2, 3);
    socket.onmessage?.({ data: au(vps, sps, pps, key) });
    // Before probe 1 finishes, rotated SPS2 + fresh keyframe arrive!
    socket.onmessage?.({ data: au(vps, sps2, pps, key) });
    while (resolvers.length > 0) {
      const r = resolvers.shift()!;
      r({ supported: true, config: { codec: 'hev1.1.6.L120.90', optimizeForLatency: true } });
      await tick();
    }
    expect(decoder).toBeDefined();
    expect(decoder.decode).toHaveBeenCalledTimes(1);
    client.stop();
  });

  it('recovers from keyframe-wait stall, decoder stall, and 320+ frame stress with zero leaked VideoFrames', async () => {
    vi.useFakeTimers();
    try {
      const sockets: FakeSocket[] = [];
      let latestDecoder!: FakeDecoder;
      let rafCb: FrameRequestCallback | null = null;
      let openFrames = 0;
      let closedFrames = 0;
      let presentedFrames = 0;
      const onReconnecting = vi.fn();
      const onFallback = vi.fn();

      class FakeSocket {
        binaryType = '';
        onmessage: ((e: { data: unknown }) => void) | null = null;
        onerror: ((e: unknown) => void) | null = null;
        onclose: ((e: unknown) => void) | null = null;
        onopen: (() => void) | null = null;
        close = vi.fn();
        constructor() { sockets.push(this); }
        send(data: ArrayBuffer) { this.onmessage?.({ data }); }
      }
      class FakeDecoder {
        public init: VideoDecoderInit;
        static isConfigSupported = vi.fn(async (config: VideoDecoderConfig) => ({ supported: true, config }));
        state = 'unconfigured';
        decodeQueueSize = 0;
        configure = vi.fn(() => { this.state = 'configured'; });
        decode = vi.fn(() => {
          openFrames++;
          const frame = {
            displayWidth: 390,
            displayHeight: 844,
            close: () => {
              openFrames--;
              closedFrames++;
            },
          } as unknown as VideoFrame;
          this.init.output(frame);
        });
        close = vi.fn(() => { this.state = 'closed'; });
        constructor(init: VideoDecoderInit) { this.init = init; latestDecoder = this; }
      }
      class FakeChunk { public init: EncodedVideoChunkInit; constructor(init: EncodedVideoChunkInit) { this.init = init; } }

      const client = createHevcStreamClient({
        url: 'ws://test/stream.hevc',
        sink: { present: () => { presentedFrames++; return true; } },
        onFallback,
        onReconnecting,
        keyframeWaitTimeoutMs: 1_000,
        decoderStallTimeoutMs: 1_000,
        WebSocket: FakeSocket as unknown as typeof WebSocket,
        VideoDecoder: FakeDecoder as unknown as typeof VideoDecoder,
        EncodedVideoChunk: FakeChunk as unknown as typeof EncodedVideoChunk,
        requestAnimationFrame: (cb) => { rafCb = cb; return 1; },
        cancelAnimationFrame: () => { rafCb = null; },
      });
      client.start();
      expect(sockets).toHaveLength(1);

      // 1. Feed 160 frames (keyframe + 159 deltas), flushing rAF periodically to exercise mailbox coalescing.
      sockets[0]!.send(au(vps, sps, pps, key));
      await tick();
      for (let i = 0; i < 159; i++) {
        sockets[0]!.send(au(delta));
        if (i % 3 === 0 && rafCb) {
          const cb = rafCb as unknown as FrameRequestCallback; rafCb = null; cb(i * 16);
        }
      }
      await tick();
      if (rafCb) { const cb = rafCb as unknown as FrameRequestCallback; rafCb = null; cb(9999); }
      expect(openFrames).toBe(0);
      expect(closedFrames).toBe(160);
      expect(presentedFrames).toBeGreaterThan(40);

      // 2. Inject GHEV discontinuity with no subsequent IDR -> keyframeWaitTimeoutMs must reconnect automatically!
      sockets[0]!.send(encodeGhev(nalusToAnnexBAu([delta]), GHEV_FLAG_DISCONTINUITY, 500_000));
      await tick();
      vi.advanceTimersByTime(1_000); // keyframeWaitTimeoutMs triggers reconnect
      expect(onReconnecting).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(500); // initial reconnect backoff
      expect(sockets).toHaveLength(2);
      expect(onFallback).not.toHaveBeenCalled();

      // 3. Inject transient VideoDecoder error on socket 2 -> bounded recovery via reconnect instead of permanent stop.
      sockets[1]!.send(au(vps, sps, pps, key));
      await tick();
      latestDecoder.init.error(new DOMException('transient hardware decode error'));
      expect(onReconnecting).toHaveBeenCalledTimes(2);
      // The first outage was seconds ago: a few frames do not start the retry budget over.
      vi.advanceTimersByTime(1000);
      expect(sockets).toHaveLength(3);

      // 4. Feed another 160 frames on socket 3 -> continuous decoding, 0 leaked VideoFrames.
      sockets[2]!.send(au(vps, sps, pps, key));
      await tick();
      for (let i = 0; i < 159; i++) {
        sockets[2]!.send(au(delta));
        if (i % 2 === 0 && rafCb) {
          const cb = rafCb as unknown as FrameRequestCallback; rafCb = null; cb(i * 16);
        }
      }
      await tick();
      if (rafCb) { const cb = rafCb as unknown as FrameRequestCallback; rafCb = null; cb(19999); }
      expect(closedFrames).toBe(321);
      expect(openFrames).toBe(0);

      // 5. Simulate silent VideoDecoder stall (decode called without output) -> decoderStallTimeoutMs reconnects.
      latestDecoder.decode.mockImplementationOnce(() => { /* no output emitted */ });
      sockets[2]!.send(au(delta));
      await tick();
      vi.advanceTimersByTime(1_000);
      expect(onReconnecting).toHaveBeenCalledTimes(3);
      vi.advanceTimersByTime(2000);
      expect(sockets).toHaveLength(4);

      client.stop();
      expect(openFrames).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it('decodes PFWS v1 + GHEV frames end-to-end and ignores malformed PFWS packets without configuring decoder', async () => {
    const t = setup();
    const badVer = encodePfws(new Uint8Array(au(vps, sps, pps, key)), 2);
    t.socket.send(badVer);
    await tick();
    expect(t.decoder).toBeUndefined();

    const ghevKey = new Uint8Array(
      encodeGhev(
        nalusToLengthPrefixedAu([vps, sps, pps, key]),
        GHEV_FLAG_KEYFRAME | GHEV_FLAG_HAS_PARAM_SETS | GHEV_FLAG_HVCC_LENGTH_PREFIXED,
        12_000,
      ),
    );
    t.socket.send(encodePfws(ghevKey, 1, 0, 9n));
    await tick();
    expect(t.decoder.configure).toHaveBeenCalledTimes(1);
    expect(t.decoder.decode).toHaveBeenCalledTimes(1);
    t.client.stop();
  });

  it('serializes ArrayBuffer frames behind queued Blob frames so ArrayBuffers cannot overtake Blobs', async () => {
    const t = setup();
    let resolveBlob!: (buf: ArrayBuffer) => void;
    const keyBlob = new Blob();
    keyBlob.arrayBuffer = () =>
      new Promise<ArrayBuffer>((resolve) => {
        resolveBlob = resolve;
      });

    // Blob keyframe arrives first, followed immediately by an ArrayBuffer delta before Blob resolves.
    t.socket.send(keyBlob);
    t.socket.send(au(delta));
    await tick();
    // Delta must wait behind the queued Blob rather than running early and being dropped.
    expect(t.decoder).toBeUndefined();

    resolveBlob(au(vps, sps, pps, key));
    await tick();
    expect(t.decoder.decode).toHaveBeenCalledTimes(2);
    expect(
      t.decoder.decode.mock.calls.map((c) => (c[0] as { init: EncodedVideoChunkInit }).init.type),
    ).toEqual(['key', 'delta']);
    t.client.stop();
  });

  it('arms firstFrameTimer on connect() handshake stall and keyframeWaitTimer when VCL arrives before SPS/PPS', async () => {
    vi.useFakeTimers();
    try {
      const sockets: FakeSocket[] = [];
      const onReconnecting = vi.fn();
      class FakeSocket {
        binaryType = '';
        onmessage: ((e: { data: unknown }) => void) | null = null;
        onerror: ((e: unknown) => void) | null = null;
        onclose: ((e: unknown) => void) | null = null;
        onopen: (() => void) | null = null;
        close = vi.fn();
        constructor() { sockets.push(this); }
      }
      class FakeDecoder {
        static isConfigSupported = vi.fn(async (config: VideoDecoderConfig) => ({ supported: true, config }));
        state = 'unconfigured';
        decodeQueueSize = 0;
        configure = vi.fn(() => { this.state = 'configured'; });
        decode = vi.fn();
        close = vi.fn(() => { this.state = 'closed'; });
      }
      class FakeChunk { public init: EncodedVideoChunkInit; constructor(init: EncodedVideoChunkInit) { this.init = init; } }

      const client = createHevcStreamClient({
        url: 'ws://test/stream.hevc',
        sink: { present: () => true },
        onFallback: vi.fn(),
        onReconnecting,
        firstFrameTimeoutMs: 2_000,
        keyframeWaitTimeoutMs: 1_000,
        WebSocket: FakeSocket as unknown as typeof WebSocket,
        VideoDecoder: FakeDecoder as unknown as typeof VideoDecoder,
        EncodedVideoChunk: FakeChunk as unknown as typeof EncodedVideoChunk,
        requestAnimationFrame: () => 1,
        cancelAnimationFrame: () => {},
      });
      client.start();
      expect(sockets).toHaveLength(1);

      // 1. Socket never fires onopen -> firstFrameTimeoutMs armed in connect() must still trigger reconnect.
      vi.advanceTimersByTime(1_999);
      expect(onReconnecting).toHaveBeenCalledTimes(0);
      vi.advanceTimersByTime(1);
      expect(onReconnecting).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(500);
      expect(sockets).toHaveLength(2);

      // 2. VCL delta arrives without SPS/PPS -> keyframeWaitTimeoutMs must trigger reconnect cleanly.
      sockets[1]!.onmessage?.({ data: au(delta) });
      await tick();
      vi.advanceTimersByTime(999);
      expect(onReconnecting).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(1);
      expect(onReconnecting).toHaveBeenCalledTimes(2);

      // 3. stop() clears timers cleanly.
      client.stop();
      vi.advanceTimersByTime(30_000);
      expect(sockets).toHaveLength(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('toggles preferAnnexB across reconnect attempts when hvcc decoder stalls with 0 decoded frames', async () => {
    vi.useFakeTimers();
    try {
      const sockets: FakeSocket[] = [];
      const configuredConfigs: VideoDecoderConfig[] = [];
      const decodedPayloads: Uint8Array[] = [];
      const onReconnecting = vi.fn();

      class FakeSocket {
        binaryType = '';
        onmessage: ((e: { data: unknown }) => void) | null = null;
        onerror: ((e: unknown) => void) | null = null;
        onclose: ((e: unknown) => void) | null = null;
        onopen: (() => void) | null = null;
        close = vi.fn();
        constructor() { sockets.push(this); }
        send(data: ArrayBuffer) { this.onmessage?.({ data }); }
      }
      class FakeDecoder {
        static isConfigSupported = vi.fn(async (config: VideoDecoderConfig) => ({ supported: true, config }));
        state = 'unconfigured';
        decodeQueueSize = 0;
        configure = vi.fn((config: VideoDecoderConfig) => {
          configuredConfigs.push(config);
          this.state = 'configured';
        });
        decode = vi.fn((chunk: { init: EncodedVideoChunkInit }) => {
          decodedPayloads.push(chunk.init.data as Uint8Array);
          // Emit 0 frames to simulate hardware decoder stall.
        });
        close = vi.fn(() => { this.state = 'closed'; });
      }
      class FakeChunk { public init: EncodedVideoChunkInit; constructor(init: EncodedVideoChunkInit) { this.init = init; } }

      const client = createHevcStreamClient({
        url: 'ws://test/stream.hevc',
        sink: { present: () => true },
        onFallback: vi.fn(),
        onReconnecting,
        decoderStallTimeoutMs: 1_000,
        firstFrameTimeoutMs: 2_500,
        WebSocket: FakeSocket as unknown as typeof WebSocket,
        VideoDecoder: FakeDecoder as unknown as typeof VideoDecoder,
        EncodedVideoChunk: FakeChunk as unknown as typeof EncodedVideoChunk,
        requestAnimationFrame: () => 1,
        cancelAnimationFrame: () => {},
      });
      client.start();

      // Attempt 1: defaults to hvcc (description present). Stalls with 0 decoded frames.
      sockets[0]!.send(au(vps, sps, pps, key));
      await tick();
      expect(configuredConfigs).toHaveLength(1);
      expect(configuredConfigs[0]!.description).toBeInstanceOf(Uint8Array);
      expect(Array.from(decodedPayloads[0]!.slice(0, 4))).toEqual([0, 0, 0, 3]);

      vi.advanceTimersByTime(1_000); // decoderStallTimeoutMs triggers reconnect & toggles preferAnnexB -> true
      expect(onReconnecting).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(500);
      expect(sockets).toHaveLength(2);

      // Attempt 2: preferAnnexB === true -> configures Annex-B (no description) and sends start-code prefixed AU.
      sockets[1]!.send(au(vps, sps, pps, key));
      await tick();
      expect(configuredConfigs).toHaveLength(2);
      expect(configuredConfigs[1]!.description).toBeUndefined();
      expect(Array.from(decodedPayloads[1]!.slice(0, 4))).toEqual([0, 0, 0, 1]);

      // Disable decoderStallTimeoutMs path via a fresh client to prove firstFrameTimeoutMs also toggles preferAnnexB.
      client.stop();
      sockets.length = 0;
      configuredConfigs.length = 0;

      const client2 = createHevcStreamClient({
        url: 'ws://test/stream.hevc',
        sink: { present: () => true },
        onFallback: vi.fn(),
        onReconnecting,
        decoderStallTimeoutMs: 0,
        firstFrameTimeoutMs: 1_500,
        WebSocket: FakeSocket as unknown as typeof WebSocket,
        VideoDecoder: FakeDecoder as unknown as typeof VideoDecoder,
        EncodedVideoChunk: FakeChunk as unknown as typeof EncodedVideoChunk,
        requestAnimationFrame: () => 1,
        cancelAnimationFrame: () => {},
      });
      client2.start();
      sockets[0]!.send(au(vps, sps, pps, key));
      await tick();
      expect(configuredConfigs[0]!.description).toBeInstanceOf(Uint8Array);

      vi.advanceTimersByTime(1_500); // firstFrameTimeoutMs with fed hvcc frames toggles preferAnnexB -> true
      vi.advanceTimersByTime(500);
      sockets[1]!.send(au(vps, sps, pps, key));
      await tick();
      expect(configuredConfigs[1]!.description).toBeUndefined();
      client2.stop();
    } finally {
      vi.useRealTimers();
    }
  });
});
