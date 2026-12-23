import type { DeviceFrameSink } from './frame';

export const HEVC_NAL_VPS = 32;
export const HEVC_NAL_SPS = 33;
export const HEVC_NAL_PPS = 34;

export const PFWS_MAGIC = [0x50, 0x46, 0x57, 0x53] as const;
export const PFWS_HEADER_BYTES = 16;
export const PFWS_VERSION = 1;

export const GHEV_MAGIC = [0x47, 0x48, 0x45, 0x56] as const;
export const GHEV_HEADER_BYTES = 16;
export const GHEV_VERSION = 1;
export const GHEV_FLAG_KEYFRAME = 1;
export const GHEV_FLAG_HAS_PARAM_SETS = 2;
export const GHEV_FLAG_DISCONTINUITY = 4;
export const GHEV_FLAG_HVCC_LENGTH_PREFIXED = 8;

/**
 * Unwrap a 16-byte PFWS v1 frame envelope:
 * [magic: "PFWS"][version: u8 = 1][flags: u8][reserved: u16][control_epoch: u64 BE][payload...]
 * Returns `null` if the header is truncated, has zero payload bytes, or carries an unsupported version.
 */
export function unwrapPfwsFrame(packet: Uint8Array): Uint8Array | null {
  if (
    packet.length < 4 ||
    packet[0] !== PFWS_MAGIC[0] ||
    packet[1] !== PFWS_MAGIC[1] ||
    packet[2] !== PFWS_MAGIC[2] ||
    packet[3] !== PFWS_MAGIC[3]
  ) {
    return null;
  }
  if (packet.length <= PFWS_HEADER_BYTES || packet[4] !== PFWS_VERSION) {
    return null;
  }
  return packet.subarray(PFWS_HEADER_BYTES);
}

export interface GhevFrame {
  readonly version: number;
  readonly flags: number;
  readonly timestampUs: number;
  readonly isKeyframe: boolean;
  readonly hasParamSets: boolean;
  readonly discontinuity: boolean;
  readonly hvccLengthPrefixed: boolean;
  readonly payload: Uint8Array;
}

export function parseGhevFrame(packet: Uint8Array): GhevFrame | null {
  if (
    packet.length < GHEV_HEADER_BYTES ||
    packet[0] !== GHEV_MAGIC[0] ||
    packet[1] !== GHEV_MAGIC[1] ||
    packet[2] !== GHEV_MAGIC[2] ||
    packet[3] !== GHEV_MAGIC[3]
  ) {
    return null;
  }
  const version = packet[4] ?? 0;
  if (version !== GHEV_VERSION) return null;
  const flags = packet[5] ?? 0;
  const view = new DataView(packet.buffer, packet.byteOffset, packet.byteLength);
  const timestampUs = view.getUint32(8) * 2 ** 32 + view.getUint32(12);
  return {
    version,
    flags,
    timestampUs,
    isKeyframe: (flags & GHEV_FLAG_KEYFRAME) !== 0,
    hasParamSets: (flags & GHEV_FLAG_HAS_PARAM_SETS) !== 0,
    discontinuity: (flags & GHEV_FLAG_DISCONTINUITY) !== 0,
    hvccLengthPrefixed: (flags & GHEV_FLAG_HVCC_LENGTH_PREFIXED) !== 0,
    payload: packet.subarray(GHEV_HEADER_BYTES),
  };
}

export function parseHevcLengthPrefixedNalus(data: Uint8Array): Uint8Array[] {
  const nalus: Uint8Array[] = [];
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  let offset = 0;
  while (offset < data.length) {
    if (offset + 4 > data.length) return [];
    const length = view.getUint32(offset);
    offset += 4;
    if (length === 0 || offset + length > data.length) return [];
    nalus.push(data.subarray(offset, offset + length));
    offset += length;
  }
  return nalus;
}

/**
 * Parse VPS/SPS/PPS parameter-set NALUs from an ISO/IEC 14496-15
 * `HEVCDecoderConfigurationRecord` (`hvcC`) payload.
 * Returns `null` unless `record` is a valid 4-byte-length-prefixed `hvcC`
 * record whose `numOfArrays` layout consumes `record.length` exactly and
 * yields at least one parameter-set NALU.
 */
export function parseHevcDecoderConfigurationRecordNalus(record: Uint8Array): Uint8Array[] | null {
  if (record.length < 23 || record[0] !== 1 || ((record[21] ?? 0) & 3) !== 3) {
    return null;
  }
  const numOfArrays = record[22] ?? 0;
  if (numOfArrays === 0) return null;

  const view = new DataView(record.buffer, record.byteOffset, record.byteLength);
  const extracted: Uint8Array[] = [];
  let offset = 23;
  for (let i = 0; i < numOfArrays; i++) {
    if (offset + 3 > record.length) return null;
    const declaredType = (record[offset] ?? 0) & 0x3f;
    const numNalus = view.getUint16(offset + 1);
    offset += 3;
    for (let j = 0; j < numNalus; j++) {
      if (offset + 2 > record.length) return null;
      const naluLength = view.getUint16(offset);
      offset += 2;
      if (naluLength === 0 || offset + naluLength > record.length) return null;
      const nalu = record.subarray(offset, offset + naluLength);
      const actualType = ((nalu[0] ?? 0) >> 1) & 63;
      if (actualType !== declaredType) return null;
      if (
        declaredType === HEVC_NAL_VPS ||
        declaredType === HEVC_NAL_SPS ||
        declaredType === HEVC_NAL_PPS
      ) {
        extracted.push(nalu);
      }
      offset += naluLength;
    }
  }
  if (offset !== record.length || extracted.length === 0) return null;
  return extracted;
}

