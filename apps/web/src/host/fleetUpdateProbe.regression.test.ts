import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "./client.ts";
import type { FleetUpdateCheckAnswer, FleetUpdateCheckInput } from "./fleetUpdateRpc.ts";
import { fleetUpdateProbe } from "./fleetUpdateProbe.ts";

const partial: FleetUpdateCheckAnswer = { ok: true, value: { checkedAt: "", checkingMore: true, appAndServers: [], runtimes: [] } };
const settled: FleetUpdateCheckAnswer = { ok: true, value: { ...partial.value, checkingMore: false } };

function harness() {
  let open = true;
  let outbox: "queued" | "sending" | null = null;
  const connectionListeners = new Set<() => void>();
  const outboxListeners = new Set<() => void>();
  const replies: Array<(answer: FleetUpdateCheckAnswer) => void> = [];
  const check = vi.fn((_input?: FleetUpdateCheckInput) => new Promise<FleetUpdateCheckAnswer>((resolve) => replies.push(resolve)));
  const client = {
    getSnapshot: () => ({ connection: open ? "open" : "closed" }),
    getOutboxLastSendEnd: () => 0,
    subscribeConnection: (cb: () => void) => { connectionListeners.add(cb); return () => connectionListeners.delete(cb); },
    outbox: {
      list: () => outbox ? [{ status: outbox }] : [],
      subscribe: (cb: () => void) => { outboxListeners.add(cb); return () => outboxListeners.delete(cb); },
    },
    fleetUpdateCheck: check,
  } as unknown as HostClient;
  return {
    client, check,
    reply: (answer: FleetUpdateCheckAnswer) => { const resolve = replies.shift(); if (!resolve) throw new Error("no outstanding check"); resolve(answer); },
    send: (value: boolean) => { outbox = value ? "sending" : null; for (const cb of outboxListeners) cb(); },
    setOutbox: (value: "queued" | "sending" | null) => { outbox = value; for (const cb of outboxListeners) cb(); },
    connect: (value: boolean) => { open = value; for (const cb of connectionListeners) cb(); },
  };
}
const flush = async () => { await Promise.resolve(); await Promise.resolve(); };
afterEach(() => { vi.useRealTimers(); });

describe("fleet probe regressions", () => {
  it("settles a rejected check and drains the next request", async () => {
    vi.useFakeTimers();
    const h = harness();
    h.check.mockRejectedValueOnce(new Error("offline"));
    const probe = fleetUpdateProbe(h.client);
    const first = probe.request();
    const next = probe.request({ force: true });
    const observed = vi.fn();
    void first.then(observed);
    await flush();
    expect(observed).toHaveBeenCalledWith({ ok: false, unsupported: false });
    expect(h.check).toHaveBeenCalledTimes(2);
    h.reply(settled);
    await next;
    expect(probe.getSnapshot().checking).toBe(false);
    h.connect(false);
  });

  it("preserves other machines' auto update settings on a host retry", async () => {
    vi.useFakeTimers();
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    const state = { runtimes: true, servers: true, outcome: "waiting" as const };
    const first = probe.request();
    h.reply({ ok: true, value: { ...settled.value, autoUpdate: [{ host: "local", state }, { host: "remote", state }] } });
    await first; await flush();
    const retry = probe.request({ hosts: ["remote"] });
    h.reply({ ok: true, value: { ...settled.value, autoUpdate: [{ host: "remote", state: { ...state, servers: false } }] } });
    await retry; await flush();
    expect(probe.getSnapshot().latest?.autoUpdate).toEqual([{ host: "local", state }, { host: "remote", state: { ...state, servers: false } }]);
    const absent = probe.request({ hosts: ["remote"] });
    h.reply(settled);
    await absent; await flush();
    expect(probe.getSnapshot().latest?.autoUpdate).toEqual([{ host: "local", state }, { host: "remote", state: { ...state, servers: false } }]);
    h.connect(false);
  });

  it("keeps one entry per machine when a remote retry also reports this machine", async () => {
    vi.useFakeTimers();
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    const state = { runtimes: true, servers: true, outcome: "waiting" as const };
    const first = probe.request();
    h.reply({ ok: true, value: { ...settled.value, autoUpdate: [{ host: "local", state }, { host: "remote", state }] } });
    await first; await flush();
    // The host always reports its own (local) entry, also when only "remote" was asked for.
    const retry = probe.request({ hosts: ["remote"] });
    h.reply({ ok: true, value: { ...settled.value, autoUpdate: [{ host: "local", state: { ...state, runtimes: false } }, { host: "remote", state }] } });
    await retry; await flush();
    const entries = probe.getSnapshot().latest?.autoUpdate ?? [];
    expect(entries.filter((entry) => entry.host === "local")).toEqual([{ host: "local", state: { ...state, runtimes: false } }]);
    expect(entries.filter((entry) => entry.host === "remote")).toHaveLength(1);
    h.connect(false);
  });
});
