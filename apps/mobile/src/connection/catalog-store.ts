import { TokenStore } from "@goat2/client-runtime/authorization";
import { ConnectionTransientError } from "@goat2/client-runtime/connection";
import {
  decodeConnectionCatalogStorage,
  encodeConnectionCatalogStorage,
  isFutureConnectionCatalog,
  removeConnectionFromCatalog,
  StoredConnectionCredential,
  type ConnectionCatalogDocument as ConnectionCatalogDocumentType,
  EMPTY_CONNECTION_CATALOG_DOCUMENT,
} from "@goat2/client-runtime/platform";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Semaphore from "effect/Semaphore";

import {
  CATALOG_METADATA_KEY,
  defaultHotShellKvStore,
  isDurableHotShellStorageAvailable,
  isRustHotShellBackendActive,
  readStoredHubEnvironmentIdSync,
  waitForRustHotShellReady,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";
import * as MobileSecureStorage from "../persistence/mobile-secure-storage";
import { secureStore } from "../persistence/namespaced-secure-store";
import { migrateLegacyConnectionCatalog } from "./migration";
import { penMachineRecords, penMachineTarget } from "./penMachines";
import { penPairingRecords, serialized } from "./penSecureItems";

export { CATALOG_METADATA_KEY, readStoredHubEnvironmentIdSync };
export const CONNECTION_CATALOG_KEY = "goat.connection-catalog.v1";
export const LEGACY_CONNECTIONS_KEY = "goat.connections";
export const SHARDED_PHONE_IDENTITY_KEY = "goat.secret.phone-identity.v1";
export const SHARDED_HOME_TOKEN_KEY = "goat.secret.home-token.v1";
export const SHARDED_CREDENTIAL_KEY_PREFIX = "goat.secret.cred.";
export const SHARDED_DPOP_TOKEN_KEY_PREFIX = "goat.secret.dpop.";

const StoredCredentialJson = Schema.fromJsonString(StoredConnectionCredential);
const decodeStoredCredential = Schema.decodeUnknownEffect(StoredCredentialJson);
const encodeStoredCredential = Schema.encodeEffect(StoredCredentialJson);

const RemoteDpopTokenJson = Schema.fromJsonString(TokenStore.RemoteDpopAccessToken);
const decodeRemoteDpopToken = Schema.decodeUnknownEffect(RemoteDpopTokenJson);
const encodeRemoteDpopToken = Schema.encodeEffect(RemoteDpopTokenJson);

interface LocalCatalogMetadataEnvelope {
  readonly schemaVersion: 2;
  readonly metadataDocumentRaw: string;
  readonly credentialIds: ReadonlyArray<string>;
  readonly remoteDpopEnvironmentIds: ReadonlyArray<string>;
  readonly lastSeenByEnvironmentId: Readonly<Record<string, number>>;
}

function encodeSecureKeySegment(raw: string): string {
  return raw.replace(/[^A-Za-z0-9._-]/g, (char) => {
    const code = char.codePointAt(0) ?? 0;
    return `_${code.toString(16)}_`;
  });
}

export function shardedCredentialKey(connectionId: string): string {
  return `${SHARDED_CREDENTIAL_KEY_PREFIX}${encodeSecureKeySegment(connectionId)}`;
}

export function shardedRemoteDpopTokenKey(environmentId: string): string {
  return `${SHARDED_DPOP_TOKEN_KEY_PREFIX}${encodeSecureKeySegment(environmentId)}`;
}

function catalogError(operation: string, cause: unknown) {
  return new ConnectionTransientError({
    reason: "remote-unavailable",
    detail: `Could not ${operation} the local connection catalog: ${String(cause)}`,
  });
}

const decodeCatalog = Effect.fn("mobile.connectionStorage.decodeCatalog")(function* (raw: string) {
  return yield* decodeConnectionCatalogStorage(raw).pipe(
    Effect.mapError((cause) => catalogError("decode", cause)),
  );
});

const encodeCatalog = Effect.fn("mobile.connectionStorage.encodeCatalog")(function* (
  catalog: ConnectionCatalogDocumentType,
) {
  return yield* encodeConnectionCatalogStorage(catalog).pipe(
    Effect.mapError((cause) => catalogError("encode", cause)),
  );
});

function stripSecrets(document: ConnectionCatalogDocumentType): ConnectionCatalogDocumentType {
  return {
    ...document,
    credentials: [],
    remoteDpopTokens: [],
  };
}

function isTestRuntime(): boolean {
  return (
    typeof process !== "undefined" &&
    Boolean(process.env?.VITEST || process.env?.NODE_ENV === "test")
  );
}

function parseMetadataEnvelope(raw: string): LocalCatalogMetadataEnvelope | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
  const record = parsed as Record<string, unknown>;
  if (
    record.schemaVersion !== 2 ||
    typeof record.metadataDocumentRaw !== "string" ||
    !Array.isArray(record.credentialIds) ||
    !record.credentialIds.every((id) => typeof id === "string") ||
    !Array.isArray(record.remoteDpopEnvironmentIds) ||
    !record.remoteDpopEnvironmentIds.every((id) => typeof id === "string") ||
    typeof record.lastSeenByEnvironmentId !== "object" ||
    record.lastSeenByEnvironmentId === null ||
    Array.isArray(record.lastSeenByEnvironmentId)
  ) {
    return null;
  }
  return record as unknown as LocalCatalogMetadataEnvelope;
}

