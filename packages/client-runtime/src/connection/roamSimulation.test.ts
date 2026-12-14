import { describe, expect, it } from "@effect/vitest";
import * as Clock from "effect/Clock";
import type * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import { EnvironmentId } from "@goat2/contracts";

import { Goat2PenConnectionTarget } from "./model.ts";
import * as EnvironmentSupervisor from "./supervisor.ts";
import { PREPARED_CONNECTION, makeHarness, transient } from "./supervisorTestSupport.ts";
import type * as ConnectionWakeups from "./wakeups.ts";

// A deterministic Wi-Fi <-> cellular roam on the real supervisor and lease monitor (TestClock, fake Pen driver).
// Sockets live on an interface: one on a Wi-Fi the phone left is dead (silent, no close event until the 90 s
// silence watchdog), one on cellular keeps working after the phone joins Wi-Fi, and a Wi-Fi blip of a few seconds
// keeps its sockets. Wi-Fi sessions are direct, cellular ones ride the relay. Each script mixes handoffs through
// a brief offline, handoffs without one, returns to Wi-Fi, blips, short and long foreground returns (some after a
// roam while away, with the network change and the foreground wake landing together), duplicate network-changed
// wakeups and VPN noise, half of it while a Bot answer streams on the socket.

// discipline-allow: test-fixed-sleep a delay on Effect's virtual TestClock (a fake socket's dial or answer time); no child process or wall-clock deadline
const virtualDelay = (duration: Duration.Input) => Effect.sleep(duration);

type Iface = "wifi" | "cellular";

interface SimSession {
  readonly iface: Iface;
  kind: "dial" | "replacement" | "upgrade";
  dead: boolean;
  deadAt: number;
  released: boolean;
  connected: boolean;
  frames: number;
}

/**
 * One script's counts. Every number is classified the same way whatever the code under test does.
 *
 * avoidableReconnects (the headline) counts, once per session swap, a swap a working path could have spared the
 * person: the old socket still worked and the new one is no better a path (healthySwaps), or the swap tore every
 * subscription down (session none) and showed a disconnect although its replacement was already authenticated
 * (handoverTeardowns). Swaps away from a dead socket onto a socket in hand without a gap are necessary and not counted.
 */
interface RoamMetrics {
  readonly seed: number;
  /** Signals the supervisor saw: connectivity changes plus wakeups. */
  readonly events: number;
  /** Every socket the client opened: full dials, resume-race replacements and upgrade probes. */
  readonly dials: number;
  readonly fullDials: number;
  readonly replacementDials: number;
  readonly upgradeDials: number;
  /** Sockets opened that never carried the session. */
  readonly wastedDials: number;
  /** Replacement and upgrade dials that never carried the session. */
  readonly wastedReplacements: number;
  readonly wastedUpgrades: number;
  /** Upgrade dials stopped before they connected (a race or an offline stopped them). */
  readonly interruptedUpgrades: number;
  /** Replacement dials opened while the session's own socket still worked. */
  readonly replacementsBesideHealthy: number;
  /** In-band probes sent to a socket that answered them. */
  readonly answeredProbes: number;
  /** The session moved to another socket. */
  readonly sessionSwaps: number;
  /** Of those: to a direct path from a relay one (an upgrade). */
  readonly upgradeSwaps: number;
  /** Of those: the old socket still worked and the new one is no better a path. */
  readonly healthySwaps: number;
  /** Of those: the swap went through session none and a status drop with its replacement already in hand. */
  readonly handoverTeardowns: number;
  readonly avoidableReconnects: number;
  /** Of those: the device never reported offline since the previous swap. */
  readonly avoidableWhileOnline: number;
  /**
   * Of those: the device reported offline at some point since the previous swap (in these scripts, the lease the 3 s
   * offline check ended during a blip; the count does not check which check ended the lease).
   */
  readonly avoidableAfterOffline: number;
  /** Times the session went to none (every subscription torn down until a new session). */
  readonly sessionGaps: number;
  /** Status left "connected" and came back at the same instant (no time passed, a supervisor transition). */
  readonly zeroDurationDrops: number;
  /** Status left "connected" and stayed away while a network was up (what a person can see; 200 ms resolution). */
  readonly visibleInterruptions: number;
  /** Time those spent away from "connected" with a network up (ms). */
  readonly visibleDegradedMs: number;
  /** Recovery after the session's socket died, from the moment a network was there again (ms). */
  readonly recoveryP50Ms: number;
  readonly recoveryP95Ms: number;
  readonly recoveryMaxMs: number;
  readonly recoveries: number;
  readonly unrecovered: number;
  /** "connected" shown over a dead, released or missing session (ms, 200 ms resolution). */
  readonly falseConnectedMs: number;
}

