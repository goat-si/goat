import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import {
  DIRECT_SOCKET_BACKGROUND_CLOSE_MS,
  DIRECT_SOCKET_LAN_IDLE_CLOSE_MS,
  DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS,
  DIRECT_SOCKET_SWITCH_GRACE_MS,
  MAX_ACTIVE_MOBILE_SOCKETS,
  MAX_GOVERNED_PEN_SOCKET_NODES,
  MAX_RACING_MOBILE_SOCKETS,
  MOBILE_RESUME_SETTLE_MS,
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

    // Background close: backgrounding closes Socket #2 after 30s plus the resume settle window; Home Socket #1 remains.
    gov.focusMachine({ nodeId: "m-2", name: "M2" });
    gov.acquireSocket({
      socketId: "direct-m2",
      nodeId: "m-2",
      role: "direct",
      routeKind: "lan",
      close: () => closed.push("direct-m2"),
    });
    gov.onAppStateChange("background");
    vi.advanceTimersByTime(29_999 + MOBILE_RESUME_SETTLE_MS);
    expect(closed).toEqual(["direct-m1"]);
    vi.advanceTimersByTime(1);
    expect(closed).toEqual(["direct-m1", "direct-m2"]);
    expect(gov.getActiveSocketCount()).toBe(1);
    gov.dispose();
  });

  it("runs an overdue background close on a native background mark while JS timers are frozen", () => {
    let nowMs = 1_000_000;
    const closed: Array<string> = [];
    const evicted: Array<string> = [];
    const gov = createMobileSocketGovernor({
      now: () => nowMs,
      onSocketEvicted: (info) => evicted.push(info.reason),
    });
    gov.focusMachine({ nodeId: "m-1", name: "M1" });
    gov.acquireSocket({
      socketId: "direct-m1",
      nodeId: "m-1",
      role: "direct",
      routeKind: "lan",
      close: () => closed.push("direct-m1"),
    });
    gov.onAppStateChange("background");

    // Android pauses JS timers with the host: only the wall clock moves, and the native mark arrives.
    nowMs += 10_000;
    gov.onBackgroundQuiesce();
    expect(closed).toEqual([]);
    // The native mark and the JS arm come from the same pause a few milliseconds apart.
    nowMs += DIRECT_SOCKET_BACKGROUND_CLOSE_MS - 10_000 - 5;
    gov.onBackgroundQuiesce();
    expect(closed).toEqual(["direct-m1"]);
    expect(evicted).toEqual(["background"]);
    // The frozen JS timer firing later finds nothing left to close.
    vi.advanceTimersByTime(DIRECT_SOCKET_BACKGROUND_CLOSE_MS);
    expect(closed).toEqual(["direct-m1"]);
    gov.dispose();
  });

  // ResumeFreeze-L2: iOS restarts JS timers before it reports "active", so the 30 s background close used to run at the
  // moment of the return and close the focused machine's Direct socket (and drop its focus) right as it came back.
  it("a background close that runs late after a suspension waits for the return instead of closing the focused socket", () => {
    let nowMs = 2_000_000;
    const closed: Array<string> = [];
    const gov = createMobileSocketGovernor({ now: () => nowMs });
    gov.focusMachine({ nodeId: "m-1", name: "M1" });
    gov.acquireSocket({
      socketId: "direct-m1",
      nodeId: "m-1",
      role: "direct",
      routeKind: "relay",
      close: () => closed.push("direct-m1"),
    });
    gov.onAppStateChange("background");
    // Suspended for two minutes: the wall clock moves, the timer does not.
    nowMs += 120_000;
    vi.advanceTimersByTime(DIRECT_SOCKET_BACKGROUND_CLOSE_MS);
    expect(closed).toEqual([]);
    gov.onAppStateChange("active");
    vi.advanceTimersByTime(MOBILE_RESUME_SETTLE_MS);
    expect(closed).toEqual([]);
    expect(gov.getSnapshot().focusedNodeId).toBe("m-1");

    // A late run while the app stays in the background (an iOS background wake) still closes after the settle window.
    gov.onAppStateChange("background");
    nowMs += 120_000;
    vi.advanceTimersByTime(DIRECT_SOCKET_BACKGROUND_CLOSE_MS);
    expect(closed).toEqual([]);
    // Suspended again past the settle window: the second late run does not defer again.
    nowMs += 60_000;
    vi.advanceTimersByTime(MOBILE_RESUME_SETTLE_MS);
    expect(closed).toEqual(["direct-m1"]);
    gov.dispose();
  });

  it("ignores a native background mark after the app returned to the foreground", () => {
    let nowMs = 1_000_000;
    const closed: Array<string> = [];
    const gov = createMobileSocketGovernor({ now: () => nowMs });
    gov.focusMachine({ nodeId: "m-1", name: "M1" });
    gov.acquireSocket({
      socketId: "direct-m1",
      nodeId: "m-1",
      role: "direct",
      routeKind: "lan",
      close: () => closed.push("direct-m1"),
    });
    gov.onAppStateChange("background");
    nowMs += 5_000;
    gov.onAppStateChange("active");
    nowMs += DIRECT_SOCKET_BACKGROUND_CLOSE_MS;
    gov.onBackgroundQuiesce();
    expect(closed).toEqual([]);
    gov.dispose();
  });

  it("clears matching focusedMachine on idle and background eviction so a later direct probe is not killed by switch-grace", () => {
    const closed: Array<string> = [];
    const evicted: Array<{ socketId: string; nodeId: string; reason: string }> = [];
    const gov = createMobileSocketGovernor({
      onSocketEvicted: (info) =>
        evicted.push({ socketId: info.socketId, nodeId: info.nodeId, reason: info.reason }),
    });
    gov.setHomeMachine("standby-hub");
    gov.acquireSocket({
      socketId: "home-sock",
      nodeId: "standby-hub",
      role: "home",
      routeKind: "relay",
      close: () => closed.push("home-sock"),
    });

    // Idle eviction clears matching focusedMachine.
    gov.focusMachine({ nodeId: "peer-1", name: "Peer 1" });
    gov.acquireSocket({
      socketId: "direct-peer-1",
      nodeId: "peer-1",
      role: "direct",
      routeKind: "relay",
      close: () => closed.push("direct-peer-1"),
    });
    vi.advanceTimersByTime(DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS);
    expect(closed).toEqual(["direct-peer-1"]);
    expect(gov.getSnapshot().focusedNodeId).toBeNull();

    // A failback probe dialing preferred-hub on directSlot must NOT be hit by 15s switch-grace.
    gov.acquireSocket({
      socketId: "probe-1",
      nodeId: "preferred-hub",
      role: "direct",
      routeKind: "relay",
      close: () => closed.push("probe-1"),
    });
    vi.advanceTimersByTime(DIRECT_SOCKET_SWITCH_GRACE_MS + 5_000);
    expect(closed).toEqual(["direct-peer-1"]);
    expect(evicted.filter((e) => e.reason === "switch-grace")).toEqual([]);

    // Background eviction also clears matching focusedMachine.
    gov.focusMachine({ nodeId: "peer-2", name: "Peer 2" });
    gov.acquireSocket({
      socketId: "direct-peer-2",
      nodeId: "peer-2",
      role: "direct",
      routeKind: "lan",
      close: () => closed.push("direct-peer-2"),
    });
    gov.onAppStateChange("background");
    vi.advanceTimersByTime(DIRECT_SOCKET_BACKGROUND_CLOSE_MS + MOBILE_RESUME_SETTLE_MS);
    expect(closed).toContain("direct-peer-2");
    expect(gov.getSnapshot().focusedNodeId).toBeNull();

    gov.onAppStateChange("active");
    gov.acquireSocket({
      socketId: "probe-2",
      nodeId: "preferred-hub",
      role: "direct",
      routeKind: "relay",
      close: () => closed.push("probe-2"),
    });
    vi.advanceTimersByTime(DIRECT_SOCKET_SWITCH_GRACE_MS + 5_000);
    expect(closed).not.toContain("probe-2");
    expect(evicted.filter((e) => e.reason === "switch-grace")).toEqual([]);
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

describe("MobileSocketGovernor resume race", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("lets one replacement wait beside a resumed socket and hands it the slot when the old one closes", () => {
    expect(MAX_RACING_MOBILE_SOCKETS).toBe(1);
    const closed: Array<string> = [];
    const gov = createMobileSocketGovernor();
    gov.setHomeMachine("home-node");
    const old = gov.acquireSocket({ socketId: "old", nodeId: "home-node", routeKind: "relay", close: () => closed.push("old") });
    const racer = gov.acquireSocket({ socketId: "racer", nodeId: "home-node", routeKind: "relay", racing: true, close: () => closed.push("racer") });
    // The resumed socket stays open while the replacement races it: cap + 1.
    expect(closed).toEqual([]);
    expect(gov.getActiveSocketCount()).toBe(MAX_ACTIVE_MOBILE_SOCKETS);
    expect(gov.getSnapshot().racingSocket).toMatchObject({ slot: "home", socketId: "racer" });

    // A second racer replaces the first, so the count never exceeds cap + 1.
    gov.acquireSocket({ socketId: "direct", nodeId: "other", routeKind: "lan", close: () => closed.push("direct") });
    gov.acquireSocket({ socketId: "racer-2", nodeId: "home-node", routeKind: "relay", racing: true, close: () => closed.push("racer-2") });
    expect(closed).toEqual(["racer"]);
    racer.release();
    expect(gov.getActiveSocketCount()).toBe(MAX_ACTIVE_MOBILE_SOCKETS + MAX_RACING_MOBILE_SOCKETS);

    // The old socket closes with its lease: the racer takes the Home slot.
    old.release();
    expect(gov.getSnapshot().homeSocket?.socketId).toBe("racer-2");
    expect(gov.getSnapshot().racingSocket).toBeNull();
    expect(gov.getActiveSocketCount()).toBe(2);
    gov.dispose();
  });

  it("closes a racer with its slot when the slot is evicted or replaced", () => {
    const closed: Array<string> = [];
    const gov = createMobileSocketGovernor();
    gov.setHomeMachine("home-node");
    gov.acquireSocket({ socketId: "home", nodeId: "home-node", routeKind: "relay", close: () => closed.push("home") });
    gov.acquireSocket({ socketId: "direct", nodeId: "m1", routeKind: "relay", close: () => closed.push("direct") });
    gov.acquireSocket({ socketId: "direct-racer", nodeId: "m1", routeKind: "relay", racing: true, close: () => closed.push("direct-racer") });
    gov.onAppStateChange("background");
    vi.advanceTimersByTime(DIRECT_SOCKET_BACKGROUND_CLOSE_MS + MOBILE_RESUME_SETTLE_MS);
    expect(closed).toEqual(["direct-racer", "direct"]);
    gov.acquireSocket({ socketId: "home-racer", nodeId: "home-node", routeKind: "relay", racing: true, close: () => closed.push("home-racer") });
    gov.acquireSocket({ socketId: "home-2", nodeId: "home-node", routeKind: "relay", close: () => closed.push("home-2") });
    expect(closed).toEqual(["direct-racer", "direct", "home-racer", "home"]);
    expect(gov.getActiveSocketCount()).toBe(1);
    gov.dispose();
  });

  it("never exceeds the cap + 1 and leaks no socket over 1,000 seeded resume races", () => {
    let seed = 0xc0ffee;
    const random = () => {
      seed = (seed + 0x6d2b79f5) | 0;
      let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
    type Fake = { id: string; nodeId: string; state: "open" | "closing" | "closed"; release: () => void };
    const sockets = new Map<string, Fake>();
    const gov = createMobileSocketGovernor({ random });
    gov.setHomeMachine("home-node");
    let next = 0;
    // The app closes a socket asynchronously, as PenSocket does: release comes with the close event.
    const closeFake = (fake: Fake) => {
      if (fake.state !== "open") return;
      fake.state = "closing";
      setTimeout(() => {
        fake.state = "closed";
        fake.release();
      }, Math.floor(random() * 50));
    };
    const failFake = (fake: Fake) => {
      if (fake.state === "closed") return;
      fake.state = "closed";
      fake.release();
    };
    const open = (nodeId: string, racing: boolean): Fake => {
      const fake: Fake = { id: `s${++next}`, nodeId, state: "open", release: () => {} };
      sockets.set(fake.id, fake);
      fake.release = gov.acquireSocket({
        socketId: fake.id,
        nodeId,
        routeKind: random() < 0.5 ? "lan" : "relay",
        ...(racing ? { racing: true } : {}),
        close: () => closeFake(fake),
      }).release;
      return fake;
    };
    const holders = () => {
      const snapshot = gov.getSnapshot();
      return [snapshot.homeSocket?.socketId, snapshot.directSocket?.socketId].filter(
        (id): id is string => id !== undefined,
      );
    };
    const check = () => {
      const snapshot = gov.getSnapshot();
      expect(gov.getActiveSocketCount()).toBeLessThanOrEqual(MAX_ACTIVE_MOBILE_SOCKETS + MAX_RACING_MOBILE_SOCKETS);
      for (const id of [...holders(), snapshot.racingSocket?.socketId].filter((x): x is string => x !== undefined)) {
        // The governor never counts a socket whose close already finished.
        expect(sockets.get(id)?.state).not.toBe("closed");
      }
    };
    for (let cycle = 0; cycle < 1_000; cycle++) {
      if (gov.getSnapshot().homeSocket === null) open("home-node", false);
      if (gov.getSnapshot().directSocket === null && random() < 0.6) {
        open(random() < 0.5 ? "m1" : "m2", false);
      }
      const snapshot = gov.getSnapshot();
      const slots = [snapshot.homeSocket, snapshot.directSocket].filter((slot) => slot !== null);
      const holder = sockets.get(slots[Math.floor(random() * slots.length)]!.socketId)!;
      const racer = open(holder.nodeId, true);
      check();
      const roll = random();
      let winner: Fake | undefined;
      if (roll < 0.4) {
        closeFake(holder);
        winner = racer;
      } else if (roll < 0.75) {
        closeFake(racer);
        winner = holder;
      } else if (roll < 0.85) {
        failFake(racer);
        winner = holder;
      } else {
        // A second resume before the first race ended: the newer racer replaces the older one.
        const second = open(holder.nodeId, true);
        check();
        expect(racer.state).not.toBe("open");
        if (random() < 0.5) closeFake(holder);
        else closeFake(second);
      }
      const interference = random();
      if (interference < 0.1) {
        gov.onAppStateChange("background");
        vi.advanceTimersByTime(Math.floor(random() * DIRECT_SOCKET_BACKGROUND_CLOSE_MS * 1.2));
        check();
        gov.onAppStateChange("active");
      } else if (interference < 0.15) {
        gov.focusMachine({ nodeId: random() < 0.5 ? "m1" : "m2", name: "Machine" });
      }
      for (let step = 0; step < 3; step++) {
        vi.advanceTimersByTime(Math.floor(random() * 30));
        check();
      }
      vi.advanceTimersByTime(100);
      check();
      const settled = gov.getSnapshot();
      expect(settled.racingSocket, `cycle ${cycle}`).toBeNull();
      expect(gov.getActiveSocketCount()).toBeLessThanOrEqual(MAX_ACTIVE_MOBILE_SOCKETS);
      if (winner !== undefined && winner.state === "open" && interference >= 0.1) {
        expect(holders(), `cycle ${cycle}`).toContain(winner.id);
      }
      // No leak: every socket still open is one the governor holds, and it holds no other.
      const openIds = [...sockets.values()].filter((fake) => fake.state === "open").map((fake) => fake.id);
      expect(openIds.sort(), `cycle ${cycle}`).toEqual(holders().sort());
    }
    gov.dispose();
    vi.advanceTimersByTime(100);
    expect([...sockets.values()].filter((fake) => fake.state !== "closed")).toEqual([]);
    expect(gov.getActiveSocketCount()).toBe(0);
  });

  it("cancels background close on iOS background -> inactive -> active while preserving switch-grace/idle across active -> inactive -> active", () => {
    const closed: Array<string> = [];
    const gov = createMobileSocketGovernor();
    gov.setHomeMachine("home-node");
    gov.focusMachine({ nodeId: "m-1", name: "M1" });
    gov.acquireSocket({
      socketId: "direct-m1",
      nodeId: "m-1",
      role: "direct",
      routeKind: "relay",
      close: () => closed.push("direct-m1"),
    });

    // 1. iOS background -> inactive -> active MUST cancel the 30s background close timer.
    gov.onAppStateChange("background");
    vi.advanceTimersByTime(10_000);
    // Duplicate background event must not extend deadline.
    gov.onAppStateChange("background");
    gov.onAppStateChange("inactive");
    vi.advanceTimersByTime(100);
    gov.onAppStateChange("active");
    vi.advanceTimersByTime(DIRECT_SOCKET_BACKGROUND_CLOSE_MS + MOBILE_RESUME_SETTLE_MS);
    expect(closed).toEqual([]);

    // 2. active -> inactive -> active bounce MUST NOT reset an in-flight 15s switch-grace timer.
    gov.focusMachine({ nodeId: "home-node", name: "Home" });
    vi.advanceTimersByTime(10_000);
    gov.onAppStateChange("inactive");
    vi.advanceTimersByTime(1_000);
    gov.onAppStateChange("active");
    // Only 4s remain on the 15s switch-grace timer.
    vi.advanceTimersByTime(4_000);
    expect(closed).toEqual(["direct-m1"]);
    gov.dispose();
  });

  it("bounds governor per-node backoff and over-cap maps without evicting active slot nodes", () => {
    const gov = createMobileSocketGovernor();
    gov.setHomeMachine("active-home");
    gov.acquireSocket({
      socketId: "home-sock",
      nodeId: "active-home",
      role: "home",
      routeKind: "relay",
      close: () => {},
    });
    const homeBackoff = gov.getBackoff("active-home");
    homeBackoff.nextDelayMs();
    gov.recordOverCap("active-home");

    const firstDisposable = gov.getBackoff("ephemeral-0");
    firstDisposable.nextDelayMs();
    gov.recordOverCap("ephemeral-0");

    for (let i = 1; i <= MAX_GOVERNED_PEN_SOCKET_NODES + 20; i++) {
      gov.getBackoff(`ephemeral-${i}`);
      gov.recordOverCap(`ephemeral-${i}`);
    }

    // Active home node was never evicted; oldest disposable entry was evicted to keep maps bounded.
    expect(gov.getBackoff("active-home")).toBe(homeBackoff);
    expect(gov.getOverCapUntilMs("active-home")).not.toBeNull();
    expect(gov.getBackoff("ephemeral-0")).not.toBe(firstDisposable);
    expect(gov.getOverCapUntilMs("ephemeral-0")).toBeNull();
    gov.dispose();
  });
});
