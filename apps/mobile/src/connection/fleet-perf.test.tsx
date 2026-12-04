// @vitest-environment jsdom
// PERF fleet lane, step 1: what a phone does with 25 linked machines. One home host forwards every machine's cards
// (includeRemote), the whole fleet on each reading change, host_status and the inbox (fleetFixture.ts). The frames go
// through the phone's real paths: makeGoat2Wire, subscribeGoat2Shell with the phone's cursor persistence, the shell
// reducer (applyShellStreamEvents, as state/shell.ts applyItems), the steady-shell and thread-shell atoms Home and a
// thread screen read, FleetInterestSession (as goat2/session.ts) and the real useFleetMachines hook. React renders
// into jsdom: Home rows and the machines list are counted with Profiler.
import { writeFileSync } from "node:fs";
import { Session } from "node:inspector";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import { Profiler, memo, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "@effect/vitest";
import { Effect, Stream } from "effect";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { vi } from "vite-plus/test";

vi.mock("@goat/mobile-pen-native", () => ({
  openSocket: vi.fn(async () => "sock"),
  cancelOpen: vi.fn(async () => {}),
  sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}),
  onSocketMessage: vi.fn(() => ({ remove() {} })),
  onSocketClose: vi.fn(() => ({ remove() {} })),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
}));
vi.mock("expo-crypto", () => ({
  randomUUID: () => "uuid-1",
  getRandomBytes: (size: number) => new Uint8Array(size),
  digest: async () => new ArrayBuffer(32),
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
}));
vi.mock("expo-constants", () => ({ default: { expoConfig: { version: "1.0.0" } } }));
vi.mock("expo-device", () => ({ DeviceType: { PHONE: 1, TABLET: 2 }, deviceType: 1, modelName: "iPhone", osVersion: "18.0" }));
vi.mock("expo-network", () => ({
  getNetworkStateAsync: vi.fn(async () => ({ isConnected: true, type: "WIFI" })),
  addNetworkStateListener: vi.fn(() => ({ remove: () => {} })),
}));
vi.mock("expo-secure-store", () => ({
  getItemAsync: vi.fn(async () => "noise-key"),
  setItemAsync: vi.fn(async () => {}),
  deleteItemAsync: vi.fn(async () => {}),
}));
vi.mock("expo-sqlite", () => ({
  openDatabaseSync: vi.fn(() => ({ execSync: vi.fn(), getFirstSync: vi.fn(() => null), getAllSync: vi.fn(() => []), runSync: vi.fn() })),
}));
vi.mock("react-native", () => ({
  AppState: { currentState: "active", addEventListener: vi.fn(() => ({ remove: () => {} })) },
  Platform: { OS: "ios", Version: "18.0" },
}));
vi.mock("../lib/runtime", async () => {
  const L = await import("effect/Layer");
  return { layer: L.empty };
});
// useFleetMachines reads the live machines' thread indexes: on GOAT 2 that is the home host's environment, which
// holds every machine's threads (includeRemote).
const threadsState = vi.hoisted(() => ({ value: {} as Record<string, unknown> }));
vi.mock("../state/threads", () => ({
  get steadyLiveMachineIdsAtom() {
    return threadsState.value.steadyLiveMachineIdsAtom;
  },
  get environmentThreadShells() {
    return threadsState.value.environmentThreadShells;
  },
}));
vi.mock("../state/workspace", () => ({
  useWorkspaceState: () => ({
    environments: [{ environmentId: "machine", environmentLabel: "Home", connectionState: "connected", isEnabled: true, displayUrl: null }],
  }),
}));

