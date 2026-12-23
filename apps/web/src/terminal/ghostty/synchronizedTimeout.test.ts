import { expect, it, vi } from "vitest";
import { createHarness } from "./test/surfaceHarness";
import { resolveSynchronizedOutputTimeoutMs } from "./surface";

it.each([
  [null, 1_000],
  [0, 1_000],
  [50, 1_000],
  [150, 2_200],
  [400, 4_200],
  [5_000, 20_000],
])("waits for a synchronized update by the round trip (%s ms)", (rtt, timeout) => {
  expect(resolveSynchronizedOutputTimeoutMs(rtt)).toBe(timeout);
});

it("keeps a slow host's half-sent frame off the screen for longer than a near host's", async () => {
  const h = createHarness();
  const s = await h.create({ getTransportRttMs: () => 400 });
  h.snapshot.mockClear();
  s.write("\x1b[?2026hhalf");
  vi.advanceTimersByTime(4_100);
  h.flushFrame();
  expect(h.snapshot).not.toHaveBeenCalled();
  vi.advanceTimersByTime(200);
  h.flushFrame();
  expect(h.snapshot).toHaveBeenCalled();
});
