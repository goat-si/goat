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

describe("connection-scoped fleet update probe", () => {
  it("shares one check through five rail remounts and retries at 5, 15, and 60 seconds", async () => {
    vi.useFakeTimers();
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
    expect(probe.getSnapshot().stopped).toBe(true);
    await vi.advanceTimersByTimeAsync(60000);
    expect(h.check).toHaveBeenCalledTimes(4);
    h.connect(false);
  });

  it("defers checks while sending and for two seconds after the last send", async () => {
    vi.useFakeTimers();
    const h = harness();
    h.send(true);
    const probe = fleetUpdateProbe(h.client);
    probe.subscribeAuto(() => {});
    const joined = probe.request();
    expect(h.check).toHaveBeenCalledTimes(0);
    await vi.advanceTimersByTimeAsync(5000);
    h.send(false);
    await vi.advanceTimersByTimeAsync(1999);
    expect(h.check).toHaveBeenCalledTimes(0);
    h.send(true);
    await vi.advanceTimersByTimeAsync(1000);
    h.send(false);
    await vi.advanceTimersByTimeAsync(2000);
    expect(h.check).toHaveBeenCalledTimes(1);
    h.reply(settled);
    expect(await joined).toEqual(settled);
    await flush();
    h.connect(false);
  });

  it("defers the reconnect check while an outbox entry is queued, then sending", async () => {
    vi.useFakeTimers();
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    probe.subscribeAuto(() => {});
    h.reply(settled); await flush();
    h.connect(false);
    h.setOutbox("queued");
    h.connect(true);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(h.check).toHaveBeenCalledTimes(1);
    h.setOutbox("sending");
    await vi.advanceTimersByTimeAsync(5_000);
    expect(h.check).toHaveBeenCalledTimes(1);
    h.setOutbox(null);
    await vi.advanceTimersByTimeAsync(1_999);
    expect(h.check).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(h.check).toHaveBeenCalledTimes(2);
    h.reply(settled); await flush();
    h.connect(false);
  });

  it("gives the next periodic round a fresh three-retry budget", async () => {
    vi.useFakeTimers();
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    probe.subscribeAuto(() => {});
    h.reply(partial); await flush();
    for (const delay of [5_000, 15_000, 60_000]) {
      await vi.advanceTimersByTimeAsync(delay);
      h.reply(partial); await flush();
    }
    expect(h.check).toHaveBeenCalledTimes(4);
    await vi.advanceTimersByTimeAsync(30 * 60_000);
    expect(h.check).toHaveBeenCalledTimes(5);
    h.reply(partial); await flush();
    for (const [index, delay] of [5_000, 15_000, 60_000].entries()) {
      await vi.advanceTimersByTimeAsync(delay - 1);
      expect(h.check).toHaveBeenCalledTimes(5 + index);
      await vi.advanceTimersByTimeAsync(1);
      expect(h.check).toHaveBeenCalledTimes(6 + index);
      h.reply(partial); await flush();
    }
    expect(probe.getSnapshot().stopped).toBe(true);
    h.connect(false);
  });

  it("does not probe again on repeated view subscriptions", async () => {
    vi.useFakeTimers();
    const h = harness();
    const probe = fleetUpdateProbe(h.client);
    probe.subscribeView(() => {})();
    h.reply(settled); await flush();
    for (let i = 0; i < 5; i++) probe.subscribeView(() => {})();
    expect(h.check).toHaveBeenCalledTimes(1);
    h.connect(false);
  });

  it("serializes forced checks, retains the settled result, and resets on reconnect", async () => {
    vi.useFakeTimers();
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
    expect(probe.getSnapshot().capability).toBe("unknown");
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