function credentialsByConnectionId(
  entries: ReadonlyArray<StoredConnectionCredential>,
): Map<string, StoredConnectionCredential> {
  const map = new Map<string, StoredConnectionCredential>();
  for (const entry of entries) {
    map.set(entry.connectionId, entry);
  }
  return map;
}

function dpopTokensByEnvironmentId(
  entries: ReadonlyArray<TokenStore.RemoteDpopAccessToken>,
): Map<string, TokenStore.RemoteDpopAccessToken> {
  const map = new Map<string, TokenStore.RemoteDpopAccessToken>();
  for (const entry of entries) {
    map.set(entry.environmentId, entry);
  }
  return map;
}

function sameJsonValue(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (typeof left !== typeof right || left === null || right === null) return false;
  if (Array.isArray(left) && Array.isArray(right)) {
    return (
      left.length === right.length &&
      left.every((item, index) => sameJsonValue(item, right[index]))
    );
  }
  if (typeof left === "object" && typeof right === "object") {
    const leftObj = left as Record<string, unknown>;
    const rightObj = right as Record<string, unknown>;
    const leftKeys = Object.keys(leftObj);
    const rightKeys = Object.keys(rightObj);
    if (leftKeys.length !== rightKeys.length) return false;
    return leftKeys.every(
      (key) => Object.hasOwn(rightObj, key) && sameJsonValue(leftObj[key], rightObj[key]),
    );
  }
  return false;
}

function metadataChanged(
  previous: ConnectionCatalogDocumentType,
  next: ConnectionCatalogDocumentType,
): boolean {
  return (
    previous.hub?.environmentId !== next.hub?.environmentId ||
    !sameJsonValue(previous.targets, next.targets) ||
    !sameJsonValue(previous.profiles, next.profiles) ||
    !sameJsonValue(previous.githubRoutingPermissions ?? [], next.githubRoutingPermissions ?? []) ||
    !sameJsonValue(previous.disabledEnvironmentIds, next.disabledEnvironmentIds) ||
    !sameJsonValue(
      previous.credentials.map((entry) => entry.connectionId),
      next.credentials.map((entry) => entry.connectionId),
    ) ||
    !sameJsonValue(
      previous.remoteDpopTokens.map((entry) => entry.environmentId),
      next.remoteDpopTokens.map((entry) => entry.environmentId),
    )
  );
}

export interface CatalogStore {
  readonly read: Effect.Effect<ConnectionCatalogDocumentType, ConnectionTransientError>;
  readonly removeConnection: (environmentId: EnvironmentId) => Effect.Effect<void, ConnectionTransientError>;
  readonly update: (
    transform: (catalog: ConnectionCatalogDocumentType) => ConnectionCatalogDocumentType,
  ) => Effect.Effect<void, ConnectionTransientError>;
  readonly readPhoneIdentity: Effect.Effect<string | null, ConnectionTransientError>;
  readonly writePhoneIdentity: (identity: string) => Effect.Effect<void, ConnectionTransientError>;
  readonly deletePhoneIdentity: Effect.Effect<void, ConnectionTransientError>;
  readonly readHomeToken: Effect.Effect<string | null, ConnectionTransientError>;
  readonly writeHomeToken: (token: string) => Effect.Effect<void, ConnectionTransientError>;
  readonly deleteHomeToken: Effect.Effect<void, ConnectionTransientError>;
  readonly readMachineLastSeen: (environmentId: string) => number | null;
  readonly updateMachineLastSeen: (environmentId: string, lastSeenMs: number) => void;
}