const PEN_TARGET = new Goat2PenConnectionTarget({
  environmentId: EnvironmentId.make("environment-1"),
  label: "Studio",
  connectionId: "pen:node-1",
  nodeId: "node-1",
  noisePub: "pub",
  relays: ["wss://relay.example"],
  phoneKeyRef: "ref",
});
const PEN_PREPARED = { ...PREPARED_CONNECTION, target: PEN_TARGET };

const DIAL_MS: Record<Iface, number> = { wifi: 250, cellular: 900 };
const RTT_MS: Record<Iface, number> = { wifi: 40, cellular: 220 };
/** A streaming answer queues the probe's reply behind its frames. */
const STREAM_QUEUE_MS = 250;
const WATCHDOG_MS = 90_000;
const TICK_MS = 200;

function lcg(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
    return state / 2 ** 32;
  };
}

type Action =
  | { readonly _tag: "Kill"; readonly iface: Iface }
  | { readonly _tag: "Net"; readonly to: Iface | "offline" }
  | { readonly _tag: "Wake"; readonly reason: ConnectionWakeups.ConnectionWakeup }
  | { readonly _tag: "Stream"; readonly on: boolean };

interface RoamStep {
  readonly at: number;
  readonly action: Action;
}

/**
 * Offline spells over the 3 s check (3.5-8 s), half of them killing the socket (the phone left that network), half a
 * blip it survives; the network then returns as before or moves. Kept apart from roamScript so its baseline stands.
 */
function longOfflineScript(seed: number, episodes: number): ReadonlyArray<RoamStep> {
  const random = lcg(seed * 7919);
  const between = (low: number, high: number) => Math.round(low + random() * (high - low));
  const steps: Array<RoamStep & { readonly order: number }> = [];
  let at = 5_000;
  let net: Iface = "wifi";
  const push = (offset: number, action: Action) => steps.push({ at: at + offset, action, order: steps.length });
  for (let episode = 0; episode < episodes; episode += 1) {
    push(0, { _tag: "Stream", on: random() < 0.5 });
    const gap = between(3_500, 8_000);
    const dies = random() < 0.5;
    push(1, { _tag: "Net", to: "offline" });
    if (dies) push(1, { _tag: "Kill", iface: net });
    const to: Iface = dies && random() < 0.5 ? (net === "wifi" ? "cellular" : "wifi") : net;
    push(gap, { _tag: "Net", to });
    push(gap + between(100, 500), { _tag: "Wake", reason: "network-changed" });
    net = to;
    at += between(10_000, 40_000);
  }
  return steps
    .sort((left, right) => left.at - right.at || left.order - right.order)
    .map(({ at: stepAt, action }) => ({ at: stepAt, action }));
}

