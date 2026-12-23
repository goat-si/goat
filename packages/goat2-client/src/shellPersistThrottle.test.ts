import { describe, expect, it, vi } from "vitest";
import { flushGoat2PendingPersistence, makePersistThrottle, SHELL_BASELINE_PERSIST_EVERY_MS } from "./shellPersistThrottle.ts";

describe("shell baseline persistence", () => {
  it("limits writes over a minute", () => {
    vi.useFakeTimers();
    let writes = 0;
    const throttle = makePersistThrottle(() => writes++, SHELL_BASELINE_PERSIST_EVERY_MS);
    for (let i = 0; i < 300; i++) { throttle.request(); vi.advanceTimersByTime(200); }
    expect(writes).toBeLessThanOrEqual(5);
    throttle.close(); vi.useRealTimers();
  });
  it("flushes pending work and remains usable", () => {
    vi.useFakeTimers();
    let writes = 0;
    const throttle = makePersistThrottle(() => writes++, 15000);
    throttle.request(); throttle.request();
    flushGoat2PendingPersistence();
    expect(writes).toBe(2);
    throttle.request(); vi.advanceTimersByTime(15000);
    expect(writes).toBe(3);
    throttle.close(); vi.useRealTimers();
  });
});
