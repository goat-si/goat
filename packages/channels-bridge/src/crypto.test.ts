import { describe, expect, it } from "vitest";
import { base64UrlEncode, hexEncode } from "./crypto.ts";

describe("byte encoding", () => {
  it("matches standard encoding across chunk boundaries and for empty input", () => {
    for (const length of [0, 0x7fff, 0x8000, 0x8001, 200_000]) {
      const bytes = Uint8Array.from({ length }, (_, i) => i % 256);
      const cycle = Array.from({ length: 256 }, (_, i) => String.fromCharCode(i)).join("");
      const binary = cycle.repeat(Math.ceil(length / 256)).slice(0, length);
      const hexCycle = Array.from({ length: 256 }, (_, i) => i.toString(16).padStart(2, "0")).join("");
      expect(base64UrlEncode(bytes)).toBe(btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, ""));
      expect(hexEncode(bytes)).toBe(hexCycle.repeat(Math.ceil(length / 256)).slice(0, length * 2));
    }
  });
});
