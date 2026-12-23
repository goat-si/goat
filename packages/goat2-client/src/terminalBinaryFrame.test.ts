import { describe, expect, it } from "vitest";

declare const TextEncoder: new () => { encode(input: string): Uint8Array };
import {
  createStreamingUtf8Decoder,
  decodeTerminalBinaryFrame,
  isTerminalBinaryFrame,
  TERMINAL_WS_BINARY_FLAG_GAP,
  TERMINAL_WS_BINARY_FLAG_RESET,
  TERMINAL_WS_BINARY_FLAG_SEQ,
  TERMINAL_WS_BINARY_HEADER_LEN,
  TERMINAL_WS_BINARY_MAGIC_0,
  TERMINAL_WS_BINARY_MAGIC_1,
  TERMINAL_WS_BINARY_VERSION,
} from "./terminalBinaryFrame.ts";

function buildT1(opts: {
  subId: string;
  terminalId: string;
  epoch: number;
  position: number;
  gap?: boolean;
  reset?: boolean;
  seq?: number;
  data: Uint8Array;
  flagsOverride?: number;
  versionOverride?: number;
}): Uint8Array {
  const enc = new TextEncoder();
  const subBytes = enc.encode(opts.subId);
  const termBytes = enc.encode(opts.terminalId);
  const header = TERMINAL_WS_BINARY_HEADER_LEN + (opts.seq === undefined ? 0 : 8);
  const out = new Uint8Array(
    header + subBytes.length + termBytes.length + opts.data.length,
  );
  const view = new DataView(out.buffer);
  out[0] = TERMINAL_WS_BINARY_MAGIC_0;
  out[1] = TERMINAL_WS_BINARY_MAGIC_1;
  out[2] = opts.versionOverride ?? TERMINAL_WS_BINARY_VERSION;
  out[3] =
    opts.flagsOverride ??
    ((opts.gap ? TERMINAL_WS_BINARY_FLAG_GAP : 0) |
      (opts.reset ? TERMINAL_WS_BINARY_FLAG_RESET : 0) |
      (opts.seq === undefined ? 0 : TERMINAL_WS_BINARY_FLAG_SEQ));
  view.setBigUint64(4, BigInt(opts.epoch), false);
  view.setBigUint64(12, BigInt(opts.position), false);
  view.setUint16(20, subBytes.length, false);
  view.setUint16(22, termBytes.length, false);
  view.setUint32(24, opts.data.length, false);
  if (opts.seq !== undefined) view.setBigUint64(TERMINAL_WS_BINARY_HEADER_LEN, BigInt(opts.seq), false);
  out.set(subBytes, header);
  out.set(termBytes, header + subBytes.length);
  out.set(opts.data, header + subBytes.length + termBytes.length);
  return out;
}

