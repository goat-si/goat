import { describe, expect, it } from "@effect/vitest";
import { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { EMPTY_CONNECTION_CATALOG_DOCUMENT, encodeConnectionCatalogStorage } from "@goat2/client-runtime/platform";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { AtomRegistry } from "effect/reactivity";
import { vi } from "vite-plus/test";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((resume) => {
    resolve = resume;
  });
  return { promise, resolve } as const;
}

const probes = vi.hoisted(() => ({
  networkStateCalls: [] as Array<{ resolve: (state: { isConnected: boolean; type: string }) => void }>,
  networkStateListeners: new Set<(state: { isConnected: boolean; type: string }) => void>(),
  deviceIdReadStarted: false,
  penKeyReads: 0,
  relayReads: 0,
  resolveDeviceId: null as ((value: string | null) => void) | null,
  openSocketCalls: [] as Array<{ nodeId: string }>,
  appStateListeners: new Set<(state: string) => void>(),
}));

vi.mock("expo", () => ({
  requireOptionalNativeModule: () => null,
}));

vi.mock("@goat/mobile-pen-native", () => ({
  openSocket: vi.fn((opts: { nodeId: string }) => {
    probes.openSocketCalls.push({ nodeId: opts.nodeId });
    return new Promise<string>(() => {});
  }),
  cancelOpen: vi.fn(async () => {}),
  sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}),
  onSocketMessage: vi.fn(() => ({ remove() {} })),
  onTransportActivity: vi.fn(() => ({ remove() {} })),
  onSocketClose: vi.fn(() => ({ remove() {} })),
  allowedRelays: vi.fn(async () => {
    probes.relayReads += 1;
    return ["wss://relay.example"];
  }),
  addNetworkPathListener: vi.fn(() => ({ remove() {} })),
  addBackgroundQuiesceListener: vi.fn(() => ({ remove() {} })),
  addLanCandidateListener: vi.fn(() => ({ remove() {} })),
  networkPathSummary: vi.fn(async () => null),
  localTailnet: vi.fn(async () => null),
  forgetRelayWinners: vi.fn(async () => {}),
  socketPath: vi.fn(async () => "direct"),
  lanCandidates: vi.fn(() => []),
}));

vi.mock("expo-crypto", () => ({
  randomUUID: () => "uuid-boot-test",
  getRandomBytes: (size: number) => new Uint8Array(size).fill(7),
  digest: async () => new ArrayBuffer(32),
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
}));

vi.mock("expo-constants", () => ({
  default: { expoConfig: { version: "1.0.0", extra: { appVariant: "development" } }, sessionId: "sess-1" },
}));

vi.mock("expo-device", () => ({
  DeviceType: { PHONE: 1, TABLET: 2 },
  deviceType: 1,
  modelName: "iPhone",
  osVersion: "18.0",
}));

vi.mock("expo-network", () => ({
  getNetworkStateAsync: vi.fn(() => {
    const gate = deferred<{ isConnected: boolean; type: string }>();
    probes.networkStateCalls.push({ resolve: gate.resolve });
    return gate.promise;
  }),
  addNetworkStateListener: vi.fn((listener: (state: { isConnected: boolean; type: string }) => void) => {
    probes.networkStateListeners.add(listener);
    return {
      remove: () => {
        probes.networkStateListeners.delete(listener);
      },
    };
  }),
}));