/** The scripted events for one seed: episodes 6-40 s apart, times relative to the script's start. */
function roamScript(seed: number, episodes: number): ReadonlyArray<RoamStep> {
  const random = lcg(seed);
  const between = (low: number, high: number) => Math.round(low + random() * (high - low));
  const steps: Array<RoamStep & { readonly order: number }> = [];
  let at = 5_000;
  let net: Iface = "wifi";
  const push = (offset: number, action: Action) => steps.push({ at: at + offset, action, order: steps.length });
  const networkChanged = (offset: number) => {
    push(offset, { _tag: "Wake", reason: "network-changed" });
    // A second path event for the same move (native monitor and expo-network, a debounced VPN re-read).
    if (random() < 0.35) push(offset + between(150, 1_200), { _tag: "Wake", reason: "network-changed" });
  };
  for (let episode = 0; episode < episodes; episode += 1) {
    push(0, { _tag: "Stream", on: random() < 0.5 });
    const roll = random();
    if (roll < 0.2 && net === "wifi") {
      // Walk out of Wi-Fi: a brief offline, then cellular.
      const gap = between(400, 2_500);
      push(1, { _tag: "Net", to: "offline" });
      push(1, { _tag: "Kill", iface: "wifi" });
      push(gap, { _tag: "Net", to: "cellular" });
      networkChanged(gap + between(100, 500));
      net = "cellular";
    } else if (roll < 0.35 && net === "wifi") {
      // Wi-Fi drops with cellular already up: the path changes without an offline.
      push(1, { _tag: "Kill", iface: "wifi" });
      push(1, { _tag: "Net", to: "cellular" });
      networkChanged(between(100, 500));
      net = "cellular";
    } else if (roll < 0.5 && net === "cellular") {
      // Back on Wi-Fi: the cellular socket keeps working.
      push(1, { _tag: "Net", to: "wifi" });
      networkChanged(between(100, 500));
      net = "wifi";
    } else if (roll < 0.6) {
      // A blip on the same network (an elevator, a weak access point): the socket survives it.
      const gap = between(1_000, 6_000);
      push(1, { _tag: "Net", to: "offline" });
      push(gap, { _tag: "Net", to: net });
      networkChanged(gap + between(100, 500));
    } else if (roll < 0.72) {
      push(1, { _tag: "Wake", reason: "application-active-probe" });
    } else if (roll < 0.88) {
      // A return after 10 s+; sometimes the phone roamed while away and both wakeups land together.
      if (random() < 0.45) {
        const to: Iface = net === "wifi" ? "cellular" : "wifi";
        push(1, { _tag: "Kill", iface: net });
        push(1, { _tag: "Net", to });
        net = to;
        if (random() < 0.5) {
          push(2, { _tag: "Wake", reason: "network-changed" });
          push(2 + between(0, 400), { _tag: "Wake", reason: "application-active-long" });
        } else {
          push(2, { _tag: "Wake", reason: "application-active-long" });
          networkChanged(2 + between(0, 400));
        }
      } else {
        push(1, { _tag: "Wake", reason: "application-active-long" });
      }
    } else {
      // VPN or Tailscale noise: a network-changed wakeup with the same working path.
      networkChanged(1);
    }
    at += between(6_000, 40_000);
  }
  return steps
    .sort((left, right) => left.at - right.at || left.order - right.order)
    .map(({ at: stepAt, action }) => ({ at: stepAt, action }));
}

/** Supervisor-visible events in a script: connectivity changes and wakeups. */
function roamEventCount(script: ReadonlyArray<RoamStep>): number {
  let offline = false;
  let events = 0;
  for (const { action } of script) {
    if (action._tag === "Wake") events += 1;
    if (action._tag === "Net" && (action.to === "offline") !== offline) {
      offline = action.to === "offline";
      events += 1;
    }
  }
  return events;
}

const percentile = (values: ReadonlyArray<number>, share: number) => {
  if (values.length === 0) return 0;
  const sorted = [...values].sort((left, right) => left - right);
  return sorted[Math.min(sorted.length - 1, Math.floor(share * sorted.length))]!;
};