export function extractHevcNalus(bytes: Uint8Array): {
  readonly nalus: Uint8Array[];
  readonly timestampUs?: number;
  readonly discontinuity?: boolean;
} {
  const hasPfwsPrefix =
    bytes.length >= 4 &&
    bytes[0] === PFWS_MAGIC[0] &&
    bytes[1] === PFWS_MAGIC[1] &&
    bytes[2] === PFWS_MAGIC[2] &&
    bytes[3] === PFWS_MAGIC[3];
  if (hasPfwsPrefix) {
    const unwrapped = unwrapPfwsFrame(bytes);
    if (!unwrapped) return { nalus: [] };
    bytes = unwrapped;
  }
  const hasGhevPrefix =
    bytes.length >= 4 &&
    bytes[0] === GHEV_MAGIC[0] &&
    bytes[1] === GHEV_MAGIC[1] &&
    bytes[2] === GHEV_MAGIC[2] &&
    bytes[3] === GHEV_MAGIC[3];
  if (hasGhevPrefix) {
    const ghev = parseGhevFrame(bytes);
    if (!ghev) return { nalus: [] };
    let resolved: Uint8Array[];
    if (ghev.hvccLengthPrefixed) {
      const lengthPrefixed = parseHevcLengthPrefixedNalus(ghev.payload);
      if (lengthPrefixed.length > 0) {
        const first = lengthPrefixed[0];
        const hvccParamSets =
          ghev.hasParamSets && first
            ? parseHevcDecoderConfigurationRecordNalus(first)
            : null;
        if (hvccParamSets) {
          const rest = lengthPrefixed.slice(1);
          const restParamTypes = new Set<number>(
            rest
              .map((n) => ((n[0] ?? 0) >> 1) & 63)
              .filter(
                (t) => t === HEVC_NAL_VPS || t === HEVC_NAL_SPS || t === HEVC_NAL_PPS,
              ),
          );
          const missingParamSets = hvccParamSets.filter(
            (n) => !restParamTypes.has(((n[0] ?? 0) >> 1) & 63),
          );
          resolved = [...missingParamSets, ...rest];
        } else {
          resolved = lengthPrefixed;
        }
      } else {
        resolved = parseHevcAnnexBNalus(ghev.payload);
      }
    } else {
      const annexb = parseHevcAnnexBNalus(ghev.payload);
      resolved = annexb.length > 0 ? annexb : parseHevcLengthPrefixedNalus(ghev.payload);
    }
    return {
      nalus: resolved,
      timestampUs: ghev.timestampUs,
      discontinuity: ghev.discontinuity,
    };
  }
  return { nalus: parseHevcAnnexBNalus(bytes) };
}

export function parseDisplayServiceFrame(packet: Uint8Array): { messageType: number; payload: Uint8Array } | null {
  if (packet.length < 5) return null;
  const length = new DataView(packet.buffer, packet.byteOffset, packet.byteLength).getUint32(0);
  const messageType = packet[4];
  if (messageType === undefined || length < 1 || length + 4 > packet.length) return null;
  return { messageType, payload: packet.subarray(5, 4 + length) };
}

export function parseHevcAnnexBNalus(data: Uint8Array): Uint8Array[] {
  const starts: { start: number; end: number }[] = [];
  for (let i = 0; i + 2 < data.length; i++) {
    if (data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1) {
      const start = i > 0 && data[i - 1] === 0 ? i - 1 : i;
      starts.push({ start, end: i + 3 });
      i += 2;
    }
  }
  return starts.flatMap((s, i) => {
    let end = starts[i + 1]?.start ?? data.length;
    while (end > s.end && data[end - 1] === 0) end--;
    return end > s.end ? [data.subarray(s.end, end)] : [];
  });
}

export function removeEmulationPreventionBytes(nalu: Uint8Array): Uint8Array {
  const result: number[] = [];
  let zeros = 0;
  for (let i = 0; i < nalu.length; i++) {
    const b = nalu[i] ?? 0;
    const next = nalu[i + 1];
    if (zeros >= 2 && b === 3 && next !== undefined && next <= 3) { zeros = 0; continue; }
    result.push(b);
    zeros = b === 0 ? zeros + 1 : 0;
  }
  return Uint8Array.from(result);
}

export interface HevcProfileTierLevel {
  profileSpace: number; tierFlag: number; profileIdc: number; compatibilityFlags: number;
  constraintBytes: Uint8Array; levelIdc: number; chromaFormatIdc: number;
  bitDepthLumaMinus8: number; bitDepthChromaMinus8: number;
  maxSubLayersMinus1: number; temporalIdNested: number;
}

