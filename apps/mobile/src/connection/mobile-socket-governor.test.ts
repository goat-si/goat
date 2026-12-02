import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import {
  DIRECT_SOCKET_BACKGROUND_CLOSE_MS,
  DIRECT_SOCKET_LAN_IDLE_CLOSE_MS,
  DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS,
  DIRECT_SOCKET_SWITCH_GRACE_MS,
  MAX_ACTIVE_MOBILE_SOCKETS,
  RECONNECT_HEALTHY_RESET_MS,
  createMobileSocketGovernor,
  fullJitterBackoffMs,
} from "./mobile-socket-governor";

describe("MobileSocketGovernor", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("enforces active_mobile_sockets <= 2 across 30 machines (Home + max 1 Direct upgrade)", () => {
    expect(MAX_ACTIVE_MOBILE_SOCKETS).toBe(2);
    const closed: Array<string> = [];
    const evicted: Array<{ socketId: string; reason: string }> = [];
    const gov = createMobileSocketGovernor({
      onSocketEvicted: (info) => evicted.push({ socketId: info.socketId, reason: info.reason }),
    });

    gov.setHomeMachine("home-node");
    gov.acquireSocket({
      socketId: "home-sock",
      nodeId: "home-node",
      role: "home",
      routeKind: "relay",
      close: () => closed.push("home-sock"),
    });
    expect(gov.getActiveSocketCount()).toBe(1);

    for (let i = 1; i <= 29; i++) {
      const id = `direct-${i}`;
      gov.acquireSocket({
        socketId: id,
        nodeId: `machine-${i}`,
        role: "direct",
        routeKind: i % 2 === 0 ? "lan" : "relay",
        close: () => closed.push(id),
      });
      expect(gov.getActiveSocketCount()).toBeLessThanOrEqual(MAX_ACTIVE_MOBILE_SOCKETS);
      expect(gov.getActiveSocketCount()).toBe(2);
    }

    // Home socket stayed persistent; every replaced direct socket was cleanly evicted.
    expect(closed).not.toContain("home-sock");
    expect(closed).toHaveLength(28);
    expect(evicted.every((e) => e.reason === "replaced")).toBe(true);
    expect(gov.getActiveNodeIds()).toEqual(["home-node", "machine-29"]);
    gov.dispose();
  });

  it("applies 60s relay and 300s LAN idle-close timers, reset by activity touch()", () => {
    expect(DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS).toBe(60_000);
    expect(DIRECT_SOCKET_LAN_IDLE_CLOSE_MS).toBe(300_000);
    const closed: Array<string> = [];
    const gov = createMobileSocketGovernor();
    gov.setHomeMachine("home-node");

    const relayLease = gov.acquireSocket({
      socketId: "relay-direct",
      nodeId: "m-relay",
      role: "direct",
      routeKind: "relay",
      close: () => closed.push("relay-direct"),
    });
    vi.advanceTimersByTime(50_000);
    expect(closed).toEqual([]);
    relayLease.touch();
    vi.advanceTimersByTime(59_999);
    expect(closed).toEqual([]);
    vi.advanceTimersByTime(1);
    expect(closed).toEqual(["relay-direct"]);
    expect(gov.getActiveSocketCount()).toBe(0);

    gov.acquireSocket({
      socketId: "lan-direct",
      nodeId: "m-lan",
      role: "direct",
      routeKind: "lan",
      close: () => closed.push("lan-direct"),
    });
    vi.advanceTimersByTime(299_999);
    expect(closed).toEqual(["relay-direct"]);
    vi.advanceTimersByTime(1);
    expect(closed).toEqual(["relay-direct", "lan-direct"]);
    gov.dispose();
  });

  it("closes Socket #2 after 15s switch grace and 30s in background while keeping Home Socket #1", () => {
    expect(DIRECT_SOCKET_SWITCH_GRACE_MS).toBe(15_000);
    expect(DIRECT_SOCKET_BACKGROUND_CLOSE_MS).toBe(30_000);
    const closed: Array<string> = [];
    const gov = createMobileSocketGovernor();
    gov.setHomeMachine("home-node");
    gov.acquireSocket({
      socketId: "home-sock",
      nodeId: "home-node",
      role: "home",
      routeKind: "relay",
      close: () => closed.push("home-sock"),
    });

    // Switch grace: focusing away from m-1 closes Socket #2 after 15s.
    gov.focusMachine({ nodeId: "m-1", name: "M1" });
    gov.acquireSocket({
      socketId: "direct-m1",
      nodeId: "m-1",
      role: "direct",
      routeKind: "lan",
      close: () => closed.push("direct-m1"),
    });
    gov.focusMachine({ nodeId: "home-node", name: "Home" });
    vi.advanceTimersByTime(14_999);
    expect(closed).toEqual([]);
    vi.advanceTimersByTime(1);
    expect(closed).toEqual(["direct-m1"]);
    expect(gov.getActiveSocketCount()).toBe(1);

    // Background close: backgrounding closes Socket #2 after 30s; Home Socket #1 remains.
    gov.focusMachine({ nodeId: "m-2", name: "M2" });
    gov.acquireSocket({
      socketId: "direct-m2",
      nodeId: "m-2",
      role: "direct",
      routeKind: "lan",
      close: () => closed.push("direct-m2"),
    });
    gov.onAppStateChange("background");
    vi.advanceTimersByTime(29_999);
    expect(closed).toEqual(["direct-m1"]);
    vi.advanceTimersByTime(1);
    expect(closed).toEqual(["direct-m1", "direct-m2"]);
    expect(gov.getActiveSocketCount()).toBe(1);
    gov.dispose();
  });

  it("coordinates set_machine_interest (visible / focus / summary) and open_machine without ever emitting none", () => {
    const interests: Array<{ nodeId: string; level: string }> = [];
    const opened: Array<string> = [];
    const gov = createMobileSocketGovernor({
      onMachineInterest: (m, level) => interests.push({ nodeId: m.nodeId, level }),
      onOpenMachine: (m) => opened.push(m.nodeId),
    });

    const m1 = { nodeId: "m-1", name: "Mac Studio" };
    const m2 = { nodeId: "m-2", name: "Linux Box" };
    const m3 = { nodeId: "m-3", name: "Mini" };

    gov.setVisibleMachines([m1, m2]);
    expect(interests).toEqual([
      { nodeId: "m-1", level: "visible" },
      { nodeId: "m-2", level: "visible" },
    ]);

    gov.focusMachine(m1);
    expect(opened).toEqual(["m-1"]);
    expect(interests.at(-1)).toEqual({ nodeId: "m-1", level: "focus" });

    // Switching focus from m1 (still visible) to m3 demotes m1 to visible, promotes m3 to focus.
    gov.focusMachine(m3);
    expect(opened).toEqual(["m-1", "m-3"]);
    expect(interests.slice(-2)).toEqual([
      { nodeId: "m-1", level: "visible" },
      { nodeId: "m-3", level: "focus" },
    ]);

    // Removing m2 from visible sends summary (never "none"); m3 stays focused.
    gov.setVisibleMachines([m1]);
    expect(interests.at(-1)).toEqual({ nodeId: "m-2", level: "summary" });

    // Unfocusing non-visible m3 demotes m3 to summary (never "none").
    gov.focusMachine(null);
    expect(interests.at(-1)).toEqual({ nodeId: "m-3", level: "summary" });

    expect(interests.every((entry) => entry.level !== "none")).toBe(true);
    gov.dispose();
  });

  it("tracks Full Jitter reconnect backoff reset only after >= 30s healthy uptime or network path change", () => {
    expect(RECONNECT_HEALTHY_RESET_MS).toBe(30_000);
    expect(fullJitterBackoffMs(0, () => 1)).toBe(300);
    expect(fullJitterBackoffMs(8, () => 1)).toBe(30_000);

    let nowMs = 10_000;
    const gov = createMobileSocketGovernor({ random: () => 1, now: () => nowMs });
    const backoff = gov.getBackoff("home-node");

    expect(backoff.nextDelayMs()).toBe(300);
    expect(backoff.nextDelayMs()).toBe(600);
    backoff.onConnected(nowMs);
    nowMs += 15_000;
    backoff.onDisconnected(nowMs);
    // < 30s healthy: does NOT reset
    expect(backoff.nextDelayMs()).toBe(1_200);

    backoff.onConnected(nowMs);
    nowMs += 30_000;
    backoff.onDisconnected(nowMs);
    // >= 30s healthy: resets to attempt 0
    expect(backoff.nextDelayMs()).toBe(300);

    // Network path change resets all machine backoffs immediately.
    expect(backoff.nextDelayMs()).toBe(600);
    gov.onNetworkPathChanged();
    expect(backoff.getAttempt()).toBe(0);
    gov.dispose();
  });

  it("guards resolveSlot cleanly when homeNodeId is set vs unset and prevents dual-slot occupancy", () => {
    const closed: Array<string> = [];
    const gov = createMobileSocketGovernor();

    // When homeNodeId is explicitly set, a direct machine dialing while Home is offline
    // takes the direct slot and does NOT steal the home slot or overwrite homeNodeId.
    gov.setHomeMachine("home-node");
    const directFirst = gov.acquireSocket({
      socketId: "direct-before-home",
      nodeId: "remote-1",
      routeKind: "relay",
      close: () => closed.push("direct-before-home"),
    });
    expect(directFirst.slot).toBe("direct");
    expect(gov.getSnapshot().homeNodeId).toBe("home-node");
    expect(gov.getSnapshot().homeSocket).toBeNull();
    expect(gov.getSnapshot().directSocket?.nodeId).toBe("remote-1");

    // Home dialing afterwards takes the home slot without evicting direct.
    const homeLease = gov.acquireSocket({
      socketId: "home-sock-1",
      nodeId: "home-node",
      routeKind: "relay",
      close: () => closed.push("home-sock-1"),
    });
    expect(homeLease.slot).toBe("home");
    expect(closed).toEqual([]);
    expect(gov.getActiveSocketCount()).toBe(2);

    // If homeNodeId is later cleared while homeSlot holds "home-node", re-acquiring
    // "home-node" reuses the home slot instead of leaking into direct and evicting remote-1.
    gov.setHomeMachine(null);
    const homeReconnect = gov.acquireSocket({
      socketId: "home-sock-2",
      nodeId: "home-node",
      routeKind: "relay",
      close: () => closed.push("home-sock-2"),
    });
    expect(homeReconnect.slot).toBe("home");
    expect(closed).toEqual(["home-sock-1"]);
    expect(gov.getSnapshot().directSocket?.nodeId).toBe("remote-1");

    // Promoting remote-1 to Home closes its direct socket cleanly so one node never holds both slots.
    gov.setHomeMachine("remote-1");
    expect(closed).toEqual(["home-sock-1", "direct-before-home"]);
    expect(gov.getSnapshot().directSocket).toBeNull();
    expect(gov.getActiveSocketCount()).toBe(1);

    gov.dispose();
  });

  it("coalesces idle touch() calls without clearing and re-creating setTimeout on every frame", () => {
    const setTimeoutSpy = vi.spyOn(globalThis, "setTimeout");
    const clearTimeoutSpy = vi.spyOn(globalThis, "clearTimeout");
    const closed: Array<string> = [];
    const gov = createMobileSocketGovernor();
    try {
      gov.setHomeMachine("home-node");
      const lease = gov.acquireSocket({
        socketId: "direct-burst",
        nodeId: "m-burst",
        role: "direct",
        routeKind: "relay",
        close: () => closed.push("direct-burst"),
      });

      const setBefore = setTimeoutSpy.mock.calls.length;
      const clearBefore = clearTimeoutSpy.mock.calls.length;
      for (let i = 0; i < 100; i++) {
        vi.advanceTimersByTime(100);
        lease.touch();
      }
      expect(setTimeoutSpy.mock.calls.length - setBefore).toBe(0);
      expect(clearTimeoutSpy.mock.calls.length - clearBefore).toBe(0);

      // Idle deadline was extended to last touch (10s) + 60s = 70s total.
      vi.advanceTimersByTime(59_999);
      expect(closed).toEqual([]);
      vi.advanceTimersByTime(1);
      expect(closed).toEqual(["direct-burst"]);
    } finally {
      gov.dispose();
      setTimeoutSpy.mockRestore();
      clearTimeoutSpy.mockRestore();
    }
  });
});
