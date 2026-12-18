/** @vitest-environment jsdom */
// Inject only at the OS and native transport boundaries. In particular, neither supervisor signals
// nor a replacement socket are supplied by the test.
import { afterEach, expect, it, vi } from "vite-plus/test";
import {
  CHANNEL_GATEWAY_WS_METHODS,
  CommandId,
  EnvironmentId,
  MessageId,
  ThreadId,
} from "@goat2/contracts";
import type { ClientFrame } from "../../../../packages/client-runtime/src/goat2/frames.ts";
import {
  presentConnectionState,
  EnvironmentSupervisor,
  Goat2PenConnectionTarget,
} from "@goat2/client-runtime/connection";
import { createElement } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { Atom, AtomRegistry } from "effect/reactivity";
import { createGoatBotSendQueue } from "@goat2/client-runtime/goatBot";
import { goatBotIngestInput } from "@goat2/client-runtime/state/channels";
import {
  goat2ThreadConfirmations,
  hasGoat2ConfirmedClientRequestId,
} from "@goat2/client/thread-confirmation";
import { mobileGoatBotEnvironmentInput } from "../features/goat-bot/mobileGoatBotEnvironments";
import { useGoatBotDraftOwnerState } from "../features/goat-bot/useGoatBotDraftOwner";
import { scopedThreadKey } from "../lib/scopedEntities";
import { resolveThreadOutboxFailureAction } from "../state/thread-outbox-model";
import { createRemoteEnvironmentProjectionAtoms } from "../state/remote-environment-projections";
import { startThreadTurn } from "@goat2/client-runtime/operations";
import { ClientCapabilities } from "@goat2/client-runtime/platform";
import { Effect, Fiber, Layer, Option, Stream, SubscriptionRef } from "effect";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as TestClock from "effect/testing/TestClock";
import { EMPTY_ENVIRONMENT_THREAD_STATE } from "../../../../packages/client-runtime/src/state/threadState.ts";
import {
  prepareThreadStreamBatch,
  foldThreadStreamBatch,
} from "../../../../packages/client-runtime/src/state/threadStreamBatch.ts";
import * as Authorization from "../../../../packages/client-runtime/src/authorization/service.ts";
import * as Driver from "../../../../packages/client-runtime/src/connection/driver.ts";
import * as Resolver from "../../../../packages/client-runtime/src/connection/resolver.ts";
import { isGoat2SendOutcomeUnknown } from "../../../../packages/client-runtime/src/goat2/commandMethod.ts";
import { buildLongThreadLog } from "../../../../packages/client-runtime/src/goat2/testing/longThreadFixture.ts";
import { makeHostDouble } from "../../../../packages/client-runtime/src/goat2/testing/hostDouble.ts";
import { clearDefaultGoat2ThreadCursorStoreForTests } from "../../../../packages/client-runtime/src/goat2/threadMethod.ts";
import { subscribeThreadItems } from "../../../../packages/client-runtime/src/rpc/client.ts";
import * as RpcHttp from "../../../../packages/client-runtime/src/rpc/http.ts";
import * as RpcSession from "../../../../packages/client-runtime/src/rpc/session.ts";
import { Goat2MachineIdentity } from "../../../../packages/client-runtime/src/goat2/machineIdentity.ts";
import { resetHotShellStoreForTests } from "../persistence/hot-shell-store";
import { createOfflineRevocation } from "./offlineRevocation";
import { resetRustPenAdapterCacheForTests, type RustPenNativeModule } from "./penTransportBridge";
import { roamingRustNative } from "./roaming-rust.test-support";
import { readLanDiscovery, readPhoneTailnet, tryDirectNow } from "./penDirectNative";
import { mobileGoat2MachineIdentity } from "./goat2Session";
import { resetPenRelaysForTests } from "./penRelays";
import { resetPenShellForTests } from "./penShell";
import {
  createMobilePenSocket,
  layerConnectivity,
  layerWakeups,
  penSocketOpenOptions,
  subscribePenBackgroundQuiesce,
} from "./platform";

