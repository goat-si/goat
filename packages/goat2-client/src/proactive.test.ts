import { describe, expect, it } from "vitest";
import {
  sha256HexUtf8,
} from "./proactive.ts";

describe("proactive client helpers", () => {
  it("computes standard FIPS 180-4 SHA-256 digests including UTF-8 and emoji", () => {
    const vectors: ReadonlyArray<readonly [string, string]> = [
      ["", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"],
      ["abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"],
      ["확인했습니다 👍", "a753246849adfb9abe6f8528d884ca9dd9f497965da556e23d6e4e0cc29aa45c"],
      ["a".repeat(200), "c2a908d98f5df987ade41b5fce213067efbcc21ef2240212a41e54b5e7c28ae5"],
    ];
    for (const [sample, expected] of vectors) {
      expect(sha256HexUtf8(sample)).toBe(expected);
    }
  });
});
