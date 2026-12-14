// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ScopedUsageLedger } from "@goat2/client";
import { WARMING_RETRY_MS, hasWarmingMachines, useScopedUsageLedger, type ScopedUsageLedgerState, type UsageLedgerTarget } from "./useScopedUsageLedger.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

const answer = (tag: string) => ({ snapshot: { generatedAt: tag }, scope: { machines: [], omittedMachines: 0 } }) as unknown as ScopedUsageLedger;

let unmount: (() => void) | null = null;
afterEach(() => {
  unmount?.();
  unmount = null;
});

function harness() {
  const calls: Array<{ target: UsageLedgerTarget; refresh: boolean; done: ReturnType<typeof deferred<ScopedUsageLedger | null>> }> = [];
  const client = {
    queryScopedUsageLedger(target: UsageLedgerTarget, options?: { readonly refresh?: boolean }) {
      const done = deferred<ScopedUsageLedger | null>();
      calls.push({ target, refresh: options?.refresh === true, done });
      return done.promise;
    },
  };
  let state: ScopedUsageLedgerState | null = null;
  function Probe(props: { supported: boolean | null; target: UsageLedgerTarget | null }) {
    state = useScopedUsageLedger(client, props.supported, props.target);
    return null;
  }
  const host = document.createElement("div");
  const root = createRoot(host);
  unmount = () => act(() => root.unmount());
  const render = (supported: boolean | null, target: UsageLedgerTarget | null) => act(() => root.render(<Probe supported={supported} target={target} />));
  return { calls, render, get state() { return state as ScopedUsageLedgerState | null; } };
}

describe("useScopedUsageLedger", () => {
  it("reads once per target, never on an older host, and keeps the last answer through a refresh", async () => {
    const h = harness();
    h.render(true, null);
    expect(h.state?.status).toBe("local");
    expect(h.calls).toHaveLength(0);

    h.render(false, { fleet: true });
    expect(h.state?.status).toBe("unsupported");
    expect(h.calls).toHaveLength(0);

    h.render(true, { fleet: true });
    expect(h.state?.status).toBe("loading");
    expect(h.calls).toHaveLength(1);
    // A re-render with a new but equal target object does not read again.
    h.render(true, { fleet: true });
    expect(h.calls).toHaveLength(1);
    await act(async () => h.calls[0]?.done.resolve(answer("first")));
    expect(h.state?.status).toBe("ready");

    let refreshing: Promise<void> | undefined;
    act(() => {
      refreshing = h.state?.refresh();
    });
    expect(h.calls.at(-1)?.refresh).toBe(true);
    expect(h.state?.status).toBe("ready");
    expect(h.state?.ledger?.snapshot.generatedAt).toBe("first");
    await act(async () => {
      h.calls.at(-1)?.done.resolve(answer("second"));
      await refreshing;
    });
    expect(h.state?.ledger?.snapshot.generatedAt).toBe("second");

    // Another machine: its own read; a refusal reads as failed, never as the fleet's answer.
    h.render(true, { machine: { nodeId: "studio", name: "studio" } });
    expect(h.state?.status).toBe("loading");
    await act(async () => h.calls.at(-1)?.done.resolve(null));
    expect(h.state?.status).toBe("failed");
    expect(h.state?.ledger).toBeNull();
  });

  it("drops an answer that arrives after the target changed", async () => {
    const h = harness();
    h.render(true, { machine: { nodeId: "a", name: "a" } });
    h.render(true, { machine: { nodeId: "b", name: "b" } });
    await act(async () => h.calls[0]?.done.resolve(answer("from-a")));
    expect(h.state?.status).toBe("loading");
    await act(async () => h.calls[1]?.done.resolve(answer("from-b")));
    expect(h.state?.ledger?.snapshot.generatedAt).toBe("from-b");
  });
});