export function parseHevcSpsProfileTierLevel(sps: Uint8Array): HevcProfileTierLevel {
  const defaults: HevcProfileTierLevel = { profileSpace: 0, tierFlag: 0, profileIdc: 1, compatibilityFlags: 0x60000000, constraintBytes: Uint8Array.of(0x90, 0, 0, 0, 0, 0), levelIdc: 120, chromaFormatIdc: 1, bitDepthLumaMinus8: 0, bitDepthChromaMinus8: 0, maxSubLayersMinus1: 0, temporalIdNested: 1 };
  const bytes = removeEmulationPreventionBytes(sps.subarray(2));
  let pos = 0;
  const bits = (count: number): number => {
    if (pos + count > bytes.length * 8) throw new Error('Truncated SPS');
    let value = 0;
    while (count-- > 0) { value = value * 2 + (((bytes[pos >> 3] ?? 0) >> (7 - (pos & 7))) & 1); pos++; }
    return value;
  };
  const ue = (): number => { let n = 0; while (bits(1) === 0) { if (++n > 30) throw new Error('Invalid Exp-Golomb'); } return 2 ** n - 1 + bits(n); };
  try {
    bits(4); const maxSubLayersMinus1 = bits(3); const temporalIdNested = bits(1);
    const profileSpace = bits(2), tierFlag = bits(1), profileIdc = bits(5);
    const compatibilityFlags = bits(32);
    const constraintBytes = Uint8Array.from({ length: 6 }, () => bits(8));
    const levelIdc = bits(8);
    Object.assign(defaults, { maxSubLayersMinus1, temporalIdNested, profileSpace, tierFlag, profileIdc, compatibilityFlags, constraintBytes, levelIdc });
    const flags: [number, number][] = [];
    for (let i = 0; i < maxSubLayersMinus1; i++) flags.push([bits(1), bits(1)]);
    if (maxSubLayersMinus1) for (let i = maxSubLayersMinus1; i < 8; i++) bits(2);
    for (const [profile, level] of flags) { if (profile) { bits(32); bits(32); bits(24); } if (level) bits(8); }
    ue(); const chromaFormatIdc = ue(); if (chromaFormatIdc === 3) bits(1);
    ue(); ue(); if (bits(1)) { ue(); ue(); ue(); ue(); }
    const bitDepthLumaMinus8 = ue(), bitDepthChromaMinus8 = ue();
    Object.assign(defaults, { chromaFormatIdc, bitDepthLumaMinus8, bitDepthChromaMinus8 });
  } catch { /* Minimal SPS retains the fields parsed so far and conservative defaults. */ }
  return defaults;
}

export function formatHevcCodecString(ptl: HevcProfileTierLevel, prefix: 'hev1' | 'hvc1' = 'hev1'): string {
  let reversed = 0, value = ptl.compatibilityFlags >>> 0;
  for (let i = 0; i < 32; i++) { reversed = ((reversed << 1) | (value & 1)) >>> 0; value >>>= 1; }
  const constraints = Array.from(ptl.constraintBytes);
  while (constraints.length && constraints[constraints.length - 1] === 0) constraints.pop();
  const suffix = constraints.map((b) => b.toString(16).toUpperCase().padStart(2, '0')).join('.');
  return `${prefix}.${['', 'A', 'B', 'C'][ptl.profileSpace]}${ptl.profileIdc}.${reversed.toString(16).toUpperCase()}.${ptl.tierFlag ? 'H' : 'L'}${ptl.levelIdc}${suffix ? '.' + suffix : ''}`;
}

export function buildHevcDecoderConfigurationRecord({ vps, sps, pps }: { vps: Uint8Array; sps: Uint8Array; pps: Uint8Array }): Uint8Array<ArrayBuffer> {
  const p = parseHevcSpsProfileTierLevel(sps), arrays = [[32, vps], [33, sps], [34, pps]] as const;
  if (arrays.some(([, n]) => n.length > 65535)) throw new Error('HEVC parameter set too large');
  const out = new Uint8Array(23 + arrays.reduce((n, [, a]) => n + 5 + a.length, 0));
  const view = new DataView(out.buffer);
  out[0] = 1; out[1] = (p.profileSpace << 6) | (p.tierFlag << 5) | p.profileIdc;
  view.setUint32(2, p.compatibilityFlags); out.set(p.constraintBytes, 6); out[12] = p.levelIdc;
  out[13] = 0xf0; out[14] = 0; out[15] = 0xfc; out[16] = 0xfc | (p.chromaFormatIdc & 3);
  out[17] = 0xf8 | (p.bitDepthLumaMinus8 & 7); out[18] = 0xf8 | (p.bitDepthChromaMinus8 & 7);
  out[21] = (((p.maxSubLayersMinus1 + 1) & 7) << 3) | ((p.temporalIdNested & 1) << 2) | 3; out[22] = 3;
  let offset = 23;
  for (const [type, nalu] of arrays) { out[offset] = type; view.setUint16(offset + 1, 1); view.setUint16(offset + 3, nalu.length); out.set(nalu, offset + 5); offset += 5 + nalu.length; }
  return out;
}

