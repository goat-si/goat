import { describe, expect, it } from "vitest";
import {
  CONTROL_MEDIA_FLAG_KEYFRAME,
  CONTROL_MEDIA_FLAG_PRIVATE_WIPE,
  CONTROL_MEDIA_FLAG_TAKEOVER_ACTIVE,
  CONTROL_MEDIA_HEADER_BYTES,
  CONTROL_MEDIA_PROTOCOL_VERSION,
  controlMediaMimeType,
  parseControlMediaFrame,
  type ControlMediaCodec,
  type ControlMediaSurface,
} from "./controlMediaEnvelope.ts";

const SURFACE_CODE: Record<ControlMediaSurface, number> = { desktop: 0, browser: 1, phone: 2 };
const CODEC_CODE: Record<ControlMediaCodec, number> = { jpeg: 0, png: 1, webp: 2, signal: 3 };

function encodeControlMediaFrame(input: {
  surface: ControlMediaSurface;
  codec: ControlMediaCodec;
  flags: number;
  seq: number;
  width: number;
  height: number;
  timestampDeltaMs: number;
  cadenceStage: number;
  payload?: Uint8Array;
}): Uint8Array {
  const payload = input.payload ?? new Uint8Array(0);
  const out = new Uint8Array(CONTROL_MEDIA_HEADER_BYTES + payload.byteLength);
  const view = new DataView(out.buffer);
  view.setUint8(0, CONTROL_MEDIA_PROTOCOL_VERSION);
  view.setUint8(1, SURFACE_CODE[input.surface]);
  view.setUint8(2, CODEC_CODE[input.codec]);
  view.setUint8(3, input.flags);
  view.setUint32(4, input.seq >>> 0, false);
  view.setUint16(8, input.width & 0xffff, false);
  view.setUint16(10, input.height & 0xffff, false);
  view.setUint32(12, input.timestampDeltaMs >>> 0, false);
  view.setUint8(16, input.cadenceStage & 0xff);
  if (payload.byteLength > 0) out.set(payload, CONTROL_MEDIA_HEADER_BYTES);
  return out;
}

describe("controlMediaEnvelope (17-byte binary frame parser)", () => {
  it("encodes and parses a 17-byte big-endian binary media envelope with zero-copy payload", () => {
    const jpeg = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0xff, 0xd9]);
    const raw = encodeControlMediaFrame({
      surface: "desktop",
      codec: "jpeg",
      flags: CONTROL_MEDIA_FLAG_KEYFRAME | CONTROL_MEDIA_FLAG_TAKEOVER_ACTIVE,
      seq: 123,
      width: 1280,
      height: 720,
      timestampDeltaMs: 4_567,
      cadenceStage: 1,
      payload: jpeg,
    });

    expect(raw.byteLength).toBe(CONTROL_MEDIA_HEADER_BYTES + jpeg.byteLength);
    const parsed = parseControlMediaFrame(raw.buffer);
    expect(parsed).not.toBeNull();
    expect(parsed?.surface).toBe("desktop");
    expect(parsed?.codec).toBe("jpeg");
    expect(parsed?.seq).toBe(123);
    expect(parsed?.width).toBe(1280);
    expect(parsed?.height).toBe(720);
    expect(parsed?.timestampDeltaMs).toBe(4_567);
    expect(parsed?.cadenceStage).toBe(1);
    expect(parsed?.isKeyframe).toBe(true);
    expect(parsed?.isTakeoverActive).toBe(true);
    expect(parsed?.isPrivateWipe).toBe(false);
    expect(Array.from(parsed?.payload ?? [])).toEqual(Array.from(jpeg));
    expect(controlMediaMimeType("jpeg")).toBe("image/jpeg");
    expect(controlMediaMimeType("signal")).toBeNull();
  });

  it("parses a 17-byte zero-payload PRIVATE_WIPE signal and rejects private wipes with bytes", () => {
    const wipe = encodeControlMediaFrame({
      surface: "browser",
      codec: "signal",
      flags: CONTROL_MEDIA_FLAG_PRIVATE_WIPE,
      seq: 9,
      width: 0,
      height: 0,
      timestampDeltaMs: 0,
      cadenceStage: 0,
    });
    expect(wipe.byteLength).toBe(CONTROL_MEDIA_HEADER_BYTES);
    const parsed = parseControlMediaFrame(wipe);
    expect(parsed?.isPrivateWipe).toBe(true);
    expect(parsed?.payload.byteLength).toBe(0);

    const leaked = new Uint8Array(CONTROL_MEDIA_HEADER_BYTES + 1);
    leaked.set(wipe, 0);
    leaked[CONTROL_MEDIA_HEADER_BYTES] = 0xaa;
    expect(parseControlMediaFrame(leaked)).toBeNull();
  });

  it("rejects truncated frames, bad version, unknown surface/codec/flags, and out-of-range cadence", () => {
    expect(parseControlMediaFrame(new Uint8Array(16))).toBeNull();

    const valid = encodeControlMediaFrame({
      surface: "desktop",
      codec: "png",
      flags: CONTROL_MEDIA_FLAG_KEYFRAME,
      seq: 1,
      width: 640,
      height: 480,
      timestampDeltaMs: 10,
      cadenceStage: 0,
      payload: new Uint8Array([0x89, 0x50, 0x4e, 0x47]),
    });

    const badVer = valid.slice();
    badVer[0] = 2;
    expect(parseControlMediaFrame(badVer)).toBeNull();

    const badSurface = valid.slice();
    badSurface[1] = 7;
    expect(parseControlMediaFrame(badSurface)).toBeNull();

    const badCodec = valid.slice();
    badCodec[2] = 7;
    expect(parseControlMediaFrame(badCodec)).toBeNull();

    const badFlags = valid.slice();
    badFlags[3] = 0x80;
    expect(parseControlMediaFrame(badFlags)).toBeNull();

    const badStage = valid.slice();
    badStage[16] = 4;
    expect(parseControlMediaFrame(badStage)).toBeNull();
  });
});