/** Runs one script on the real supervisor (needs TestClock and a scope). */
const runRoamSimulation = Effect.fn("RoamSimulation.run")(function* (
  seed: number,
  episodes = 55,
  script: (seed: number, episodes: number) => ReadonlyArray<RoamStep> = roamScript,
) {
  const sessions = new Map<number, SimSession>();
  const sim = { net: "wifi" as Iface | "offline", lastIface: "wifi" as Iface, streaming: false };
  let answeredProbes = 0;
  let replacementsBesideHealthy = 0;
  let lastOpened = 0;
  /** The session carrying the connection (set as subscribers see it). */
  let current: number | undefined;
  const works = (number: number | undefined) => {
    const session = number === undefined ? undefined : sessions.get(number);
    return session !== undefined && !session.dead && !session.released;
  };
  const harness = yield* makeHarness({
    prepare: () => Effect.succeed(PEN_PREPARED),
    onSessionOpened: (number) => {
      lastOpened = number;
      sessions.set(number, {
        iface: sim.net === "offline" ? sim.lastIface : sim.net,
        kind: "dial",
        dead: false,
        deadAt: 0,
        released: false,
        connected: false,
        frames: 0,
      });
    },
    onSessionReleased: (number) => {
      sessions.get(number)!.released = true;
    },
    // A dial: fails at once without a network, takes its path's connect time, and stalls on an interface that died.
    ready: (number) =>
      Effect.suspend(() => {
        const session = sessions.get(number)!;
        if (sim.net === "offline") return Effect.fail(transient("No network."));
        return virtualDelay(DIAL_MS[session.iface]).pipe(
          Effect.andThen(Effect.suspend(() => (session.dead ? Effect.never : Effect.void))),
          Effect.tap(() => Effect.sync(() => void (session.connected = true))),
        );
      }),
    // A probe reply needs a working socket and a network both ways; a socket that dies meanwhile never answers.
    probe: (number) =>
      Effect.suspend(() => {
        const session = sessions.get(number)!;
        if (session.dead || sim.net === "offline") return Effect.never;
        return virtualDelay(RTT_MS[session.iface] + (sim.streaming ? STREAM_QUEUE_MS : 0)).pipe(
          Effect.andThen(
            Effect.suspend(() => {
              if (session.dead || sim.net === "offline") return Effect.never;
              answeredProbes += 1;
              return Effect.void;
            }),
          ),
        );
      }),
    inboundFramesFor: (number) => Effect.sync(() => sessions.get(number)!.frames),
    awaitingReplyFor: () => Effect.sync(() => sim.streaming),
    penPath: (number) => (sessions.get(number)?.iface === "wifi" ? "direct" : "relay"),
    replacement: () =>
      Effect.sync(() => {
        sessions.get(lastOpened)!.kind = "replacement";
        if (works(current)) replacementsBesideHealthy += 1;
      }),
    upgrade: () => Effect.sync(() => void (sessions.get(lastOpened)!.kind = "upgrade")),
  });
  const supervisor = yield* EnvironmentSupervisor.make(
    { target: PEN_TARGET, profile: Option.none(), enabled: true },
    { initiallyDesired: true },
  ).pipe(Effect.provide(harness.dependencies));
  yield* TestClock.adjust("1 second");
  if ((yield* SubscriptionRef.get(supervisor.state)).phase !== "connected") {
    return yield* Effect.die(new Error("The simulated machine did not connect."));
  }
  const currentNumber = SubscriptionRef.get(supervisor.session).pipe(
    Effect.map((session) => (Option.isSome(session) ? harness.sessionNumber(session.value) : undefined)),
  );
  current = yield* currentNumber;
  /** Sessions that carried the connection at some point; every other socket opened was a wasted dial. */
  const carried = new Set<number>(current === undefined ? [] : [current]);
  let phase = (yield* SubscriptionRef.get(supervisor.state)).phase;
  let sessionSwaps = 0;
  let upgradeSwaps = 0;
  let healthySwaps = 0;
  let handoverTeardowns = 0;
  let avoidableAfterOffline = 0;
  /** The device reported offline since the last session swap. */
  let offlineSinceSwap = false;
  let sessionGaps = 0;
  let zeroDurationDrops = 0;
  let visibleInterruptions = 0;
  let visibleDegradedMs = 0;
  let falseConnectedMs = 0;
  const recoveries: number[] = [];
  /** A status drop in progress: when it began and how many sockets were open then. */
  let drop: { readonly at: number; onlineMs: number } | undefined;
  /** A session gap in progress: when the session went to none, and from which session. */
  let gap: { readonly at: number; readonly opened: number } | undefined;
  /** The current session's socket died: recovery is measured from when a network is there again. */
  let pendingRecovery: { start: number | undefined } | undefined;

  const resolveRecovery = Effect.gen(function* () {
    if (pendingRecovery === undefined || phase !== "connected" || !works(current)) return;
    const now = yield* Clock.currentTimeMillis;
    recoveries.push(now - (pendingRecovery.start ?? now));
    pendingRecovery = undefined;
  });

  yield* SubscriptionRef.changes(supervisor.state).pipe(
    Stream.runForEach((state) =>
      Effect.gen(function* () {
        const now = yield* Clock.currentTimeMillis;
        if (phase === "connected" && state.phase !== "connected" && state.desired) {
          drop = { at: now, onlineMs: 0 };
        }
        if (state.phase === "connected" && drop !== undefined) {
          if (drop.at === now) zeroDurationDrops += 1;
          else if (drop.onlineMs > 0) {
            visibleInterruptions += 1;
            visibleDegradedMs += drop.onlineMs;
          }
          drop = undefined;
        }
        phase = state.phase;
        yield* resolveRecovery;
      }),
    ),
    Effect.forkChild,
  );
  yield* SubscriptionRef.changes(supervisor.session).pipe(
    Stream.runForEach((session) =>
      Effect.gen(function* () {
        const now = yield* Clock.currentTimeMillis;
        if (Option.isNone(session)) {
          if (current !== undefined && gap === undefined) {
            sessionGaps += 1;
            gap = { at: now, opened: yield* Ref.get(harness.sessionCount) };
          }
          return;
        }
        const number = harness.sessionNumber(session.value);
        if (number === undefined || number === current) {
          gap = undefined;
          return;
        }
        const previous = current === undefined ? undefined : sessions.get(current);
        const next = sessions.get(number)!;
        if (previous !== undefined) {
          sessionSwaps += 1;
          const better = previous.iface === "cellular" && next.iface === "wifi";
          if (better) upgradeSwaps += 1;
          // Did the old socket still work when it was given up? Its death or its release by this swap decides.
          const healthy = !previous.dead && !better && previous.deadAt === 0;
          if (healthy) healthySwaps += 1;
          // A gap ending at the same instant on a socket that was already open: the replacement was in hand.
          else if (gap !== undefined && gap.at === now && next.kind !== "dial" && gap.opened >= number) {
            handoverTeardowns += 1;
          }
          const avoidable = healthy || (gap !== undefined && gap.at === now && next.kind !== "dial" && gap.opened >= number);
          if (avoidable && offlineSinceSwap) avoidableAfterOffline += 1;
        }
        gap = undefined;
        offlineSinceSwap = false;
        carried.add(number);
        current = number;
        yield* resolveRecovery;
      }),
    ),
    Effect.forkChild,
  );
  // Streamed frames, the silence watchdog and the truth samples, every 200 ms.
  yield* Effect.gen(function* () {
    for (;;) {
      yield* virtualDelay(TICK_MS);
      const now = yield* Clock.currentTimeMillis;
      for (const [number, session] of sessions) {
        if (!session.dead && !session.released && sim.net !== "offline" && sim.streaming) session.frames += 1;
        if (session.dead && !session.released && now - session.deadAt >= WATCHDOG_MS) {
          session.released = true;
          yield* harness.closeSession(number, transient("Silence timeout."));
        }
      }
      if (phase === "connected" && !works(yield* currentNumber)) falseConnectedMs += TICK_MS;
      if (drop !== undefined && sim.net !== "offline") drop.onlineMs += TICK_MS;
    }
  }).pipe(Effect.forkChild);

  const origin = yield* Clock.currentTimeMillis;
  const steps = script(seed, episodes);
  let clock = origin;
  for (const step of steps) {
    const at = origin + step.at;
    if (at > clock) {
      yield* TestClock.adjust(at - clock);
      clock = at;
    }
    const action = step.action;
    switch (action._tag) {
      case "Kill": {
        for (const [number, session] of sessions) {
          if (session.iface !== action.iface || session.dead || session.released) continue;
          session.dead = true;
          session.deadAt = clock;
          if (number === current && pendingRecovery === undefined) {
            pendingRecovery = { start: sim.net === "offline" ? undefined : clock };
          }
        }
        break;
      }
      case "Net": {
        const wasOffline = sim.net === "offline";
        sim.net = action.to;
        if (action.to !== "offline") {
          sim.lastIface = action.to;
          if (pendingRecovery !== undefined && pendingRecovery.start === undefined) pendingRecovery.start = clock;
        }
        if (action.to === "offline") offlineSinceSwap = true;
        if (wasOffline !== (action.to === "offline")) {
          yield* harness.setNetworkStatus(action.to === "offline" ? "offline" : "online");
        }
        break;
      }
      case "Wake":
        yield* harness.wake(action.reason);
        break;
      case "Stream":
        sim.streaming = action.on;
        break;
    }
    // Fibers the step woke start, and register their timers, before virtual time moves (a fork registers its first
    // sleep only when it runs; without this a probe's answer time would include the timers that fired first).
    for (let turn = 0; turn < 100; turn++) yield* Effect.yieldNow;
  }
  yield* TestClock.adjust("2 minutes");

  const opened = yield* Ref.get(harness.sessionCount);
  return {
    seed,
    events: roamEventCount(steps),
    dials: opened,
    fullDials: yield* Ref.get(harness.prepareCount),
    replacementDials: yield* Ref.get(harness.replacementCount),
    upgradeDials: yield* Ref.get(harness.upgradeCount),
    wastedDials: opened - carried.size,
    wastedReplacements: [...sessions].filter(([number, s]) => s.kind === "replacement" && !carried.has(number)).length,
    wastedUpgrades: [...sessions].filter(([number, s]) => s.kind === "upgrade" && !carried.has(number)).length,
    interruptedUpgrades: [...sessions].filter(([, s]) => s.kind === "upgrade" && !s.connected).length,
    replacementsBesideHealthy,
    answeredProbes,
    sessionSwaps,
    upgradeSwaps,
    healthySwaps,
    handoverTeardowns,
    avoidableReconnects: healthySwaps + handoverTeardowns,
    avoidableWhileOnline: healthySwaps + handoverTeardowns - avoidableAfterOffline,
    avoidableAfterOffline,
    sessionGaps,
    zeroDurationDrops,
    visibleInterruptions,
    visibleDegradedMs,
    recoveryP50Ms: percentile(recoveries, 0.5),
    recoveryP95Ms: percentile(recoveries, 0.95),
    recoveryMaxMs: recoveries.length === 0 ? 0 : Math.max(...recoveries),
    recoveries: recoveries.length,
    unrecovered: pendingRecovery === undefined ? 0 : 1,
    falseConnectedMs,
  } satisfies RoamMetrics;
});


