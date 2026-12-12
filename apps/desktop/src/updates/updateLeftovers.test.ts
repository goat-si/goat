import assert from "node:assert/strict";
import { test } from "node:test";
import { parsePlist } from "./updateLeftovers.ts";

test("plist text preserves long and surrogate contents across entity decoding", () => {
  assert.equal(parsePlist("<plist><string></string></plist>"), "");
  const value = "a".repeat(100_000) + "😀\ud800";
  assert.equal(parsePlist(`<plist><string>${value}&amp;b</string></plist>`), value + "&b");
});
