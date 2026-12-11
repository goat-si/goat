import { EnvironmentId } from "@goat2/contracts";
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
  ConnectionCatalogDocument,
  EMPTY_CONNECTION_CATALOG_DOCUMENT,
  Persistence,
} from "@goat2/client-runtime/platform";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { vi } from "vite-plus/test";

vi.mock("react-native", () => ({ Platform: { OS: "ios" } }));
vi.mock("expo-secure-store", () => ({
  deleteItemAsync: vi.fn(),
  getItemAsync: vi.fn(),
  setItemAsync: vi.fn(),
}));

import * as MobileSecureStorage from "../../persistence/mobile-secure-storage";
import type { HotShellKvStore } from "../../persistence/hot-shell-store";
import * as ConnectionStorage from "../../connection/storage";
import {
  CATALOG_METADATA_KEY,
  CONNECTION_CATALOG_KEY,
  LEGACY_CONNECTIONS_KEY,
} from "../../connection/catalog-store";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  loadHubEnvironmentId,
  rememberHubEnvironment,
  selectHubEnvironmentId,
  setHubEnvironment,
  storedHubIdAtom,
} from "./hubEnvironment";

const a = EnvironmentId.make("hub-a");
const b = EnvironmentId.make("advanced-b");
const c = EnvironmentId.make("hub-c");

function registration(environmentId: EnvironmentId) {
  const connectionId = `connection-${environmentId}`;
  return new BearerConnectionRegistration({
    target: new BearerConnectionTarget({ environmentId, connectionId, label: environmentId }),
    profile: new BearerConnectionProfile({
      environmentId,
      connectionId,
      label: environmentId,
      httpBaseUrl: `https://${environmentId}.example.test`,
      wsBaseUrl: `wss://${environmentId}.example.test`,
    }),
    credential: new BearerConnectionCredential({ token: `token-${environmentId}` }),
  });
}

function makeStorage(document = EMPTY_CONNECTION_CATALOG_DOCUMENT) {
  const schema = Schema.fromJsonString(ConnectionCatalogDocument);
  const values = new Map([[CONNECTION_CATALOG_KEY, Schema.encodeSync(schema)(document)]]);
  const localValues = new Map<string, string>();
  let failWrites = false;
  const storage = MobileSecureStorage.MobileSecureStorage.of({
    getItem: (key) => Effect.sync(() => values.get(key) ?? null),
    setItem: (key, value) =>
      Effect.gen(function* () {
        if (failWrites) {
          return yield* new MobileSecureStorage.MobileSecureStorageError({
            operation: "write",
            key,
            cause: new Error("storage unavailable"),
          });
        }
        values.set(key, value);
      }),
    removeItem: (key) =>
      Effect.sync(() => {
        values.delete(key);
      }),
  });
  const localStore: HotShellKvStore = {
    getStringSync: (key) => localValues.get(key) ?? null,
    setStringSync: (key, value) => {
      if (failWrites) {
        throw new Error("local storage unavailable");
      }
      localValues.set(key, value);
    },
    deleteKeySync: (key) => {
      localValues.delete(key);
    },
    clearAllSync: () => {
      localValues.clear();
    },
  };
  return {
    values,
    localValues,
    failWrites: () => {
      failWrites = true;
    },
    build: () =>
      Layer.build(ConnectionStorage.makeLayer({ localStore })).pipe(
        Effect.provideService(MobileSecureStorage.MobileSecureStorage, storage),
      ),
    read: () => {
      const localRaw = localValues.get(CATALOG_METADATA_KEY);
      if (localRaw !== undefined) {
        const envelope = JSON.parse(localRaw) as { readonly metadataDocumentRaw: string };
        return Schema.decodeSync(schema)(envelope.metadataDocumentRaw);
      }
      return Schema.decodeSync(schema)(values.get(CONNECTION_CATALOG_KEY)!);
    },
  };
}

