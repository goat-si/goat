import { describe, expect, it } from "vitest";
import {
  ChunkReassembler,
  FramingError,
  encodeOutboundFrames,
  hasDuplicateJsonObjectKeys,
  isChunkFrame,
  rejectDuplicateJsonObjectKeys,
  utf8ByteLength,
} from "../framing.ts";
import { MAX_HOST_FRAME_BYTES, PROTOCOL_VERSION, type ChunkFrame } from "../protocol.ts";

describe("framing: symmetric 768 KiB UTF-8 chunking", () => {
  it("keeps small payloads in a single frame without chunk envelope", () => {
    const payload = JSON.stringify({ v: 1, t: "ping", ts: 1234 });
    const frames = encodeOutboundFrames(payload);
    expect(frames).toHaveLength(1);
    expect(frames[0]).toBe(payload);
  });

  it("roundtrips 2 MiB multibyte/escaped UTF-8 and 6 MiB base64 payloads under 900,000 B cap", () => {
    const unit = '{"k":"한글\\"quoted\\"\\\\emoji😀data"}';
    const repeatCount = Math.floor((2 * 1024 * 1024) / utf8ByteLength(unit)) + 1;
    const payload2m = unit.repeat(repeatCount);

    const frames2m = encodeOutboundFrames(payload2m);
    expect(frames2m.length).toBeGreaterThanOrEqual(3);
    expect(frames2m.length).toBeLessThanOrEqual(12);
    for (const f of frames2m) {
      expect(utf8ByteLength(f)).toBeLessThanOrEqual(MAX_HOST_FRAME_BYTES);
    }

    const reassembler = new ChunkReassembler();
    let out2m: string | null = null;
    for (const f of frames2m) {
      const parsed: unknown = JSON.parse(f);
      expect(isChunkFrame(parsed)).toBe(true);
      if (isChunkFrame(parsed)) {
        out2m = reassembler.feed(parsed, 1_000);
      }
    }
    expect(out2m).toBe(payload2m);
    expect(reassembler.activeStreamCount()).toBe(0);

    // 6 MiB screenshot-like base64 payload
    const payload6m = "A".repeat(6 * 1024 * 1024);
    const frames6m = encodeOutboundFrames(payload6m);
    expect(frames6m.length).toBeLessThanOrEqual(12);
    for (const f of frames6m) {
      expect(utf8ByteLength(f)).toBeLessThanOrEqual(MAX_HOST_FRAME_BYTES);
    }
    let out6m: string | null = null;
    for (const f of frames6m) {
      const parsed: unknown = JSON.parse(f);
      if (isChunkFrame(parsed)) {
        out6m = reassembler.feed(parsed, 2_000);
      }
    }
    expect(out6m).toBe(payload6m);
    expect(reassembler.activeStreamCount()).toBe(0);
  });

  it("rejects empty frames and payloads exceeding 8 MiB", () => {
    expect(() => encodeOutboundFrames("")).toThrow(FramingError);
    const over8m = "X".repeat(8 * 1024 * 1024 + 1);
    expect(() => encodeOutboundFrames(over8m)).toThrow(FramingError);
  });
});

