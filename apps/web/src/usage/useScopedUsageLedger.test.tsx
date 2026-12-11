// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ScopedUsageLedger } from "@goat2/client";
import { useScopedUsageLedger, type ScopedUsageLedgerState, type UsageLedgerTarget } from "./useScopedUsageLedger.ts";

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
});