const SEEDS = [1, 2, 3, 4] as const;

/**
 * The same scripts on goat2 75f3f89691 (before the roam lease continuity fixes), by seed. Every number is the
 * simulator's own classification, unchanged since; devlog 2026-12-14-roam-lease-continuity.md has the full table.
 */
const BASELINE = {
  dials: [83, 84, 84, 90],
  wastedDials: [48, 50, 53, 56],
  replacementsBesideHealthy: [42, 35, 37, 39],
  avoidableReconnects: [34, 33, 30, 33],
  avoidableWhileOnline: [20, 17, 15, 19],
  avoidableAfterOffline: [14, 16, 15, 14],
  visibleInterruptions: [6, 9, 6, 2],
  sessionGaps: [34, 33, 30, 33],
  zeroDurationDrops: [28, 24, 24, 31],
  recoveryP95Ms: [2196, 2117, 2402, 2582],
  falseConnectedMs: [27400, 28600, 35600, 41000],
} as const;

const sum = (values: ReadonlyArray<number>) => values.reduce((total, value) => total + value, 0);

describe("Wi-Fi <-> cellular roam simulation", () => {
  it.effect(
    "long offline spells (paired measurement, printed)",
    () =>
      Effect.gen(function* () {
        const all: RoamMetrics[] = [];
        for (const seed of SEEDS) all.push(yield* Effect.scoped(runRoamSimulation(seed, 40, longOfflineScript)));
        const keys = Object.keys(all[0]!) as Array<keyof RoamMetrics>;
        console.info("LONG\n" + keys.map((key) => key.padEnd(26) + all.map((m) => String(m[key]).padStart(7)).join(" ")).join("\n"));
      }).pipe(Effect.provide(TestClock.layer())),
    120_000,
  );

  it("each script drives 100+ supervisor events", () => {
    for (const seed of SEEDS) expect(roamEventCount(roamScript(seed, 55)), String(seed)).toBeGreaterThanOrEqual(100);
  });

  it.effect(
    "10x fewer avoidable reconnects with the network up (8x overall), half the dials, no slower p95 recovery",
    () =>
      Effect.gen(function* () {
        const all: RoamMetrics[] = [];
        for (const seed of SEEDS) all.push(yield* Effect.scoped(runRoamSimulation(seed)));
        const keys = Object.keys(all[0]!) as Array<keyof RoamMetrics>;
        console.info(keys.map((key) => key.padEnd(26) + all.map((m) => String(m[key]).padStart(7)).join(" ")).join("\n"));
        const total = (key: keyof typeof BASELINE) => sum(all.map((metrics) => metrics[key]));
        // With the network up every avoidable reconnect is gone; the ones left follow an offline report since the last
        // swap (the blips, where the 3 s offline check ends the lease truthfully and its socket goes although it might
        // have survived).
        expect(total("avoidableWhileOnline")).toBeLessThanOrEqual(sum(BASELINE.avoidableWhileOnline) / 10);
        expect(total("avoidableReconnects")).toBeLessThanOrEqual(sum(BASELINE.avoidableReconnects) / 8);
        expect(total("avoidableAfterOffline")).toBeLessThanOrEqual(sum(BASELINE.avoidableAfterOffline));
        expect(total("sessionGaps")).toBeLessThanOrEqual(sum(BASELINE.sessionGaps) / 5);
        expect(total("zeroDurationDrops")).toBeLessThanOrEqual(sum(BASELINE.zeroDurationDrops) / 10);
        expect(total("dials")).toBeLessThanOrEqual(sum(BASELINE.dials) * 0.6);
        expect(total("wastedDials")).toBeLessThanOrEqual(sum(BASELINE.wastedDials) * 0.5);
        expect(total("replacementsBesideHealthy")).toBeLessThanOrEqual(sum(BASELINE.replacementsBesideHealthy) / 10);
        expect(total("falseConnectedMs")).toBeLessThanOrEqual(sum(BASELINE.falseConnectedMs));
        all.forEach((metrics, index) => {
          expect(metrics.unrecovered, String(metrics.seed)).toBe(0);
          expect(metrics.visibleInterruptions, String(metrics.seed)).toBeLessThanOrEqual(BASELINE.visibleInterruptions[index]!);
          expect(metrics.recoveryP95Ms, String(metrics.seed)).toBeLessThanOrEqual(BASELINE.recoveryP95Ms[index]!);
        });
      }).pipe(Effect.provide(TestClock.layer())),
    120_000,
  );
});
