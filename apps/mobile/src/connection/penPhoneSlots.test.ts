import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import {
  createGoDialGuard,
  dialGoAfterFreeingSlots,
  FREE_PHONE_SLOTS_WAIT_MS,
  freeRustHttpSlotsBeforeGoDial,
  GoDialCancelledError,
  setRunningRustHttpForTests,
} from "./penPhoneSlots";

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

function gate() {
  let open!: () => void;
  const opened = new Promise<void>((resolve) => {
    open = resolve;
  });
  return { open, opened };
}

describe("dialGoAfterFreeingSlots", () => {
  const target = { noiseKey: "key", nodeId: "node" };

  it("frees the slots, loads GoatPen, then dials", async () => {
    const order: string[] = [];
    setRunningRustHttpForTests({
      started: () => true,
      closeIdleForNode: async () => {
        order.push("free");
      },
    });
    const result = await dialGoAfterFreeingSlots(
      target,
      createGoDialGuard(),
      async () => {
        order.push("load");
        return { pair: async () => "opened" };
      },
      async (pen) => {
        order.push("dial");
        return pen.pair();
      },
    );
    expect(result).toBe("opened");
    expect(order).toEqual(["free", "load", "dial"]);
  });

  it("a cancel while the slot close is held ends the dial at once and never loads or dials Go", async () => {
    const held = gate();
    const asked = gate();
    setRunningRustHttpForTests({
      started: () => true,
      closeIdleForNode: async () => {
        asked.open();
        await held.opened;
      },
    });
    const load = vi.fn(async () => ({}));
    const dial = vi.fn(async () => "socket");
    const guard = createGoDialGuard();
    const dialing = dialGoAfterFreeingSlots(target, guard, load, dial);
    await asked.opened;
    guard.cancel();
    // Rejects while the close is still held: the cancel does not wait for the slot bound.
    await expect(dialing).rejects.toBeInstanceOf(GoDialCancelledError);
    // The dial has ended, so releasing the close cannot start the load or the dial afterwards.
    held.open();
    expect(load).not.toHaveBeenCalled();
    expect(dial).not.toHaveBeenCalled();
  });

  it("a cancel during the module load is checked again before the dial", async () => {
    setRunningRustHttpForTests(null);
    const loaded = gate();
    const loading = gate();
    const dial = vi.fn(async () => "pairing");
    const guard = createGoDialGuard();
    const dialing = dialGoAfterFreeingSlots(
      target,
      guard,
      async () => {
        loading.open();
        await loaded.opened;
        return {};
      },
      dial,
    );
    await loading.opened;
    guard.cancel();
    loaded.open();
    await expect(dialing).rejects.toBeInstanceOf(GoDialCancelledError);
    expect(dial).not.toHaveBeenCalled();
    // An attempt cancelled before it starts asks nothing.
    await expect(dialGoAfterFreeingSlots(target, guard, async () => ({}), dial)).rejects.toBeInstanceOf(GoDialCancelledError);
    expect(dial).not.toHaveBeenCalled();
  });
});