export interface MakeCatalogStoreOptions {
  readonly localStore?: HotShellKvStore;
}

export const make = Effect.fn("mobile.connectionStorage.makeCatalogStore")(function* (
  options?: MakeCatalogStoreOptions,
) {
  const storage = yield* MobileSecureStorage.MobileSecureStorage;
  const usingDefaultLocalStore = options?.localStore === undefined;
  const localStore = options?.localStore ?? defaultHotShellKvStore;

  const requireDurableLocalStore = Effect.fn("mobile.connectionStorage.requireDurableLocalStore")(
    function* () {
      if (usingDefaultLocalStore) {
        // Ensure any one-time legacy `goat-hot-shell.db` -> Rust `kv_entries` import and L0
        // hydration have settled so steady-state catalog reads/writes hit Rust SQLite directly.
        yield* Effect.promise(() => waitForRustHotShellReady());
      }
      if (
        usingDefaultLocalStore &&
        !isTestRuntime() &&
        !isDurableHotShellStorageAvailable() &&
        !isRustHotShellBackendActive()
      ) {
        return yield* catalogError(
          "open",
          "Durable local catalog storage is unavailable; refusing ephemeral in-memory fallback.",
        );
      }
    },
  );

  const readLocalMetadataRaw = Effect.fn("mobile.connectionStorage.readLocalMetadataRaw")(
    function* () {
      if (localStore.getStringAsync !== undefined) {
        const readAsync = localStore.getStringAsync;
        return yield* Effect.tryPromise({
          try: () => readAsync(CATALOG_METADATA_KEY),
          catch: (cause) => catalogError("load", cause),
        });
      }
      return yield* Effect.try({
        try: () => localStore.getStringSync(CATALOG_METADATA_KEY),
        catch: (cause) => catalogError("load", cause),
      });
    },
  );

  const writeLocalMetadataRaw = Effect.fn("mobile.connectionStorage.writeLocalMetadataRaw")(
    function* (encoded: string) {
      if (localStore.setStringAsync !== undefined) {
        const writeAsync = localStore.setStringAsync;
        yield* Effect.tryPromise({
          try: () => writeAsync(CATALOG_METADATA_KEY, encoded),
          catch: (cause) => catalogError("save", cause),
        });
        return;
      }
      if (localStore.flushBatchAsync !== undefined) {
        const flushAsync = localStore.flushBatchAsync;
        yield* Effect.tryPromise({
          try: () => flushAsync([[CATALOG_METADATA_KEY, encoded]]),
          catch: (cause) => catalogError("save", cause),
        });
        return;
      }
      yield* Effect.try({
        try: () => {
          localStore.setStringSync(CATALOG_METADATA_KEY, encoded);
        },
        catch: (cause) => catalogError("save", cause),
      });
    },
  );

  const getItem = (key: string) =>
    storage.getItem(key).pipe(Effect.mapError((cause) => catalogError("load", cause)));
  const setItem = (key: string, value: string) =>
    storage.setItem(key, value).pipe(Effect.mapError((cause) => catalogError("save", cause)));
  const deleteItem = (key: string) =>
    storage.removeItem(key).pipe(Effect.mapError((cause) => catalogError("delete", cause)));
  const penItems = MobileSecureStorage.isAppSecureStorage(storage) ? secureStore : {
    getItem: (key: string) => Effect.runPromise(getItem(key)),
    setItem: (key: string, value: string) => Effect.runPromise(setItem(key, value)),
    removeItem: (key: string) => Effect.runPromise(deleteItem(key)),
  };
  const machines = penMachineRecords(penItems);

  const state = yield* Ref.make<Option.Option<ConnectionCatalogDocumentType>>(Option.none());
  const catalogLock = yield* Semaphore.make(1);
  const perSecretKeyLocks = new Map<string, Semaphore.Semaphore>();
  let lastSeenMap: Record<string, number> = {};

  const withSecretKeyLock = <A, E>(
    secretKey: string,
    effect: Effect.Effect<A, E>,
  ): Effect.Effect<A, E> =>
    Effect.suspend(() => {
      let keyLock = perSecretKeyLocks.get(secretKey);
      if (keyLock === undefined) {
        keyLock = Semaphore.makeUnsafe(1);
        perSecretKeyLocks.set(secretKey, keyLock);
      }
      return keyLock.withPermits(1)(effect);
    });

  const persistLocalMetadata = Effect.fn("mobile.connectionStorage.persistLocalMetadata")(function* (
    catalog: ConnectionCatalogDocumentType,
  ) {
    const metadataDocumentRaw = yield* encodeCatalog(stripSecrets(catalog));
    const envelope: LocalCatalogMetadataEnvelope = {
      schemaVersion: 2,
      metadataDocumentRaw,
      credentialIds: catalog.credentials.map((entry) => entry.connectionId),
      remoteDpopEnvironmentIds: catalog.remoteDpopTokens.map((entry) => entry.environmentId),
      lastSeenByEnvironmentId: { ...lastSeenMap },
    };
    yield* writeLocalMetadataRaw(JSON.stringify(envelope));
  });

  const persistAllShardedSecrets = Effect.fn("mobile.connectionStorage.persistAllShardedSecrets")(
    function* (catalog: ConnectionCatalogDocumentType) {
      yield* Effect.forEach(
        catalog.credentials,
        (entry) =>
          Effect.gen(function* () {
            const key = shardedCredentialKey(entry.connectionId);
            const encoded = yield* encodeStoredCredential(entry).pipe(
              Effect.mapError((cause) => catalogError("encode", cause)),
            );
            yield* withSecretKeyLock(key, setItem(key, encoded));
          }),
        { concurrency: "unbounded" },
      );
      yield* Effect.forEach(
        catalog.remoteDpopTokens,
        (token) =>
          Effect.gen(function* () {
            const key = shardedRemoteDpopTokenKey(token.environmentId);
            const encoded = yield* encodeRemoteDpopToken(token).pipe(
              Effect.mapError((cause) => catalogError("encode", cause)),
            );
            yield* withSecretKeyLock(key, setItem(key, encoded));
          }),
        { concurrency: "unbounded" },
      );
    },
  );

  const loadShardedSecrets = Effect.fn("mobile.connectionStorage.loadShardedSecrets")(function* (
    credentialIds: ReadonlyArray<string>,
    remoteDpopEnvironmentIds: ReadonlyArray<string>,
  ) {
    const loadedCredentials = yield* Effect.forEach(
      credentialIds,
      (connectionId) =>
        Effect.gen(function* () {
          const raw = yield* getItem(shardedCredentialKey(connectionId));
          if (raw === null || raw.trim() === "") return null;
          return yield* decodeStoredCredential(raw).pipe(
            Effect.catch((error) =>
              Effect.logWarning("Discarding corrupt sharded mobile credential", {
                connectionId,
                error: String(error),
              }).pipe(
                Effect.andThen(deleteItem(shardedCredentialKey(connectionId))),
                Effect.as(null),
              ),
            ),
          );
        }),
      { concurrency: "unbounded" },
    );

    const loadedDpopTokens = yield* Effect.forEach(
      remoteDpopEnvironmentIds,
      (environmentId) =>
        Effect.gen(function* () {
          const raw = yield* getItem(shardedRemoteDpopTokenKey(environmentId));
          if (raw === null || raw.trim() === "") return null;
          return yield* decodeRemoteDpopToken(raw).pipe(
            Effect.catch((error) =>
              Effect.logWarning("Discarding corrupt sharded mobile DPoP token", {
                environmentId,
                error: String(error),
              }).pipe(
                Effect.andThen(deleteItem(shardedRemoteDpopTokenKey(environmentId))),
                Effect.as(null),
              ),
            ),
          );
        }),
      { concurrency: "unbounded" },
    );

    return {
      credentials: loadedCredentials.filter(
        (entry): entry is StoredConnectionCredential => entry !== null,
      ),
      remoteDpopTokens: loadedDpopTokens.filter(
        (entry): entry is TokenStore.RemoteDpopAccessToken => entry !== null,
      ),
    };
  });

  const loadLegacyConnections = Effect.fn("mobile.connectionStorage.loadLegacyConnections")(
    function* () {
      const legacyRaw = yield* getItem(LEGACY_CONNECTIONS_KEY);
      const catalog =
        legacyRaw === null || legacyRaw.trim() === ""
          ? EMPTY_CONNECTION_CATALOG_DOCUMENT
          : yield* migrateLegacyConnectionCatalog(legacyRaw).pipe(
              Effect.mapError((cause) => catalogError("migrate", cause)),
              Effect.catch((error) =>
                Effect.logWarning("Discarding corrupt legacy mobile connections", error).pipe(
                  Effect.as(EMPTY_CONNECTION_CATALOG_DOCUMENT),
                ),
              ),
            );
      if (legacyRaw !== null && legacyRaw.trim() !== "") {
        yield* persistAllShardedSecrets(catalog);
        yield* persistLocalMetadata(catalog);
      }
      return catalog;
    },
  );

  const restorePenTargets = Effect.fn("mobile.connectionStorage.restorePenTargets")(function* (
    catalog: ConnectionCatalogDocumentType,
  ) {
    const targets = yield* Effect.tryPromise({
      try: async () =>
        (await machines.list()).flatMap((machine) => {
          if (!machine.environmentId || !machine.label?.trim() || machine.refusedAt !== undefined) {
            return [];
          }
          const target = penMachineTarget(machine, machine.environmentId, machine.label);
          const alreadyRegistered = catalog.targets.some(
            (entry) => entry._tag === "Goat2PenConnectionTarget" && entry.nodeId === target.nodeId,
          );
          return alreadyRegistered ? [] : [target];
        }),
      catch: () => catalogError("restore Pen machines in", "Could not read paired machines."),
    }).pipe(
      Effect.catch(() =>
        Effect.logWarning("Could not restore paired machines into the mobile catalog.").pipe(
          Effect.as([]),
        ),
      ),
    );
    if (targets.length === 0) return catalog;
    const recovered = { ...catalog, targets: [...catalog.targets, ...targets] };
    yield* persistLocalMetadata(recovered);
    return recovered;
  });

  const loadUnlocked = Effect.fn("mobile.connectionStorage.loadCatalog")(function* () {
    yield* requireDurableLocalStore();
    const cached = yield* Ref.get(state);
    if (Option.isSome(cached)) {
      return cached.value;
    }

    const localMetaRaw = yield* readLocalMetadataRaw();
    if (localMetaRaw !== null && localMetaRaw.trim() !== "") {
      const localEnvelope = parseMetadataEnvelope(localMetaRaw);
      if (localEnvelope === null) {
        return yield* catalogError(
          "decode",
          "Local catalog metadata is undecodable or requires a newer client.",
        );
      }
      if (isFutureConnectionCatalog(localEnvelope.metadataDocumentRaw)) {
        return yield* catalogError("decode", "This catalog requires a newer client.");
      }
      const baseCatalog = yield* decodeCatalog(localEnvelope.metadataDocumentRaw);
      lastSeenMap = { ...localEnvelope.lastSeenByEnvironmentId };
      const secrets = yield* loadShardedSecrets(
        localEnvelope.credentialIds,
        localEnvelope.remoteDpopEnvironmentIds,
      );
      const catalog: ConnectionCatalogDocumentType = {
        ...baseCatalog,
        credentials: secrets.credentials,
        remoteDpopTokens: secrets.remoteDpopTokens,
      };
      yield* Ref.set(state, Option.some(catalog));
      return catalog;
    }

    // Backward-compatible migration from monolithic goat.connection-catalog.v1 blob.
    // Retain CONNECTION_CATALOG_KEY intact after sharding for downgrade/rollback safety.
    const raw = yield* getItem(CONNECTION_CATALOG_KEY);
    let catalog: ConnectionCatalogDocumentType;
    if (raw !== null && raw.trim() !== "") {
      if (isFutureConnectionCatalog(raw)) {
        return yield* catalogError("decode", "This catalog requires a newer client.");
      }
      const decoded = yield* decodeCatalog(raw).pipe(
        Effect.map(Option.some),
        Effect.catch((error) =>
          Effect.logWarning("Discarding corrupt mobile connection catalog", error).pipe(
            Effect.andThen(deleteItem(CONNECTION_CATALOG_KEY)),
            Effect.as(Option.none<ConnectionCatalogDocumentType>()),
          ),
        ),
      );
      if (Option.isSome(decoded)) {
        catalog = decoded.value;
        yield* persistAllShardedSecrets(catalog);
        yield* persistLocalMetadata(catalog);
      } else {
        catalog = yield* loadLegacyConnections();
      }
    } else {
      catalog = yield* loadLegacyConnections();
    }

    // On iOS the Keychain can survive the loss of app-local catalog metadata.
    // Once a local catalog exists it is authoritative, including deliberate removals.
    catalog = yield* restorePenTargets(catalog);
    yield* Ref.set(state, Option.some(catalog));
    return catalog;
  });

  const ensureLoaded = Effect.gen(function* () {
    yield* requireDurableLocalStore();
    const cached = yield* Ref.get(state);
    if (Option.isSome(cached)) {
      return cached.value;
    }
    return yield* catalogLock.withPermits(1)(loadUnlocked());
  });

  const syncCredentialShards = Effect.fn("mobile.connectionStorage.syncCredentialShards")(
    function* (
      previous: ReadonlyArray<StoredConnectionCredential>,
      next: ReadonlyArray<StoredConnectionCredential>,
    ) {
      const prevMap = credentialsByConnectionId(previous);
      const nextMap = credentialsByConnectionId(next);

      const writes: Array<StoredConnectionCredential> = [];
      for (const [connectionId, entry] of nextMap) {
        const existing = prevMap.get(connectionId);
        if (existing === undefined || !sameJsonValue(existing, entry)) {
          writes.push(entry);
        }
      }
      const removals: Array<string> = [];
      for (const connectionId of prevMap.keys()) {
        if (!nextMap.has(connectionId)) {
          removals.push(connectionId);
        }
      }

      if (writes.length > 0) {
        yield* Effect.forEach(
          writes,
          (entry) =>
            Effect.gen(function* () {
              const key = shardedCredentialKey(entry.connectionId);
              const encoded = yield* encodeStoredCredential(entry).pipe(
                Effect.mapError((cause) => catalogError("encode", cause)),
              );
              yield* withSecretKeyLock(key, setItem(key, encoded));
            }),
          { concurrency: "unbounded" },
        );
      }
      if (removals.length > 0) {
        yield* Effect.forEach(
          removals,
          (connectionId) => {
            const key = shardedCredentialKey(connectionId);
            return withSecretKeyLock(key, deleteItem(key));
          },
          { concurrency: "unbounded" },
        );
      }
    },
  );

  const syncDpopShards = Effect.fn("mobile.connectionStorage.syncDpopShards")(function* (
    previous: ReadonlyArray<TokenStore.RemoteDpopAccessToken>,
    next: ReadonlyArray<TokenStore.RemoteDpopAccessToken>,
  ) {
    const prevMap = dpopTokensByEnvironmentId(previous);
    const nextMap = dpopTokensByEnvironmentId(next);

    const writes: Array<TokenStore.RemoteDpopAccessToken> = [];
    for (const [environmentId, token] of nextMap) {
      const existing = prevMap.get(environmentId);
      if (existing === undefined || !sameJsonValue(existing, token)) {
        writes.push(token);
      }
    }
    const removals: Array<string> = [];
    for (const environmentId of prevMap.keys()) {
      if (!nextMap.has(environmentId)) {
        removals.push(environmentId);
      }
    }

    if (writes.length > 0) {
      yield* Effect.forEach(
        writes,
        (token) =>
          Effect.gen(function* () {
            const key = shardedRemoteDpopTokenKey(token.environmentId);
            const encoded = yield* encodeRemoteDpopToken(token).pipe(
              Effect.mapError((cause) => catalogError("encode", cause)),
            );
            yield* withSecretKeyLock(key, setItem(key, encoded));
          }),
        { concurrency: "unbounded" },
      );
    }
    if (removals.length > 0) {
      yield* Effect.forEach(
        removals,
        (environmentId) => {
          const key = shardedRemoteDpopTokenKey(environmentId);
          return withSecretKeyLock(key, deleteItem(key));
        },
        { concurrency: "unbounded" },
      );
    }
  });

  const update = Effect.fn("mobile.connectionStorage.updateCatalog")(
    function* (
      transform: Parameters<CatalogStore["update"]>[0],
      removeEnvironmentId?: EnvironmentId,
    ) {
      yield* catalogLock.withPermits(1)(
        Effect.gen(function* () {
          yield* requireDurableLocalStore();
          const previous = yield* loadUnlocked();
          const next = transform(previous);

          const removed = previous.targets.find(
            (target) => target.environmentId === removeEnvironmentId,
          );
          if (removed?._tag === "Goat2PenConnectionTarget") {
            const { environmentId, nodeId } = removed;
            // The direct-address cache uses the secure machine record to resolve the environment.
            yield* Effect.tryPromise({
              try: async () => {
                const { forgetPenDirectAddrsForEnvironment } = await import("./penDirectAddrs");
                await forgetPenDirectAddrsForEnvironment(environmentId, penItems);
              },
              catch: () => catalogError("remove", "Could not clear the paired machine's address cache."),
            }).pipe(
              Effect.timeout(5_000),
              Effect.catch(() => Effect.logWarning("Could not clear Pen direct addresses.", { environmentId })),
            );
            // Remove both sources of recovery before the catalog forgets the connection.
            yield* Effect.tryPromise({
              try: async () => {
                await serialized(penItems, "pen-pairings", () => penPairingRecords(penItems).remove(nodeId));
                await serialized(penItems, "pen-machines", () => machines.remove(nodeId));
              },
              catch: () => catalogError("remove", "Could not forget the paired machine."),
            });
          }

          // Persist ONLY changed secret shards to Keychain (0 Keychain calls for route/profile/metadata updates).
          yield* syncCredentialShards(previous.credentials, next.credentials);
          yield* syncDpopShards(previous.remoteDpopTokens, next.remoteDpopTokens);

          // Persist non-secret roster/routes/profiles/hub to fast local storage without touching Keychain.
          const hasLocalMetadata = (yield* readLocalMetadataRaw()) !== null;
          if (metadataChanged(previous, next) || !hasLocalMetadata) {
            yield* persistLocalMetadata(next);
          }
          yield* Ref.set(state, Option.some(next));
        }),
      );
    },
  );

  const readPhoneIdentity = withSecretKeyLock(
    SHARDED_PHONE_IDENTITY_KEY,
    getItem(SHARDED_PHONE_IDENTITY_KEY),
  );
  const writePhoneIdentity = (identity: string) =>
    withSecretKeyLock(SHARDED_PHONE_IDENTITY_KEY, setItem(SHARDED_PHONE_IDENTITY_KEY, identity));
  const deletePhoneIdentity = withSecretKeyLock(
    SHARDED_PHONE_IDENTITY_KEY,
    deleteItem(SHARDED_PHONE_IDENTITY_KEY),
  );

  const readHomeToken = withSecretKeyLock(SHARDED_HOME_TOKEN_KEY, getItem(SHARDED_HOME_TOKEN_KEY));
  const writeHomeToken = (token: string) =>
    withSecretKeyLock(SHARDED_HOME_TOKEN_KEY, setItem(SHARDED_HOME_TOKEN_KEY, token));
  const deleteHomeToken = withSecretKeyLock(
    SHARDED_HOME_TOKEN_KEY,
    deleteItem(SHARDED_HOME_TOKEN_KEY),
  );

  const readMachineLastSeen = (environmentId: string): number | null => {
    const localMetaRaw = localStore.getStringSync(CATALOG_METADATA_KEY);
    if (localMetaRaw !== null) {
      const envelope = parseMetadataEnvelope(localMetaRaw);
      if (envelope !== null && typeof envelope.lastSeenByEnvironmentId[environmentId] === "number") {
        return envelope.lastSeenByEnvironmentId[environmentId];
      }
    }
    return lastSeenMap[environmentId] ?? null;
  };

  const updateMachineLastSeen = (environmentId: string, lastSeenMs: number): void => {
    lastSeenMap = { ...lastSeenMap, [environmentId]: Math.floor(lastSeenMs) };
    const localMetaRaw = localStore.getStringSync(CATALOG_METADATA_KEY);
    if (localMetaRaw === null) return;
    const envelope = parseMetadataEnvelope(localMetaRaw);
    if (envelope === null) return;
    localStore.setStringSync(
      CATALOG_METADATA_KEY,
      JSON.stringify({
        ...envelope,
        lastSeenByEnvironmentId: {
          ...envelope.lastSeenByEnvironmentId,
          [environmentId]: Math.floor(lastSeenMs),
        },
      } satisfies LocalCatalogMetadataEnvelope),
    );
  };

  return {
    read: ensureLoaded,
    update,
    removeConnection: (environmentId: EnvironmentId) =>
      update((document) => removeConnectionFromCatalog(document, environmentId), environmentId),
    readPhoneIdentity,
    writePhoneIdentity,
    deletePhoneIdentity,
    readHomeToken,
    writeHomeToken,
    deleteHomeToken,
    readMachineLastSeen,
    updateMachineLastSeen,
  } satisfies CatalogStore;
});
