import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { createKeychainReadCache } from "./keychain-read-cache";
import { secureStore, subscribeSecureStoreChange } from "./namespaced-secure-store";
import type { AsyncKeyValueStore } from "./simulator-keychain-fallback";

const MobileSecureStorageOperation = Schema.Literals(["read", "write", "delete"]);

export class MobileSecureStorageError extends Schema.TaggedError<MobileSecureStorageError>()(
  "MobileSecureStorageError",
  {
    operation: MobileSecureStorageOperation,
    key: Schema.String,
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return `Mobile secure storage operation ${this.operation} failed for key ${this.key}.`;
  }
}

export class MobileSecureStorage extends Context.Service<
  MobileSecureStorage,
  {
    readonly getItem: (key: string) => Effect.Effect<string | null, MobileSecureStorageError>;
    readonly setItem: (key: string, value: string) => Effect.Effect<void, MobileSecureStorageError>;
    readonly removeItem: (key: string) => Effect.Effect<void, MobileSecureStorageError>;
  }
>()("@goat/mobile/persistence/MobileSecureStorage") {}

function makeFromStore(store: AsyncKeyValueStore): MobileSecureStorage["Service"] {
  return MobileSecureStorage.of({
    getItem: Effect.fn("MobileSecureStorage.getItem")((key) =>
      Effect.tryPromise({
        try: () => store.getItem(key),
        catch: (cause) => new MobileSecureStorageError({ operation: "read", key, cause }),
      }),
    ),
    setItem: Effect.fn("MobileSecureStorage.setItem")((key, value) =>
      Effect.tryPromise({
        try: () => store.setItem(key, value),
        catch: (cause) => new MobileSecureStorageError({ operation: "write", key, cause }),
      }),
    ),
    removeItem: Effect.fn("MobileSecureStorage.removeItem")((key) =>
      Effect.tryPromise({
        try: () => store.removeItem(key),
        catch: (cause) => new MobileSecureStorageError({ operation: "delete", key, cause }),
      }),
    ),
  });
}

export const make = makeFromStore(secureStore);

const appSecureStorages = new WeakSet<MobileSecureStorage["Service"]>([make]);

/** True when `service` is backed by the app's canonical `secureStore` (cached or uncached). */
export function isAppSecureStorage(service: MobileSecureStorage["Service"]): boolean {
  return appSecureStorages.has(service);
}

/**
 * Fail-closed allowlist of non-credential keys that may be retained in memory across reads.
 * All credential/secret/token keys (sharded credentials, DPoP tokens, phone identity, home token,
 * saved connections) coalesce concurrent in-flight reads only and are never retained across re-lock.
 */
const CACHEABLE_NON_CREDENTIAL_KEYS: ReadonlySet<string> = new Set([
  "goat.preferences",
  "goat.preferences.fallback",
  "goat.agent-awareness.device-id",
  "goat.analytics.device-id",
  "goat.agent-awareness.registration",
  "goat.recent-thread-shortcuts",
]);

const makeCached = Effect.acquireRelease(
  Effect.sync(() => {
    const cachedStore = createKeychainReadCache(secureStore, {
      shouldCacheValue: (key) => CACHEABLE_NON_CREDENTIAL_KEYS.has(key),
    });
    const unsubscribe = subscribeSecureStoreChange((key) => {
      if (key === null) cachedStore.clear();
      else cachedStore.invalidate(key);
    });
    const service = makeFromStore(cachedStore);
    appSecureStorages.add(service);
    return { service, cachedStore, unsubscribe };
  }),
  ({ cachedStore, unsubscribe }) =>
    Effect.sync(() => {
      unsubscribe();
      cachedStore.clear();
    }),
).pipe(Effect.map(({ service }) => service));

export const layer = Layer.effect(MobileSecureStorage, makeCached);
