import { describe, expect, it } from "@effect/vitest";
import {
  BearerConnectionCredential,
  BearerConnectionProfile,
  BearerConnectionRegistration,
  BearerConnectionTarget,
  CredentialStore,
  ProfileStore,
} from "@goat2/client-runtime/connection";
import {
  encodeConnectionCatalogStorage,
  EMPTY_CONNECTION_CATALOG_DOCUMENT,
  Persistence,
  registerConnectionInCatalog,
} from "@goat2/client-runtime/platform";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import { beforeEach, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
}));

vi.mock("expo-secure-store", () => ({
  deleteItemAsync: vi.fn(),
  getItemAsync: vi.fn(),
  setItemAsync: vi.fn(),
}));
vi.mock("./penDirectAddrs", () => ({ forgetPenDirectAddrsForEnvironment: vi.fn() }));

import {
  CATALOG_METADATA_KEY,
  CONNECTION_CATALOG_KEY,
  LEGACY_CONNECTIONS_KEY,
  SHARDED_HOME_TOKEN_KEY,
  SHARDED_PHONE_IDENTITY_KEY,
  make,
  shardedCredentialKey,
} from "./catalog-store";
import * as ConnectionStorage from "./storage";
import { forgetPenDirectAddrsForEnvironment } from "./penDirectAddrs";
import { MACHINE_INDEX_KEY, MACHINE_KEY_PREFIX } from "./penMachines";
import { createMemoryKvBackend, resetHotShellStoreForTests } from "../persistence/hot-shell-store";
import * as MobileSecureStorage from "../persistence/mobile-secure-storage";

function makeStorage(initial: Readonly<Record<string, string>>) {
  const values = new Map(Object.entries(initial));
  const deleted: Array<string> = [];
  const writtenKeys: Array<string> = [];
  const storage = MobileSecureStorage.MobileSecureStorage.of({
    getItem: (key) => Effect.sync(() => values.get(key) ?? null),
    setItem: (key, value) =>
      Effect.sync(() => {
        writtenKeys.push(key);
        values.set(key, value);
      }),
    removeItem: (key) =>
      Effect.sync(() => {
        deleted.push(key);
        values.delete(key);
      }),
  });
  return { deleted, writtenKeys, storage, values };
}

function makeRegistration(environmentId: EnvironmentId, token = `token-${environmentId}`) {
  const connectionId = `conn:${environmentId}`;
  return new BearerConnectionRegistration({
    target: new BearerConnectionTarget({ environmentId, connectionId, label: environmentId }),
    profile: new BearerConnectionProfile({
      environmentId,
      connectionId,
      label: environmentId,
      httpBaseUrl: `https://${environmentId}.example.test`,
      wsBaseUrl: `wss://${environmentId}.example.test`,
    }),
    credential: new BearerConnectionCredential({ token }),
  });
}