type Network = { type: string; isConnected: boolean };
type Path = { summary: string; satisfied: boolean };
const os = vi.hoisted(() => {
  function events<T>() {
    const listeners = new Set<(event: T) => void>();
    return {
      listeners,
      listen(fn: (event: T) => void) {
        listeners.add(fn);
        return { remove: () => listeners.delete(fn) };
      },
      emit(event: T) {
        for (const fn of listeners) fn(event);
      },
    };
  }
  return {
    rust: null as ReturnType<typeof roamingRustNative> | null,
    platform: "ios",
    app: events<string>(),
    blur: events<string>(),
    network: events<Network>(),
    path: events<Path>(),
    lan: events<{ nodeId: string }>(),
    quiesce: events<{ elapsedMs: number }>(),
    // Whether this process made a Go dial: GoatPen records it natively in the shell (A2); the Go dial mock sets it.
    goUsed: false,
    // The native Go entries the shell reports (PenGoUse): the Go dial mock records each dial, as GoatPen's node() does.
    goEntries: [] as string[],
    state: "active",
    current: { type: "WIFI", isConnected: true },
    read: vi.fn(async (): Promise<Network> => os.current),
  };
});
const pen = vi.hoisted(() => ({
  lanCandidates: () => [],
  isMachineSocketCapEnforced: () => false,
  openSocket: vi.fn(),
  closeSocket: vi.fn(),
  onSocketMessage: vi.fn(),
  onSocketClose: vi.fn(),
  sendText: vi.fn(),
  cancelOpen: vi.fn(async (_requestId: string) => {}),
  allowedRelays: async () => ["wss://relay.example"],
  socketPath: vi.fn(async (_socketId: string) => "direct"),
  onTransportActivity: () => ({ remove() {} }),
  evictPenTunnelSessions: vi.fn(async () => 0),
  addNetworkPathListener: os.path.listen,
  networkPathSummary: vi.fn(async () =>
    os.platform === "android" ? "satisfied|wifi:validated:wlan0" : "satisfied|wifi|wifi:en0",
  ),
  localTailnet: vi.fn(async () => false),
  forgetRelayWinners: vi.fn(async () => {}),
}));
// Mobile Pen L3-A: production never loads the Go-linked module. Any import of it gets this trap, which records and
// refuses every access, so a test can assert that no path reached Go.
const goTrap = vi.hoisted(() => {
  const touches: string[] = [];
  const module = new Proxy({}, {
    get(_target, key) {
      if (typeof key !== "string" || key === "then") return undefined;
      touches.push(key);
      throw new Error("Go Pen module touched: " + key);
    },
  });
  return { touches, module };
});
vi.mock("@goat/mobile-pen-native", () => goTrap.module);
// The account room broadcast goes through the pairing group's routing (L2-A-wire), which tells each room on its
// backend; this records the state the platform hands that routing and keeps the rest of the group real.
const rooms = vi.hoisted(() => ({ updateActiveAccountRoomsNetworkState: vi.fn(async (_state: string) => {}) }));
vi.mock("./penPairingServices", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./penPairingServices")>();
  return { ...actual, penPairingServices: () => ({ ...actual.penPairingServices(), ...rooms }) };
});
// The Go-free native shell (goat-native-controls GoatPenShell): the OS path, LAN and background marks.
const shell = vi.hoisted(() => ({
  addListener(name: string, listener: (event: never) => void) {
    if (name === "onPenShellNetworkPath") return os.path.listen(listener as (event: Path) => void);
    if (name === "onPenShellLanCandidate") return os.lan.listen(listener as (event: { nodeId: string }) => void);
    if (name === "onPenShellBackgroundQuiesce") return os.quiesce.listen(listener as (event: { elapsedMs: number }) => void);
    throw new Error("unexpected shell event " + name);
  },
  lanCandidates: vi.fn((_nodeId: string) => ""),
  lanDiscoveryStatus: vi.fn(async (_nodeId: string) => ({
    permission: "granted", browsing: false, advertised: false, resolved: false, lastResult: "",
  })),
  networkPathSummary: vi.fn(async () =>
    os.platform === "android" ? "satisfied|wifi:validated:wlan0" : "satisfied|wifi|wifi:en0",
  ),
  localTailnet: vi.fn(async () => false),
  goTransportUsed: vi.fn(() => os.goUsed),
  goNativeEntries: vi.fn((): string[] => [...os.goEntries]),
}));
vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) =>
    name === "GoatPenRs" ? os.rust?.native ?? null : name === "GoatPenShell" ? shell : null,
}));
vi.mock("expo-network", () => ({
  getNetworkStateAsync: os.read,
  addNetworkStateListener: os.network.listen,
}));
vi.mock("react-native", () => ({
  AppState: {
    get currentState() {
      return os.state;
    },
    addEventListener: (event: string, fn: (state: string) => void) =>
      (event === "blur" ? os.blur : os.app).listen(fn),
  },
  Platform: {
    get OS() {
      return os.platform;
    },
    Version: "18.0",
  },
}));
vi.mock("expo-constants", () => ({ default: { expoConfig: { version: "1.0.0" } } }));
vi.mock("expo-device", () => ({ DeviceType: { PHONE: 1 }, deviceType: 1, deviceName: "Phone" }));
vi.mock("expo-application", () => ({ nativeApplicationVersion: "1.0.0" }));
vi.mock("expo-crypto", () => ({
  randomUUID: () => crypto.randomUUID(),
  getRandomBytes: (size: number) => crypto.getRandomValues(new Uint8Array(size)),
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
  digest: async () => new ArrayBuffer(32),
}));
const files = vi.hoisted(() => new Map<string, string>());
vi.mock("expo-file-system", () => ({
  Paths: { document: { uri: "file:///synthetic/" } },
  Directory: class {
    create() {}
  },
  File: class {
    constructor(
      readonly parentDirectory: unknown,
      readonly name: string,
    ) {}
    get exists() {
      return files.has(this.name);
    }
    create() {
      files.set(this.name, "");
    }
    text() {
      return Promise.resolve(files.get(this.name));
    }
    write(contents: string) {
      files.set(this.name, contents);
    }
    moveSync(target: { name: string }) {
      files.set(target.name, files.get(this.name)!);
      files.delete(this.name);
    }
  },
}));
vi.mock("expo-secure-store", () => ({ getItemAsync: async () => null }));
vi.mock("expo-sqlite", () => ({
  openDatabaseSync: () => ({
    execSync() {},
    getFirstSync: () => null,
    getAllSync: () => [],
    runSync() {},
  }),
}));
vi.mock("../lib/runtime", async () => ({ layer: (await import("effect/Layer")).empty }));

const target = new Goat2PenConnectionTarget({
  environmentId: EnvironmentId.make("machine"),
  label: "Machine",
  connectionId: "pen:node",
  nodeId: "node",
  noisePub: "pub",
  relays: ["wss://relay.example"],
  phoneKeyRef: "ref",
});
const threadId = ThreadId.make("t-1");
// A machine the phone holds a real record for: a Pen node id and a goat.pen.key reference to a 32-byte key, so the
// production identity service (mobileGoat2MachineIdentity) records its session after phone_hello.
const identified = new Goat2PenConnectionTarget({
  environmentId: EnvironmentId.make("machine"),
  label: "Machine",
  connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
  nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
  noisePub: "pub",
  relays: ["wss://relay.example"],
  phoneKeyRef: "goat.pen.key." + "A".repeat(43),
});

const history = buildLongThreadLog({
  totalTurns: 3,
  toolsPerTurn: 0,
  childCount: 0,
  threadId,
}).lines;
const cuts = history.filter((line) => line.type === "run.finished").map((line) => line.seq);

// Capture before run() installs fake timers. Only readiness polling uses wall time.
const scheduleRealTimer = globalThis.setTimeout;

/**
 * The roaming world's sockets. Mobile Pen L3-A: every socket runs on the Rust transport (GoatPenRs). `linked` true uses
 * roamingRustNative's own hosts; false puts the socket double above (pen.*: open, messages, close, refusals) behind a
 * GoatPenRs native, so the same roaming expectations hold for Rust opens.
 */