function joinNalus(nalus: ReadonlyArray<Uint8Array>, annexb: boolean): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(nalus.reduce((n, a) => n + 4 + a.length, 0)); const view = new DataView(out.buffer); let offset = 0;
  for (const nalu of nalus) { view.setUint32(offset, annexb ? 1 : nalu.length); out.set(nalu, offset + 4); offset += 4 + nalu.length; }
  return out;
}
export const nalusToLengthPrefixedAu = (nalus: ReadonlyArray<Uint8Array>): Uint8Array<ArrayBuffer> => joinNalus(nalus, false);
export const nalusToAnnexBAu = (nalus: ReadonlyArray<Uint8Array>): Uint8Array<ArrayBuffer> => joinNalus(nalus, true);

export async function probeHevcDecoderConfig(params: {
  vps?: Uint8Array | undefined;
  sps: Uint8Array;
  pps: Uint8Array;
  preferAnnexB?: boolean | undefined;
  VideoDecoder?: typeof VideoDecoder | undefined;
}): Promise<{ config: VideoDecoderConfig; format: 'hvcc' | 'annexb' } | null> {
  const Decoder = params.VideoDecoder ?? globalThis.VideoDecoder;
  if (!Decoder || typeof Decoder.isConfigSupported !== 'function') return null;
  const codec = formatHevcCodecString(parseHevcSpsProfileTierLevel(params.sps));
  const candidates: { config: VideoDecoderConfig; format: 'hvcc' | 'annexb' }[] = [];
  const hvccDescription = params.vps
    ? buildHevcDecoderConfigurationRecord({ vps: params.vps, sps: params.sps, pps: params.pps })
    : undefined;
  const pushHvccCandidates = (optimizeForLatency: boolean) => {
    if (!hvccDescription) return;
    for (const hardwareAcceleration of ['prefer-hardware', 'no-preference'] as const) {
      candidates.push({
        config: {
          codec,
          description: hvccDescription,
          hardwareAcceleration,
          ...(optimizeForLatency ? { optimizeForLatency: true } : {}),
        },
        format: 'hvcc',
      });
    }
  };
  const pushAnnexBCandidates = (optimizeForLatency: boolean) => {
    for (const name of new Set([codec, 'hev1.1.6.L120.90', 'hev1.1.6.L150.90', 'hvc1.1.6.L120.90'])) {
      for (const hardwareAcceleration of ['prefer-hardware', 'no-preference'] as const) {
        candidates.push({
          config: {
            codec: name,
            hardwareAcceleration,
            ...(optimizeForLatency ? { optimizeForLatency: true } : {}),
          },
          format: 'annexb',
        });
      }
    }
  };
  if (params.preferAnnexB) {
    for (const optimizeForLatency of [true, false] as const) pushAnnexBCandidates(optimizeForLatency);
    for (const optimizeForLatency of [true, false] as const) pushHvccCandidates(optimizeForLatency);
  } else {
    for (const optimizeForLatency of [true, false] as const) {
      pushHvccCandidates(optimizeForLatency);
      pushAnnexBCandidates(optimizeForLatency);
    }
  }
  for (const candidate of candidates) {
    try {
      if ((await Decoder.isConfigSupported(candidate.config)).supported) return candidate;
    } catch { /* Try the next advertised format. */ }
  }
  return null;
}

/** 'retry': a few quick attempts, then slow ones. 'slow': slow attempts from now on. 'stop': none. */
export type HevcErrorDecision = 'retry' | 'slow' | 'stop';

const SOCKET_RETRY_LIMIT = 8;
const STOP_RETRY_LIMIT = 3;
const SLOW_RETRY_MS = [15_000, 30_000, 60_000] as const;
/** Retry budgets start over only after video ran this long, so one frame per connection cannot retry forever. */
const HEALTHY_VIDEO_MS = 30_000;
const FIRST_PICTURE_LIMIT_MS = 5_000;
const LOST_PICTURE_LIMIT_MS = 15_000;

export interface HevcStreamOptions {
  url: string; sink: DeviceFrameSink; onFallback: (reason: 'unsupported' | 'decoder-error', detail?: unknown) => void;
  /** Optional notification on transient socket reconnect attempts before bounded retries exhaust. `opened`: the lost socket had opened, so its ticket was accepted. */
  onReconnecting?: (attempt: number, detail?: unknown, opened?: boolean) => void;
  /** A JSON text frame {ok:false, code, message} from the bridge. The answer decides what happens next; without one the stream stops. */
  onStreamError?: (error: { code: string; message: string }) => HevcErrorDecision | void;
  /** No live picture for too long or no retries left: show something else. Live video keeps trying slowly, and its next frame ends the outage. Sent once per outage. */
  onDegraded?: () => void;
  framing?: 'annexb' | 'display-service'; videoMessageType?: number; onMessage?: (type: number, payload: Uint8Array) => void;
  maxDecodeQueueSize?: number;
  /** Reconnect if waiting for an IDR keyframe exceeds this many milliseconds (default 3000; 0 disables). */
  keyframeWaitTimeoutMs?: number;
  /** Reconnect if chunks are fed to VideoDecoder without output for this many milliseconds (default 3000; 0 disables). */
  decoderStallTimeoutMs?: number;
  /** Reconnect if no frame is decoded after opening the socket within this many milliseconds (default 12000; 0 disables). */
  firstFrameTimeoutMs?: number;
  WebSocket?: typeof WebSocket; VideoDecoder?: typeof VideoDecoder; EncodedVideoChunk?: typeof EncodedVideoChunk;
  requestAnimationFrame?: typeof requestAnimationFrame; cancelAnimationFrame?: typeof cancelAnimationFrame;
}
export interface HevcStreamClient {
  readonly start: () => void;
  readonly stop: () => void;
  readonly dispose: () => void;
}

