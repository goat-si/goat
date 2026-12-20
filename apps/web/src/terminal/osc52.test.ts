import { describe, expect, it } from "vitest";
import { createOsc52Scanner, decodeOsc52Write, OSC52_MAX_BYTES } from "./osc52";

function toBase64(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("base64");
}

function encodeAscii(text: string): Uint8Array {
  return new TextEncoder().encode(text);
}

describe("OSC 52 streaming parser & fail-closed decoder", () => {
  it("decodes valid BEL- and ST-terminated OSC 52 writes including Korean and emoji UTF-8", () => {
    const scanner = createOsc52Scanner();
    const payload = "안녕하세요 🚀 OSC52";
    const b64 = toBase64(new TextEncoder().encode(payload));

    expect(scanner.scan(`\x1b]52;c;${b64}\x07`)).toEqual([payload]);
    expect(scanner.scan(`\x1b]52;;${b64}\x1b\\`)).toEqual([payload]);
    expect(scanner.scan(encodeAscii(`\x1b]52;pc;${b64}\x07`))).toEqual([payload]);
  });

  it("handles OSC 52 sequences split across arbitrary byte chunks", () => {
    const scanner = createOsc52Scanner();
    const b64 = toBase64(new TextEncoder().encode("split-chunk-copy"));
    const full = encodeAscii(`prefix\x1b]52;c;${b64}\x1b\\suffix`);
    const collected: string[] = [];
    for (let i = 0; i < full.length; i += 3) {
      collected.push(...scanner.scan(full.subarray(i, i + 3)));
    }
    expect(collected).toEqual(["split-chunk-copy"]);
  });

  it("refuses clipboard read queries (?) and clipboard clear sequences (empty / zero bytes)", () => {
    const scanner = createOsc52Scanner();
    expect(scanner.scan("\x1b]52;c;?\x07")).toEqual([]);
    expect(scanner.scan("\x1b]52;c;?\x1b\\")).toEqual([]);
    expect(scanner.scan("\x1b]52;;?\x07")).toEqual([]);
    expect(scanner.scan("\x1b]52;c;\x07")).toEqual([]);
    expect(scanner.scan("\x1b]52;;\x1b\\")).toEqual([]);
    expect(scanner.scan("\x1b]52;c;!\x07")).toEqual([]);

    expect(decodeOsc52Write(encodeAscii("c"), encodeAscii("?"))).toEqual({
      ok: false,
      reason: "query_refused",
    });
    expect(decodeOsc52Write(encodeAscii("c"), encodeAscii(""))).toEqual({
      ok: false,
      reason: "clear_refused",
    });
  });

  it("enforces the exact 100 KiB decoded byte cap (accepts 100 KiB, refuses 100 KiB + 1)", () => {
    const exactBytes = new Uint8Array(OSC52_MAX_BYTES).fill(0x61); // 'a' * 102400
    const overBytes = new Uint8Array(OSC52_MAX_BYTES + 1).fill(0x61);

    const scanner = createOsc52Scanner();
    const exactWrites = scanner.scan(`\x1b]52;c;${toBase64(exactBytes)}\x07`);
    expect(exactWrites).toHaveLength(1);
    expect(exactWrites[0]!.length).toBe(OSC52_MAX_BYTES);

    const overWrites = scanner.scan(`\x1b]52;c;${toBase64(overBytes)}\x07`);
    expect(overWrites).toEqual([]);

    // Scanner recovers cleanly after an oversized payload is dropped.
    const small = toBase64(encodeAscii("after-cap"));
    expect(scanner.scan(`\x1b]52;c;${small}\x07`)).toEqual(["after-cap"]);
  });

  it("never lets bare 8-bit C1 bytes (0x9d / 0x9c) in UTF-8 Korean or emoji spoof or terminate OSC 52", () => {
    const scanner = createOsc52Scanner();
    // '핝' = 0xED 0x95 0x9D (ends with 0x9D!). Plain UTF-8 text followed by 52;c;... MUST NOT trigger OSC 52.
    const koreanSpoof = new TextEncoder().encode(`핝52;c;${toBase64(encodeAscii("spoofed"))}\x07`);
    expect(koreanSpoof).toContain(0x9d);
    expect(scanner.scan(koreanSpoof)).toEqual([]);

    // '한' = 0xED 0x95 0x9C (ends with 0x9C!). Inside an OSC 52 payload, non-ASCII bytes fail closed and never terminate early.
    const with0x9c = new Uint8Array([
      ...encodeAscii("\x1b]52;c;"),
      ...encodeAscii(toBase64(encodeAscii("hi"))),
      ...new TextEncoder().encode("한"),
      0x07,
    ]);
    expect(with0x9c).toContain(0x9c);
    expect(scanner.scan(with0x9c)).toEqual([]);
  });

  it("aborts in-progress OSC 52 on CAN (0x18), SUB (0x1a), invalid targets, malformed base64, and invalid UTF-8", () => {
    const scanner = createOsc52Scanner();
    const okB64 = toBase64(encodeAscii("ok"));
    expect(scanner.scan(`\x1b]52;c;${okB64}\x18\x07`)).toEqual([]);
    expect(scanner.scan(`\x1b]52;c;${okB64}\x1a\x07`)).toEqual([]);
    expect(scanner.scan(`\x1b]52;invalid!;${okB64}\x07`)).toEqual([]);
    expect(scanner.scan("\x1b]52;c;not_base64!!!\x07")).toEqual([]);
    // Non-canonical trailing padding bits rejected.
    expect(decodeOsc52Write(encodeAscii("c"), encodeAscii("AB=="))).toEqual({
      ok: false,
      reason: "invalid_base64",
    });
    // Invalid UTF-8 bytes inside valid base64 rejected.
    const badUtf8B64 = toBase64(new Uint8Array([0xff, 0xfe, 0x80]));
    expect(scanner.scan(`\x1b]52;c;${badUtf8B64}\x07`)).toEqual([]);

    // Non-52 OSC sequences are ignored and do not interfere with subsequent OSC 52.
    expect(scanner.scan(`\x1b]0;Window Title\x07\x1b]52;c;${okB64}\x07`)).toEqual(["ok"]);
  });

  it("reset() discards an unterminated OSC 52 sequence", () => {
    const scanner = createOsc52Scanner();
    const okB64 = toBase64(encodeAscii("stale"));
    expect(scanner.scan(`\x1b]52;c;${okB64}`)).toEqual([]);
    scanner.reset();
    expect(scanner.scan("\x07")).toEqual([]);
  });
});