function transport(linked: boolean) {
  const hosts = new Map<string, ReturnType<typeof makeHostDouble>>();
  const writes: ClientFrame[] = [];
  const silent = new Set<string>();
  const wipeRevoked = vi.fn(async (_id: string) => {});
  const revocation = createOfflineRevocation({ wipeRevoked, reinstate: async () => {} });
  const refused = vi.fn(revocation.refused);
  let through = cuts[0]!;
  pen.openSocket.mockImplementation(async () => String(pen.openSocket.mock.calls.length));
  function openHost(id: string) {
    const host = makeHostDouble({
      command: () => undefined, // the command reached the peer, the acknowledgement never comes back
      subscriptions: {
        // Answer every startup subscription. Leaving one unanswered arms the real stalled-request
        // monitor, which would measure recovery traffic rather than idle work.
        subscribe_fleet: [{ type: "fleet", snapshot: { machines: [] } }],
        subscribe_settings: [{ type: "error", code: "not_available", message: "no settings" }],
        subscribe_providers: [{ type: "providers", providers: [] }],
        subscribe_cards: [
          {
            type: "bot_changed",
            bot: {
              botId: "main",
              name: "GOAT Bot",
              role: "main",
              purpose: "Coordinate",
              sessionThreadId: threadId,
              face: { shape: "circle", color: "gray", goat: true },
              defaultModelSelection: { instanceId: "codex", model: "gpt-5" },
            },
          },
          { type: "cards_caught_up", cursor: { epoch: "ep", cardSeq: 1 } },
        ],
        subscribe_thread: (frame) => [
          ...history
            .filter((line) => line.seq > (frame.after?.seq ?? 0) && line.seq <= through)
            .map((line) => ({ type: "thread_event" as const, threadId, line })),
          { type: "thread_caught_up", threadId, cursor: { epoch: "ep", seq: through } },
        ],
      },
    });
    hosts.set(id, host);
    return host;
  }
  pen.onSocketMessage.mockImplementation((id: string, receive: (msg: { text: string }) => void) => {
    // The native bridge queues phone_hello until this listener attaches.
    const host = openHost(id);
    const listener = (event: { type?: string; data?: unknown }) =>
      receive({ text: String(event.data) });
    host.socket.addEventListener("message", listener);
    return { remove: () => host.socket.removeEventListener("message", listener) };
  });
  pen.onSocketClose.mockImplementation(
    (id: string, close: (event: { code: number; reason: string; clean: boolean }) => void) => {
      const host = hosts.get(id)!;
      const listener = (event: { code?: number; reason?: string }) =>
        close({ code: event.code ?? 1006, reason: event.reason ?? "", clean: event.code === 1000 });
      host.socket.addEventListener("close", listener);
      return { remove: () => host.socket.removeEventListener("close", listener) };
    },
  );
  pen.closeSocket.mockImplementation(async (id: string, code: number, reason: string) =>
    hosts.get(id)!.socket.close(code, reason),
  );
  function write(id: string, text: string) {
    writes.push(JSON.parse(text));
    if (!silent.has(id)) hosts.get(id)!.socket.send(text);
  }
  pen.sendText.mockImplementation(async (id: string, text: string) => write(id, text));
  resetHotShellStoreForTests(undefined, { durable: true });
  const rust = linked ? roamingRustNative(openHost, write) : null;
  os.rust = rust ?? ({ native: rustOverSocketDouble(hosts), listeners: new Map(), revoke: () => undefined } as unknown as ReturnType<typeof roamingRustNative>);
  return {
    rust,
    expectOpens(count: number) {
      if (!rust) {
        expect(pen.openSocket).toHaveBeenCalledTimes(count);
        return;
      }
      expect(pen.openSocket).not.toHaveBeenCalled();
      expect(pen.sendText).not.toHaveBeenCalled();
      expect(rust.native.penOpenSocket).toHaveBeenCalledTimes(count);
      expect(rust.native.penOpenSocket).toHaveBeenCalledWith(
        expect.objectContaining({ nodeId: target.nodeId, service: "goat2", wsPath: "/ws" }),
      );
      expect(rust.native.penSendText).toHaveBeenCalled();
    },
    hosts,
    writes,
    silent,
    refused,
    wipeRevoked,
    advanceLog: (seq: number) => {
      through = seq;
    },
  };
}

/** A GoatPenRs native whose sockets are the socket double (pen.*): the Rust adapter drives it as the real module. */
function rustOverSocketDouble(hosts: Map<string, ReturnType<typeof makeHostDouble>>): RustPenNativeModule {
  const listeners = new Map<string, (event: unknown) => void>();
  const opened = new Map<string, string>();
  const idOf = (socketId: string) => opened.get(socketId) ?? "";
  return {
    penTransportAvailable: () => true,
    addListener(name, listener) {
      listeners.set(name, listener);
      return { remove: () => listeners.delete(name) };
    },
    penOpenSocket: vi.fn<RustPenNativeModule["penOpenSocket"]>((options) => {
      const key = { socketId: options.socketId, generation: options.generation };
      const emit = (name: string, event: Record<string, unknown>) => listeners.get(name)?.({ ...key, ...event });
      void Promise.resolve()
        .then(() => pen.openSocket({
          nodeId: options.nodeId, noisePub: options.remoteNoisePub, relays: [...options.relays],
          ...(options.direct ? { direct: [...options.direct] } : {}), noiseKey: options.localNoiseKey,
          service: options.service, path: options.wsPath, timeoutMs: options.timeoutMs, requestId: options.socketId,
        }))
        .then(async (id: string) => {
          opened.set(options.socketId, id);
          emit("onPenSocketOpen", { path: (await pen.socketPath(id)) || "direct" });
          const subs: Array<{ remove(): void }> = [];
          subs.push(pen.onSocketMessage(id, (message: { text: string }) => emit("onPenSocketMessage", { data: message.text })));
          subs.push(pen.onSocketClose(id, (close: { code: number; reason: string; clean: boolean }) => {
            opened.delete(options.socketId);
            for (const sub of subs.splice(0)) sub.remove();
            emit("onPenSocketClose", { code: close.code, reason: close.reason, clean: close.clean });
          }));
        }, (error: unknown) => {
          // The Go-shaped refusal markers of the double, as the Rust transport reports them (authenticated reason).
          const message = error instanceof Error ? error.message : String(error);
          const refusalReason = /ERR_PEN_UNLISTED/.test(message) ? "unlisted" : /ERR_PEN_UNREGISTERED/.test(message) ? "unregistered" : undefined;
          emit("onPenSocketClose", refusalReason
            ? { code: 4401, reason: "", clean: false, refusalReason }
            : { code: /OVER_CAP/.test(message) ? 4430 : 1006, reason: "", clean: false, error: message });
        });
      return true;
    }),
    penCancelOpen: vi.fn((socketId: string) => {
      void pen.cancelOpen(socketId);
      return true;
    }),
    penSendText: vi.fn((socketId: string, text: string) => {
      void pen.sendText(idOf(socketId), text);
      return true;
    }),
    penCloseSocket(socketId, code, reason) {
      void pen.closeSocket(idOf(socketId), code, reason);
      return true;
    },
    penOfferSchemaBinary(socketId, reqId) {
      hosts.get(idOf(socketId))?.push({ type: "transport_negotiated", reqId, granted: [] });
      return true;
    },
    penSendSchemaBinary: () => { throw new Error("unexpected binary send"); },
    penSocketPath: () => "direct",
    penForgetRelayWinners: vi.fn(() => void pen.forgetRelayWinners()),
    penForgetNodeRelayWinner: vi.fn(),
    penForgetDirectAddrs: vi.fn(),
    penClearDirectAddrs: vi.fn(),
    penCompiledRelays: vi.fn(() => ["wss://relay.example"]),
    // The process-wide Rust tunnel retirement (penRustPaths.ts) the resume path runs: recorded on the double.
    penRetireTunnels: vi.fn(() => {
      void pen.evictPenTunnelSessions();
      return 0;
    }),
  } as RustPenNativeModule;
}

function network(type: string) {
  os.current = { type, isConnected: type !== "NONE" };
  os.network.emit(os.current);
}
function app(state: string) {
  os.state = state;
  os.app.emit(state);
}

const settle = Effect.gen(function* () {
  for (let i = 0; i < 100; i++) yield* Effect.yieldNow;
});
const tick = (ms: number) =>
  Effect.gen(function* () {
    yield* settle;
    yield* Effect.promise(() => vi.advanceTimersByTimeAsync(ms));
    yield* TestClock.adjust(ms);
    yield* settle;
  });

