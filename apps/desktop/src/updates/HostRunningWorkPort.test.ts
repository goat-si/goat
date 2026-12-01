import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createHostRunningWorkAdapter, type HostWorkStatusSource } from "./HostRunningWorkPort.ts";

describe("HostRunningWorkAdapter", () => {
  it("refreshes busy thread counts, notifies on changes, and stops polling when unsubscribed", async () => {
    let busyThreads = 2;
    let calls = 0;
    const source: HostWorkStatusSource = {
      state: { mode: "owned", phase: "ready" },
      async workStatus() {
        calls += 1;
        return { busyThreads };
      },
    };

    const adapter = createHostRunningWorkAdapter({ source, pollIntervalMs: 50 });
    const observed: number[] = [];
    const unsubscribe = adapter.subscribe(() => {
      observed.push(adapter.count());
    });

    await adapter.refresh();
    assert.equal(adapter.count(), 2);
    assert.deepEqual(observed, [2]);

    // Same count does not re-notify
    await adapter.refresh();
    assert.deepEqual(observed, [2]);

    // Dropping to 0 notifies
    busyThreads = 0;
    await adapter.refresh();
    assert.equal(adapter.count(), 0);
    assert.deepEqual(observed, [2, 0]);

    // Unsubscribe stops polling (and idempotent second call is safe)
    unsubscribe();
    unsubscribe();
    const callsAtUnsubscribe = calls;
    await new Promise((resolve) => setTimeout(resolve, 120));
    assert.equal(calls, callsAtUnsubscribe);
    adapter.dispose();
  });

  it("drops count to zero immediately when host leaves owned/ready state", async () => {
    const state: { mode: "owned" | "attached" | null; phase: string } = {
      mode: "owned",
      phase: "ready",
    };
    const source: HostWorkStatusSource = {
      state,
      async workStatus() {
        return { busyThreads: 3 };
      },
    };

    const adapter = createHostRunningWorkAdapter({ source, pollIntervalMs: 5_000 });
    const observed: number[] = [];
    const off = adapter.subscribe(() => observed.push(adapter.count()));
    await adapter.refresh();
    assert.equal(adapter.count(), 3);

    state.phase = "stopped";
    adapter.notifyHostStateChange();
    assert.equal(adapter.count(), 0);
    assert.deepEqual(observed, [3, 0]);

    off();
    adapter.dispose();
  });

  it("fails closed to non-zero when workStatus returns null or throws while owned and ready", async () => {
    let mode: "ok" | "null" | "error" = "null";
    const source: HostWorkStatusSource = {
      state: { mode: "owned", phase: "ready" },
      async workStatus() {
        if (mode === "error") throw new Error("timeout");
        if (mode === "null") return null;
        return { busyThreads: 0 };
      },
    };

    const adapter = createHostRunningWorkAdapter({ source, pollIntervalMs: 5_000 });
    assert.equal(adapter.count(), 0);

    // Null response on initial refresh must fail closed (>= 1), never look idle
    await adapter.refresh();
    assert.equal(adapter.count(), 1);

    // Explicit idle response drops back to 0
    mode = "ok";
    await adapter.refresh();
    assert.equal(adapter.count(), 0);

    // Error/timeout response fails closed back to >= 1
    mode = "error";
    await adapter.refresh();
    assert.equal(adapter.count(), 1);
    adapter.dispose();
  });
});
