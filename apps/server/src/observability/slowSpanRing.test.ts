import { assert, it } from "@effect/vitest";
import * as SlowSpanRing from "./slowSpanRing.ts";

it("bounds retained spans across many distinct milliseconds", () => {
  const ring = SlowSpanRing.makeBuffer();
  for (let i = 0; i < 50_000; i++) {
    ring.add({ name: `span-${i}`, durationMs: 200 + i, endTime: i });
  }
  assert.isAtMost(ring.size(), 7 * 16);
  assert.isAtLeast(ring.size(), 16);
  assert.equal(ring.recent(50_000)[0]?.name, "span-49999");
  assert.equal(ring.recent(110_000).length, 0);
});

it("retains a later slow span after older slower spans expire", () => {
  const ring = SlowSpanRing.makeBuffer();
  for (let i = 0; i < 16; i++) {
    ring.add({ name: `older-${i}`, durationMs: 1000 + i, endTime: 1_000 });
  }
  ring.add({ name: "later", durationMs: 250, endTime: 11_000 });
  assert.deepEqual(
    ring.recent(61_001).map((span) => span.name),
    ["later"],
  );
});

it("keeps a span through the exact rolling-window boundary", () => {
  const ring = SlowSpanRing.makeBuffer();
  ring.add({ name: "boundary", durationMs: 300, endTime: 9_999 });
  ring.add({ name: "new", durationMs: 250, endTime: 69_999 });
  assert.deepEqual(
    ring.recent(69_999).map((span) => span.name),
    ["boundary", "new"],
  );
  assert.deepEqual(
    ring.recent(70_000).map((span) => span.name),
    ["new"],
  );
});