interface SetupOptions {
  readonly machine?: Goat2PenConnectionTarget;
  /** The machine identity service the session records phone_hello with (production: mobileGoat2MachineIdentity). */
  readonly identity?: Goat2MachineIdentity["Service"];
}

const setupFor = (linked: boolean, options: SetupOptions = {}) => Effect.gen(function* () {
  const machine = options.machine ?? target;
  const link = transport(linked);
  // Registered first so this runs after supervisor and stream finalizers.
  yield* Effect.addFinalizer(() => Effect.sync(() => {
    for (const host of link.hosts.values()) {
      expect(host.socket.readyState).toBe(3);
      expect(host.listenerCount("message") + host.listenerCount("close")).toBe(0);
    }
  }));
  const driver = yield* Driver.make.pipe(
    Effect.provide(
      Layer.mergeAll(
        Layer.mock(Authorization.RemoteEnvironmentAuthorization)({
          rememberCheckedDescriptor: () => Effect.void,
        }),
        Layer.mock(Resolver.ConnectionResolver)({
          prepare: () => Effect.die("unexpected descriptor lookup"),
        }),
        Layer.mock(RpcSession.RpcSessionFactory)({
          connect: () => Effect.die("unexpected legacy session"),
        }),
        Layer.succeed(ClientCapabilities.PrimaryEnvironmentAuth, {
          bearerToken: Effect.succeed(Option.none()),
        }),
        RpcHttp.layerRemoteHttpClient(() => Promise.reject(new Error("unexpected HTTP"))),
        options.identity === undefined ? Layer.empty : Layer.succeed(Goat2MachineIdentity, options.identity),
        Layer.succeed(ClientCapabilities.Goat2PenSocket, {
          open: (machine, options) =>
            createMobilePenSocket(machine, {
              ...penSocketOpenOptions(options),
              loadNoiseKey: async () => "synthetic",
              offlineRevocation: { refused: link.refused },
            }),
        }),
      ),
    ),
  );
  const platform = yield* Layer.build(Layer.mergeAll(layerConnectivity, layerWakeups));
  const supervisor = yield* EnvironmentSupervisor.make(
    { target: machine, profile: Option.none(), enabled: true },
    { initiallyDesired: true, useFullJitterReconnectBackoff: true },
  ).pipe(Effect.provideService(Driver.ConnectionDriver, driver), Effect.provide(platform));
  const provide = Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, supervisor);
  const state = SubscriptionRef.get(supervisor.state);
  let view = EMPTY_ENVIRONMENT_THREAD_STATE;
  let sequence = 0;
  let synced = 0;
  yield* subscribeThreadItems(threadId, () =>
    Effect.sync(() => ({
      threadId,
      ...(sequence ? { afterSequence: sequence } : {}),
    })),
  ).pipe(
    Stream.runForEach(([, item]) =>
      Effect.sync(() => {
        const batch = prepareThreadStreamBatch([item], sequence);
        const [, next] = foldThreadStreamBatch(view, batch, synced === 0);
        sequence = batch.sequence;
        if (Option.isSome(next)) view = next.value;
        if (batch.sawSynchronized) synced++;
      }),
    ),
    provide,
    Effect.forkScoped,
  );
  const waitFor = (ready: () => boolean) =>
    Effect.gen(function* () {
      // PenSocket loads the native adapter asynchronously. A fixed number of fiber
      // yields can expire before the import finishes on a busy worker. Let real
      // I/O progress without advancing either virtual clock under test.
      const deadline = vi.getRealSystemTime() + 10_000;
      while (!ready() && vi.getRealSystemTime() < deadline) {
        yield* settle;
        if (!ready()) yield* Effect.promise(() => new Promise<void>((done) => scheduleRealTimer(done, 1)));
      }
      const { phase, generation, lastFailure } = yield* state;
      expect(
        ready(),
        JSON.stringify({
          phase,
          generation,
          lastFailure,
          synced,
          path: os.path.listeners.size,
          net: os.network.listeners.size,
          sent: link.writes.map((f) => f.type),
          goTouches: [...goTrap.touches],
        }),
      ).toBe(true);
    });
  yield* waitFor(() => synced === 1 && os.path.listeners.size === 1);
  yield* settle;
  return {
    ...link,
    state,
    session: supervisor.session,
    retry: supervisor.retryNow,
    provide,
    waitFor,
    projection: () => Option.getOrThrow(view.data),
    synced: () => synced,
  };
});

// The socket double behind GoatPenRs (rustOverSocketDouble): Rust opens with the double's expectations.
const setup = setupFor(false);
const builds = [{ name: "Rust", linked: true }];

afterEach(() => {
  // Mobile Pen L3-A: no test path reached the Go-linked module.
  expect(goTrap.touches).toEqual([]);
  goTrap.touches.length = 0;
  // Each test is a launch: the relay list, the shell and the hint claim are per launch.
  resetPenRelaysForTests();
  resetPenShellForTests();
  delete (globalThis as { __GOAT_PEN_DIRECT_HINT_OWNER__?: unknown }).__GOAT_PEN_DIRECT_HINT_OWNER__;
  os.goUsed = false;
  os.goEntries = [];
  shell.localTailnet.mockResolvedValue(false);
  resetRustPenAdapterCacheForTests();
  resetHotShellStoreForTests();
  if (os.rust) expect(os.rust.listeners.size).toBe(0);
  os.rust = null;
  vi.useRealTimers();
  vi.clearAllMocks();
  files.clear();
  clearDefaultGoat2ThreadCursorStoreForTests();
  goat2ThreadConfirmations.clearForTests();
  os.platform = "ios";
  expect(os.blur.listeners.size).toBe(0);
  os.state = "active";
  os.current = { type: "WIFI", isConnected: true };
  expect([os.app.listeners.size, os.network.listeners.size, os.path.listeners.size]).toEqual([
    0, 0, 0,
  ]);
});

function run<A, E>(program: Effect.Effect<A, E, import("effect/Scope").Scope>) {
  vi.useFakeTimers({
    toFake: ["Date", "setTimeout", "clearTimeout", "setInterval", "clearInterval"],
  });
  return Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(TestClock.layer())));
}

it.each(builds)("$name keeps a responsive session through a short wake and a Wi-Fi to cellular change", ({ linked }) =>
  run(
    Effect.gen(function* () {
      const h = yield* setupFor(linked);
      const before = h.writes.length;
      app("background");
      yield* tick(2_000);
      app("active");
      yield* tick(500);
      network("CELLULAR");
      yield* tick(2_000);
      // Go forgets its relay winners only where Go dialed; a Rust launch forgets its own.
      expect(pen.forgetRelayWinners).toHaveBeenCalledTimes(h.rust ? 0 : 1);
      if (h.rust) expect(h.rust.native.penForgetRelayWinners).toHaveBeenCalled();
      expect(h.writes.slice(before).some((frame) => frame.type === "subscribe_host_status")).toBe(
        true,
      );
      expect(h.writes.filter((frame) => frame.type === "subscribe_thread")).toHaveLength(1);
      h.expectOpens(1);
      expect(h.synced()).toBe(1);
      expect(yield* h.state).toMatchObject({ phase: "connected", generation: 1 });
    }),
  ));

