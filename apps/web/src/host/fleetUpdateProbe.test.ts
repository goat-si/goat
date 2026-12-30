import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "./client.ts";
import type { FleetUpdateCheckAnswer, FleetUpdateCheckInput } from "./fleetUpdateRpc.ts";
import { fleetUpdateProbe } from "./fleetUpdateProbe.ts";
import { countFleetUpdateMachines } from "../updates/updateEverything.logic.ts";

const partial: FleetUpdateCheckAnswer = { ok: true, value: { checkedAt: "", checkingMore: true, appAndServers: [], runtimes: [] } };
const settled: FleetUpdateCheckAnswer = { ok: true, value: { ...partial.value, checkingMore: false } };

function harness() {
  vi.useFakeTimers();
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
    setOutbox: (value: "queued" | "sending" | null) => { outbox = value; for (const cb of outboxListeners) cb(); },
    connect: (value: boolean) => { open = value; for (const cb of connectionListeners) cb(); },
  };
}
const flush = async () => { await Promise.resolve(); await Promise.resolve(); };
afterEach(() => { vi.useRealTimers(); });

describe("connection-scoped fleet update probe", () => {
  it("shares one check through five rail remounts and retries at 5, 15, and 60 seconds", async () => {
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    for (let i = 0; i < 5; i++) {
      const unmount = probe.subscribeAuto(() => {});
      unmount();
    }
    expect(fleetUpdateProbe(h.client)).toBe(probe);
    expect(h.check).toHaveBeenCalledTimes(1);
    h.reply(partial); await flush();
    for (const [index, delay] of [5000, 15000, 60000].entries()) {
      await vi.advanceTimersByTimeAsync(delay - 1);
      expect(h.check).toHaveBeenCalledTimes(index + 1);
      await vi.advanceTimersByTimeAsync(1);
      expect(h.check).toHaveBeenCalledTimes(index + 2);
      h.reply(partial); await flush();
    }
    expect(probe.getSnapshot().stopped).toBe(false);
    await vi.advanceTimersByTimeAsync(60000);
    expect(h.check).toHaveBeenCalledTimes(5);
    h.reply(settled); await flush();
    h.connect(false);
  });

  it("defers checks while sending and for two seconds after the last send", async () => {
    const h = harness();
    h.setOutbox("sending");
    const probe = fleetUpdateProbe(h.client);
    probe.subscribeAuto(() => {});
    const joined = probe.request();
    expect(h.check).toHaveBeenCalledTimes(0);
    await vi.advanceTimersByTimeAsync(5000);
    h.setOutbox(null);
    await vi.advanceTimersByTimeAsync(1999);
    expect(h.check).toHaveBeenCalledTimes(0);
    h.setOutbox("sending");
    await vi.advanceTimersByTimeAsync(1000);
    h.setOutbox(null);
    await vi.advanceTimersByTimeAsync(2000);
    expect(h.check).toHaveBeenCalledTimes(1);
    h.reply(settled);
    expect(await joined).toEqual(settled);
    await flush();
    h.connect(false);
  });

  it("checks with queued entries and wakes after sending ends while entries remain queued", async () => {
    const h = harness();
    h.setOutbox("queued");
    const probe = fleetUpdateProbe(h.client);
    probe.subscribeAuto(() => {});
    expect(h.check).toHaveBeenCalledTimes(1);
    h.reply(partial); await flush();
    h.setOutbox("sending");
    await vi.advanceTimersByTimeAsync(5_000);
    expect(h.check).toHaveBeenCalledTimes(1);
    h.setOutbox("queued");
    await vi.advanceTimersByTimeAsync(1_999);
    expect(h.check).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.check).toHaveBeenCalledTimes(2);
    h.reply(settled); await flush();
    h.connect(false);
  });

  it("polls partial answers for five minutes and stops on settlement without overlapping checks", async () => {
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    probe.subscribeAuto(() => {});
    for (const delay of [5_000, 15_000, 60_000, 60_000, 60_000, 60_000, 60_000]) {
      h.reply(partial); await flush();
      const previous = h.check.mock.calls.length;
      await vi.advanceTimersByTimeAsync(delay - 1);
      expect(h.check).toHaveBeenCalledTimes(previous);
      await vi.advanceTimersByTimeAsync(1);
      expect(h.check).toHaveBeenCalledTimes(previous + 1);
      await vi.advanceTimersByTimeAsync(1_000);
      expect(h.check).toHaveBeenCalledTimes(previous + 1);
    }
    h.reply(settled); await flush();
    expect(probe.getSnapshot().settled).toEqual(settled.value);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.check).toHaveBeenCalledTimes(8);
    h.connect(false);
  });

  it("does not probe again on repeated view subscriptions", async () => {
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    probe.subscribeView(() => {})();
    h.reply(settled); await flush();
    for (let i = 0; i < 5; i++) probe.subscribeView(() => {})();
    expect(h.check).toHaveBeenCalledTimes(1);
    h.connect(false);
  });

  it("keeps polling after a host-specific settled reply while the fleet round is partial", async () => {
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    probe.start();
    h.reply(partial); await flush();
    const hostRequest = probe.request({ force: true, hosts: ["remote"] });
    h.reply(settled); await hostRequest; await flush();
    expect(probe.getSnapshot().latest?.checkingMore).toBe(true);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(h.check).toHaveBeenCalledTimes(3);
    expect(h.check).toHaveBeenLastCalledWith({});
    h.reply(settled); await flush();
    expect(probe.getSnapshot().latest?.checkingMore).toBe(false);
    h.connect(false);
  });

  it("retains partial results and retries transient failures at the capped cadence", async () => {
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    probe.start();
    const positive = { ok: true as const, value: { ...partial.value, appAndServers: [{ id: "one", kind: "app" as const, hostId: "one", hostName: "One", status: "update_available" as const }] } };
    h.reply(positive); await flush();
    for (const delay of [5_000, 15_000, 60_000, 60_000]) {
      await vi.advanceTimersByTimeAsync(delay);
      h.reply({ ok: false, unsupported: false }); await flush();
      expect(probe.getSnapshot().latest).toEqual(positive.value);
      expect(probe.getSnapshot().answer).toEqual({ ok: false, unsupported: false });
    }
    expect(h.check).toHaveBeenCalledTimes(5);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.check).toHaveBeenCalledTimes(6);
    h.reply(settled); await flush();
    h.connect(false);
  });

  it("retains a positive partial count across disconnect and reconnect failure until a newer answer", async () => {
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    const positive = { ok: true as const, value: { ...partial.value, appAndServers: [{ id: "one", kind: "app" as const, hostId: "one", hostName: "One", status: "update_available" as const }] } };
    const count = () => {
      const state = probe.getSnapshot();
      return state.displayedCount ?? countFleetUpdateMachines(state.latest ?? state.settled, {});
    };
    probe.start();
    h.reply(positive); await flush();
    expect(count()).toBe(1);
    h.connect(false);
    expect(probe.getSnapshot().latest).toEqual(positive.value);
    expect(count()).toBe(1);
    h.connect(true);
    h.reply({ ok: false, unsupported: false }); await flush();
    expect(probe.getSnapshot().latest).toEqual(positive.value);
    expect(count()).toBe(1);
    await vi.advanceTimersByTimeAsync(4_999);
    expect(h.check).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.check).toHaveBeenCalledTimes(3);
    h.reply(settled); await flush();
    expect(probe.getSnapshot().latest).toEqual(settled.value);
    expect(count()).toBe(0);
    h.connect(false);
  });

  it("serializes forced checks, retains the settled result, and resets on reconnect", async () => {
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    probe.subscribeAuto(() => {});
    const force = probe.request({ force: true, hosts: ["remote"] });
    expect(h.check).toHaveBeenCalledTimes(1);
    h.reply(settled); await flush();
    expect(h.check).toHaveBeenCalledTimes(2);
    expect(h.check).toHaveBeenLastCalledWith({ force: true, hosts: ["remote"] });
    h.reply(partial); await force; await flush();
    expect(probe.getSnapshot().settled).toEqual(settled.value);
    probe.setDisplayedCount(7);
    h.connect(false);
    expect(probe.getSnapshot().settled).toEqual(settled.value);
    expect(probe.getSnapshot().displayedCount).toBe(7);
    expect(probe.getSnapshot().capability).toBe("supported");
    h.connect(true);
    expect(h.check).toHaveBeenCalledTimes(3);
    h.reply(settled); await flush();
    await vi.advanceTimersByTimeAsync(30 * 60_000 - 1);
    expect(h.check).toHaveBeenCalledTimes(3);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.check).toHaveBeenCalledTimes(4);
    h.connect(false);
  });
});

describe("fleet probe regressions", () => {
  it("settles a rejected check and drains the next request", async () => {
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
