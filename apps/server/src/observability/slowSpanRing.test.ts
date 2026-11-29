import { assert, it } from "@effect/vitest";
import * as SlowSpanRing from "./slowSpanRing.ts";

it("bounds retained spans across many distinct milliseconds", () => {
  const ring = SlowSpanRing.makeBuffer();
  for (let i = 0; i < 50_000; i++) {
    ring.add({ name: `span-${i}`, durationMs: 200 + i, endTime: i });
  }
  assert.equal(ring.size(), 16);
  assert.equal(ring.recent(50_000)[0]?.name, "span-49999");
  assert.equal(ring.recent(110_000).length, 0);
});