it.each(builds)("$name resumes twice from the last applied cursor and never replays an unacknowledged mobile send", ({ linked }) =>
  run(
    Effect.gen(function* () {
      const h = yield* setupFor(linked);
      const send = yield* startThreadTurn({
        threadId,
        commandId: CommandId.make("roam-once"),
        creationSource: "mobile",
        message: {
          role: "user",
          messageId: MessageId.make("message"),
          text: "once",
          attachments: [],
        },
        runtimeMode: "full-access",
        interactionMode: "default",
        dispatchMode: "start",
        resendAfterSocketLoss: false,
      }).pipe(
        h.provide,
        Effect.provideService(
          SecureRandom.SecureRandom,
          SecureRandom.make((size) => new Uint8Array(size)),
        ),
        Effect.flip,
        Effect.forkChild,
      );
      yield* h.waitFor(() => h.hosts.get("1")!.sent.some((frame) => frame.type === "send_input"));
      for (const [index, type] of ["CELLULAR", "WIFI"].entries()) {
        // Each clean switch must recover in the first second. Rapid bursts are measured separately.
        if (index > 0) yield* tick(10_000);
        const old = h.hosts.get(String(index + 1))!;
        h.silent.add(String(index + 1));
        h.advanceLog(cuts[index + 1]!);
        network(type);
        yield* tick(1_000);
        yield* h.waitFor(() => h.synced() === index + 2);
        expect(old.socket.readyState).toBe(3);
        expect(yield* h.state).toMatchObject({ phase: "connected", generation: index + 2 });
        expect(h.projection().messages).toHaveLength(3 * (index + 2));
        const live = h.hosts.get(String(index + 2))!;
        const subs = live.sent.filter((f) => f.type === "subscribe_thread");
        expect(subs).toMatchObject([{ after: { epoch: "ep", seq: cuts[index] } }]);
        // Replay the previous assistant message on the *live* subscription.
        live.push({
          type: "thread_event",
          subId: subs[0]!.subId,
          threadId,
          line: history[cuts[index + 1]! - 2],
        });
        yield* settle;
      }
      const error = yield* Fiber.join(send);
      expect(isGoat2SendOutcomeUnknown(error)).toBe(true);
      expect(
        resolveThreadOutboxFailureAction({ stage: "start-turn", error, interrupted: false }),
      ).toBe("uncertain");
      expect(h.projection().messages.map((m) => m.id)).toEqual([
        "in_00001",
        "msg_u_1",
        "msg_a_1",
        "in_00002",
        "msg_u_2",
        "msg_a_2",
        "in_00003",
        "msg_u_3",
        "msg_a_3",
      ]);
      expect(h.writes.filter((f) => f.type === "send_input")).toMatchObject([
        { clientRequestId: "roam-once" },
      ]);
      h.expectOpens(3);
    }),
  ));

it("parks a truly silent offline path and reconnects once on same-type recovery", () =>
  run(
    Effect.gen(function* () {
      const h = yield* setup;
      const composer = yield* Effect.promise(() => import("../state/use-composer-drafts"));
      yield* Effect.promise(composer.waitForComposerDraftsLoaded);
      const draftKey = scopedThreadKey(target.environmentId, threadId);
      composer.setComposerDraftText(draftKey, "before");
      const before = h.projection();
      h.silent.add("1");
      network("NONE");
      yield* tick(4_000);
      expect(h.projection()).toBe(before);
      expect(composer.getComposerDraftSnapshot(draftKey).text).toBe("before");
      composer.setComposerDraftText(draftKey, "edited offline");
      expect(yield* h.state).toMatchObject({ phase: "offline" });
      yield* tick(60_000);
      expect(pen.openSocket).toHaveBeenCalledTimes(1);
      h.advanceLog(cuts[1]!);
      network("WIFI");
      yield* tick(1_000);
      yield* h.waitFor(() => h.synced() === 2);
      expect(composer.getComposerDraftSnapshot(draftKey).text).toBe("edited offline");
      yield* Effect.promise(composer.flushComposerDrafts);
      const stored = files.get("drafts.json")!;
      expect(JSON.parse(stored).drafts[draftKey].text).toBe("edited offline");
      expect(h.projection().messages.map((m) => m.id)).toEqual([
        "in_00001",
        "msg_u_1",
        "msg_a_1",
        "in_00002",
        "msg_u_2",
        "msg_a_2",
      ]);
      expect(yield* h.state).toMatchObject({ phase: "connected" });
      expect(pen.openSocket).toHaveBeenCalledTimes(2);
    }),
  ));

it("blocks a removed phone on the next dial and reports the refusal to offline storage", () =>
  run(
    Effect.gen(function* () {
      const h = yield* setup;
      h.silent.add("1");
      network("NONE");
      yield* tick(4_000);
      pen.openSocket.mockRejectedValue(
        Object.assign(new Error("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: no longer listed"), {
          code: "ERR_PEN_REFUSED",
        }),
      );
      network("CELLULAR");
      yield* tick(1_000);
      expect(yield* h.state).toMatchObject({
        phase: "blocked",
        lastFailure: { reason: "permission" },
      });
      const connection = presentConnectionState(yield* h.state);
      const { runtimeStateAtom } = createRemoteEnvironmentProjectionAtoms({
        presentationAtom: () =>
          Atom.make({
            entry: { target, profile: Option.none(), enabled: true },
            connection,
            serverConfig: null,
            refusedRouteIds: [],
          }),
        preparedConnectionAtom: () => Atom.make(Option.none()),
        serverConfigAtom: () => Atom.make(null),
      });
      const registry = AtomRegistry.make();
      try {
        expect(registry.get(runtimeStateAtom(target.environmentId))).toMatchObject({
          connectionRefused: true,
          connectionState: "error",
        });
      } finally {
        registry.dispose();
      }
      expect(h.wipeRevoked.mock.calls).toEqual([["machine"]]);
      network("WIFI");
      app("background");
      yield* tick(12_000);
      app("active");
      yield* tick(60_000);
      expect(yield* h.state).toMatchObject({
        phase: "blocked",
        lastFailure: { reason: "permission" },
      });
      expect(pen.openSocket).toHaveBeenCalledTimes(2);
      expect(h.refused.mock.calls).toEqual([["machine", "ref"]]);
      expect(h.synced()).toBe(1);
      pen.openSocket.mockResolvedValue("readmitted");
      yield* h.retry;
      yield* h.waitFor(() => h.synced() === 2);
      expect(yield* h.state).toMatchObject({ phase: "connected" });
    }),
  ));