export function createHevcStreamClient(options: HevcStreamOptions): HevcStreamClient {
  let generation = 0, active = false, wanted = false, listening = false, socket: WebSocket | null = null, decoder: VideoDecoder | null = null;
  let pending: VideoFrame | null = null, raf: number | null = null, needsKeyframe = true, dirty = true, configuring = false, timestamp = 0;
  let vps: Uint8Array | undefined, sps: Uint8Array | undefined, pps: Uint8Array | undefined;
  let format: 'hvcc' | 'annexb' = 'annexb', parameterRevision = 0, decoderEpoch = 0;
  let lastConfig: VideoDecoderConfig | null = null;
  let retryTimer: ReturnType<typeof setTimeout> | null = null, retryAttempts = 0;
  let keyframeWaitTimer: ReturnType<typeof setTimeout> | null = null;
  let decoderStallTimer: ReturnType<typeof setTimeout> | null = null;
  let firstFrameTimer: ReturnType<typeof setTimeout> | null = null;
  let degradeTimer: ReturnType<typeof setTimeout> | null = null;
  let degraded = false, hadPicture = false, opened = false, stopAttempts = 0, slowAttempts = 0;
  let pictureSince: number | null = null;
  let hasDecodedFrame = false;
  let fedFramesCount = 0;
  let preferAnnexB = false;
  let probeBuffer: Array<{ readonly key: boolean; readonly nalus: Uint8Array[] }> = [];
  let probeOverflowed = false;
  let consumeChain: Promise<void> = Promise.resolve();
  let pendingQueuedFrames = 0;
  const request = options.requestAnimationFrame ?? globalThis.requestAnimationFrame;
  const cancel = options.cancelAnimationFrame ?? globalThis.cancelAnimationFrame;
  const maxQueue = () => Math.max(1, options.maxDecodeQueueSize ?? 8);
  const keyframeWaitMs = () => options.keyframeWaitTimeoutMs ?? 3_000;
  const decoderStallMs = () => options.decoderStallTimeoutMs ?? 3_000;
  const firstFrameMs = () => options.firstFrameTimeoutMs ?? 16_000;
  const clearWatchdogs = () => {
    if (keyframeWaitTimer !== null) { clearTimeout(keyframeWaitTimer); keyframeWaitTimer = null; }
    if (decoderStallTimer !== null) { clearTimeout(decoderStallTimer); decoderStallTimer = null; }
    if (firstFrameTimer !== null) { clearTimeout(firstFrameTimer); firstFrameTimer = null; }
  };
  const clearKeyframeWaitTimer = () => {
    if (keyframeWaitTimer !== null) { clearTimeout(keyframeWaitTimer); keyframeWaitTimer = null; }
  };
  const clearDecoderStallTimer = () => {
    if (decoderStallTimer !== null) { clearTimeout(decoderStallTimer); decoderStallTimer = null; }
  };
  const armKeyframeWaitTimer = (token: number) => {
    const ms = keyframeWaitMs();
    if (ms <= 0 || keyframeWaitTimer !== null || !active || generation !== token) return;
    keyframeWaitTimer = setTimeout(() => {
      keyframeWaitTimer = null;
      if (active && generation === token && needsKeyframe) {
        reconnect(new Error('Timed out waiting for HEVC keyframe'), token);
      }
    }, ms);
  };
  const armDecoderStallTimer = (token: number) => {
    const ms = decoderStallMs();
    if (ms <= 0 || decoderStallTimer !== null || !active || generation !== token) return;
    decoderStallTimer = setTimeout(() => {
      decoderStallTimer = null;
      if (active && generation === token) {
        reconnect(new Error('HEVC VideoDecoder stalled without emitting frames'), token);
      }
    }, ms);
  };
  const armFirstFrameTimer = (token: number) => {
    const ms = firstFrameMs();
    if (ms <= 0 || firstFrameTimer !== null || hasDecodedFrame || !active || generation !== token) return;
    firstFrameTimer = setTimeout(() => {
      firstFrameTimer = null;
      if (active && generation === token && !hasDecodedFrame) {
        reconnect(new Error('Timed out waiting for first HEVC video frame'), token);
      }
    }, ms);
  };
  const clearPendingFrame = () => {
    if (raf !== null) {
      try { cancel?.(raf); } catch { /* ignore */ }
      raf = null;
    }
    if (pending) {
      try { pending.close(); } catch { /* ignore */ }
      pending = null;
    }
  };
  const teardown = () => {
    active = false; generation++; decoderEpoch++; configuring = false;
    hasDecodedFrame = false;
    fedFramesCount = 0;
    consumeChain = Promise.resolve();
    pendingQueuedFrames = 0;
    clearWatchdogs();
    probeBuffer = []; probeOverflowed = false;
    lastConfig = null; timestamp = 0;
    clearPendingFrame();
    const prevDecoder = decoder;
    decoder = null;
    if (prevDecoder && prevDecoder.state !== 'closed') {
      try { prevDecoder.close(); } catch { /* ensure socket closes even if decoder.close() throws */ }
    }
    if (socket) { socket.onmessage = null; socket.onerror = null; socket.onclose = null; socket.onopen = null; try { socket.close(); } catch { /* ignore */ } socket = null; }
    vps = sps = pps = undefined; needsKeyframe = true; dirty = true;
  };
  const clearDegradeTimer = () => { if (degradeTimer !== null) clearTimeout(degradeTimer); degradeTimer = null; };
  const resetBudgets = () => { retryAttempts = 0; stopAttempts = 0; slowAttempts = 0; };
  const degrade = () => {
    if (degraded || !options.onDegraded) return;
    degraded = true;
    clearDegradeTimer();
    options.onDegraded();
  };
  /** Runs from the start of an outage across its reconnects, until a frame is decoded. */
  const armDegradeTimer = () => {
    if (!options.onDegraded || degraded || degradeTimer !== null) return;
    degradeTimer = setTimeout(() => { degradeTimer = null; degrade(); }, hadPicture ? LOST_PICTURE_LIMIT_MS : FIRST_PICTURE_LIMIT_MS);
  };
  const clearRetry = () => { if (retryTimer !== null) clearTimeout(retryTimer); retryTimer = null; };
  const stop = () => {
    wanted = false;
    clearRetry();
    clearDegradeTimer();
    if (typeof document !== 'undefined' && listening) {
      document.removeEventListener('visibilitychange', visibility);
      listening = false;
    }
    teardown();
  };
  const visibility = () => {
    if (document.visibilityState === 'hidden') {
      clearRetry();
      clearDegradeTimer();
      teardown();
      return;
    }
    // Returning to the tab always recovers, even after the bounded retries gave up.
    if (wanted && !active) { clearRetry(); resetBudgets(); connect(); }
  };
  const fallback = (reason: 'unsupported' | 'decoder-error', detail?: unknown) => { if (!active) return; stop(); options.onFallback(reason, detail); };
  const recoverOrFallback = (error: unknown, token: number) => {
    if (!active || generation !== token) return;
    if (options.onReconnecting) reconnect(error, token);
    else fallback('decoder-error', error);
  };
  const presentAndClose = (frame: VideoFrame, token: number) => {
    let ok = true;
    try {
      if (active && generation === token) {
        ok = options.sink.present(frame, frame.displayWidth || frame.codedWidth, frame.displayHeight || frame.codedHeight);
      }
    } finally {
      frame.close();
    }
    if (!ok && active && generation === token) {
      fallback('decoder-error', new Error('Canvas sink failed to present VideoFrame'));
    }
  };
  const output = (frame: VideoFrame, token: number) => {
    if (!active || generation !== token) { frame.close(); return; }
    pictureSince ??= Date.now();
    hadPicture = true;
    degraded = false;
    clearDegradeTimer();
    hasDecodedFrame = true;
    if (firstFrameTimer !== null) { clearTimeout(firstFrameTimer); firstFrameTimer = null; }
    clearDecoderStallTimer();
    if (typeof request !== 'function') {
      presentAndClose(frame, token);
      return;
    }
    const prev = pending;
    pending = frame;
    if (prev) {
      try { prev.close(); } catch { /* ignore */ }
    }
    if (raf === null) {
      try {
        raf = request(() => {
          raf = null;
          const latest = pending;
          pending = null;
          if (latest) presentAndClose(latest, token);
        });
      } catch {
        const latest = pending;
        pending = null;
        if (latest) presentAndClose(latest, token);
      }
    }
  };
  const decodeAu = (key: boolean, nalus: Uint8Array[], token: number): boolean => {
    if (!decoder || decoder.state === 'closed') return false;
    if (!key && decoder.decodeQueueSize >= maxQueue()) {
      needsKeyframe = true;
      armKeyframeWaitTimer(token);
      return false;
    }
    if (needsKeyframe && !key) {
      armKeyframeWaitTimer(token);
      return false;
    }
    if (key && decoder.decodeQueueSize >= maxQueue() && lastConfig && typeof decoder.reset === 'function') {
      try {
        clearPendingFrame();
        decoder.reset();
        decoder.configure(lastConfig);
      } catch (error) {
        recoverOrFallback(error, token);
        return false;
      }
    }
    let au = nalus;
    if (key && format === 'annexb') {
      const sets = [vps, sps, pps].filter((x): x is Uint8Array => !!x);
      au = [...sets, ...nalus.filter((n) => ![32, 33, 34].includes(((n[0] ?? 0) >> 1) & 63))];
    }
    try {
      const Chunk = options.EncodedVideoChunk ?? globalThis.EncodedVideoChunk;
      // Arm before decode() so a synchronous output() callback clears the stall timer immediately.
      armDecoderStallTimer(token);
      fedFramesCount++;
      decoder.decode(new Chunk({ type: key ? 'key' : 'delta', timestamp: timestamp++, data: format === 'hvcc' ? nalusToLengthPrefixedAu(au) : nalusToAnnexBAu(au) }));
      needsKeyframe = false;
      clearKeyframeWaitTimer();
      return true;
    } catch (error) {
      recoverOrFallback(error, token);
      return false;
    }
  };
  const configureAndDecode = async (triggerNalus: Uint8Array[], token: number) => {
    if (!sps || !pps) return;
    configuring = true;
    probeBuffer = [];
    probeOverflowed = false;
    const revision = parameterRevision;
    const Decoder = options.VideoDecoder ?? globalThis.VideoDecoder;
    const result = await probeHevcDecoderConfig({ vps, sps, pps, preferAnnexB, VideoDecoder: Decoder });
    if (!active || generation !== token) return;
    configuring = false;
    const queued = probeBuffer;
    const overflowed = probeOverflowed;
    probeBuffer = [];
    probeOverflowed = false;
    if (revision !== parameterRevision) {
      // Parameter sets updated while probing (e.g. initial rotation): re-probe immediately
      // with the newest keyframe if one arrived during the probe instead of black-screening.
      if (queued[0]?.key && sps && pps) {
        const latestKey = queued[0].nalus;
        const trailing = queued.slice(1);
        await configureAndDecode(latestKey, token);
        if (!active || generation !== token) return;
        for (const item of trailing) {
          if (!active || generation !== token) return;
          if (!decodeAu(item.key, item.nalus, token)) break;
        }
        return;
      }
      needsKeyframe = true;
      armKeyframeWaitTimer(token);
      return;
    }
    if (!result || !Decoder) return fallback('unsupported');
    try {
      const epoch = ++decoderEpoch;
      clearPendingFrame();
      if (decoder && decoder.state !== 'closed') {
        try { decoder.close(); } catch { /* ignore */ }
      }
      decoder = new Decoder({ output: (frame) => { if (epoch !== decoderEpoch) frame.close(); else output(frame, token); }, error: (error) => { if (epoch === decoderEpoch && token === generation) recoverOrFallback(error, token); } });
      decoder.configure(result.config);
      lastConfig = result.config;
      format = result.format;
      dirty = false;
    } catch (error) { return recoverOrFallback(error, token); }
    if (overflowed) { needsKeyframe = true; armKeyframeWaitTimer(token); return; }
    const replay = queued[0]?.key ? queued : [{ key: true, nalus: triggerNalus }, ...queued];
    for (const item of replay) {
      if (!active || generation !== token) return;
      if (!decodeAu(item.key, item.nalus, token)) break;
    }
  };
  const consumeBuffer = (buffer: ArrayBuffer, token: number) => {
    if (!active || generation !== token) return;
    let bytes: Uint8Array = new Uint8Array(buffer);
    if (options.framing === 'display-service') { const message = parseDisplayServiceFrame(bytes); if (!message) return; if (message.messageType !== (options.videoMessageType ?? 0)) { options.onMessage?.(message.messageType, message.payload); return; } bytes = message.payload; }
    const extracted = extractHevcNalus(bytes);
    if (extracted.discontinuity) {
      needsKeyframe = true;
      armKeyframeWaitTimer(token);
    }
    if (extracted.timestampUs !== undefined && extracted.timestampUs > timestamp) {
      timestamp = extracted.timestampUs;
    }
    const nalus = extracted.nalus;
    let key = false, vcl = false;
    for (const nalu of nalus) {
      const header = nalu[0];
      if (header === undefined) continue;
      const type = (header >> 1) & 63;
      if (type <= 31) { vcl = true; if (type >= 16 && type <= 23) key = true; }
      if (type >= 32 && type <= 34) {
        const old = type === 32 ? vps : type === 33 ? sps : pps;
        if (!old || old.length !== nalu.length || old.some((b, i) => b !== nalu[i])) { dirty = true; parameterRevision++; needsKeyframe = true; const copy = nalu.slice(); if (type === 32) vps = copy; else if (type === 33) sps = copy; else pps = copy; }
      }
    }
    if (configuring) {
      if (vcl) {
        const maxBuffered = probeBuffer[0]?.key ? maxQueue() : Math.max(0, maxQueue() - 1);
        if (key) { probeBuffer = [{ key: true, nalus }]; probeOverflowed = false; }
        else if (!probeOverflowed && probeBuffer.length < maxBuffered) probeBuffer.push({ key: false, nalus });
        else { probeBuffer = []; probeOverflowed = true; }
      }
      return;
    }
    if (!vcl) return;
    if (!sps || !pps) {
      armKeyframeWaitTimer(token);
      return;
    }
    if (needsKeyframe && !key) { armKeyframeWaitTimer(token); return; }
    if (dirty || !decoder) {
      if (!key) { armKeyframeWaitTimer(token); return; }
      void configureAndDecode(nalus, token);
      return;
    }
    decodeAu(key, nalus, token);
  };
  const consume = (data: ArrayBuffer | Blob, token: number) => {
    if (data instanceof ArrayBuffer && pendingQueuedFrames === 0) {
      consumeBuffer(data, token);
      return;
    }
    pendingQueuedFrames++;
    if (data instanceof ArrayBuffer) {
      consumeChain = consumeChain.then(() => {
        try {
          consumeBuffer(data, token);
        } finally {
          if (generation === token && pendingQueuedFrames > 0) pendingQueuedFrames--;
        }
      });
      return;
    }
    const pendingBuffer = data.arrayBuffer();
    void pendingBuffer.catch(() => {});
    consumeChain = consumeChain.then(async () => {
      try {
        let buffer: ArrayBuffer;
        try { buffer = await pendingBuffer; } catch (error) { if (active && token === generation) recoverOrFallback(error, token); return; }
        consumeBuffer(buffer, token);
      } finally {
        if (generation === token && pendingQueuedFrames > 0) pendingQueuedFrames--;
      }
    });
  };
  const connect = () => {
    if (active || !wanted) return;
    active = true;
    const token = ++generation;
    opened = false;
    pictureSince = null;
    armDegradeTimer();
    try {
      const Socket = options.WebSocket ?? globalThis.WebSocket; socket = new Socket(options.url); socket.binaryType = 'arraybuffer';
      armFirstFrameTimer(token);
      socket.onopen = () => {
        if (!active || generation !== token) return;
        opened = true;
        armFirstFrameTimer(token);
      };
      socket.onmessage = (event) => {
        if (event.data instanceof ArrayBuffer || event.data instanceof Blob) consume(event.data, token);
        else if (typeof event.data === 'string') {
          try {
            const value: unknown = JSON.parse(event.data);
            if (typeof value === 'object' && value !== null && 'ok' in value && value.ok === false && 'code' in value && typeof value.code === 'string' && 'message' in value && typeof value.message === 'string') {
              const streamErr = { code: value.code, message: value.message };
              const decision = options.onStreamError?.(streamErr);
              if (!active || generation !== token) return;
              if (decision === 'retry') reconnect(new Error(streamErr.message), token, 'stop');
              else if (decision === 'slow') reconnect(new Error(streamErr.message), token, 'slow');
              else stop();
            }
          } catch (error) { fallback('decoder-error', error); }
        }
      };
      socket.onerror = (error) => reconnect(error, token);
      socket.onclose = (event) => reconnect(event, token);
    } catch (error) { reconnect(error, token); }
  };
  /**
   * Bounded exponential backoff from 500 ms: 8 attempts for a lost socket (up to 8 s apart), 3 after the host said the
   * video stopped. With `onDegraded` it then goes on at 15, 30 and 60 s; without it the client gives up.
   */
  const reconnect = (error: unknown, token: number, cause: 'socket' | 'stop' | 'slow' = 'socket') => {
    if (!active || token !== generation) return;
    // If chunks were fed to the decoder without emitting a single frame, alternate
    // between hvcC and Annex-B across reconnect attempts so hardware format mismatches recover.
    if (!hasDecodedFrame && fedFramesCount > 0) {
      preferAnnexB = !preferAnnexB;
    }
    const wasOpened = opened;
    if (pictureSince !== null && Date.now() - pictureSince >= HEALTHY_VIDEO_MS) resetBudgets();
    teardown();
    if (options.onDegraded) {
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return;
      const attempt = cause === 'socket' ? ++retryAttempts : ++stopAttempts;
      if (cause === 'slow' || attempt > (cause === 'stop' ? STOP_RETRY_LIMIT : SOCKET_RETRY_LIMIT)) degrade();
      let delay = Math.min(8000, 500 * 2 ** (attempt - 1));
      if (degraded) {
        delay = SLOW_RETRY_MS[Math.min(slowAttempts++, SLOW_RETRY_MS.length - 1)] ?? 60_000;
      } else {
        armDegradeTimer();
        options.onReconnecting?.(attempt, error, wasOpened);
      }
      // A callback may have stopped or restarted the stream.
      if (!wanted || active || retryTimer !== null) return;
      retryTimer = setTimeout(() => { retryTimer = null; connect(); }, delay);
      return;
    }
    const canRetry = wanted && retryAttempts < SOCKET_RETRY_LIMIT && !(typeof document !== 'undefined' && document.visibilityState === 'hidden');
    if (canRetry && options.onReconnecting) {
      const attempt = ++retryAttempts;
      options.onReconnecting(attempt, error);
      if (!wanted) return;
      const delay = Math.min(8000, 500 * 2 ** (attempt - 1));
      retryTimer = setTimeout(() => { retryTimer = null; connect(); }, delay);
      return;
    }
    options.onFallback('decoder-error', error);
    if (!canRetry || !wanted) return;
    const delay = Math.min(8000, 500 * 2 ** retryAttempts++);
    retryTimer = setTimeout(() => { retryTimer = null; connect(); }, delay);
  };
  const start = () => {
    if (wanted && active) return;
    if (!wanted) { resetBudgets(); degraded = false; hadPicture = false; preferAnnexB = false; }
    wanted = true;
    if (typeof document !== 'undefined') {
      if (!listening) {
        document.addEventListener('visibilitychange', visibility);
        listening = true;
      }
      if (document.visibilityState === 'hidden') return;
    }
    connect();
  };
  return { start, stop, dispose: stop };
}
