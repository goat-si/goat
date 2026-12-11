import { describe, expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { demoWorld } from "./demoWorld.ts";

const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
const setup = (connect: "open" | "never" = "open", world = demoWorld()) => {
  const fake = new FakeHost(world, { connect, runStepMs: 5 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { fake, client };
};

describe("usage ledger feed (subscribe_usage / query_usage)", () => {
  it("ref-counts watchUsageLedger subscribe/update/unsubscribe/reconnect and supports refreshUsageLedger", async () => {
    const { client, fake } = setup();
    await tick(5);

    expect(client.getSnapshot().usageLedger).toBeNull();
    const sentOfType = (type: string) =>
      (
        fake.received as unknown as Array<{
          type: string;
          subId?: string;
          reqId?: string;
          refresh?: boolean;
        }>
      ).filter((f) => f.type === type);
    expect(sentOfType("subscribe_usage")).toHaveLength(0);

    // Two watchers share one subscribe_usage frame.
    const unwatch1 = client.watchUsageLedger();
    const unwatch2 = client.watchUsageLedger();
    await tick(5);

    const firstSubs = sentOfType("subscribe_usage");
    expect(firstSubs).toHaveLength(1);
    const firstSubId = firstSubs[0]?.subId;
    expect(firstSubId).toBeTruthy();
    const initialLedger = client.getSnapshot().usageLedger;
    expect(initialLedger).not.toBeNull();
    expect(initialLedger?.week7d.totals.totalTokens).toBeGreaterThan(0);
    if (!initialLedger || !firstSubId) throw new Error("expected initial usage ledger");

    // Live push updates snapshot.usageLedger.
    const customSnapshot = {
      ...initialLedger,
      generatedAt: "2026-12-01T18:30:00.000Z",
    };
    fake.setUsageLedger(customSnapshot);
    await tick(5);
    expect(client.getSnapshot().usageLedger?.generatedAt).toBe("2026-12-01T18:30:00.000Z");

    // Releasing the first watcher does not unsubscribe while the second is active.
    unwatch1();
    await tick(5);
    expect(sentOfType("unsubscribe").filter((f) => f.subId === firstSubId)).toHaveLength(0);

    // Reconnect re-subscribes while watchers > 0.
    fake.drop();
    await tick(5);
    fake.reconnect();
    await tick(5);
    const allSubs = sentOfType("subscribe_usage");
    expect(allSubs).toHaveLength(2);
    const secondSubId = allSubs[1]?.subId;
    expect(secondSubId).toBeTruthy();

    // refreshUsageLedger sends query_usage with refresh: true and updates snapshot.
    const refreshedSnap = {
      ...customSnapshot,
      generatedAt: "2026-12-01T19:00:00.000Z",
    };
    fake.setUsageLedger(refreshedSnap);
    const queried = await client.refreshUsageLedger();
    expect(sentOfType("query_usage")).toHaveLength(1);
    expect(sentOfType("query_usage")[0]?.refresh).toBe(true);
    expect(queried?.generatedAt).toBe("2026-12-01T19:00:00.000Z");
    expect(client.getSnapshot().usageLedger?.generatedAt).toBe("2026-12-01T19:00:00.000Z");

    // Releasing the last watcher unsubscribes.
    unwatch2();
    await tick(5);
    expect(sentOfType("unsubscribe").filter((f) => f.subId === secondSubId)).toHaveLength(1);
  });

  it("treats a malformed snapshot as unavailable, keeps the last good one and never hands rows the page cannot read", async () => {
    const { client, fake } = setup();
    await tick(5);
    const unwatch = client.watchUsageLedger();
    await tick(5);
    const good = client.getSnapshot().usageLedger;
    expect(good).not.toBeNull();
    if (!good) throw new Error("expected a usage ledger");

    fake.setUsageLedger({ ...good, generatedAt: "2026-12-02T00:00:00.000Z", week7d: { ...good.week7d, bySession: [{}] } } as never);
    await tick(5);
    expect(client.getSnapshot().usageLedgerUnavailable).toBe(true);
    expect(client.getSnapshot().usageLedger?.generatedAt).toBe(good.generatedAt);

    fake.setUsageLedger({ ...good, generatedAt: "2026-12-02T00:01:00.000Z", today: { ...good.today, totals: { totalTokens: "lots" } } } as never);
    await tick(5);
    expect(client.getSnapshot().usageLedger?.generatedAt).toBe(good.generatedAt);

    fake.setUsageLedger({ ...good, generatedAt: "2026-12-02T00:02:00.000Z" });
    await tick(5);
    expect(client.getSnapshot().usageLedger?.generatedAt).toBe("2026-12-02T00:02:00.000Z");
    expect(client.getSnapshot().usageLedgerUnavailable).toBe(false);
    unwatch();
  });

  it("tolerates not_available / unknown_frame usage errors on older hosts without breaking the connection", async () => {
    const { client, fake } = setup();
    await tick(5);

    fake.refuseUsageLedger("unknown_frame", "subscribe_usage is not supported");
    const unwatch = client.watchUsageLedger();
    await tick(5);

    expect(client.getSnapshot().connection).toBe("open");
    expect(client.getSnapshot().usageLedger).toBeNull();
    // Usage then says this machine could not report usage instead of reading forever (goat2_ts_p6_usage_reconcile U1).
    expect(client.getSnapshot().usageLedgerUnavailable).toBe(true);

    const refreshed = await client.refreshUsageLedger();
    expect(refreshed).toBeNull();
    expect(client.getSnapshot().connection).toBe("open");

    unwatch();

    // A host that serves the ledger again clears it.
    fake.setUsageLedger(null);
    const rewatch = client.watchUsageLedger();
    await tick(5);
    expect(client.getSnapshot().usageLedger).not.toBeNull();
    expect(client.getSnapshot().usageLedgerUnavailable).toBe(false);
    rewatch();
  });
});

describe("scoped usage ledger (query_usage machine / fleet)", () => {
  it("reads another machine's and the fleet's ledger without touching this host's own", async () => {
    const { client, fake } = setup();
    await tick(5);
    const unwatch = client.watchUsageLedger();
    await tick(5);
    const own = client.getSnapshot().usageLedger;
    if (!own) throw new Error("expected this host's usage ledger");
    const studio = { ...own, generatedAt: "2026-12-01T09:00:00.000Z" };

    // An older host drops machine/fleet and answers with its own ledger: never read as the other machine's.
    expect(await client.queryScopedUsageLedger({ machine: { nodeId: "studio", name: "studio" } })).toBeNull();

    fake.serveRemoteUsageLedgers({ studio, laptop: "unreachable" }, { nodeId: "here", name: "here" });
    const one = await client.queryScopedUsageLedger({ machine: { nodeId: "studio", name: "studio" } });
    expect(one?.snapshot.generatedAt).toBe("2026-12-01T09:00:00.000Z");
    expect(one?.scope.machines.map((m) => [m.machine.nodeId, m.status])).toEqual([["studio", "reporting"]]);

    const fleet = await client.queryScopedUsageLedger({ fleet: true }, { refresh: true });
    expect(fleet?.scope.machines.map((m) => [m.machine.nodeId, m.status])).toEqual([
      ["here", "reporting"],
      ["studio", "reporting"],
      ["laptop", "unreachable"],
    ]);
    expect(fleet?.snapshot.all.totals.totalTokens).toBe(own.all.totals.totalTokens * 2);

    const frames = (fake.received as unknown as Array<{ type: string; machine?: unknown; fleet?: boolean; refresh?: boolean }>).filter((f) => f.type === "query_usage");
    expect(frames.at(-1)).toMatchObject({ fleet: true, refresh: true });
    expect(frames.at(-2)).toMatchObject({ machine: { nodeId: "studio", name: "studio" } });
    // This host's own ledger stays this host's.
    expect(client.getSnapshot().usageLedger?.generatedAt).toBe(own.generatedAt);
    unwatch();
  });
});
