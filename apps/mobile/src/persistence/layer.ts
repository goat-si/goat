import * as Layer from "effect/Layer";

import * as PullRequestCacheStore from "../connection/pull-request-cache-store";
import * as EnvironmentCacheStore from "../connection/environment-cache-store";
import * as MobileDatabase from "./mobile-database";
import * as MobilePreferences from "./mobile-preferences";
import * as MobileSecureStorage from "./mobile-secure-storage";
import * as MobileStorage from "./mobile-storage";

/** Keychain-backed storage only (no SQLite open/migration). */
export const secureLayer = Layer.provideMerge(MobileStorage.layer, MobileSecureStorage.layer);

/** Boot-critical persistence: database + preferences, sharing secureLayer when provided. */
export const bootLayer = MobilePreferences.layer.pipe(
  Layer.provideMerge(MobileDatabase.layer),
);

/** Heavy SQLite cache stores (environment shells & pull requests) provided on top of MobileDatabase. */
export const cacheLayer = Layer.mergeAll(
  EnvironmentCacheStore.layer,
  PullRequestCacheStore.layer,
);

const layerBootFull = bootLayer.pipe(Layer.provideMerge(secureLayer));

export const layer = cacheLayer.pipe(Layer.provideMerge(layerBootFull));
