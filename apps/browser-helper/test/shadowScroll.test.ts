import { describe, expect, it } from "vitest";
import { dispatchWheelWithShadowFallback } from "../src/shadowScroll.ts";
import type { PageLike } from "../src/pageAdapter.ts";

function fakeScrollPage(opts: {
  readonly scrollOffsetsAtPoint: (x: number, y: number) => Promise<{ windowX: number; windowY: number; innerLeft: number; innerTop: number } | null>;
  readonly scrollAtPoint?: (x: number, y: number, dx: number, dy: number) => Promise<boolean>;
}): { page: PageLike; wheelCalls: number; fallbackCalls: number } {
  let wheelCalls = 0;
  let fallbackCalls = 0;
  const page = {
    async mouseWheel() {
      wheelCalls += 1;
    },
    scrollOffsetsAtPoint: opts.scrollOffsetsAtPoint,
    async scrollAtPoint(x: number, y: number, dx: number, dy: number) {
      fallbackCalls += 1;
      return opts.scrollAtPoint ? opts.scrollAtPoint(x, y, dx, dy) : true;
    },
  } as unknown as PageLike;
  return {
    page,
    get wheelCalls() {
      return wheelCalls;
    },
    get fallbackCalls() {
      return fallbackCalls;
    },
  };
}

describe("dispatchWheelWithShadowFallback (B012)", () => {
  const zero = { windowX: 0, windowY: 0, innerLeft: 0, innerTop: 0 };

  it("falls back once only after positively observing 0px movement across the settle window", async () => {
    const stub = fakeScrollPage({
      scrollOffsetsAtPoint: async () => zero,
    });
    const t0 = Date.now();
    await dispatchWheelWithShadowFallback(stub.page, { x: 100, y: 120 }, 0, 240, zero, () => false);
    const elapsed = Date.now() - t0;
    expect(stub.wheelCalls).toBe(1);
    expect(stub.fallbackCalls).toBe(1);
    expect(elapsed).toBeGreaterThanOrEqual(120);
  });

  it("does NOT fall back when async wheel scroll settles within the bounded window", async () => {
    let calls = 0;
    const stub = fakeScrollPage({
      scrollOffsetsAtPoint: async () => {
        calls += 1;
        // First immediate post-wheel read is 0; async wheel lands on the next poll.
        return { windowX: 0, windowY: 0, innerLeft: 0, innerTop: calls >= 2 ? 240 : 0 };
      },
    });
    await dispatchWheelWithShadowFallback(stub.page, { x: 100, y: 120 }, 0, 240, zero, () => false);
    expect(stub.wheelCalls).toBe(1);
    expect(stub.fallbackCalls).toBe(0);
    expect(calls).toBeGreaterThanOrEqual(2);
  });

  it("does NOT fall back when post-wheel offset probe fails (returns null or rejects)", async () => {
    const stub = fakeScrollPage({
      scrollOffsetsAtPoint: async () => {
        throw new Error("Execution context was destroyed");
      },
    });
    await dispatchWheelWithShadowFallback(stub.page, { x: 100, y: 120 }, 0, 240, zero, () => false);
    expect(stub.wheelCalls).toBe(1);
    expect(stub.fallbackCalls).toBe(0);
  });

  it("does NOT fall back when an initial 0px read is followed by probe failures (no stale lastValidAfter)", async () => {
    let calls = 0;
    const stub = fakeScrollPage({
      scrollOffsetsAtPoint: async () => {
        calls += 1;
        if (calls === 1) return zero;
        return null;
      },
    });
    await dispatchWheelWithShadowFallback(stub.page, { x: 100, y: 120 }, 0, 240, zero, () => false);
    expect(stub.wheelCalls).toBe(1);
    expect(stub.fallbackCalls).toBe(0);
    expect(calls).toBeGreaterThanOrEqual(2);
  });
});