describe("catalog-backed hub identity", () => {
  it.effect("falls back to the first local environment for a catalog without hub", () =>
    Effect.gen(function* () {
      const context = yield* makeStorage().build();
      const stored = yield* loadHubEnvironmentId().pipe(Effect.provide(context));
      expect(stored).toBeNull();
      expect(selectHubEnvironmentId([{ environmentId: a }, { environmentId: b }], stored)).toBe(a);
      expect(selectHubEnvironmentId([], stored)).toBeNull();
    }).pipe(Effect.scoped),
  );

  it.effect(
    "keeps C after A→C with Advanced server B retained, including a fresh catalog instance",
    () =>
      Effect.gen(function* () {
        const memory = makeStorage();
        const context = yield* memory.build();
        yield* Effect.gen(function* () {
          const registrations = yield* Persistence.ConnectionRegistrationStore;
          const targets = yield* Persistence.ConnectionTargetStore;
          // Prime the hub reader before registration to catch independent stale caches.
          expect(yield* loadHubEnvironmentId()).toBeNull();
          for (const id of [a, b]) {
            const entry = registration(id);
            yield* registrations.register(entry, [entry.target]);
          }
          yield* rememberHubEnvironment({ intent: "hub", pairedEnvironmentId: a });
          yield* rememberHubEnvironment({ intent: "add-server", pairedEnvironmentId: b });
          expect(yield* loadHubEnvironmentId()).toBe(a);
          const next = registration(c);
          yield* registrations.register(next, [next.target]);
          yield* rememberHubEnvironment({ intent: "change-hub", pairedEnvironmentId: c });
          yield* registrations.remove(a);
          const environments = yield* targets.list;
          expect(environments.map((entry) => entry.environmentId)).toEqual([b, c]);
          expect(selectHubEnvironmentId(environments, yield* loadHubEnvironmentId())).toBe(c);
        }).pipe(Effect.provide(context));
        const restarted = yield* memory.build();
        const environments = yield* Context.get(restarted, Persistence.ConnectionTargetStore).list;
        const hub = yield* loadHubEnvironmentId().pipe(Effect.provide(restarted));
        expect(selectHubEnvironmentId(environments, hub)).toBe(c);
        expect(memory.read().schemaVersion).toBe(1);
        expect(memory.read().hub).toEqual({ environmentId: c });
        expect(memory.values.has(LEGACY_CONNECTIONS_KEY)).toBe(false);
      }).pipe(Effect.scoped),
  );

  it.effect("falls back for a dangling id and clears hub on removal or explicit reset", () =>
    Effect.gen(function* () {
      const memory = makeStorage();
      const context = yield* memory.build();
      yield* Effect.gen(function* () {
        const hub = yield* ConnectionStorage.HubEnvironmentStore;
        const registrations = yield* Persistence.ConnectionRegistrationStore;
        yield* hub.setHub(a);
        expect(
          selectHubEnvironmentId([{ environmentId: b }, { environmentId: c }], yield* hub.readHub),
        ).toBe(b);
        yield* registrations.remove(a);
        expect(yield* hub.readHub).toBeNull();
        yield* hub.setHub(c);
        yield* hub.setHub(null);
        expect(yield* hub.readHub).toBeNull();
      }).pipe(Effect.provide(context));
      expect(memory.read()).not.toHaveProperty("hub");
    }).pipe(Effect.scoped),
  );

  it.effect("retains hub through route, enabled, profile and credential writes", () =>
    Effect.gen(function* () {
      const context = yield* makeStorage().build();
      yield* Effect.gen(function* () {
        const registrations = yield* Persistence.ConnectionRegistrationStore;
        const profiles = yield* ProfileStore.ConnectionProfileStore;
        const credentials = yield* CredentialStore.ConnectionCredentialStore;
        const entry = registration(c);
        yield* registrations.register(entry, [entry.target]);
        yield* rememberHubEnvironment({ intent: "hub", pairedEnvironmentId: c });
        for (const mutation of [
          registrations.setRoutes(c, [entry.target]),
          registrations.setEnabled(c, false),
          registrations.setEnabled(c, true),
          profiles.put(entry.profile),
          profiles.remove(entry.target.connectionId),
          credentials.put(entry.target.connectionId, entry.credential),
          credentials.remove(entry.target.connectionId),
        ]) {
          yield* mutation;
          expect(yield* loadHubEnvironmentId()).toBe(c);
        }
      }).pipe(Effect.provide(context));
    }).pipe(Effect.scoped),
  );

  it.effect("keeps the previous hub and saved connections when a hub write fails", () =>
    Effect.gen(function* () {
      const memory = makeStorage();
      const context = yield* memory.build();
      yield* Effect.gen(function* () {
        const registrations = yield* Persistence.ConnectionRegistrationStore;
        const entry = registration(a);
        yield* registrations.register(entry, [entry.target]);
        yield* rememberHubEnvironment({ intent: "hub", pairedEnvironmentId: a });
        const saved = memory.localValues.get(CATALOG_METADATA_KEY);
        memory.failWrites();
        const error = yield* rememberHubEnvironment({
          intent: "change-hub",
          pairedEnvironmentId: c,
        }).pipe(Effect.flip);
        expect(error._tag).toBe("ConnectionTransientError");
        expect(yield* loadHubEnvironmentId()).toBe(a);
        expect(memory.localValues.get(CATALOG_METADATA_KEY)).toBe(saved);
        expect(memory.read().targets.map((target) => target.environmentId)).toEqual([a]);
      }).pipe(Effect.provide(context));
    }).pipe(Effect.scoped),
  );

  it.effect.each(["add-server", "add-route"] as const)(
    "does not change the catalog hub for %s",
    (intent) =>
      Effect.gen(function* () {
        const memory = makeStorage();
        const context = yield* memory.build();
        yield* Effect.gen(function* () {
          yield* rememberHubEnvironment({ intent: "hub", pairedEnvironmentId: a });
          const before = memory.localValues.get(CATALOG_METADATA_KEY);
          yield* rememberHubEnvironment({ intent, pairedEnvironmentId: b });
          expect(yield* loadHubEnvironmentId()).toBe(a);
          expect(memory.localValues.get(CATALOG_METADATA_KEY)).toBe(before);
        }).pipe(Effect.provide(context));
      }).pipe(Effect.scoped),
  );

  it.effect("setHubEnvironment persists first, updates storedHubIdAtom, and keeps all saved machines", () =>
    Effect.gen(function* () {
      const memory = makeStorage();
      const context = yield* memory.build();
      yield* Effect.gen(function* () {
        const registrations = yield* Persistence.ConnectionRegistrationStore;
        const entryA = registration(a);
        const entryB = registration(b);
        yield* registrations.register(entryA, [entryA.target]);
        yield* registrations.register(entryB, [entryB.target]);
        yield* rememberHubEnvironment({ intent: "hub", pairedEnvironmentId: a });
        expect(appAtomRegistry.get(storedHubIdAtom)).toBe(a);

        // Switching Hub to b keeps both a and b saved and updates storedHubIdAtom.
        yield* setHubEnvironment(b);
        expect(yield* loadHubEnvironmentId()).toBe(b);
        expect(appAtomRegistry.get(storedHubIdAtom)).toBe(b);
        expect(memory.read().targets.map((t) => t.environmentId)).toEqual([a, b]);

        // A failing write leaves storedHubIdAtom untouched on b.
        memory.failWrites();
        const err = yield* setHubEnvironment(c).pipe(Effect.flip);
        expect(err._tag).toBe("ConnectionTransientError");
        expect(appAtomRegistry.get(storedHubIdAtom)).toBe(b);
      }).pipe(Effect.provide(context));
    }).pipe(Effect.scoped),
  );
});
