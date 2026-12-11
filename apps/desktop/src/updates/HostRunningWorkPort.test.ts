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

  it("queries attached service hosts via attachedWorkStatus and fails closed on errors", async () => {
    let busyThreads = 3;
    let attachedMode: "ok" | "null" | "error" = "ok";
    const state: {
      mode: "owned" | "attached" | null;
      phase: string;
      owner: "app" | "service" | null;
    } = {
      mode: "attached",
      phase: "ready",
      owner: "service",
    };

    const source: HostWorkStatusSource = {
      state,
      async workStatus() {
        return null;
      },
      async attachedWorkStatus() {
        if (attachedMode === "error") throw new Error("connection refused");
        if (attachedMode === "null") return null;
        return { busyThreads };
      },
    };

    const adapter = createHostRunningWorkAdapter({ source, pollIntervalMs: 5_000 });
    await adapter.refresh();
    assert.equal(adapter.count(), 3);

    busyThreads = 0;
    await adapter.refresh();
    assert.equal(adapter.count(), 0);

    // Null/error on live attached service host fails closed (>= 1)
    attachedMode = "null";
    await adapter.refresh();
    assert.equal(adapter.count(), 1);

    attachedMode = "error";
    await adapter.refresh();
    assert.equal(adapter.count(), 1);

    // Leaving ready state clears count immediately
    state.phase = "stopped";
    adapter.notifyHostStateChange();
    assert.equal(adapter.count(), 0);
    adapter.dispose();
  });

  it("falls back to loopback /lifecycle query when attached host exposes token and port", async () => {
    let observedAuth: string | null = null;
    const source: HostWorkStatusSource = {
      state: {
        mode: "attached",
        phase: "ready",
        owner: "service",
        token: "svc-token-123",
        announce: { port: 43123 },
      },
      async workStatus() {
        return null;
      },
    };

    const adapter = createHostRunningWorkAdapter({
      source,
      pollIntervalMs: 5_000,
      fetch: async (input, init) => {
        assert.equal(String(input), "http://127.0.0.1:43123/lifecycle");
        const headers = init?.headers as Record<string, string> | undefined;
        observedAuth = headers?.authorization ?? null;
        return new Response(JSON.stringify({ busyThreads: 4 }), { status: 200 });
      },
    });

    await adapter.refresh();
    assert.equal(observedAuth, "Bearer svc-token-123");
    assert.equal(adapter.count(), 4);
    adapter.dispose();
  });

  it("arms its poll timer only while subscribed and the host is ready (PR-059)", () => {
    const state: { mode: "owned" | "attached" | null; phase: string } = { mode: null, phase: "starting" };
    const source: HostWorkStatusSource = {
      state,
      async workStatus() {
        return { busyThreads: 0 };
      },
    };
    const realSetInterval = globalThis.setInterval;
    const realClearInterval = globalThis.clearInterval;
    const armed = new Set<unknown>();
    globalThis.setInterval = ((handler: () => void, ms?: number) => {
      const timer = realSetInterval(handler, ms);
      armed.add(timer);
      return timer;
    }) as typeof globalThis.setInterval;
    globalThis.clearInterval = ((timer: ReturnType<typeof setInterval> | undefined) => {
      armed.delete(timer);
      realClearInterval(timer);
    }) as typeof globalThis.clearInterval;
    const adapter = createHostRunningWorkAdapter({ source, pollIntervalMs: 60_000 });
    try {
      const off = adapter.subscribe(() => undefined);
      assert.equal(armed.size, 0, "a host that is not ready is not polled");

      state.mode = "owned";
      state.phase = "ready";
      adapter.notifyHostStateChange();
      assert.equal(armed.size, 1, "the ready host is polled while someone waits on the count");

      state.phase = "stopping";
      adapter.notifyHostStateChange();
      assert.equal(armed.size, 0, "a stopping host is not polled");

      state.phase = "ready";
      adapter.notifyHostStateChange();
      assert.equal(armed.size, 1);

      off();
      assert.equal(armed.size, 0, "nobody waiting: nothing polls");
      adapter.notifyHostStateChange();
      assert.equal(armed.size, 0, "a host state change without subscribers arms nothing");
    } finally {
      adapter.dispose();
      globalThis.setInterval = realSetInterval;
      globalThis.clearInterval = realClearInterval;
    }
  });
});