describe("mobile connection catalog storage (sharded Keychain + fast local metadata)", () => {
  it.effect("restores a complete Pen machine after reinstall and respects a later removal", () =>
    Effect.gen(function* () {
      const nodeId = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
      const phoneKeyRef = "goat.pen.key.fixture";
      const environmentId = EnvironmentId.make("env-pen");
      const memory = makeStorage({
        [MACHINE_INDEX_KEY]: JSON.stringify([nodeId]),
        [MACHINE_KEY_PREFIX + nodeId]: JSON.stringify({
          nodeId, phoneKeyRef, environmentId, label: "Paired Mac", pairedAt: 1,
          noisePub: "pub", relays: ["wss://relay.example"],
        }),
        "goat.pen.pairings": JSON.stringify([nodeId]),
        [`goat.pen.pairing.${nodeId}`]: "{}",
      });
      const localStore = createMemoryKvBackend();
      const recordExistsDuringAddressCleanup = vi.fn();
      vi.mocked(forgetPenDirectAddrsForEnvironment).mockImplementationOnce(async (id) => {
        recordExistsDuringAddressCleanup(id, memory.values.has(MACHINE_KEY_PREFIX + nodeId));
      });
      const layer = ConnectionStorage.makeLayer({ localStore }).pipe(
        Layer.provide(Layer.succeed(MobileSecureStorage.MobileSecureStorage, memory.storage)),
      );
      yield* Effect.gen(function* () {
        const targets = yield* Persistence.ConnectionTargetStore;
        expect(yield* targets.list).toEqual([
          expect.objectContaining({ _tag: "Goat2PenConnectionTarget", nodeId, environmentId, phoneKeyRef, label: "Paired Mac" }),
        ]);
        const registrations = yield* Persistence.ConnectionRegistrationStore;
        yield* registrations.remove(environmentId);
      }).pipe(Effect.provide(layer));
      const reloaded = yield* make({ localStore: createMemoryKvBackend() }).pipe(
        Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
      );
      expect((yield* reloaded.read).targets).toEqual([]);
      expect(recordExistsDuringAddressCleanup).toHaveBeenCalledExactlyOnceWith(environmentId, true);
      expect(memory.deleted).toEqual([`goat.pen.pairing.${nodeId}`, MACHINE_KEY_PREFIX + nodeId]);
    }),
  );

  beforeEach(() => {
    resetHotShellStoreForTests();
  });

  it.effect("keeps a credential saved after the one a replacement expected", () =>
    Effect.gen(function* () {
      const memory = makeStorage({});
      const credentials = yield* CredentialStore.ConnectionCredentialStore.pipe(
        Effect.provide(
          ConnectionStorage.layer.pipe(
            Layer.provide(Layer.succeed(MobileSecureStorage.MobileSecureStorage, memory.storage)),
          ),
        ),
      );
      yield* credentials.put("a", new BearerConnectionCredential({ token: "fresh" }));
      yield* credentials.put("a", new BearerConnectionCredential({ token: "adopted" }), "old");
      expect(Option.getOrNull(yield* credentials.get("a"))?.token).toBe("fresh");
      expect(memory.values.has(shardedCredentialKey("a"))).toBe(true);
      expect(memory.values.has(CONNECTION_CATALOG_KEY)).toBe(false);
    }),
  );

  it.effect("refuses a future catalog without deleting or rewriting it", () =>
    Effect.gen(function* () {
      const raw = JSON.stringify({ schemaVersion: 99 });
      const memory = makeStorage({ [CONNECTION_CATALOG_KEY]: raw });
      const catalog = yield* make({ localStore: createMemoryKvBackend() }).pipe(
        Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
      );
      expect(yield* Effect.flip(catalog.read)).toMatchObject({ _tag: "ConnectionTransientError" });
      expect(yield* Effect.flip(catalog.update((document) => document))).toMatchObject({
        _tag: "ConnectionTransientError",
      });
      expect(memory.deleted).toEqual([]);
      expect(memory.values.get(CONNECTION_CATALOG_KEY)).toBe(raw);
    }),
  );

  it.effect("recovers from a corrupt current catalog", () =>
    Effect.gen(function* () {
      const memory = makeStorage({
        [CONNECTION_CATALOG_KEY]: "{not-json",
      });
      const catalog = yield* make({ localStore: createMemoryKvBackend() }).pipe(
        Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
      );

      expect((yield* catalog.read).targets).toEqual([]);
      expect(memory.deleted).toEqual([CONNECTION_CATALOG_KEY]);
    }),
  );

  it.effect("replaces a corrupt legacy catalog in fast local metadata while retaining rollback key", () =>
    Effect.gen(function* () {
      const memory = makeStorage({
        [LEGACY_CONNECTIONS_KEY]: JSON.stringify({ connections: [{ invalid: true }] }),
      });
      const localStore = createMemoryKvBackend();
      const catalog = yield* make({ localStore }).pipe(
        Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
      );

      expect((yield* catalog.read).targets).toEqual([]);
      expect(memory.deleted).toEqual([]);
      expect(memory.values.has(LEGACY_CONNECTIONS_KEY)).toBe(true);
      expect(localStore.getStringSync(CATALOG_METADATA_KEY)).not.toBeNull();
    }),
  );

  it.effect("falls back to valid legacy data when the current catalog is corrupt and shards secrets", () =>
    Effect.gen(function* () {
      const memory = makeStorage({
        [CONNECTION_CATALOG_KEY]: "{not-json",
        [LEGACY_CONNECTIONS_KEY]: JSON.stringify({
          connections: [
            {
              environmentId: "legacy-environment",
              environmentLabel: "Legacy",
              pairingUrl: "https://legacy.example.test/pair",
              displayUrl: "https://legacy.example.test",
              httpBaseUrl: "https://legacy.example.test",
              wsBaseUrl: "wss://legacy.example.test",
              bearerToken: "legacy-token",
              authenticationMethod: "bearer",
            },
          ],
        }),
      });
      const localStore = createMemoryKvBackend();
      const catalog = yield* make({ localStore }).pipe(
        Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
      );

      const loaded = yield* catalog.read;
      expect(loaded.targets).toHaveLength(1);
      expect(loaded.credentials).toHaveLength(1);
      expect(memory.deleted).toEqual([CONNECTION_CATALOG_KEY]);
      expect(memory.values.has(LEGACY_CONNECTIONS_KEY)).toBe(true);
      expect(localStore.getStringSync(CATALOG_METADATA_KEY)).not.toBeNull();
      expect(localStore.getStringSync(CATALOG_METADATA_KEY)).not.toContain("legacy-token");
    }),
  );

  it.effect("migrates legacy goat.connection-catalog.v1 into sharded Keychain keys and local metadata", () =>
    Effect.gen(function* () {
      const envA = EnvironmentId.make("host-a");
      const envB = EnvironmentId.make("host-b");
      const regA = makeRegistration(envA, "secret-a");
      const regB = makeRegistration(envB, "secret-b");
      let legacyDoc = EMPTY_CONNECTION_CATALOG_DOCUMENT;
      legacyDoc = registerConnectionInCatalog(legacyDoc, regA, [regA.target]);
      legacyDoc = registerConnectionInCatalog(legacyDoc, regB, [regB.target]);
      const encodedLegacy = yield* encodeConnectionCatalogStorage(legacyDoc);

      const memory = makeStorage({ [CONNECTION_CATALOG_KEY]: encodedLegacy });
      const localStore = createMemoryKvBackend();

      const catalog = yield* make({ localStore }).pipe(
        Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
      );
      const readDoc = yield* catalog.read;
      expect(readDoc.targets).toHaveLength(2);
      expect(readDoc.credentials).toHaveLength(2);

      // Legacy monolithic blob is retained intact for rollback safety; credentials live in separate sharded keys.
      expect(memory.values.has(CONNECTION_CATALOG_KEY)).toBe(true);
      expect(memory.values.get(CONNECTION_CATALOG_KEY)).toBe(encodedLegacy);
      expect(memory.deleted).toEqual([]);
      expect(memory.values.has(shardedCredentialKey(regA.target.connectionId))).toBe(true);
      expect(memory.values.has(shardedCredentialKey(regB.target.connectionId))).toBe(true);

      // Local metadata holds targets/profiles but NEVER secrets.
      const metaRaw = localStore.getStringSync(CATALOG_METADATA_KEY);
      expect(metaRaw).not.toBeNull();
      expect(metaRaw).not.toContain("secret-a");
      expect(metaRaw).not.toContain("secret-b");

      // Re-opening from sharded state restores the full catalog.
      const reopened = yield* make({ localStore }).pipe(
        Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
      );
      const reopenedDoc = yield* reopened.read;
      expect(reopenedDoc.targets.map((target) => target.environmentId)).toEqual([envA, envB]);
      expect(reopenedDoc.credentials.map((entry) => entry.credential.token)).toEqual([
        "secret-a",
        "secret-b",
      ]);
    }),
  );

  it.effect("never touches Keychain on route, profile, enabled, or lastSeen mutations", () =>
    Effect.gen(function* () {
      const envA = EnvironmentId.make("host-route-a");
      const regA = makeRegistration(envA, "token-alpha");
      const memory = makeStorage({});
      const localStore = createMemoryKvBackend();

      const catalog = yield* make({ localStore }).pipe(
        Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
      );
      yield* catalog.update((document) => registerConnectionInCatalog(document, regA, [regA.target]));

      const writesAfterRegister = memory.writtenKeys.length;
      expect(memory.writtenKeys).toEqual([shardedCredentialKey(regA.target.connectionId)]);

      // Update routes, profiles, enabled flag, and lastSeen: ZERO Keychain writes!
      const context = yield* Layer.build(
        ConnectionStorage.layer.pipe(
          Layer.provide(Layer.succeed(MobileSecureStorage.MobileSecureStorage, memory.storage)),
        ),
      );
      const registrations = yield* Effect.provide(
        Persistence.ConnectionRegistrationStore,
        context,
      );
      const profiles = yield* Effect.provide(ProfileStore.ConnectionProfileStore, context);

      const writesBeforeMutations = memory.writtenKeys.length;
      yield* registrations.setRoutes(envA, [regA.target]);
      yield* registrations.setEnabled(envA, false);
      yield* registrations.setEnabled(envA, true);
      yield* profiles.put(regA.profile);
      catalog.updateMachineLastSeen(envA, 1_700_000_123_456);

      expect(memory.writtenKeys.length).toBe(writesBeforeMutations);
      expect(writesAfterRegister).toBe(1);
      expect(catalog.readMachineLastSeen(envA)).toBe(1_700_000_123_456);
    }).pipe(Effect.scoped),
  );

  it.effect("stores phoneIdentity and homeToken in independent sharded Keychain keys", () =>
    Effect.gen(function* () {
      const memory = makeStorage({});
      const catalog = yield* make({ localStore: createMemoryKvBackend() }).pipe(
        Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
      );

      yield* catalog.writePhoneIdentity("phone-ed25519-privkey");
      yield* catalog.writeHomeToken("home-bearer-secret");

      expect(yield* catalog.readPhoneIdentity).toBe("phone-ed25519-privkey");
      expect(yield* catalog.readHomeToken).toBe("home-bearer-secret");
      expect(memory.values.get(SHARDED_PHONE_IDENTITY_KEY)).toBe("phone-ed25519-privkey");
      expect(memory.values.get(SHARDED_HOME_TOKEN_KEY)).toBe("home-bearer-secret");

      yield* catalog.deleteHomeToken;
      expect(yield* catalog.readHomeToken).toBeNull();
      expect(yield* catalog.readPhoneIdentity).toBe("phone-ed25519-privkey");
    }),
  );

  it.effect(
    "serializes concurrent catalog.update and expectedToken CAS credential writes with zero lost credentials",
    () =>
      Effect.gen(function* () {
        const values = new Map<string, string>();
        const asyncStorage = MobileSecureStorage.MobileSecureStorage.of({
          getItem: (key) => Effect.yieldNow.pipe(Effect.as(values.get(key) ?? null)),
          setItem: (key, value) =>
            Effect.yieldNow.pipe(
              Effect.andThen(Effect.yieldNow),
              Effect.andThen(
                Effect.sync(() => {
                  values.set(key, value);
                }),
              ),
            ),
          removeItem: (key) =>
            Effect.yieldNow.pipe(
              Effect.andThen(
                Effect.sync(() => {
                  values.delete(key);
                }),
              ),
            ),
        });
        const localStore = createMemoryKvBackend();
        const context = yield* Layer.build(
          ConnectionStorage.makeLayer({ localStore }).pipe(
            Layer.provide(Layer.succeed(MobileSecureStorage.MobileSecureStorage, asyncStorage)),
          ),
        );
        const credentials = yield* Effect.provide(
          CredentialStore.ConnectionCredentialStore,
          context,
        );

        // Concurrent independent credential puts must NOT lose each other's entries.
        yield* Effect.all(
          [
            credentials.put("conn-a", new BearerConnectionCredential({ token: "alpha-1" })),
            credentials.put("conn-b", new BearerConnectionCredential({ token: "beta-1" })),
            credentials.put("conn-c", new BearerConnectionCredential({ token: "gamma-1" })),
          ],
          { concurrency: "unbounded" },
        );

        expect(Option.getOrNull(yield* credentials.get("conn-a"))?.token).toBe("alpha-1");
        expect(Option.getOrNull(yield* credentials.get("conn-b"))?.token).toBe("beta-1");
        expect(Option.getOrNull(yield* credentials.get("conn-c"))?.token).toBe("gamma-1");

        // Concurrent CAS replacements expecting "alpha-1": only the first writer wins;
        // the second writer sees the updated token and leaves it intact.
        yield* Effect.all(
          [
            credentials.put(
              "conn-a",
              new BearerConnectionCredential({ token: "alpha-winner" }),
              "alpha-1",
            ),
            credentials.put(
              "conn-a",
              new BearerConnectionCredential({ token: "alpha-stale" }),
              "alpha-1",
            ),
          ],
          { concurrency: "unbounded" },
        );

        expect(Option.getOrNull(yield* credentials.get("conn-a"))?.token).toBe("alpha-winner");
        // Verify reopening from sharded storage sees all 3 credentials intact.
        const reopened = yield* make({ localStore }).pipe(
          Effect.provideService(MobileSecureStorage.MobileSecureStorage, asyncStorage),
        );
        const doc = yield* reopened.read;
        const sortedCredentials = doc.credentials
          .map((entry) => [entry.connectionId, entry.credential.token] as const)
          .sort(([left], [right]) => left.localeCompare(right));
        expect(sortedCredentials).toEqual([
          ["conn-a", "alpha-winner"],
          ["conn-b", "beta-1"],
          ["conn-c", "gamma-1"],
        ]);
      }).pipe(Effect.scoped),
  );

  it.effect(
    "never deletes corrupt or future-schema CATALOG_METADATA_KEY and fails with ConnectionTransientError",
    () =>
      Effect.gen(function* () {
        const cases = [
          "{not-json",
          JSON.stringify({ schemaVersion: 99, metadataDocumentRaw: "{}" }),
          JSON.stringify({
            schemaVersion: 2,
            metadataDocumentRaw: JSON.stringify({ schemaVersion: 99 }),
            credentialIds: [],
            remoteDpopEnvironmentIds: [],
            lastSeenByEnvironmentId: {},
          }),
          JSON.stringify({
            schemaVersion: 2,
            metadataDocumentRaw: "{corrupt-inner-doc",
            credentialIds: [],
            remoteDpopEnvironmentIds: [],
            lastSeenByEnvironmentId: {},
          }),
        ];

        for (const raw of cases) {
          const memory = makeStorage({});
          const localStore = createMemoryKvBackend();
          localStore.setStringSync(CATALOG_METADATA_KEY, raw);
          const catalog = yield* make({ localStore }).pipe(
            Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
          );

          expect(yield* Effect.flip(catalog.read)).toMatchObject({
            _tag: "ConnectionTransientError",
          });
          expect(yield* Effect.flip(catalog.update((document) => document))).toMatchObject({
            _tag: "ConnectionTransientError",
          });
          expect(localStore.getStringSync(CATALOG_METADATA_KEY)).toBe(raw);
        }
      }),
  );

  it.effect(
    "refuses ephemeral memory fallback outside test runtimes when durable hot-shell storage is unavailable",
    () =>
      Effect.gen(function* () {
        const previousVitest = process.env.VITEST;
        const previousNodeEnv = process.env.NODE_ENV;
        resetHotShellStoreForTests(undefined, { durable: false });
        try {
          Reflect.deleteProperty(process.env, "VITEST");
          Reflect.deleteProperty(process.env, "NODE_ENV");

          const memory = makeStorage({});
          const catalog = yield* make().pipe(
            Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
          );
          expect(yield* Effect.flip(catalog.read)).toMatchObject({
            _tag: "ConnectionTransientError",
          });
          expect(yield* Effect.flip(catalog.update((document) => document))).toMatchObject({
            _tag: "ConnectionTransientError",
          });

          // Succeeds when durable SQLite storage is available.
          resetHotShellStoreForTests(undefined, { durable: true });
          const durableCatalog = yield* make().pipe(
            Effect.provideService(MobileSecureStorage.MobileSecureStorage, memory.storage),
          );
          expect((yield* durableCatalog.read).targets).toEqual([]);
        } finally {
          if (previousVitest !== undefined) process.env.VITEST = previousVitest;
          if (previousNodeEnv !== undefined) process.env.NODE_ENV = previousNodeEnv;
        }
      }),
  );
});