describe("framing: ChunkReassembler fail-closed invariants", () => {
  const chunk = (overrides: Partial<ChunkFrame> = {}): ChunkFrame => ({
    v: PROTOCOL_VERSION,
    t: "chunk",
    id: "chk_0123456789abcdef",
    seq: 0,
    total: 2,
    data: "part0",
    ...overrides,
  });

  it("rejects total > 12, bad id, out-of-order seq, duplicate seq=0, oversize > 8 MiB, > 8 streams, and 30 s TTL expiry", () => {
    const r = new ChunkReassembler();

    // total > 12
    expect(() => r.feed(chunk({ id: "chk_over12", total: 13 }), 100)).toThrow(FramingError);

    // invalid id characters
    expect(() => r.feed(chunk({ id: "../bad/id" }), 100)).toThrow(FramingError);

    // out-of-order seq evicts stream
    expect(r.feed(chunk({ id: "chk_ooo", seq: 0, total: 3 }), 100)).toBeNull();
    expect(r.activeStreamCount()).toBe(1);
    expect(() => r.feed(chunk({ id: "chk_ooo", seq: 2, total: 3 }), 110)).toThrow(FramingError);
    expect(r.activeStreamCount()).toBe(0);

    // duplicate seq=0 evicts stream
    expect(r.feed(chunk({ id: "chk_dup", seq: 0, total: 2 }), 200)).toBeNull();
    expect(() => r.feed(chunk({ id: "chk_dup", seq: 0, total: 2 }), 210)).toThrow(FramingError);
    expect(r.activeStreamCount()).toBe(0);

    // oversize > 8 MiB rejected & evicted
    const half = "x".repeat(4 * 1024 * 1024 + 10);
    expect(r.feed(chunk({ id: "chk_big", seq: 0, total: 2, data: half }), 300)).toBeNull();
    expect(() => r.feed(chunk({ id: "chk_big", seq: 1, total: 2, data: half }), 310)).toThrow(
      /exceeds limit/,
    );
    expect(r.activeStreamCount()).toBe(0);

    // 30 s TTL expiry reports chunk_expired specifically
    expect(r.feed(chunk({ id: "chk_ttl", seq: 0, total: 2 }), 1_000)).toBeNull();
    let ttlErr: unknown;
    try {
      r.feed(chunk({ id: "chk_ttl", seq: 1, total: 2 }), 32_000);
    } catch (e) {
      ttlErr = e;
    }
    expect(ttlErr).toBeInstanceOf(FramingError);
    expect((ttlErr as FramingError).code).toBe("chunk_expired");
    expect(r.activeStreamCount()).toBe(0);

    // max 8 concurrent streams
    for (let i = 0; i < 8; i++) {
      expect(r.feed(chunk({ id: `chk_s${i}`, seq: 0, total: 2 }), 50_000)).toBeNull();
    }
    expect(r.activeStreamCount()).toBe(8);
    expect(() => r.feed(chunk({ id: "chk_s8", seq: 0, total: 2 }), 50_001)).toThrow(
      /concurrent chunk stream limit/,
    );
  });
});

describe("framing: strict RFC 8259 duplicate-key JSON scanner", () => {
  it("detects top-level, nested, array-nested, and Unicode-escaped duplicate keys", () => {
    expect(hasDuplicateJsonObjectKeys('{"a":1,"b":2}')).toBe(false);
    expect(hasDuplicateJsonObjectKeys('{"a":{"k":1},"b":{"k":2}}')).toBe(false);
    expect(hasDuplicateJsonObjectKeys('{"a":1,"a":2}')).toBe(true);
    expect(hasDuplicateJsonObjectKeys('{"outer":[{"x":1,"x":2}]}')).toBe(true);
    // Unicode escape aliasing: "\u0074" === "t"
    expect(hasDuplicateJsonObjectKeys('{"t":"hello","\\u0074":"auth.ok"}')).toBe(true);
    // Surrogate pair key aliasing: "\uD83D\uDE00" === "😀"
    expect(hasDuplicateJsonObjectKeys('{"😀":1,"\\uD83D\\uDE00":2}')).toBe(true);

    expect(() => rejectDuplicateJsonObjectKeys('{"k":1,"\\u006b":2}')).toThrow(FramingError);
  });

  it("rejects malformed JSON, unpaired surrogates, trailing data, and excessive depth", () => {
    expect(() => hasDuplicateJsonObjectKeys('{"a":1} trailing')).toThrow(FramingError);
    expect(() => hasDuplicateJsonObjectKeys('{"\\uD800":1}')).toThrow(FramingError);
    expect(() => hasDuplicateJsonObjectKeys('{"\\uDC00":1}')).toThrow(FramingError);
    expect(() => hasDuplicateJsonObjectKeys('{"a":"\x01"}')).toThrow(FramingError);

    const tooDeep = "[".repeat(140) + "]".repeat(140);
    expect(() => hasDuplicateJsonObjectKeys(tooDeep)).toThrow(/nesting depth/);
  });
});