describe("useScopedUsageLedger stale answers", () => {
  it("keeps the selected target's answer when an older refresh of another target finishes later", async () => {
    const h = harness();
    const a = { machine: { nodeId: "a", name: "a" } } as const;
    const b = { machine: { nodeId: "b", name: "b" } } as const;
    h.render(true, a);
    await act(async () => h.calls[0]?.done.resolve(answer("a-1")));
    let refreshingA: Promise<void> | undefined;
    act(() => {
      refreshingA = h.state?.refresh();
    });
    h.render(true, b);
    await act(async () => h.calls.at(-1)?.done.resolve(answer("b-1")));
    expect(h.state?.ledger?.snapshot.generatedAt).toBe("b-1");
    // A's refresh lands after B's answer: B stays on screen and ready.
    await act(async () => {
      h.calls[1]?.done.resolve(answer("a-2"));
      await refreshingA;
    });
    expect(h.state?.status).toBe("ready");
    expect(h.state?.ledger?.snapshot.generatedAt).toBe("b-1");
  });

  it("never lets an older read of the same target overwrite a newer refresh", async () => {
    const h = harness();
    h.render(true, { fleet: true });
    let refreshing: Promise<void> | undefined;
    act(() => {
      refreshing = h.state?.refresh();
    });
    await act(async () => {
      h.calls[1]?.done.resolve(answer("refreshed"));
      await refreshing;
    });
    await act(async () => h.calls[0]?.done.resolve(answer("initial")));
    expect(h.state?.ledger?.snapshot.generatedAt).toBe("refreshed");
  });

  it("clears cached answers on client swap and retries a failed target on reconnect", async () => {
    const callsA: Array<{ done: ReturnType<typeof deferred<ScopedUsageLedger | null>> }> = [];
    const callsB: Array<{ done: ReturnType<typeof deferred<ScopedUsageLedger | null>> }> = [];
    const clientA = {
      queryScopedUsageLedger() {
        const done = deferred<ScopedUsageLedger | null>();
        callsA.push({ done });
        return done.promise;
      },
    };
    const clientB = {
      queryScopedUsageLedger() {
        const done = deferred<ScopedUsageLedger | null>();
        callsB.push({ done });
        return done.promise;
      },
    };
    let state: ScopedUsageLedgerState | null = null;
    function Probe(props: {
      client: typeof clientA;
      connected: boolean | number;
      target: UsageLedgerTarget | null;
    }) {
      state = useScopedUsageLedger(props.client, true, props.target, props.connected);
      return null;
    }
    const host = document.createElement("div");
    const root = createRoot(host);
    unmount = () => act(() => root.unmount());

    act(() => root.render(<Probe client={clientA} connected={0} target={{ fleet: true }} />));
    await act(async () => callsA[0]?.done.resolve(answer("host-a")));
    expect((state as ScopedUsageLedgerState | null)?.status).toBe("ready");
    expect((state as ScopedUsageLedgerState | null)?.ledger?.snapshot.generatedAt).toBe("host-a");

    // Swapping primary host to clientB must immediately clear Host A's cached fleet ledger.
    act(() => root.render(<Probe client={clientB} connected={0} target={{ fleet: true }} />));
    expect((state as ScopedUsageLedgerState | null)?.status).toBe("loading");
    expect((state as ScopedUsageLedgerState | null)?.ledger).toBeNull();

    // Host B fails, then recovers on a same-frame drop+reopen (epoch 0 -> 1 without observing -1).
    await act(async () => callsB[0]?.done.resolve(null));
    expect((state as ScopedUsageLedgerState | null)?.status).toBe("failed");

    act(() => root.render(<Probe client={clientB} connected={1} target={{ fleet: true }} />));
    expect(callsB).toHaveLength(2);
    await act(async () => callsB[1]?.done.resolve(answer("host-b-reconnected")));
    expect((state as ScopedUsageLedgerState | null)?.status).toBe("ready");
    expect((state as ScopedUsageLedgerState | null)?.ledger?.snapshot.generatedAt).toBe("host-b-reconnected");
  });
});

