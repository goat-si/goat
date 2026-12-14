import { describe, expect, it, vi } from "vite-plus/test";
import { DIRECT_RE_RACE_DEBOUNCE_MS } from "@goat2/client";

import {
  FORGET_RELAY_WINNERS_WAIT_MS,
  PATH_READ_WAIT_MS,
  startMobileDirectReRace,
  type MobileDirectReRaceDeps,
} from "./directReRace";

function fakes() {
  let now = 0;
  const timers = new Map<number, { at: number; fn: () => void }>();
  let id = 0;
  let pathListener: ((event: { summary: string; satisfied: boolean }) => void) | null = null;
  let networkListener: ((state: { type: string; isConnected: boolean | null }) => void) | null = null;
  let activeListener: (() => void) | null = null;
  const state = { summary: "satisfied|wifi|wifi:en0", tailnet: false as boolean | null, type: "WIFI", connected: true as boolean | null };
  const calls: string[] = [];
  const deps: MobileDirectReRaceDeps = {
    pen: {
      addNetworkPathListener: (listener) => {
        pathListener = listener;
        return { remove: () => void (pathListener = null) };
      },
      networkPathSummary: async () => state.summary,
      localTailnet: async () => state.tailnet,
      forgetRelayWinners: async () => void calls.push("forget"),
    },
    network: {
      current: async () => ({ type: state.type, isConnected: state.connected }),
      listen: (listener) => {
        networkListener = listener;
        return { remove: () => void (networkListener = null) };
      },
    },
    onForeground: (listener) => {
      activeListener = listener;
      return { remove: () => void (activeListener = null) };
    },
    onRun: () => void calls.push("wakeup"),
    timers: {
      setTimeout: (fn, ms) => {
        timers.set(++id, { at: now + ms, fn });
        return id;
      },
      clearTimeout: (handle) => void timers.delete(handle as number),
    },
    now: () => now,
  };
  const flush = async () => {
    for (let i = 0; i < 20; i++) await Promise.resolve();
  };
  const advance = async (ms: number) => {
    const end = now + ms;
    await flush();
    for (;;) {
      const due = [...timers.entries()].filter(([, t]) => t.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      timers.delete(due[0]);
      now = due[1].at;
      due[1].fn();
      await flush();
    }
    now = end;
    await flush();
  };
  return {
    deps,
    state,
    calls,
    advance,
    path: (summary: string, satisfied = true) => {
      state.summary = summary;
      pathListener?.({ summary, satisfied });
    },
    network: () => networkListener?.({ type: state.type, isConnected: state.connected }),
    foreground: () => activeListener?.(),
    listening: () => ({ path: pathListener !== null, network: networkListener !== null, active: activeListener !== null }),
  };
}

describe("startMobileDirectReRace (Part 8 TS-4)", () => {
  it("re-races once after Tailscale comes up on the same Wi-Fi: forget relay winners, then the wakeup", async () => {
    const f = fakes();
    const race = startMobileDirectReRace(f.deps);
    await f.advance(10_000);
    expect(f.calls).toEqual([]);
    f.state.tailnet = true;
    f.path("satisfied|wifi,other|other:utun4,wifi:en0");
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(f.calls).toEqual(["forget", "wakeup"]);
    race.dispose();
  });

  it("sees a VPN toggled while the app was away when it comes back, without a native event", async () => {
    const f = fakes();
    const race = startMobileDirectReRace(f.deps);
    await f.advance(0);
    f.state.tailnet = true;
    f.foreground();
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(f.calls).toEqual(["forget", "wakeup"]);
    f.foreground();
    await f.advance(10_000);
    expect(f.calls).toHaveLength(2);
    race.dispose();
  });

  it("holds while offline and settles a flapping path into one run", async () => {
    const f = fakes();
    const race = startMobileDirectReRace(f.deps);
    await f.advance(0);
    f.state.connected = false;
    f.network();
    f.path("unsatisfied||", false);
    await f.advance(10_000);
    expect(f.calls).toEqual([]);
    f.state.connected = true;
    f.state.type = "CELLULAR";
    for (let i = 0; i < 5; i++) {
      f.path(i % 2 === 0 ? "satisfied|cellular|cellular:pdp_ip0" : "satisfied|cellular,other|cellular:pdp_ip0,other:utun4");
      f.network();
      await f.advance(200);
    }
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(f.calls).toEqual(["forget", "wakeup"]);
    race.dispose();
  });

  it("stops listening and does nothing after dispose", async () => {
    const f = fakes();
    const race = startMobileDirectReRace(f.deps);
    await f.advance(0);
    f.path("satisfied|wifi,other|other:utun4,wifi:en0");
    race.dispose();
    expect(f.listening()).toEqual({ path: false, network: false, active: false });
    await f.advance(60_000);
    expect(f.calls).toEqual([]);
  });

  it("a native build without the monitor still re-races on Tailscale seen at foreground", async () => {
    const f = fakes();
    f.deps.pen.addNetworkPathListener = vi.fn(() => {
      throw new Error("no native event");
    });
    const race = startMobileDirectReRace(f.deps);
    await f.advance(0);
    f.state.tailnet = true;
    f.foreground();
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(f.calls).toEqual(["forget", "wakeup"]);
    race.dispose();
  });

  // forgetRelayWinners is a GoatPen AsyncFunction: it waits behind whatever holds the module's serial
  // native queue (a dead tunnel's WebSocket close took 5 s + 5 s each). A run must still send the
  // wakeup within a bound, and a forget that never answers must not end every later re-race.
  it("sends the wakeup within a bound while forgetRelayWinners is stuck, and later changes still re-race", async () => {
    const f = fakes();
    let answerForget: (() => void) | null = null;
    f.deps.pen.forgetRelayWinners = () => {
      f.calls.push("forget");
      return new Promise<void>((resolve) => {
        answerForget ??= resolve;
      });
    };
    const race = startMobileDirectReRace(f.deps);
    await f.advance(0);
    f.state.tailnet = true;
    f.path("satisfied|wifi,other|other:utun4,wifi:en0");
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(f.calls).toEqual(["forget"]);
    await f.advance(FORGET_RELAY_WINNERS_WAIT_MS);
    expect(f.calls).toEqual(["forget", "wakeup"]);

    f.state.tailnet = false;
    f.path("satisfied|wifi|wifi:en0");
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS + FORGET_RELAY_WINNERS_WAIT_MS);
    expect(f.calls).toEqual(["forget", "wakeup", "forget", "wakeup"]);

    // The first forget answering late sends nothing more.
    answerForget!();
    await f.advance(10_000);
    expect(f.calls).toHaveLength(4);
    race.dispose();
  });

  it("sends the wakeup as soon as forgetRelayWinners answers", async () => {
    const f = fakes();
    const race = startMobileDirectReRace(f.deps);
    await f.advance(0);
    f.state.tailnet = true;
    f.path("satisfied|wifi,other|other:utun4,wifi:en0");
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(f.calls).toEqual(["forget", "wakeup"]);
    race.dispose();
  });

  // localTailnet, networkPathSummary and expo-network's state are native calls on the same shared queues: with them
  // stuck, the path the native monitor reports must still be observed and re-raced within a bound.
  it("re-races on a native path change while the path reads are stuck behind a blocked queue", async () => {
    const f = fakes();
    const stuck = () => new Promise<never>(() => {});
    f.deps.pen.localTailnet = stuck;
    f.deps.pen.networkPathSummary = stuck;
    f.deps.network.current = stuck;
    const race = startMobileDirectReRace(f.deps);
    await f.advance(PATH_READ_WAIT_MS);
    f.path("satisfied|wifi,other|other:utun4,wifi:en0");
    await f.advance(PATH_READ_WAIT_MS + DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(f.calls).toEqual(["forget", "wakeup"]);
    // A read that timed out keeps the last value, so later stuck reads alone change nothing.
    f.foreground();
    await f.advance(60_000);
    expect(f.calls).toEqual(["forget", "wakeup"]);
    race.dispose();
  });

  it("comes back online from the native monitor's event when the stuck network read last said offline", async () => {
    const f = fakes();
    f.state.connected = false;
    const race = startMobileDirectReRace(f.deps);
    await f.advance(0);
    const stuck = () => new Promise<never>(() => {});
    f.deps.pen.localTailnet = stuck;
    f.deps.pen.networkPathSummary = stuck;
    f.deps.network.current = stuck;
    f.state.tailnet = true;
    f.path("satisfied|wifi,other|other:utun4,wifi:en0", true);
    await f.advance(PATH_READ_WAIT_MS + DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(f.calls).toEqual(["forget", "wakeup"]);
    race.dispose();
  });

  it("ignores iOS standby available-interface churn and Android unvalidated non-VPN probes while keeping Android split-tunnel VPN", async () => {
    const f = fakes();
    const race = startMobileDirectReRace(f.deps);
    await f.advance(0);

    // 100 iOS standby interface fluctuations (awdl0, llw0, standby pdp_ip0) while active used=wifi stays steady.
    for (let i = 0; i < 100; i++) {
      f.path(
        i % 3 === 0
          ? "satisfied|wifi|cellular:pdp_ip0,other:awdl0,wifi:en0"
          : i % 3 === 1
            ? "satisfied|wifi|other:llw0,wifi:en0"
            : "satisfied|wifi|wifi:en0",
      );
      await f.advance(2_000);
    }
    expect(f.calls).toEqual([]);

    // Android unvalidated cellular probe beside validated Wi-Fi causes zero re-races.
    const a = fakes();
    a.state.summary = "satisfied|wifi:validated:wlan0";
    const androidRace = startMobileDirectReRace(a.deps);
    await a.advance(0);
    for (let i = 0; i < 20; i++) {
      a.path(
        i % 2 === 0
          ? "satisfied|cellular:unvalidated:rmnet_data0,wifi:validated:wlan0"
          : "satisfied|wifi:validated:wlan0",
      );
      await a.advance(2_000);
    }
    expect(a.calls).toEqual([]);

    // Android split-tunnel VPN (unvalidated vpn:tun0) MUST still trigger one re-race.
    a.path("satisfied|vpn:unvalidated:tun0,wifi:validated:wlan0");
    await a.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(a.calls).toEqual(["forget", "wakeup"]);

    race.dispose();
    androidRace.dispose();
  });

  it("makes zero native path IPC calls while offline and preserves last state across transient native rejections", async () => {
    const f = fakes();
    const currentSpy = vi.spyOn(f.deps.network, "current");
    const tailnetSpy = vi.spyOn(f.deps.pen, "localTailnet");
    const summarySpy = vi.spyOn(f.deps.pen, "networkPathSummary");
    const race = startMobileDirectReRace(f.deps);
    await f.advance(0);
    currentSpy.mockClear();
    tailnetSpy.mockClear();
    summarySpy.mockClear();

    // 25 offline teardown events must do 0 native IPC calls and 0 wakeups.
    f.state.connected = false;
    for (let i = 0; i < 25; i++) {
      f.network();
      f.path("unsatisfied||", false);
      await f.advance(200);
    }
    expect(currentSpy).not.toHaveBeenCalled();
    expect(tailnetSpy).not.toHaveBeenCalled();
    expect(summarySpy).not.toHaveBeenCalled();
    expect(f.calls).toEqual([]);

    // Come back online cleanly, then simulate transient native read rejections: must not fabricate a signature flip.
    f.state.connected = true;
    f.path("satisfied|wifi|wifi:en0", true);
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(f.calls).toEqual(["forget", "wakeup"]);

    f.deps.pen.localTailnet = async () => {
      throw new Error("transient native failure");
    };
    f.deps.network.current = async () => {
      throw new Error("transient native failure");
    };
    f.foreground();
    await f.advance(10_000);
    expect(f.calls).toEqual(["forget", "wakeup"]);
    race.dispose();
  });

  it("paces 120 rapid urgent Wi-Fi <-> cellular flaps to <= 3 wakeups per 60s window while keeping the first switch immediate", async () => {
    const f = fakes();
    const runTimes: number[] = [];
    const origOnRun = f.deps.onRun;
    const race = startMobileDirectReRace({
      ...f.deps,
      onRun: () => {
        runTimes.push(f.deps.now());
        origOnRun();
      },
    });
    await f.advance(0);

    // 120 rapid urgent transitions over 24 seconds (every 200 ms).
    for (let i = 0; i < 120; i++) {
      const cellular = i % 2 === 0;
      f.state.type = cellular ? "CELLULAR" : "WIFI";
      f.state.summary = cellular ? "satisfied|cellular|cellular:pdp_ip0" : "satisfied|wifi|wifi:en0";
      race.urgent();
      await f.advance(200);
    }
    // Wait for final debounce to settle.
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS + 100);
    // First switch was immediate (0 ms delay from t=0), and total runs across 120 flaps stay <= 3.
    expect(runTimes[0]).toBe(0);
    expect(runTimes.length).toBeLessThanOrEqual(3);
    expect(runTimes.length).toBeGreaterThanOrEqual(2);
    race.dispose();
  });

  it("latches transportChanged across an overlay event during debounce and never drops cooled-down urgent recovery", async () => {
    const f = fakes();
    const runs: Array<{ transportChanged: boolean; atMs: number }> = [];
    const race = startMobileDirectReRace({
      ...f.deps,
      onRun: (info) => {
        runs.push({ transportChanged: info?.transportChanged ?? true, atMs: f.deps.now() });
      },
    });
    await f.advance(0);

    // 1. Clean urgent switch #1 (WIFI -> CELLULAR) at t=0: immediate (0 ms), transportChanged=true.
    f.state.type = "CELLULAR";
    f.state.summary = "satisfied|cellular|cellular:pdp_ip0";
    race.urgent({ type: "CELLULAR", isConnected: true });
    await f.advance(0);
    expect(runs).toEqual([{ transportChanged: true, atMs: 0 }]);

    // 2. Inside urgent cooldown (t=1s), a same-signature urgent recovery arrives (e.g. missed offline edge):
    // MUST fire once after debounce, and a subsequent benign standby event on the same state must NOT fire a spurious 3rd run.
    await f.advance(1_000);
    race.urgent({ type: "CELLULAR", isConnected: true });
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(runs).toHaveLength(2);
    expect(runs[1]!.transportChanged).toBe(true);

    f.path("satisfied|cellular|cellular:pdp_ip0,wifi:en0");
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS + 5_000);
    expect(runs).toHaveLength(2);

    // 3. Latch test: a cooled-down urgent followed by an additive Tailscale event during debounce MUST keep transportChanged=true.
    race.urgent({ type: "CELLULAR", isConnected: true });
    await f.advance(200);
    f.state.tailnet = true;
    f.path("satisfied|cellular,other|cellular:pdp_ip0,other:utun4");
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(runs).toHaveLength(3);
    expect(runs[2]!.transportChanged).toBe(true);
    race.dispose();
  });

  it("refreshes stale nativeSummary on foreground and recovers cleanly when nativeSatisfied was false before resume or urgent online", async () => {
    const f = fakes();
    const runs: Array<{ transportChanged: boolean }> = [];
    const race = startMobileDirectReRace({
      ...f.deps,
      onRun: (info) => runs.push({ transportChanged: info?.transportChanged ?? true }),
    });
    await f.advance(0);

    // 1. Native listener sets nativeSummary while online; then Tailscale comes up while away (no native event).
    f.path("satisfied|wifi|wifi:en0", true);
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(runs).toEqual([]);

    f.state.tailnet = true;
    f.state.summary = "satisfied|wifi,other|other:utun4,wifi:en0";
    f.foreground();
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(runs).toEqual([{ transportChanged: false }]);

    // Subsequent non-forced network event on the same state must NOT revert to stale nativeSummary and fire a 2nd run.
    f.network();
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS + 2_000);
    expect(runs).toEqual([{ transportChanged: false }]);

    // 2. Native listener reports unsatisfied (offline), then OS recovers while away without another native callback.
    f.path("unsatisfied||", false);
    await f.advance(200);
    f.state.connected = true;
    f.state.type = "CELLULAR";
    f.state.summary = "satisfied|cellular|cellular:pdp_ip0";
    f.state.tailnet = false;
    f.foreground();
    await f.advance(DIRECT_RE_RACE_DEBOUNCE_MS);
    expect(runs).toEqual([{ transportChanged: false }, { transportChanged: true }]);

    // 3. Native listener reports unsatisfied, then urgent(liveOnlineState) arrives before native callback: must recover immediately!
    await f.advance(15_000);
    f.path("unsatisfied||", false);
    await f.advance(200);
    f.state.connected = true;
    f.state.type = "WIFI";
    f.state.summary = "satisfied|wifi|wifi:en0";
    race.urgent({ type: "WIFI", isConnected: true });
    await f.advance(0);
    expect(runs).toEqual([
      { transportChanged: false },
      { transportChanged: true },
      { transportChanged: true },
    ]);
    race.dispose();
  });
});