vi.mock("expo-secure-store", () => ({
  getItemAsync: vi.fn(async (key: string) => {
    if (key.includes("goat.agent-awareness.device-id")) {
      probes.deviceIdReadStarted = true;
      const gate = deferred<string | null>();
      probes.resolveDeviceId = gate.resolve;
      return gate.promise;
    }
    if (key === "goat.pen.key.boot-test") {
      probes.penKeyReads += 1;
      return "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    }
    return null;
  }),
  setItemAsync: vi.fn(async () => {}),
  deleteItemAsync: vi.fn(async () => {}),
}));

vi.mock("expo-sqlite", () => ({
  openDatabaseSync: vi.fn(() => ({
    execSync: vi.fn(),
    getFirstSync: vi.fn(() => null),
    getAllSync: vi.fn(() => []),
    runSync: vi.fn(),
  })),
}));

vi.mock("react-native", () => ({
  AppState: {
    currentState: "active",
    addEventListener: vi.fn((_event: string, listener: (state: string) => void) => {
      probes.appStateListeners.add(listener);
      return {
        remove: () => {
          probes.appStateListeners.delete(listener);
        },
      };
    }),
  },
  Platform: { OS: "ios", Version: "18.0" },
}));

vi.mock("../lib/runtime", async () => {
  const [L, E, Persistence, MobileSecureStorage, MobileStorage, HttpClient, Socket, Dpop, ManagedRelayLayer] =
    await Promise.all([
      import("effect/Layer"),
      import("effect/Effect"),
      import("@goat2/client-runtime/platform").then((m) => m.Persistence),
      import("../persistence/mobile-secure-storage"),
      import("../persistence/mobile-storage"),
      import("@goat2/client-runtime/rpc"),
      import("effect/socket/Socket"),
      import("../features/cloud/dpop"),
      import("../features/cloud/managedRelayLayer"),
    ]);
  const cacheLayer = L.succeed(
    Persistence.EnvironmentCacheStore,
    Persistence.EnvironmentCacheStore.of({
      loadShellMeta: () => E.succeedNone,
      saveShellMeta: () => E.void,
      loadShell: () => E.succeedNone,
      saveShell: () => E.void,
      loadThread: () => E.succeedNone,
      saveThread: () => E.void,
      removeThread: () => E.void,
      loadServerConfig: () => E.succeedNone,
      saveServerConfig: () => E.void,
      loadVcsRefs: () => E.succeedNone,
      saveVcsRefs: () => E.void,
      removeVcsRefs: () => E.void,
      clearVcsRefs: () => E.void,
      clear: () => E.void,
    }),
  );
  const httpLayer = HttpClient.layerRemoteHttpClient(fetch);
  const relayLayer = ManagedRelayLayer.layer("http://relay.invalid").pipe(
    L.provideMerge(Dpop.layer),
    L.provideMerge(httpLayer),
  );
  const wsLayer = L.succeed(Socket.WebSocketConstructor, (() => {
    throw new Error("unused");
  }) as never);
  const baseLayer = L.mergeAll(
    MobileSecureStorage.layer,
    MobileStorage.layer.pipe(L.provide(MobileSecureStorage.layer)),
    cacheLayer,
    relayLayer,
    wsLayer,
  );
  return { layer: baseLayer };
});

function resetProbes() {
  probes.penKeyReads = probes.relayReads = 0;
  probes.networkStateCalls.length = 0;
  probes.networkStateListeners.clear();
  probes.deviceIdReadStarted = false;
  probes.resolveDeviceId = null;
  probes.openSocketCalls.length = 0;
  probes.appStateListeners.clear();
}

async function waitFor(predicate: () => boolean, label: string, timeoutMs = 2_000): Promise<void> {
  await vi.waitFor(() => {
    expect(predicate(), label).toBe(true);
  }, { timeout: timeoutMs, interval: 10 });
}

async function seedPenCatalog(mode: "empty" | "disabled" | "single" | "multiple" = "single") {
  const [{ CATALOG_METADATA_KEY }, { createMemoryKvBackend, resetHotShellStoreForTests }, { environmentCatalog }] =
    await Promise.all([
      import("./catalog-store"),
      import("../persistence/hot-shell-store"),
      import("./catalog"),
    ]);

  const kv = createMemoryKvBackend();
  resetHotShellStoreForTests(kv, { durable: true });

  const envId = EnvironmentId.make("pen-boot-host");
  const target = new Goat2PenConnectionTarget({
    environmentId: envId,
    label: "Studio Mac",
    connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
    nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    noisePub: "pub-boot",
    relays: ["wss://relay.example"],
    phoneKeyRef: "goat.pen.key.boot-test",
  });
  const metadataDocumentRaw = await Effect.runPromise(
    encodeConnectionCatalogStorage({
      ...EMPTY_CONNECTION_CATALOG_DOCUMENT,
      targets: mode === "empty" ? [] : mode === "multiple" ? [
        new Goat2PenConnectionTarget({
          ...target, environmentId: EnvironmentId.make("other"), nodeId: "b".repeat(26),
          connectionId: "pen:" + "b".repeat(26),
        }),
        target,
      ] : [target],
      ...(mode === "multiple" ? { hub: { environmentId: envId } } : {}),
      disabledEnvironmentIds: mode === "disabled" ? [envId] : [],
    }),
  );
  kv.setStringSync(
    CATALOG_METADATA_KEY,
    JSON.stringify({
      schemaVersion: 2,
      metadataDocumentRaw,
      credentialIds: [],
      remoteDpopEnvironmentIds: [],
      lastSeenByEnvironmentId: {},
    }),
  );
  return { envId, environmentCatalog };
}

describe("mobile cold-launch connection runtime boot path", () => {
  for (const mode of ["empty", "disabled", "multiple"] as const) {
    it(`requests keys and relays only for the entry host on ${mode} launch`, async () => {
      vi.resetModules();
      resetProbes();
      const { environmentCatalog } = await seedPenCatalog(mode);
      const registry = AtomRegistry.make();
      const unmount = registry.mount(environmentCatalog.catalogValueAtom);
      try {
        await waitFor(() => probes.networkStateCalls.length > 0, "connectivity");
        probes.networkStateCalls[0]!.resolve({ isConnected: true, type: "WIFI" });
        await waitFor(() => registry.get(environmentCatalog.catalogValueAtom).isReady, "catalog ready");
        await waitFor(() => probes.deviceIdReadStarted, "deferred reporter");
        const paired = mode === "multiple";
        if (paired) await waitFor(() => probes.openSocketCalls.length > 0, "entry host");
        expect(probes.openSocketCalls).toEqual(paired ? [{ nodeId: "a".repeat(26) }] : []);
        expect(probes.penKeyReads).toBe(paired ? 1 : 0);
        expect(probes.relayReads).toBe(paired ? 1 : 0);
      } finally {
        probes.resolveDeviceId?.("fixture");
        unmount();
        registry.dispose();
      }
    });
  }

  it(
    "starts the first Pen host dial after a single connectivity IPC and publishes catalog readiness without waiting for BackgroundActivity Keychain I/O",
    { timeout: 10_000 },
    async () => {
      vi.resetModules();
      resetProbes();
      const { envId, environmentCatalog } = await seedPenCatalog();

      const registry = AtomRegistry.make();
      const unmount = registry.mount(environmentCatalog.catalogValueAtom);

      try {
        // Wait for EnvironmentRegistry.makeWithOptions to issue the first connectivity.status IPC.
        await waitFor(() => probes.networkStateCalls.length >= 1, "initial connectivity.status call");
        expect(probes.networkStateCalls).toHaveLength(1);
        expect(probes.openSocketCalls).toHaveLength(0);

        // Resolve ONLY the first connectivity.status IPC.
        // Without boot coalescing, EnvironmentSupervisor.make issues a second serial
        // getNetworkStateAsync() and blocks Pen.openSocket indefinitely here.
        probes.networkStateCalls[0]!.resolve({ isConnected: true, type: "WIFI" });

        await waitFor(() => probes.openSocketCalls.length > 0, "first dial after one native connectivity read", 1_000);
        expect(probes.openSocketCalls).toEqual([{ nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa" }]);

        // BackgroundActivity.layerReporter's Keychain read for goat.agent-awareness.device-id
        // is intentionally still pending; catalog readiness MUST NOT block on it.
        await waitFor(
          () => registry.get(environmentCatalog.catalogValueAtom).isReady,
          "environmentCatalog.catalogValueAtom.isReady while BackgroundActivity Keychain read is pending",
          1_000,
        );
        expect(registry.get(environmentCatalog.catalogValueAtom).entries.has(envId)).toBe(true);
        // Wait for the forked BackgroundActivity fiber to reach its Keychain read while still unresolved.
        await waitFor(
          () => probes.deviceIdReadStarted,
          "BackgroundActivity Keychain read started in background",
          1_000,
        );
        expect(registry.get(environmentCatalog.catalogValueAtom).isReady).toBe(true);

        // Resolving the Keychain read lets BackgroundActivity finish attaching in the background.
        probes.resolveDeviceId?.("device-id-boot");
      } finally {
        for (const call of probes.networkStateCalls) {
          call.resolve({ isConnected: true, type: "WIFI" });
        }
        probes.resolveDeviceId?.("device-id-boot");
        unmount();
        registry.dispose();
      }
    },
  );

  it(
    "stays parked offline on offline cold boot and dials immediately when network transitions online",
    { timeout: 10_000 },
    async () => {
      vi.resetModules();
      resetProbes();
      const { envId, environmentCatalog } = await seedPenCatalog();

      const registry = AtomRegistry.make();
      const unmount = registry.mount(environmentCatalog.catalogValueAtom);

      try {
        await waitFor(() => probes.networkStateCalls.length >= 1, "initial offline connectivity.status call");
        expect(probes.networkStateCalls).toHaveLength(1);
        expect(probes.openSocketCalls).toHaveLength(0);

        // First boot connectivity resolves offline; catalog still becomes ready without a 2nd blocking IPC.
        probes.networkStateCalls[0]!.resolve({ isConnected: false, type: "NONE" });

        await waitFor(
          () => registry.get(environmentCatalog.catalogValueAtom).isReady,
          "catalog readiness during offline boot",
          1_000,
        );
        expect(registry.get(environmentCatalog.catalogValueAtom).entries.has(envId)).toBe(true);
        // Both boot services have reached their parked states before we allow a network change.
        await waitFor(() => probes.deviceIdReadStarted, "offline reporter is parked on Keychain");
        expect(probes.openSocketCalls).toHaveLength(0);
        expect(probes.penKeyReads).toBe(0);
        expect(probes.relayReads).toBe(0);

        // Network comes online after offline boot -> must dial promptly without stale offline replay.
        await waitFor(
          () => probes.networkStateListeners.size >= 1,
          "network state listener attached",
          1_000,
        );
        for (const listener of [...probes.networkStateListeners]) {
          listener({ isConnected: true, type: "WIFI" });
        }

        await waitFor(() => probes.openSocketCalls.length > 0, "first dial after offline to online", 1_500);
        expect(probes.openSocketCalls).toEqual([{ nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa" }]);

        // Wait for BackgroundActivity's deferred Keychain read, record AppState listeners before it
        // attaches, resolve it, verify it adds its AppState listener, then dispose and assert 0 leaks.
        await waitFor(
          () => probes.deviceIdReadStarted,
          "BackgroundActivity Keychain read started during offline boot",
          1_000,
        );
        const appStateListenersBeforeReporter = probes.appStateListeners.size;
        probes.resolveDeviceId?.("device-id-offline-boot");
        await waitFor(
          () => probes.appStateListeners.size > appStateListenersBeforeReporter,
          "BackgroundActivity AppState listener attached after Keychain resolved",
          1_000,
        );
      } finally {
        for (const call of probes.networkStateCalls) {
          call.resolve({ isConnected: true, type: "WIFI" });
        }
        probes.resolveDeviceId?.("device-id-offline-boot");
        unmount();
        registry.dispose();
      }
      await waitFor(
        () => probes.networkStateListeners.size === 0 && probes.appStateListeners.size === 0,
        "all native listeners cleaned up on runtime dispose",
        1_000,
      );
    },
  );
});