it("recovers a temporarily unregistered machine without treating it as revoked", () =>
  run(
    Effect.gen(function* () {
      const h = yield* setup;
      h.silent.add("1");
      network("NONE");
      yield* tick(4_000);
      expect(Option.isNone(yield* SubscriptionRef.get(h.session))).toBe(true);
      expect(h.hosts.get("1")!.socket.readyState).toBe(3);
      pen.openSocket.mockRejectedValue(
        Object.assign(new Error("ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: restarting"), {
          code: "ERR_PEN_REFUSED",
        }),
      );
      network("WIFI");
      yield* tick(1_000);
      expect(yield* h.state).toMatchObject({
        phase: "backoff",
        lastFailure: { reason: "transport" },
      });
      pen.openSocket.mockResolvedValue("restarted");
      yield* tick(12_000);
      yield* h.waitFor(() => h.synced() === 2);
      expect(h.refused).not.toHaveBeenCalled();
      expect(h.wipeRevoked).not.toHaveBeenCalled();
      expect(yield* h.state).toMatchObject({ phase: "connected" });
    }),
  ));

it("keeps background idle work bounded during repeated path notifications", () =>
  run(
    Effect.gen(function* () {
      const h = yield* setup;
      app("background");
      yield* settle;
      const counters = () => ({
        reads: os.read.mock.calls.length,
        tailnet: shell.localTailnet.mock.calls.length,
        evictions: pen.evictPenTunnelSessions.mock.calls.length,
        forgets: pen.forgetRelayWinners.mock.calls.length,
        opens: pen.openSocket.mock.calls.length,
        writes: h.writes.length,
      });
      const live = Option.getOrThrow(yield* SubscriptionRef.get(h.session));
      expect(yield* live.awaitingReply!).toBe(false);
      const before = counters();
      for (let i = 0; i < 10; i++) {
        const wifi = i % 2 === 1;
        network(wifi ? "WIFI" : "CELLULAR");
        os.path.emit({ summary: wifi ? "wifi" : "cellular", satisfied: true });
        yield* tick(3_000);
      }
      expect(counters()).toEqual(before);
      expect(rooms.updateActiveAccountRoomsNetworkState.mock.calls.at(-1)).toEqual(["background"]);
      app("active");
      yield* tick(1_000);
      expect(yield* h.state).toMatchObject({ phase: "connected" });
      expect(pen.openSocket).toHaveBeenCalledTimes(1);
    }),
  ));

// Render the same draft owner through live, offline and live again. The send queue observes a
// lost channel.ingest receipt and can reconcile only when the replay confirms its client key.
it("retains the bot draft and history and reconciles a pending send without dispatching twice", () =>
  run(
    Effect.gen(function* () {
      const h = yield* setup;
      const clearDraft = vi.fn();
      function Owner({ connected }: { connected: boolean }) {
        const owner = useGoatBotDraftOwnerState(
          {
            botId: "main",
            taskId: null,
            environmentId: connected ? target.environmentId : null,
            threadId: connected ? threadId : null,
          },
          clearDraft,
        );
        return createElement("textarea", {
          key: owner.generation,
          "data-owner": owner.destination,
        });
      }
      const screen = document.createElement("div");
      const mounted = createRoot(screen);
      const render = Effect.gen(function* () {
        const { connected } = mobileGoatBotEnvironmentInput({
          environmentId: target.environmentId,
          label: target.label,
          connection: presentConnectionState(yield* h.state),
          serverConfig: null,
        });
        flushSync(() => mounted.render(createElement(Owner, { connected })));
        return screen.querySelector("textarea")!;
      });
      const key = "req_2";
      const queue = createGoatBotSendQueue({
        makeKey: () => key,
        onChange: () => {},
        canDispatch: () => true,
        send: async ({ bot, text, clientKey, receivedAt }) => {
          const session = Option.getOrThrow(
            await Effect.runPromise(SubscriptionRef.get(h.session)),
          );
          const result = await Effect.runPromise(
            session.client[CHANNEL_GATEWAY_WS_METHODS.ingest](
              goatBotIngestInput({ bot, text, clientMessageId: clientKey, receivedAt }),
            ),
          );
          return { requestKey: result.inputId };
        },
      });
      yield* Effect.addFinalizer(() =>
        Effect.sync(() => {
          queue.dispose();
          mounted.unmount();
        }),
      );
      const draft = yield* render;
      draft.value = "next thought";
      const confirmed = (clientRequestId = key) =>
        hasGoat2ConfirmedClientRequestId({
          environmentId: target.environmentId,
          threadId,
          clientRequestId,
          projection: h.projection(),
        });
      expect(confirmed()).toBe(false);
      const input = history.find(
        (line) => line.type === "input.accepted" && line.clientRequestId === key,
      );
      if (input?.type !== "input.accepted") throw new Error("missing replay input");
      queue.submit(input.text, { environmentId: target.environmentId, threadId });
      yield* h.waitFor(() => h.hosts.get("1")!.sent.some((f) => f.type === "send_input"));
      const retained = h.projection();
      h.silent.add("1");
      network("NONE");
      // The offline probe owns the last three seconds of the send. A silent socket must
      // release its session and settle the command without waiting for a native close event.
      yield* tick(2_999);
      expect(queue.pendingInputs()).toMatchObject([{ state: "sending", clientKey: key }]);
      expect(h.hosts.get("1")!.socket.readyState).toBe(1);
      yield* tick(1);
      expect((yield* h.state).phase).toBe("offline");
      expect(Option.isNone(yield* SubscriptionRef.get(h.session))).toBe(true);
      expect(h.hosts.get("1")!.socket.readyState).toBe(3);
      expect(h.projection()).toBe(retained);
      expect(yield* render).toBe(draft);
      expect(queue.pendingInputs()).toMatchObject([{ state: "failed", clientKey: key }]);
      h.advanceLog(cuts[1]!);
      network("WIFI");
      yield* tick(1_000);
      yield* h.waitFor(() => h.synced() === 2);
      queue.resume();
      yield* settle;
      expect(confirmed()).toBe(true);
      queue.acknowledge(
        new Set(
          queue
            .pendingInputs()
            .map((message) => message.clientKey)
            .filter((id) => confirmed(id)),
        ),
      );
      expect(queue.pendingInputs()).toEqual([]);
      expect(h.writes.filter((f) => f.type === "send_input")).toMatchObject([
        { clientRequestId: key },
      ]);
      expect((yield* render).value).toBe("next thought");
      expect(clearDraft).not.toHaveBeenCalled();
    }),
  ));