import { RegistryContext, useAtomValue } from "@effect/atom-react";
import { EnvironmentId, ThreadId, type OrchestrationV2ShellSnapshot } from "@goat/contracts";
import { FleetInterestSession } from "@goat/client-runtime/goat2/fleet-interest";
import { followGoat2Fleet } from "../../../../packages/v1/client-runtime/src/goat2/fleetFeed.ts";
import { AVAILABLE_CONNECTION_STATE } from "../../../../packages/v1/client-runtime/src/connection/model.ts";
import type { EnvironmentCatalogState } from "../../../../packages/v1/client-runtime/src/state/connections.ts";
import { createGoat2ShellCursorStore, subscribeGoat2Shell } from "../../../../packages/v1/client-runtime/src/goat2/shellMethod.ts";
import { makeFleetFixture, nodeIdOf } from "../../../../packages/v1/client-runtime/src/goat2/testing/fleetFixture.ts";
import { makeGoat2Wire } from "../../../../packages/v1/client-runtime/src/goat2/wire.ts";
import { EMPTY_SHELL_STATE } from "../../../../packages/v1/client-runtime/src/state/shell.ts";
import { applyShellStreamEvents, type ShellStreamEvent } from "../../../../packages/v1/client-runtime/src/state/shellReducer.ts";
import { createSteadyShellAtoms } from "../../../../packages/v1/client-runtime/src/state/steadyShells.ts";
import { createEnvironmentThreadShellAtoms } from "../../../../packages/v1/client-runtime/src/state/threadShell.ts";
import { encodeRemoteMachineThreadId } from "../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity.ts";
import { useFleetMachines } from "../features/fleet/useFleetMachines";
import { createMemoryKvBackend } from "../persistence/hot-shell-store";
import { createMobileGoat2CursorPersistence } from "./runtime";

const ENV = EnvironmentId.make("machine");

interface FleetPerfOptions {
  readonly machines: number;
  readonly threadsPerMachine: number;
  readonly running: number;
  readonly seconds: number;
  readonly memoryEverySec?: number;
  readonly caughtUp?: "sync" | "change" | "push";
}

const gc: (() => void) | undefined = (() => {
  try {
    setFlagsFromString("--expose_gc");
    return runInNewContext("gc") as () => void;
  } catch {
    return undefined;
  }
})();
const heapMb = () => {
  gc?.();
  gc?.();
  return Math.round((process.memoryUsage().heapUsed / 1024 / 1024) * 10) / 10;
};
const turn = () => new Promise<void>((resolve) => setImmediate(resolve));
const settle = async () => {
  for (let i = 0; i < 8; i++) await turn();
};

