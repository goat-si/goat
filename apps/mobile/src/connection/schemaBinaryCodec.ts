/**
 * SchemaBinary v1 frames (Part 9 P9-1), the same layout as crates/goat2-mobile-transport/src/frame.rs:
 * a 20-byte big-endian header (magic "GSB1", version 1, flags, stream, reserved, sequence, decoded
 * length, wire length) and the UTF-8 JSON text of one protocol frame. The header, including the
 * 8 MiB cap, is checked before the payload is read. This side has no zstd decoder: it never offers
 * codec/zstd-v1 and refuses compressed frames.
 */

export const SCHEMA_BINARY_HEADER_LEN = 20;
export const SCHEMA_BINARY_MAX_DECODED_BYTES = 8 * 1024 * 1024;
/** A whole frame is one WebSocket message of at most 8 MiB; the wire payload gets the rest. */
export const SCHEMA_BINARY_MAX_FRAME_BYTES = 8 * 1024 * 1024;
export const SCHEMA_BINARY_MAX_WIRE_BYTES = SCHEMA_BINARY_MAX_FRAME_BYTES - SCHEMA_BINARY_HEADER_LEN;
export const SB_FLAG_ZSTD = 0x01;
export const SB_FLAG_ACK = 0x02;
export const SB_FLAG_IDEMPOTENT = 0x04;
export const CREDIT_WINDOW_BYTES = 256 * 1024;
export const ACK_WINDOW_FRAMES = 4;

export type StreamId = 0 | 1 | 2;
export const STREAM_CONTROL: StreamId = 0;
export const STREAM_BULK: StreamId = 1;
export const STREAM_VT_DELTA: StreamId = 2;

/** WebSocket close codes a refused frame maps to. */
export const CLOSE_PROTOCOL_ERROR = 1002;
export const CLOSE_UNSUPPORTED_DATA = 1003;
export const CLOSE_INVALID_PAYLOAD = 1007;
export const CLOSE_TOO_BIG = 1009;

const MAGIC = [0x47, 0x53, 0x42, 0x31] as const;
const KNOWN_FLAGS = SB_FLAG_ZSTD | SB_FLAG_ACK | SB_FLAG_IDEMPOTENT;

export interface SchemaBinaryFrame {
  readonly stream: StreamId;
  readonly seq: number;
  readonly idempotent: boolean;
  /** The JSON text of a data frame; undefined for an acknowledgement. */
  readonly text: string | undefined;
}

export type DecodeResult =
  | { readonly ok: true; readonly frame: SchemaBinaryFrame }
  | { readonly ok: false; readonly closeCode: number; readonly reason: string };

/** Whether the bytes start like a SchemaBinary frame (magic only; decode checks the rest). */
export function looksLikeSchemaBinary(bytes: Uint8Array): boolean {
  return bytes.length >= 4 && MAGIC.every((byte, i) => bytes[i] === byte);
}

function refused(closeCode: number, reason: string): DecodeResult {
  return { ok: false, closeCode, reason };
}

export function decodeSchemaBinary(bytes: Uint8Array): DecodeResult {
  if (bytes.length < SCHEMA_BINARY_HEADER_LEN) return refused(CLOSE_PROTOCOL_ERROR, "truncated frame");
  if (!looksLikeSchemaBinary(bytes) || bytes[4] !== 1) return refused(CLOSE_PROTOCOL_ERROR, "bad magic or version");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const flags = view.getUint8(5);
  const stream = view.getUint8(6);
  if ((flags & ~KNOWN_FLAGS) !== 0 || stream > 2 || view.getUint8(7) !== 0) {
    return refused(CLOSE_PROTOCOL_ERROR, "unknown flags or stream");
  }
  const seq = view.getUint32(8);
  const decoded = view.getUint32(12);
  const wire = view.getUint32(16);
  if (decoded > SCHEMA_BINARY_MAX_DECODED_BYTES || wire > SCHEMA_BINARY_MAX_WIRE_BYTES) {
    return refused(CLOSE_TOO_BIG, "frame over the 8 MiB cap");
  }
  if (wire !== bytes.length - SCHEMA_BINARY_HEADER_LEN) return refused(CLOSE_PROTOCOL_ERROR, "wire length mismatch");
  if ((flags & SB_FLAG_ZSTD) !== 0) return refused(CLOSE_UNSUPPORTED_DATA, "zstd was not negotiated");
  if ((flags & SB_FLAG_ACK) !== 0) {
    if (flags !== SB_FLAG_ACK || decoded !== 0 || wire !== 0) return refused(CLOSE_PROTOCOL_ERROR, "malformed acknowledgement");
    return { ok: true, frame: { stream: stream as StreamId, seq, idempotent: false, text: undefined } };
  }
  if (decoded !== wire) return refused(CLOSE_PROTOCOL_ERROR, "length mismatch");
  let text: string;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(SCHEMA_BINARY_HEADER_LEN));
  } catch {
    return refused(CLOSE_INVALID_PAYLOAD, "payload is not UTF-8");
  }
  return { ok: true, frame: { stream: stream as StreamId, seq, idempotent: (flags & SB_FLAG_IDEMPOTENT) !== 0, text } };
}

function header(stream: StreamId, flags: number, seq: number, length: number): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(SCHEMA_BINARY_HEADER_LEN + length);
  out.set(MAGIC, 0);
  const view = new DataView(out.buffer);
  view.setUint8(4, 1);
  view.setUint8(5, flags);
  view.setUint8(6, stream);
  view.setUint32(8, seq);
  view.setUint32(12, length);
  view.setUint32(16, length);
  return out;
}

/** Encodes a data frame (never compressed). Throws when the whole frame would not fit one 8 MiB message. */
export function encodeSchemaBinary(
  stream: StreamId,
  seq: number,
  text: string,
  options?: { readonly idempotent?: boolean },
): Uint8Array<ArrayBuffer> {
  const payload = new TextEncoder().encode(text);
  if (payload.length > SCHEMA_BINARY_MAX_WIRE_BYTES) throw new RangeError("schema-binary frame over the 8 MiB message cap");
  const out = header(stream, options?.idempotent === true ? SB_FLAG_IDEMPOTENT : 0, seq, payload.length);
  out.set(payload, SCHEMA_BINARY_HEADER_LEN);
  return out;
}

/** An acknowledgement of every frame of `stream` through `through`. */
export function encodeSchemaBinaryAck(stream: StreamId, through: number): Uint8Array<ArrayBuffer> {
  return header(stream, SB_FLAG_ACK, through, 0);
}

/** The receiving side of the S2 credit window: in order, acknowledged every 4 frames or half a window. */
export class S2AckTracker {
  private expected = 0;
  private frames = 0;
  private bytes = 0;

  /** The sequence number to acknowledge through, null when none is due; throws on a gap. */
  onFrame(seq: number, length: number): number | null {
    if (seq !== this.expected) throw new Error(`S2 frame ${seq} out of order (expected ${this.expected})`);
    if (length > CREDIT_WINDOW_BYTES / 2) throw new Error(`S2 frame of ${length} bytes is too large`);
    this.expected = (seq + 1) >>> 0;
    this.frames += 1;
    this.bytes += length;
    if (this.frames >= ACK_WINDOW_FRAMES || this.bytes >= CREDIT_WINDOW_BYTES / 2) {
      this.frames = 0;
      this.bytes = 0;
      return seq;
    }
    return null;
  }
}
