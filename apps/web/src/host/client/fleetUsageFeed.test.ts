import { describe, expect, it } from "vitest";
import type { ClientFrame, FleetMachineUsage, HostFrame } from "@goat2/contracts-rs";
import { HostStatusFeed } from "../hostStatus.ts";
import { FleetUsageFeedController, type FleetUsageFeed } from "./fleetUsageFeed.ts";

const usage = (nodeId: string, state: FleetMachineUsage["state"], usedPercent: number, lastSeenAt?: string): FleetMachineUsage => ({
  machine: { nodeId, name: nodeId.toUpperCase() },
  state,
  ...(lastSeenAt ? { lastSeenAt } : {}),
  providers: [{ instanceId: "codex", driver: "codex", usage: { providerInstanceId: "codex", checkedAt: "2026-12-09T00:00:00Z", windows: [{ id: "5h", kind: "session", label: "5h window", usedPercent }] } }],
});

function setup() {
  const sent: ClientFrame[] = [];
  let n = 0;
  const send = (frame: ClientFrame) => void sent.push(frame);
  const status = new HostStatusFeed(send, () => `host-status-${++n}`);
  status.watch(() => {});
  const feed = new FleetUsageFeedController(send, (prefix) => `${prefix}-${++n}`, status);
  const seen: FleetUsageFeed[] = [];
  const open = () => { status.onOpen(); feed.onOpen(); };
  const close = () => { status.onClosed(); feed.onClosed(); };
  const frame = (f: HostFrame) => status.onFrame(f) || feed.onFrame(f);
  const statusSubId = () => (sent.filter((f) => f.type === "subscribe_host_status").at(-1) as { subId: string }).subId;
  const usageSubIds = () => sent.filter((f) => f.type === "subscribe_fleet_usage").map((f) => (f as { subId: string }).subId);
  const hostStatus = (fleetUsage: boolean) => frame({ type: "host_status", subId: statusSubId(), fleetUsage } as unknown as HostFrame);
  return { sent, feed, seen, open, close, frame, hostStatus, usageSubIds };
}

const rows = (feed: FleetUsageFeed) =>
  feed.machines.map((m) => `${m.machine.nodeId}:${m.state}:${m.lastSeenAt ?? "-"}:${m.providers[0]?.usage.windows[0]?.usedPercent}`);

describe("FleetUsageFeedController", () => {
  it("subscribes only while watched and the host serves subscribe_fleet_usage", () => {
    const t = setup();
    t.open();
    const stop = t.feed.watch((f) => t.seen.push(f));
    expect(t.usageSubIds()).toEqual([]);
    expect(t.seen.at(-1)?.supported).toBeNull();
    t.hostStatus(false);
    expect(t.usageSubIds()).toEqual([]);
    expect(t.seen.at(-1)?.supported).toBe(false);
    t.hostStatus(true);
    expect(t.usageSubIds()).toHaveLength(1);
    stop();
    expect(t.sent.at(-1)).toEqual({ type: "unsubscribe", subId: t.usageSubIds()[0] });
  });

  it("folds fleet_usage and fleet_usage_delta and keeps an offline machine's last reading, state and lastSeenAt", () => {
    const t = setup();
    t.open();
    t.feed.watch((f) => t.seen.push(f));
    t.hostStatus(true);
    const subId = t.usageSubIds()[0]!;
    t.frame({ type: "fleet_usage", subId, seq: 1, machines: [usage("b", "online", 20), usage("a", "online", 10)] });
    t.frame({ type: "fleet_usage_delta", subId, seq: 2, updated: [usage("b", "offline", 20, "2026-12-09T00:05:00Z")] });
    t.frame({ type: "fleet_usage_delta", subId, seq: 3 });
    expect(rows(t.seen.at(-1)!)).toEqual(["a:online:-:10", "b:offline:2026-12-09T00:05:00Z:20"]);
    expect(t.seen.at(-1)!.live).toBe(true);
    // The connection to this host drops: the readings stay shown as history.
    t.close();
    expect(rows(t.seen.at(-1)!)).toEqual(["a:online:-:10", "b:offline:2026-12-09T00:05:00Z:20"]);
    expect(t.seen.at(-1)!.live).toBe(false);
  });

  it("subscribes again on a seq gap, keeping the readings until the new snapshot", () => {
    const t = setup();
    t.open();
    t.feed.watch((f) => t.seen.push(f));
    t.hostStatus(true);
    const first = t.usageSubIds()[0]!;
    t.frame({ type: "fleet_usage", subId: first, seq: 1, machines: [usage("a", "offline", 10, "2026-12-09T00:01:00Z")] });
    t.frame({ type: "fleet_usage_delta", subId: first, seq: 5, updated: [usage("a", "online", 99)] });
    const ids = t.usageSubIds();
    expect(ids).toHaveLength(2);
    expect(t.sent).toContainEqual({ type: "unsubscribe", subId: first });
    expect(rows(t.seen.at(-1)!)).toEqual(["a:offline:2026-12-09T00:01:00Z:10"]);
    expect(t.seen.at(-1)!.live).toBe(false);
    // A late frame of the old subscription is ignored.
    expect(t.frame({ type: "fleet_usage_delta", subId: first, seq: 6, removed: ["a"] })).toBe(false);
    t.frame({ type: "fleet_usage", subId: ids[1]!, seq: 9, machines: [usage("a", "online", 50)] });
    expect(rows(t.seen.at(-1)!)).toEqual(["a:online:-:50"]);
    expect(t.seen.at(-1)!.live).toBe(true);
    // The host stops serving the feed: no longer live, the subscription ends, the readings stay.
    t.hostStatus(false);
    expect(t.seen.at(-1)).toMatchObject({ supported: false, live: false });
    expect(t.sent.at(-1)).toEqual({ type: "unsubscribe", subId: ids[1] });
    expect(rows(t.seen.at(-1)!)).toEqual(["a:online:-:50"]);
  });

  it("reports a refusal and stops the subscription", () => {
    const t = setup();
    t.open();
    t.feed.watch((f) => t.seen.push(f));
    t.hostStatus(true);
    t.frame({ type: "error", subId: t.usageSubIds()[0]!, code: "not_available", message: "the fleet feed is off" } as HostFrame);
    expect(t.seen.at(-1)!.refusal).toBe("the fleet feed is off");
    expect(t.seen.at(-1)!.live).toBe(false);
    // Later host_status frames do not retry it; a new connection does.
    t.hostStatus(true);
    expect(t.usageSubIds()).toHaveLength(1);
    t.close();
    t.open();
    t.hostStatus(true);
    expect(t.usageSubIds()).toHaveLength(2);
    expect(t.seen.at(-1)!.refusal).toBeNull();
  });
});
