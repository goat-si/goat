import { describe, expect, it } from "vitest";
import type { FleetMachineUsage, HostFrame } from "@goat2/contracts-rs";
import { FleetUsageFeedController, type FleetUsageFeed } from "./fleetUsage.ts";
import type { HostStatus, HostStatusEvent } from "./hostStatus.ts";
import type { ClientFrame } from "./wire.ts";

function harness() {
  const sent: ClientFrame[] = [];
  let statusCb: ((status: HostStatus | null, event: HostStatusEvent) => void) | null = null;
  let n = 0;
  const controller = new FleetUsageFeedController(
    (frame) => sent.push(frame),
    () => `fu-${++n}`,
    {
      watch(cb) {
        statusCb = cb;
        return () => {
          statusCb = null;
        };
      },
    },
  );
  const feeds: FleetUsageFeed[] = [];
  const status = (fleetUsage: boolean) =>
    statusCb?.({ type: "host_status", subId: "hs", ...(fleetUsage ? { fleetUsage: true } : {}) } as HostStatus, "status");
  return { controller, sent, feeds, status, watching: () => statusCb !== null };
}

const machine = (nodeId: string, used: number): FleetMachineUsage => ({
  machine: { nodeId, name: nodeId },
  state: "online",
  providers: [
    {
      instanceId: "codex",
      driver: "codex",
      usage: { providerInstanceId: "codex", checkedAt: "2026-12-05T10:00:00Z", windows: [{ id: "w", kind: "weekly", label: "Weekly", usedPercent: used }] },
    },
  ],
});

describe("FleetUsageFeedController", () => {
  it("never subscribes on a host that does not serve the feed", () => {
    const h = harness();
    h.controller.onOpen();
    h.controller.watch((f) => h.feeds.push(f));
    h.status(false);
    expect(h.sent).toEqual([]);
    expect(h.feeds.at(-1)?.state).toBe("unsupported");
  });

  it("subscribes once served, applies the whole list and deltas, and resubscribes on a gap", () => {
    const h = harness();
    h.controller.onOpen();
    const stop = h.controller.watch((f) => h.feeds.push(f));
    h.status(true);
    expect(h.sent).toEqual([{ type: "subscribe_fleet_usage", subId: "fu-1" }]);
    const whole: HostFrame = { type: "fleet_usage", subId: "fu-1", seq: 1, machines: [machine("a", 1), machine("b", 2)] };
    expect(h.controller.onFrame(whole)).toBe(true);
    h.controller.onFrame({ type: "fleet_usage_delta", subId: "fu-1", seq: 2, updated: [machine("a", 9)], removed: ["b"] });
    const live = h.feeds.at(-1)!;
    expect(live.state).toBe("live");
    expect(live.machines?.map((m) => [m.machine.nodeId, m.providers[0]?.usage.windows[0]?.usedPercent])).toEqual([["a", 9]]);
    // A frame of another subscription is not this feed's.
    expect(h.controller.onFrame({ type: "fleet_usage", subId: "other", seq: 1, machines: [] })).toBe(false);
    // seq 4 after 2: subscribe again for the whole list; the last machines stay shown meanwhile.
    h.controller.onFrame({ type: "fleet_usage_delta", subId: "fu-1", seq: 4, removed: ["a"] });
    expect(h.sent.slice(-2)).toEqual([
      { type: "unsubscribe", subId: "fu-1" },
      { type: "subscribe_fleet_usage", subId: "fu-2" },
    ]);
    expect(h.feeds.at(-1)?.machines?.length).toBe(1);
    stop();
    expect(h.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "fu-2" });
    expect(h.watching()).toBe(false);
  });

  it("keeps the last machines across a reconnect and subscribes again on open", () => {
    const h = harness();
    h.controller.onOpen();
    h.controller.watch((f) => h.feeds.push(f));
    h.status(true);
    h.controller.onFrame({ type: "fleet_usage", subId: "fu-1", seq: 1, machines: [machine("a", 1)] });
    h.controller.onClosed();
    expect(h.feeds.at(-1)?.machines?.length).toBe(1);
    h.controller.onOpen();
    // Nothing is sent until the new connection's host_status says it serves the feed.
    expect(h.sent.filter((f) => f.type === "subscribe_fleet_usage")).toHaveLength(1);
    h.status(true);
    expect(h.sent.at(-1)).toEqual({ type: "subscribe_fleet_usage", subId: "fu-2" });
    expect(h.feeds.at(-1)?.machines?.length).toBe(1);
  });

  it("never subscribes after reconnecting to a host that does not serve the feed", () => {
    const h = harness();
    h.controller.onOpen();
    h.controller.watch((f) => h.feeds.push(f));
    h.status(true);
    h.controller.onFrame({ type: "fleet_usage", subId: "fu-1", seq: 1, machines: [machine("a", 1)] });
    h.controller.onClosed();
    h.controller.onOpen();
    h.status(false);
    expect(h.sent.filter((f) => f.type === "subscribe_fleet_usage")).toHaveLength(1);
    expect(h.feeds.at(-1)?.state).toBe("unsupported");
  });
  it("subscribes when the host already said it serves the feed before the first view watched", () => {
    const sent: ClientFrame[] = [];
    const served = { type: "host_status", subId: "hs", fleetUsage: true } as HostStatus;
    const controller = new FleetUsageFeedController((frame) => sent.push(frame), () => "fu-1", {
      watch(cb) {
        cb(served, "status");
        return () => {};
      },
    });
    controller.onOpen();
    const stop = controller.watch(() => {});
    expect(sent).toEqual([{ type: "subscribe_fleet_usage", subId: "fu-1" }]);
    stop();
    // Watching again later subscribes again (the status replay says nothing new).
    controller.watch(() => {});
    expect(sent.at(-1)).toEqual({ type: "subscribe_fleet_usage", subId: "fu-1" });
    expect(sent.filter((f) => f.type === "subscribe_fleet_usage")).toHaveLength(2);
  });
});