it("recovers a silent path after a suppressed burst, retiring the Rust relay tunnels before the redial", () =>
  run(
    Effect.gen(function* () {
      const h = yield* setup;
      for (let i = 0; i < 60; i++) {
        const wifi = i % 2 === 1;
        network(wifi ? "WIFI" : "CELLULAR");
        os.path.emit({
          summary: wifi
            ? "satisfied|wifi|wifi:en0,other:awdl0"
            : "satisfied|cellular|cellular:pdp_ip0",
          satisfied: true,
        });
        yield* tick(400);
      }
      yield* tick(3_000);
      const evictions = pen.evictPenTunnelSessions.mock.calls.length;
      expect(evictions).toBe(2);
      expect(pen.openSocket).toHaveBeenCalledTimes(1);
      h.silent.add("1");
      h.advanceLog(cuts[1]!);
      network("CELLULAR");
      os.path.emit({ summary: "satisfied|cellular|cellular:pdp_ip0", satisfied: true });
      yield* tick(500);
      yield* tick(500);
      yield* h.waitFor(() => h.synced() === 2);
      // Rust retires its relay tunnels synchronously (penRetireTunnels; Go's eviction could stall), before the redial.
      expect(pen.evictPenTunnelSessions).toHaveBeenCalledTimes(evictions + 1);
      expect(pen.evictPenTunnelSessions.mock.invocationCallOrder.at(-1)!).toBeLessThan(
        pen.openSocket.mock.invocationCallOrder[1]!,
      );
      expect(h.hosts.get("2")!.sent.filter((f) => f.type === "subscribe_thread")).toMatchObject([
        { after: { epoch: "ep", seq: cuts[0] } },
      ]);
      yield* tick(3_000);
      expect(pen.openSocket).toHaveBeenCalledTimes(2);

      // Both immediate moves and the debounced run have now been spent. Real connectivity
      // and permission evidence must still get through without waiting for the path budget.
      h.silent.add("2");
      network("NONE");
      yield* tick(4_000);
      expect(yield* h.state).toMatchObject({ phase: "offline" });
      expect(pen.openSocket).toHaveBeenCalledTimes(2);
      pen.openSocket.mockRejectedValue(
        Object.assign(new Error("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: no longer listed"), {
          code: "ERR_PEN_REFUSED",
        }),
      );
      network("CELLULAR");
      yield* tick(1_000);
      expect(yield* h.state).toMatchObject({
        phase: "blocked",
        lastFailure: { reason: "permission" },
      });
      expect(h.wipeRevoked.mock.calls).toEqual([["machine"]]);
    }),
  ));

it("keeps the last projection while a slow replacement opens, then applies the missed turn", () =>
  run(
    Effect.gen(function* () {
      const h = yield* setup;
      const first = h.projection();
      const opened = Promise.withResolvers<string>();
      pen.openSocket.mockImplementationOnce(() => opened.promise);
      h.silent.add("1");
      try {
        network("CELLULAR");
        yield* tick(500);
        // The racer's extra slot is the Rust adapter's cap rule; the native open itself carries no racer flag.
        expect(pen.openSocket).toHaveBeenCalledTimes(2);
        h.advanceLog(cuts[1]!);
        yield* tick(1_200);
        expect(h.projection()).toBe(first);
        expect(h.synced()).toBe(1);
        expect(pen.cancelOpen).not.toHaveBeenCalled();
      } finally {
        opened.resolve("2");
      }
      yield* h.waitFor(() => h.synced() === 2);
      expect(h.projection().messages.at(-1)?.id).toBe("msg_a_2");
      expect(h.hosts.get("1")!.socket.readyState).toBe(3);
      expect(h.hosts.get("2")!.socket.readyState).toBe(1);
      expect(pen.openSocket).toHaveBeenCalledTimes(2);
    }),
  ));

it("ignores Android standby churn for ten minutes, then recovers on a native-only VPN move", () =>
  run(
    Effect.gen(function* () {
      os.platform = "android";
      const h = yield* setup;
      expect(os.blur.listeners.size).toBe(1);
      const idle = h.writes.length;
      for (let i = 0; i < 20; i++) {
        os.path.emit({
          summary: `satisfied|wifi:validated:wlan0,cellular:unvalidated:rmnet${i}`,
          satisfied: true,
        });
        h.hosts.get("1")!.push({ type: "ping", at: i });
        yield* tick(30_000);
      }
      expect(h.writes.slice(idle).map((frame) => frame.type)).toEqual(Array(20).fill("pong"));
      expect(pen.evictPenTunnelSessions).not.toHaveBeenCalled();
      expect(pen.forgetRelayWinners).not.toHaveBeenCalled();
      expect(pen.openSocket).toHaveBeenCalledTimes(1);
      h.silent.add("1");
      h.advanceLog(cuts[1]!);
      os.path.emit({
        summary: "satisfied|wifi:validated:wlan0,vpn:unvalidated:tun0",
        satisfied: true,
      });
      yield* tick(1_500);
      yield* tick(500);
      yield* h.waitFor(() => h.synced() === 2);
      expect(pen.openSocket).toHaveBeenCalledTimes(2);
      expect(h.projection().messages.at(-1)?.id).toBe("msg_a_2");
    }),
  ));

it.each(builds)("$name honors an explicit refusal from a replacement dial while the old path stays silent", ({ linked }) =>
  run(
    Effect.gen(function* () {
      const h = yield* setupFor(linked);
      h.silent.add("1");
      if (h.rust) {
        h.rust.revoke();
      } else {
        pen.openSocket.mockRejectedValue(
          Object.assign(new Error("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: no longer listed"), {
            code: "ERR_PEN_REFUSED",
          }),
        );
      }
      network("CELLULAR");
      yield* tick(4_000);
      expect(h.refused.mock.calls).toEqual([["machine", "ref"]]);
      expect(h.wipeRevoked.mock.calls).toEqual([["machine"]]);
      expect(yield* h.state).toMatchObject({
        phase: "blocked",
        lastFailure: { reason: "permission" },
      });
      expect(Option.isNone(yield* SubscriptionRef.get(h.session))).toBe(true);
      expect(h.hosts.get("1")!.socket.readyState).toBe(3);
      h.expectOpens(2);
    }),
  ));

it("does not keep a live relay or repeat upgrade dials after the machine unlists this phone", () =>
  run(
    Effect.gen(function* () {
      pen.socketPath.mockResolvedValueOnce("relay");
      const h = yield* setup;
      pen.openSocket.mockRejectedValue(
        Object.assign(new Error("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: no longer listed"), {
          code: "ERR_PEN_REFUSED",
        }),
      );
      yield* tick(37_000);
      expect(h.wipeRevoked.mock.calls).toEqual([["machine"]]);
      expect(yield* h.state).toMatchObject({
        phase: "blocked",
        lastFailure: { reason: "permission" },
      });
      expect(Option.isNone(yield* SubscriptionRef.get(h.session))).toBe(true);
      expect(h.hosts.get("1")!.socket.readyState).toBe(3);
      expect(pen.openSocket).toHaveBeenCalledTimes(2);
    }),
  ));

