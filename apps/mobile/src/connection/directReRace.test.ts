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
});