async function measureFleet(options: FleetPerfOptions) {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = false;
  const fixture = makeFleetFixture(options);
  const m = {
    framesIn: {} as Record<string, number>,
    bytesIn: {} as Record<string, number>,
    shellItems: 0,
    threadUpdates: 0,
    shellChunks: 0,
    homeCommits: 0,
    homeRowRenders: 0,
    threadCommits: 0,
    machinesCommits: 0,
    machinesRenders: 0,
    fleetPublishes: 0,
    interestFrames: 0,
    persistMs: 0,
    persistCalls: 0,
    persistBytes: 0,
    reducerMs: 0,
    atomsMs: 0,
    reactMs: 0,
    liveMs: 0,
  };

  // Phone persistence (createMobileGoat2CursorPersistence over the in-memory KV), timed.
  const persistence = createMobileGoat2CursorPersistence(createMemoryKvBackend()).shell;
  const timed = <A extends Array<unknown>, R>(f: (...args: A) => R) => (...args: A): R => {
    const t0 = performance.now();
    try {
      return f(...args);
    } finally {
      m.persistMs += performance.now() - t0;
      m.persistCalls += 1;
    }
  };

  // Atoms Home and a thread screen read (mobile state/threads.ts wiring, one environment: the home host).
  const catalog = Atom.make<EnvironmentCatalogState>({ isReady: true, entries: new Map([[ENV, { enabled: true }]]) } as never);
  const liveSnapshots = Atom.family((_: EnvironmentId) => Atom.make<OrchestrationV2ShellSnapshot | null>(null));
  const shellStates = Atom.family((_: EnvironmentId) => Atom.make({ ...EMPTY_SHELL_STATE, status: "live" as const, generation: 1 }));
  const steady = createSteadyShellAtoms({
    catalogValueAtom: catalog,
    snapshotAtom: liveSnapshots,
    shellStateAtom: shellStates,
    rowActionsAtom: Atom.family((_: EnvironmentId) => Atom.make(0)),
    connectionStateAtom: Atom.family((_: EnvironmentId) =>
      Atom.make(AsyncResult.success({ ...AVAILABLE_CONNECTION_STATE, desired: true, phase: "connected" } as never)),
    ),
  });
  const navigation = createEnvironmentThreadShellAtoms({ catalogValueAtom: catalog, snapshotAtom: steady.snapshotAtom }).navigationThreadShellsAtom;
  const live = createEnvironmentThreadShellAtoms({ catalogValueAtom: catalog, snapshotAtom: liveSnapshots });
  threadsState.value = {
    steadyLiveMachineIdsAtom: Atom.make([ENV]),
    environmentThreadShells: { environmentThreadIndexAtom: live.environmentThreadIndexAtom },
  };
  const focused = { environmentId: ENV, threadId: ThreadId.make(encodeRemoteMachineThreadId(nodeIdOf(3), "thr-3-5")) };

  const registry = AtomRegistry.make({ defaultIdleTTL: 400 });
  const onRender = (target: "home" | "thread" | "machines") => (_id: string, _phase: string, actualMs: number) => {
    m.reactMs += actualMs;
    if (target === "home") m.homeCommits += 1;
    else if (target === "thread") m.threadCommits += 1;
    else m.machinesCommits += 1;
  };
  const Row = memo(function Row(props: { readonly title: string; readonly status: string; readonly thread: unknown }) {
    m.homeRowRenders += 1;
    return <div>{props.title + props.status}</div>;
  });
  const Home = () => {
    const threads = useAtomValue(navigation);
    return (
      <Profiler id="home" onRender={onRender("home")}>
        {threads.map((thread) => (
          <Row key={String(thread.environmentId) + String(thread.id)} title={thread.title} status={String(thread.latestRun?.status ?? "")} thread={thread} />
        ))}
      </Profiler>
    );
  };
  const ThreadScreen = () => {
    const shell = useAtomValue(live.threadShellAtom(focused));
    return (
      <Profiler id="thread" onRender={onRender("thread")}>
        <div>{shell?.title ?? "missing"}</div>
      </Profiler>
    );
  };
  const Machines = () => {
    const machines = useFleetMachines();
    m.machinesRenders += 1;
    return (
      <Profiler id="machines" onRender={onRender("machines")}>
        {machines.map((machine) => (
          <div key={String(machine.environmentId)}>{machine.label}</div>
        ))}
      </Profiler>
    );
  };
  const Screens = (props: { readonly children?: ReactNode }) => (
    <RegistryContext.Provider value={registry}>
      <Home />
      <ThreadScreen />
      <Machines />
      {props.children}
    </RegistryContext.Provider>
  );

  const container = document.createElement("div");
  const root = createRoot(container);
  root.render(<Screens />);

  const memory: Array<{ readonly second: number; readonly heapMb: number }> = [];
  let snapshot: OrchestrationV2ShellSnapshot | null = null;
  let synchronized = false;
  let connectInterestFrames = 0;

  await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(fixture.host.socket);
        // goat2/session.ts: the fleet subscription feeds FleetInterestSession; host_status is consumed.
        const fleet = new FleetInterestSession("machine", "machine", {
          openMachine: () => {
            m.interestFrames += 1;
          },
          setMachineInterest: () => {
            m.interestFrames += 1;
          },
        });
        yield* Effect.addFinalizer(() => Effect.sync(() => fleet.close()));
        const fleetUpdate = fleet.update.bind(fleet);
        fleet.update = (machines) => {
          m.fleetPublishes += 1;
          fleetUpdate(machines);
        };
        // GOAT2_FLEET_PERF_WHOLE_FEED replays the phone before PERF fleet (session.ts read the whole-fleet feed).
        yield* (process.env.GOAT2_FLEET_PERF_WHOLE_FEED === undefined
          ? followGoat2Fleet(wire, (machines) => fleet.update(machines))
          : wire.subscribe({ type: "subscribe_fleet" }).pipe(
              Stream.runForEach((frame) => Effect.sync(() => {
                if (frame.type === "fleet") fleet.update(frame.snapshot.machines);
              })),
            )
        ).pipe(Effect.forkScoped);
        yield* wire.subscribe({ type: "subscribe_host_status" }).pipe(Stream.runDrain, Effect.forkScoped);

        yield* subscribeGoat2Shell(wire, {}, {
          cursorStore: createGoat2ShellCursorStore(),
          includeRemote: true,
          loadCursor: persistence.loadCursor,
          saveCursor: timed(persistence.saveCursor),
          loadBaseline: persistence.loadBaseline,
          saveBaseline: timed(persistence.saveBaseline),
        }).pipe(
          Stream.runForEachArray((items) =>
            Effect.sync(() => {
              const t0 = performance.now();
              m.shellChunks += 1;
              let deltas: Array<ShellStreamEvent> = [];
              const flush = () => {
                if (deltas.length > 0 && snapshot !== null) snapshot = applyShellStreamEvents(snapshot, deltas);
                deltas = [];
              };
              for (const item of items) {
                m.shellItems += 1;
                if (item.kind === "snapshot") {
                  flush();
                  snapshot = item.snapshot;
                } else if (item.kind === "synchronized") {
                  flush();
                  synchronized = true;
                } else if (item.kind !== "snapshot-required") {
                  if (item.kind === "thread.updated") m.threadUpdates += 1;
                  deltas.push(item);
                }
              }
              flush();
              m.reducerMs += performance.now() - t0;
              const t1 = performance.now();
              registry.set(liveSnapshots(ENV), snapshot);
              m.atomsMs += performance.now() - t1;
            }),
          ),
          Effect.forkScoped,
        );

        // Connect: hello, subscriptions, the initial burst, then the 3 s shell timeout window.
        for (let i = 0; i < 40 && !synchronized; i++) {
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(100));
          yield* Effect.promise(settle);
        }
        expect(synchronized).toBe(true);
        expect(snapshot?.threads.length).toBe(fixture.threadCount);
        yield* Effect.promise(() => vi.advanceTimersByTimeAsync(1_000));
        yield* Effect.promise(settle);
        connectInterestFrames = m.interestFrames;
        for (const key of Object.keys(m) as Array<keyof typeof m>) {
          if (typeof m[key] === "number") (m as Record<string, unknown>)[key] = 0;
        }
        const subscribeTypes = fixture.host.sent.filter((frame) => frame.type.startsWith("subscribe_")).map((frame) => frame.type).sort();
        (m as Record<string, unknown>).subscribeTypes = subscribeTypes;
        const subscriptions = subscribeTypes.length;
        memory.push({ second: 0, heapMb: heapMb() });

        // Live: frames at their times, each its own task, as a socket delivers them.
        let now = 0;
        const profilePath = process.env.GOAT2_FLEET_PERF_PROFILE;
        const session = profilePath === undefined ? undefined : new Session();
        if (session !== undefined) {
          session.connect();
          yield* Effect.promise(() => new Promise<void>((resolve) => session.post("Profiler.enable", () => session.post("Profiler.start", () => resolve()))));
        }
        const started = performance.now();
        for (let second = 0; second < options.seconds; second++) {
          for (const frame of fixture.framesBetween(second * 1000, (second + 1) * 1000)) {
            if (frame.at > now) {
              yield* Effect.promise(() => vi.advanceTimersByTimeAsync(frame.at - now));
              now = frame.at;
            }
            m.framesIn[frame.kind] = (m.framesIn[frame.kind] ?? 0) + 1;
            m.bytesIn[frame.kind] = (m.bytesIn[frame.kind] ?? 0) + frame.data.length;
            fixture.host.raw(frame.data);
            yield* Effect.promise(settle);
          }
          if ((second + 1) * 1000 > now) {
            yield* Effect.promise(() => vi.advanceTimersByTimeAsync((second + 1) * 1000 - now));
            now = (second + 1) * 1000;
          }
          yield* Effect.promise(settle);
          if (options.memoryEverySec !== undefined && (second + 1) % options.memoryEverySec === 0) {
            const t = performance.now();
            memory.push({ second: second + 1, heapMb: heapMb() });
            m.liveMs -= performance.now() - t;
          }
        }
        m.liveMs += performance.now() - started;
        if (session !== undefined && profilePath !== undefined) {
          yield* Effect.promise(
            () =>
              new Promise<void>((resolve) =>
                session.post("Profiler.stop", (_error, result) => {
                  writeFileSync(profilePath + "-" + options.machines + ".cpuprofile", JSON.stringify(result.profile));
                  session.disconnect();
                  resolve();
                }),
              ),
          );
        }
        (m as Record<string, unknown>).subscriptions = subscriptions;
      }),
    ),
  );
  root.unmount();
  vi.useRealTimers();

  const s = options.seconds;
  const per = (value: number) => Math.round((value / s) * 100) / 100;
  const totalBytes = Object.values(m.bytesIn).reduce((a, b) => a + b, 0);
  const cardFrames = m.framesIn.card ?? 0;
  return {
    machines: options.machines,
    threads: fixture.threadCount,
    running: fixture.runningCount,
    seconds: s,
    sockets: 1,
    subscriptions: (m as Record<string, unknown>).subscriptions,
    subscribeTypes: (m as Record<string, unknown>).subscribeTypes as ReadonlyArray<string>,
    interestFramesOnConnect: connectInterestFrames,
    interestFramesLive: m.interestFrames,
    framesInPerSec: Object.fromEntries(Object.entries(m.framesIn).map(([k, v]) => [k, per(v)])),
    kBInPerSec: Math.round(totalBytes / s / 102.4) / 10,
    kBInPerSecByKind: Object.fromEntries(Object.entries(m.bytesIn).map(([k, v]) => [k, Math.round(v / s / 102.4) / 10])),
    shellItemsPerSec: per(m.shellItems),
    threadUpdatesPerSec: per(m.threadUpdates),
    shellChunksPerSec: per(m.shellChunks),
    homeCommitsPerSec: per(m.homeCommits),
    homeRowRendersPerSec: per(m.homeRowRenders),
    threadScreenCommitsPerSec: per(m.threadCommits),
    machinesCommitsPerSec: per(m.machinesCommits),
    fleetPublishesPerSec: per(m.fleetPublishes),
    persistCallsPerSec: per(m.persistCalls),
    jsMsPerSec: {
      total: per(m.liveMs),
      persistence: per(m.persistMs),
      reducer: per(m.reducerMs),
      atomsOnSet: per(m.atomsMs),
      reactRender: per(m.reactMs),
    },
    jsMsPerCardFrame: cardFrames === 0 ? 0 : Math.round((m.liveMs / cardFrames) * 1000) / 1000,
    memory,
  };
}