it("uses a long wake delayed by eviction exactly once when the offline probe stays silent", () =>
  run(
    Effect.gen(function* () {
      const h = yield* setup;
      app("background");
      yield* tick(12_000);
      h.silent.add("1");
      h.advanceLog(cuts[1]!);
      network("NONE");
      yield* settle;
      const eviction = Promise.withResolvers<number>();
      pen.evictPenTunnelSessions.mockImplementationOnce(() => eviction.promise);
      try {
        app("active");
        yield* tick(500);
        expect(pen.evictPenTunnelSessions).toHaveBeenCalledTimes(1);
        yield* tick(2_499);
        expect(pen.openSocket).toHaveBeenCalledTimes(1);
        yield* tick(1);
        yield* h.waitFor(() => h.synced() === 2);
        expect(h.projection().messages.at(-1)?.id).toBe("msg_a_2");
        expect(yield* h.state).toMatchObject({ phase: "connected", generation: 2 });
        expect(h.hosts.get("1")!.socket.readyState).toBe(3);
      } finally {
        eviction.resolve(0);
      }
      yield* tick(10_000);
      expect(pen.openSocket).toHaveBeenCalledTimes(2);
    }),
  ));

// Mobile Pen L3-A: the Go-linked module is a trap here (goTrap) and never loads in production. The machine socket path
// runs without it end to end: cold launch with the production machine identity service recording the session, a
// reconnect, a Wi-Fi to cellular move, a native-only VPN move, a background stay past the 30 s mark (Android's native
// marks, JS timers standing still) and the Direct connection reads plus "Try direct"; the native Go record stays empty.
it.each(["ios", "android"])("Rust only (%s): the machine socket path never touches the Go module", (platform) =>
  run(
    Effect.gen(function* () {
      os.platform = platform;
      // The launch claimed the Rust direct-hint store (#6227), as App does on a Rust launch.
      const hints = {
        claimDirectHints: () => true,
        directHintsReady: async () => true,
        directHintsForget: vi.fn(async (_nodeIds: readonly string[]) => {}),
        directHintsForgetStoredBefore: vi.fn(async (_nodeIds: readonly string[], _atMs: number) => {}),
        directHintsClear: vi.fn(async () => {}),
        directHintsNetworkChanged: vi.fn(async () => {}),
      };
      (globalThis as { __GOAT_PEN_DIRECT_HINT_OWNER__?: unknown }).__GOAT_PEN_DIRECT_HINT_OWNER__ = hints;
      const noted = Promise.withResolvers<void>();
      const identity: Goat2MachineIdentity["Service"] = {
        completeMachineIdentity: mobileGoat2MachineIdentity.completeMachineIdentity,
        noteMachineSession: (nodeId, phoneKeyRef, deviceId) =>
          mobileGoat2MachineIdentity.noteMachineSession(nodeId, phoneKeyRef, deviceId).then(noted.resolve, noted.reject),
        isBusyError: mobileGoat2MachineIdentity.isBusyError,
      };
      const h = yield* setupFor(true, { machine: identified, identity });
      yield* Effect.promise(() => noted.promise);
      const quiesce = vi.fn();
      const stopQuiesce = subscribePenBackgroundQuiesce(quiesce);
      yield* settle;
      try {
        // A reconnect after the machine ended the socket.
        h.advanceLog(cuts[1]!);
        h.hosts.get("1")!.socket.close(1011, "host restarted");
        yield* tick(1_000);
        yield* tick(12_000);
        yield* h.waitFor(() => h.synced() === 2);
        // Wi-Fi to cellular.
        h.silent.add("2");
        h.advanceLog(cuts[2]!);
        network("CELLULAR");
        yield* tick(1_000);
        yield* h.waitFor(() => h.synced() === 3);
        // A VPN comes up on the same transport (native path only): the re-race forgets the relay winners again.
        const forgetsBeforeVpn = hints.directHintsNetworkChanged.mock.calls.length;
        shell.localTailnet.mockResolvedValue(true);
        os.path.emit({ summary: "satisfied|cellular|vpn:utun4", satisfied: true });
        yield* tick(2_000);
        expect(hints.directHintsNetworkChanged.mock.calls.length).toBeGreaterThan(forgetsBeforeVpn);
        // A background stay past the 30 s direct-close mark, then foreground. Android's native marks arrive while the JS
        // clock stands still (JS timers pause with the host there); iOS has no such marks from the shell.
        app("background");
        yield* settle;
        if (platform === "android") {
          os.quiesce.emit({ elapsedMs: 10_000 });
          os.quiesce.emit({ elapsedMs: 30_000 });
        }
        yield* settle;
        yield* tick(35_000);
        app("active");
        yield* tick(3_000);
        // The Direct connection section, then the person asks to try the direct path.
        const machines = yield* Effect.promise(async () => (await import("./penPairingPlatform")).getMobilePenMachines());
        yield* Effect.promise(() => machines.list());
        expect(yield* Effect.promise(() => readPhoneTailnet())).toBe(true);
        expect(yield* Effect.promise(() => readLanDiscovery(identified.nodeId))).toMatchObject({ permission: "granted" });
        const opensBeforeTryDirect = vi.mocked(h.rust!.native.penOpenSocket).mock.calls.length;
        const syncedBeforeTryDirect = h.synced();
        expect(yield* Effect.promise(() => tryDirectNow(identified.nodeId))).toBe(true);
        yield* tick(3_000);
        yield* h.waitFor(() => h.synced() > syncedBeforeTryDirect);
        expect(vi.mocked(h.rust!.native.penOpenSocket).mock.calls.length).toBeGreaterThan(opensBeforeTryDirect);
        expect(yield* h.state).toMatchObject({ phase: "connected" });
        expect(quiesce).toHaveBeenCalledTimes(platform === "android" ? 2 : 0);
        expect(hints.directHintsNetworkChanged).toHaveBeenCalled();
        expect(h.rust!.native.penForgetNodeRelayWinner).toHaveBeenCalledWith(identified.nodeId);
        expect(h.rust!.native.penCompiledRelays).toHaveBeenCalled();
        expect(goTrap.touches).toEqual([]);
        expect(shell.goNativeEntries()).toEqual([]);
      } finally {
        stopQuiesce();
      }
    }),
  ));

// Mobile Pen L3-A: a network change forgets the Rust relay winners only. Even when the native record says this process
// dialed Go (an older JS runtime before an OTA, os.goUsed), nothing reaches the Go module.
it.each([true, false])("Rust roaming forgets only Rust's relay winners (native Go record=%s)", (goUsed) =>
  run(
    Effect.gen(function* () {
      const h = yield* setupFor(true);
      os.goUsed = goUsed;
      os.goEntries = goUsed ? ["dial"] : [];
      network("CELLULAR");
      yield* tick(2_000);
      expect(h.rust!.native.penForgetRelayWinners).toHaveBeenCalled();
      expect(pen.forgetRelayWinners).not.toHaveBeenCalled();
      expect(goTrap.touches).toEqual([]);
      expect(yield* h.state).toMatchObject({ phase: "connected" });
    }),
  ));