describe("terminalBinaryFrame (T1)", () => {
  it("reads the sequence number behind its flag and refuses a cut or unsafe one", () => {
    const base = { subId: "s", terminalId: "t", epoch: 1, position: 2, data: new Uint8Array([104, 105]) };
    const plain = decodeTerminalBinaryFrame(buildT1(base));
    expect(plain.ok && "seq" in plain.frame).toBe(false);
    const wire = buildT1({ ...base, seq: 41 });
    const decoded = decodeTerminalBinaryFrame(wire);
    expect(decoded).toMatchObject({ ok: true, frame: { subId: "s", terminalId: "t", seq: 41 } });
    if (decoded.ok) expect([...decoded.frame.bytes]).toEqual([104, 105]);
    expect(decodeTerminalBinaryFrame(wire.subarray(0, 32))).toEqual({ ok: false, reason: "truncated" });
    wire.fill(0xff, TERMINAL_WS_BINARY_HEADER_LEN, TERMINAL_WS_BINARY_HEADER_LEN + 8);
    expect(decodeTerminalBinaryFrame(wire)).toEqual({ ok: false, reason: "unsafe_cursor" });
  });

  it("decodes T1 frames zero-copy with exact Korean, emoji, and ANSI bytes", () => {
    const raw = new TextEncoder().encode("안녕🚀\x1b[32mOK\x1b[0m");
    const wire = buildT1({
      subId: "term-1",
      terminalId: "host-t9",
      epoch: 4,
      position: 987654,
      gap: true,
      reset: true,
      data: raw,
    });
    expect(isTerminalBinaryFrame(wire)).toBe(true);
    const decoded = decodeTerminalBinaryFrame(wire.buffer as ArrayBuffer);
    expect(decoded.ok).toBe(true);
    if (!decoded.ok) return;
    expect(decoded.frame.type).toBe("terminal_output");
    expect(decoded.frame.subId).toBe("term-1");
    expect(decoded.frame.terminalId).toBe("host-t9");
    expect(decoded.frame.cursor).toEqual({ epoch: 4, position: 987654 });
    expect(decoded.frame.gap).toBe(true);
    expect(decoded.frame.reset).toBe(true);
    expect(decoded.frame.bytes).toEqual(raw);
    expect(decoded.frame.bytes.buffer).toBe(wire.buffer);
  });

  it("rejects truncated, reserved-flag, unsafe-cursor, empty-id, and length-mismatched frames", () => {
    const raw = new TextEncoder().encode("ok");
    expect(decodeTerminalBinaryFrame(new Uint8Array([0x54, 0x31]))).toEqual({
      ok: false,
      reason: "truncated",
    });
    expect(
      decodeTerminalBinaryFrame(
        buildT1({ subId: "s", terminalId: "t", epoch: 1, position: 1, data: raw, flagsOverride: 0x08 }),
      ),
    ).toEqual({ ok: false, reason: "invalid_header" });
    expect(
      decodeTerminalBinaryFrame(
        buildT1({ subId: "s", terminalId: "t", epoch: 1, position: 1, data: raw, versionOverride: 2 }),
      ),
    ).toEqual({ ok: false, reason: "invalid_header" });
    expect(
      decodeTerminalBinaryFrame(
        buildT1({ subId: "", terminalId: "t", epoch: 1, position: 1, data: raw }),
      ),
    ).toEqual({ ok: false, reason: "invalid_id" });

    const valid = buildT1({ subId: "s", terminalId: "t", epoch: 1, position: 1, data: raw });
    expect(decodeTerminalBinaryFrame(valid.subarray(0, valid.length - 1))).toEqual({
      ok: false,
      reason: "length_mismatch",
    });

    // Cursor above Number.MAX_SAFE_INTEGER refused.
    const hugeCursor = buildT1({ subId: "s", terminalId: "t", epoch: 1, position: 1, data: raw });
    new DataView(hugeCursor.buffer).setBigUint64(12, BigInt(Number.MAX_SAFE_INTEGER) + 1n, false);
    expect(decodeTerminalBinaryFrame(hugeCursor)).toEqual({ ok: false, reason: "unsafe_cursor" });
  });

  it("streaming UTF-8 decoder preserves split Korean and emoji bytes across arbitrary boundaries", () => {
    const decoder = createStreamingUtf8Decoder();
    const bytes = new TextEncoder().encode("안녕하세요🚀끝");
    // Feed 1 byte at a time so every multi-byte Korean (3B) and emoji (4B) sequence splits.
    let text = "";
    for (let i = 0; i < bytes.length; i += 1) {
      text += decoder.decode(bytes.subarray(i, i + 1));
    }
    expect(text).toBe("안녕하세요🚀끝");
    expect(text).not.toContain("\uFFFD");

    // Reset drops an incomplete trailing sequence without contaminating the next stream.
    decoder.decode(bytes.subarray(0, 2)); // 2/3 bytes of '안'
    decoder.reset();
    expect(decoder.decode(new TextEncoder().encode("OK"))).toBe("OK");
  });
});