describe("PERF fleet: phone with many linked machines", () => {
  // Counts only (no timings), so the budget holds on any machine. Before PERF fleet at 25 machines: machines-list
  // commits 8.8/s and the whole-fleet feed at 28.6 kB/s with either host; with a caught_up per change (push/1) also
  // Home commits 7.0/s (each caught_up ended the 250 ms batch) and baseline writes 14/s. Timings: "measures" below.
  it.each(["sync", "change", "push"] as const)(
    "25 machines, 200 threads, 12 running, caught_up per %s: bounded commits, writes and bytes",
    async (caughtUp) => {
      const result = await measureFleet({ machines: 25, threadsPerMachine: 8, running: 12, seconds: 60, caughtUp });
      // push/1: one cards_changed per 300 ms window with changes, else one card_changed per change.
      if (caughtUp === "push") expect(result.framesInPerSec.card).toBeLessThanOrEqual(1000 / 300);
      else expect(result.framesInPerSec.card).toBe(12);
      expect(result.subscribeTypes).not.toContain("subscribe_fleet");
      expect(result.kBInPerSecByKind.fleet ?? 0).toBe(0);
      expect(result.machinesCommitsPerSec).toBeLessThanOrEqual(0.1);
      expect(result.threadScreenCommitsPerSec).toBe(0);
      // 250 ms card batches: at most 4 Home commits a second, and each re-renders only the rows that changed.
      expect(result.homeCommitsPerSec).toBeLessThanOrEqual(4);
      expect(result.homeRowRendersPerSec).toBeLessThanOrEqual(result.threadUpdatesPerSec);
      // Cursor + baseline at most once per 2 s window.
      expect(result.persistCallsPerSec).toBeLessThanOrEqual(1.1);
    },
    120_000,
  );

  it.skipIf(process.env.GOAT2_FLEET_PERF === undefined)("measures", async () => {
    const out: Array<unknown> = [];
    const seconds = Number(process.env.GOAT2_FLEET_PERF_SECONDS ?? "60");
    for (const machines of (process.env.GOAT2_FLEET_PERF_MACHINES ?? "5,10,25").split(",").map(Number)) {
      out.push(
        await measureFleet({
          machines,
          threadsPerMachine: 8,
          running: Math.round((12 * machines) / 25),
          seconds,
          caughtUp:
            process.env.GOAT2_FLEET_PERF_CAUGHT_UP === "change" || process.env.GOAT2_FLEET_PERF_CAUGHT_UP === "push"
              ? process.env.GOAT2_FLEET_PERF_CAUGHT_UP
              : "sync",
          ...(process.env.GOAT2_FLEET_PERF_MEMORY === undefined ? {} : { memoryEverySec: 60 }),
        }),
      );
    }
    const file = process.env.GOAT2_FLEET_PERF_OUT;
    if (file !== undefined) writeFileSync(file, JSON.stringify(out, null, 1));
  }, 1_800_000);
});
