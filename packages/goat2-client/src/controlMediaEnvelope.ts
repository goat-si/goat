// Pure ES 17-byte binary control media frame envelope parser & encoder (Zone A: zero DOM globals).
// Wire layout matches crates/goat2-host-screen/src/screen/control_media/envelope.rs 1:1.

export const CONTROL_MEDIA_HEADER_BYTES = 17;
export const CONTROL_MEDIA_PROTOCOL_VERSION = 1;
export const MAX_BINARY_MEDIA_PAYLOAD_BYTES = 512 * 1024;
export const MAX_BINARY_MEDIA_DIMENSION = 4_096;
export const MAX_CADENCE_STAGE = 3;
export const CONTROL_MEDIA_CLOSE_REVOKED = 4401;

export const CONTROL_MEDIA_FLAG_KEYFRAME = 1 << 0;
export const CONTROL_MEDIA_FLAG_DEDUP_REPEAT = 1 << 1;
export const CONTROL_MEDIA_FLAG_PRIVATE_WIPE = 1 << 2;
export const CONTROL_MEDIA_FLAG_TAKEOVER_ACTIVE = 1 << 3;
const VALID_FLAGS_MASK =
  CONTROL_MEDIA_FLAG_KEYFRAME |
  CONTROL_MEDIA_FLAG_DEDUP_REPEAT |
  CONTROL_MEDIA_FLAG_PRIVATE_WIPE |
  CONTROL_MEDIA_FLAG_TAKEOVER_ACTIVE;

export type ControlMediaSurface = "desktop" | "browser" | "phone";
export type ControlMediaCodec = "jpeg" | "png" | "webp" | "signal";

const SURFACE_BY_CODE: Readonly<Record<number, ControlMediaSurface>> = {
  0: "desktop",
  1: "browser",
  2: "phone",
};

const CODEC_BY_CODE: Readonly<Record<number, ControlMediaCodec>> = {
  0: "jpeg",
  1: "png",
  2: "webp",
  3: "signal",
};

export interface ParsedControlMediaFrame {
  readonly version: number;
  readonly surface: ControlMediaSurface;
  readonly codec: ControlMediaCodec;
  readonly flags: number;
  readonly seq: number;
  readonly width: number;
  readonly height: number;
  readonly timestampDeltaMs: number;
  readonly cadenceStage: number;
  readonly isKeyframe: boolean;
  readonly isDedupRepeat: boolean;
  readonly isPrivateWipe: boolean;
  readonly isTakeoverActive: boolean;
  readonly payload: Uint8Array;
}

export function controlMediaMimeType(codec: ControlMediaCodec): string | null {
  switch (codec) {
    case "jpeg":
      return "image/jpeg";
    case "png":
      return "image/png";
    case "webp":
      return "image/webp";
    case "signal":
      return null;
  }
}

/**
 * Zero-copy parse and strict validation of a 17-byte binary control media frame envelope.
 * Returns `null` for any malformed, truncated, unknown-version, unknown-flag, or oversized frame.
 */
export function parseControlMediaFrame(buffer: ArrayBufferLike | Uint8Array): ParsedControlMediaFrame | null {
  const bytes = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer);
  if (bytes.byteLength < CONTROL_MEDIA_HEADER_BYTES) return null;

  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const version = view.getUint8(0);
  if (version !== CONTROL_MEDIA_PROTOCOL_VERSION) return null;

  const surface = SURFACE_BY_CODE[view.getUint8(1)];
  if (surface === undefined) return null;

  const codec = CODEC_BY_CODE[view.getUint8(2)];
  if (codec === undefined) return null;

  const flags = view.getUint8(3);
  if ((flags & ~VALID_FLAGS_MASK) !== 0) return null;

  const seq = view.getUint32(4, false);
  const width = view.getUint16(8, false);
  const height = view.getUint16(10, false);
  const timestampDeltaMs = view.getUint32(12, false);
  const cadenceStage = view.getUint8(16);
  if (cadenceStage > MAX_CADENCE_STAGE) return null;

  const payload = bytes.subarray(CONTROL_MEDIA_HEADER_BYTES);
  if (payload.byteLength > MAX_BINARY_MEDIA_PAYLOAD_BYTES) return null;

  const isPrivateWipe = (flags & CONTROL_MEDIA_FLAG_PRIVATE_WIPE) !== 0;
  if (isPrivateWipe || codec === "signal") {
    if (payload.byteLength !== 0) return null;
  } else {
    if (payload.byteLength === 0) return null;
    if (
      width === 0 ||
      height === 0 ||
      width > MAX_BINARY_MEDIA_DIMENSION ||
      height > MAX_BINARY_MEDIA_DIMENSION
    ) {
      return null;
    }
  }

  return {
    version,
    surface,
    codec,
    flags,
    seq,
    width,
    height,
    timestampDeltaMs,
    cadenceStage,
    isKeyframe: (flags & CONTROL_MEDIA_FLAG_KEYFRAME) !== 0,
    isDedupRepeat: (flags & CONTROL_MEDIA_FLAG_DEDUP_REPEAT) !== 0,
    isPrivateWipe,
    isTakeoverActive: (flags & CONTROL_MEDIA_FLAG_TAKEOVER_ACTIVE) !== 0,
    payload,
  };
}