describe("useScopedUsageLedger warming machines", () => {
  const warming = (tag: string, detail = "remote host usage request timed out") =>
    ({
      snapshot: { generatedAt: tag },
      scope: {
        machines: [
          { machine: { nodeId: "here", name: "here" }, status: "reporting" },
          { machine: { nodeId: "studio", name: "studio" }, status: "unreachable", detail },
        ],
        omittedMachines: 0,
      },
    }) as unknown as ScopedUsageLedger;

  afterEach(() => {
    vi.useRealTimers();
  });

  it("recognises only warm-up misses as worth another read", () => {
    expect(hasWarmingMachines(warming("a"))).toBe(true);
    expect(hasWarmingMachines(warming("a", "remote host closed before returning usage snapshot"))).toBe(true);
    expect(hasWarmingMachines(warming("a", "the remote could not be reached: the machine is offline"))).toBe(false);
    expect(hasWarmingMachines(answer("a"))).toBe(false);
  });

  it("reads once more after a warm-up miss, shows that answer, and never repeats", async () => {
    vi.useFakeTimers();
    const h = harness();
    h.render(true, { fleet: true });
    await act(async () => h.calls[0]?.done.resolve(warming("cold")));
    expect(h.state?.ledger?.snapshot.generatedAt).toBe("cold");

    act(() => vi.advanceTimersByTime(WARMING_RETRY_MS - 1));
    expect(h.calls).toHaveLength(1);
    act(() => vi.advanceTimersByTime(1));
    expect(h.calls).toHaveLength(2);
    expect(h.calls[1]?.refresh).toBe(false);
    expect(h.state?.ledger?.snapshot.generatedAt).toBe("cold");

    // Even a retry that still finds a warming machine is the last automatic read.
    await act(async () => h.calls[1]?.done.resolve(warming("warmer")));
    expect(h.state?.status).toBe("ready");
    expect(h.state?.ledger?.snapshot.generatedAt).toBe("warmer");
    act(() => vi.advanceTimersByTime(10 * WARMING_RETRY_MS));
    expect(h.calls).toHaveLength(2);
  });

  it("keeps the first answer when the retry fails", async () => {
    vi.useFakeTimers();
    const h = harness();
    h.render(true, { fleet: true });
    await act(async () => h.calls[0]?.done.resolve(warming("cold")));
    act(() => vi.advanceTimersByTime(WARMING_RETRY_MS));
    await act(async () => h.calls[1]?.done.resolve(null));
    expect(h.state?.status).toBe("ready");
    expect(h.state?.ledger?.snapshot.generatedAt).toBe("cold");
  });

  it("drops the pending retry on a manual refresh, on unmount, and for answers with no warming machine", async () => {
    vi.useFakeTimers();
    const h = harness();
    h.render(true, { fleet: true });
    await act(async () => h.calls[0]?.done.resolve(warming("cold")));
    act(() => {
      void h.state?.refresh();
    });
    expect(h.calls).toHaveLength(2);
    expect(h.calls[1]?.refresh).toBe(true);
    act(() => vi.advanceTimersByTime(2 * WARMING_RETRY_MS));
    expect(h.calls).toHaveLength(2);

    const quiet = harness();
    quiet.render(true, { fleet: true });
    await act(async () => quiet.calls[0]?.done.resolve(answer("all-reporting")));
    act(() => vi.advanceTimersByTime(2 * WARMING_RETRY_MS));
    expect(quiet.calls).toHaveLength(1);

    const leaving = harness();
    leaving.render(true, { fleet: true });
    await act(async () => leaving.calls[0]?.done.resolve(warming("cold")));
    unmount?.();
    unmount = null;
    act(() => vi.advanceTimersByTime(2 * WARMING_RETRY_MS));
    expect(leaving.calls).toHaveLength(1);
  });
});

describe("useScopedUsageLedger warming retry after the page moved on", () => {
  const warmingAnswer = () =>
    ({
      snapshot: { generatedAt: "cold" },
      scope: {
        machines: [{ machine: { nodeId: "studio", name: "studio" }, status: "unreachable", detail: "remote host usage request timed out" }],
        omittedMachines: 0,
      },
    }) as unknown as ScopedUsageLedger;

  afterEach(() => {
    vi.useRealTimers();
  });

  it("schedules nothing when the first read lands after the target changed or the page closed", async () => {
    vi.useFakeTimers();
    const h = harness();
    h.render(true, { fleet: true });
    h.render(true, { machine: { nodeId: "studio", name: "studio" } });
    expect(h.calls).toHaveLength(2);
    // The machine read warms up too and owns the one retry.
    await act(async () => h.calls[1]?.done.resolve(warmingAnswer()));
    // The fleet read lands late: it must neither cancel the machine's retry nor schedule its own.
    await act(async () => h.calls[0]?.done.resolve(warmingAnswer()));
    act(() => vi.advanceTimersByTime(WARMING_RETRY_MS));
    expect(h.calls).toHaveLength(3);
    expect(h.calls[2]?.target).toEqual({ machine: { nodeId: "studio", name: "studio" } });
    act(() => vi.advanceTimersByTime(10 * WARMING_RETRY_MS));
    expect(h.calls).toHaveLength(3);

    const leaving = harness();
    leaving.render(true, { fleet: true });
    unmount?.();
    unmount = null;
    await act(async () => leaving.calls[0]?.done.resolve(warmingAnswer()));
    act(() => vi.advanceTimersByTime(10 * WARMING_RETRY_MS));
    expect(leaving.calls).toHaveLength(1);
  });
});

it("keeps the same target during negotiation but never revives a withdrawn usage capability", async () => {
  const h = harness();
  const target = { fleet: true } as const;
  h.render(true, target);
  await act(async () => h.calls[0]?.done.resolve(answer("old")));
  h.render(null, target);
  expect(h.state?.ledger?.snapshot.generatedAt).toBe("old");
  h.render(true, target);
  h.render(false, target);
  await act(async () => h.calls[1]?.done.resolve(answer("late")));
  h.render(null, target);
  expect(h.state?.ledger).toBeNull();
  h.render(true, target);
  expect(h.state?.ledger).toBeNull();
  await act(async () => h.calls.at(-1)?.done.resolve(answer("new")));
  expect(h.state?.ledger?.snapshot.generatedAt).toBe("new");
});
