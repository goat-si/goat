import { describe, expect, it } from "vitest";
import { utf8ByteLength } from "./utf8.ts";

// Node has TextEncoder; this package's types carry no DOM or Node lib.
const encoder = new (globalThis as unknown as { TextEncoder: new () => { encode(text: string): Uint8Array } }).TextEncoder();
const encoded = (text: string) => encoder.encode(text).length;

const PIECES = ["a", "~", "\u00e9", "\u07ff", "\u0800", "\u4e2d", "\uffff", "\ud83d\ude00", "\udbff\udfff", "\ud800", "\udc00", "\udbff"];

function seeded(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** The ends of the whole code points (a pair is one; a lone surrogate is one), as the counter walks them. */
function codePointEnds(text: string): number[] {
  const ends: number[] = [];
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    const low = text.charCodeAt(i + 1);
    if (code >= 0xd800 && code <= 0xdbff && low >= 0xdc00 && low <= 0xdfff) i++;
    ends.push(i + 1);
  }
  return ends;
}

/** The capped answer from TextEncoder: the first whole code-point prefix whose length passes the cap, else the whole. */
function cappedByEncoder(text: string, cap: number): number {
  for (const end of codePointEnds(text)) {
    const bytes = encoded(text.slice(0, end));
    if (bytes > cap) return bytes;
  }
  return encoded(text);
}

describe("utf8ByteLength", () => {
  it("matches TextEncoder on random text with pairs and lone surrogates, uncapped and capped", () => {
    const random = seeded(3);
    let checks = 0;
    for (let n = 0; n < 4000; n++) {
      let text = "";
      const length = Math.floor(random() * 24);
      for (let i = 0; i < length; i++) text += PIECES[Math.floor(random() * PIECES.length)];
      const whole = encoded(text);
      expect(utf8ByteLength(text)).toBe(whole);
      for (const cap of [0, 1, 2, 3, 4, Math.floor(random() * (whole + 2)), whole - 1, whole, whole + 1]) {
        if (cap < 0) continue;
        const capped = utf8ByteLength(text, cap);
        expect(capped).toBe(cappedByEncoder(text, cap));
        expect(capped > cap).toBe(whole > cap);
        checks++;
      }
    }
    expect(checks).toBeGreaterThan(30000);
  });

  it("stops at the first whole code point over the cap", () => {
    expect(utf8ByteLength("abc", 0)).toBe(1);
    expect(utf8ByteLength("a\ud83d\ude00b", 1)).toBe(5);
    expect(utf8ByteLength("\ud800\ud800", 2)).toBe(3);
  });

  it("decides the 8 MiB frame limit at the exact byte", () => {
    const cap = 8 * 1024 * 1024;
    expect(utf8ByteLength("a".repeat(cap), cap)).toBe(cap);
    expect(utf8ByteLength("\u00e9".repeat(cap / 2), cap)).toBe(cap);
    expect(utf8ByteLength("\u00e9".repeat(cap / 2) + "a", cap)).toBe(cap + 1);
    expect(utf8ByteLength("a".repeat(cap - 1) + "\ud83d\ude00", cap)).toBe(cap + 3);
    expect(utf8ByteLength("a".repeat(cap - 1) + "\ud800", cap)).toBe(cap + 2);
  });
});
