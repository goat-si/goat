import assert from "node:assert/strict";
import { test } from "node:test";
import { routeGlob } from "./AutomationRoutes.ts";

test("route glob preserves escaped and wildcard pattern source", () => {
  assert.equal(routeGlob("").source, "^$");
  assert.equal(routeGlob(String.raw`a\*?b`).source, String.raw`^a\*.b$`);
  const literal = "a".repeat(100_000) + "😀\ud800";
  assert.equal(routeGlob(literal).source, `^${literal}$`);
});
