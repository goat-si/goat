import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import { FREE_PHONE_SLOTS_WAIT_MS, freeRustHttpSlotsBeforeGoDial, setRunningRustHttpForTests } from "./penPhoneSlots";

const slot = globalThis as { expo?: { modules?: Record<string, unknown> | null } };

afterEach(() => {
  setRunningRustHttpForTests(undefined);
  vi.useRealTimers();
});

describe("freeRustHttpSlotsBeforeGoDial", () => {
  it("asks the running Rust HTTP service, read from the Expo module table, for this key and node only", async () => {
    const closeIdleForNode = vi.fn(async (_json: string) => '{"closed":true}');
    const saved = slot.expo;
    try {
      slot.expo = { modules: { GoatPenRs: { HttpMedia: { started: () => true, closeIdleForNode } } } };
      await freeRustHttpSlotsBeforeGoDial("key", "node");
      expect(closeIdleForNode).toHaveBeenCalledExactlyOnceWith(JSON.stringify({ noiseKey: "key", nodeId: "node" }));
      // No service in this process: nothing is asked (and none is started).
      slot.expo = { modules: { GoatPenRs: { HttpMedia: { started: () => false, closeIdleForNode } } } };
      await freeRustHttpSlotsBeforeGoDial("key", "node");
      // A binary without the call, or without GoatPenRs.
      slot.expo = { modules: { GoatPenRs: { HttpMedia: { started: () => true } } } };
      await freeRustHttpSlotsBeforeGoDial("key", "node");
      slot.expo = { modules: {} };
      await freeRustHttpSlotsBeforeGoDial("key", "node");
      expect(closeIdleForNode).toHaveBeenCalledOnce();
    } finally {
      slot.expo = saved;
    }
  });

  it("never holds a dial past its bound, and a failure frees nothing", async () => {
    vi.useFakeTimers();
    setRunningRustHttpForTests({ started: () => true, closeIdleForNode: () => new Promise(() => undefined) });
    let done = false;
    const wait = freeRustHttpSlotsBeforeGoDial("key", "node").then(() => {
      done = true;
    });
    await vi.advanceTimersByTimeAsync(FREE_PHONE_SLOTS_WAIT_MS - 1);
    expect(done).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    await wait;
    setRunningRustHttpForTests({
      started: () => true,
      closeIdleForNode: async () => {
        throw new Error("native failure");
      },
    });
    await expect(freeRustHttpSlotsBeforeGoDial("key", "node")).resolves.toBeUndefined();
  });
});
