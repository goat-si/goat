import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { Atom } from "effect/reactivity";

import * as MobileDatabase from "../persistence/mobile-database";
import { clearDisplayData } from "../persistence/pairedDisplayCache";
import { clearConversationCache } from "../connection/conversation-cache";
import { clearPenDirectAddrs } from "../connection/penDirectAddrs";
import { projectFaviconDatabaseCache } from "../lib/projectFaviconDatabaseCache";
import * as Runtime from "../lib/runtime";

export interface EnvironmentClientCacheSummary {
  readonly environmentId: EnvironmentId;
  readonly recordCount: number;
  readonly payloadBytes: number;
  readonly kinds: Readonly<Partial<Record<MobileDatabase.ClientCacheKind, number>>>;
}

export interface ClientCacheSummary {
  readonly recordCount: number;
  readonly payloadBytes: number;
  readonly environments: ReadonlyArray<EnvironmentClientCacheSummary>;
}

export type ClientCacheClearScope =
  | { readonly type: "all" }
  | { readonly type: "environment"; readonly environmentId: EnvironmentId };

function aggregateCacheSummary(
  rows: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly kind: MobileDatabase.ClientCacheKind;
    readonly recordCount: number;
    readonly payloadBytes: number;
  }>,
): ClientCacheSummary {
  const environments = new Map<EnvironmentId, EnvironmentClientCacheSummary>();
  let recordCount = 0;
  let payloadBytes = 0;

  for (const row of rows) {
    recordCount += row.recordCount;
    payloadBytes += row.payloadBytes;
    const current = environments.get(row.environmentId) ?? {
      environmentId: row.environmentId,
      recordCount: 0,
      payloadBytes: 0,
      kinds: {},
    };
    environments.set(row.environmentId, {
      environmentId: row.environmentId,
      recordCount: current.recordCount + row.recordCount,
      payloadBytes: current.payloadBytes + row.payloadBytes,
      kinds: { ...current.kinds, [row.kind]: row.recordCount },
    });
  }

  return {
    recordCount,
    payloadBytes,
    environments: [...environments.values()],
  };
}

const clientCacheRuntime = Atom.runtime(
  Object.hasOwn(Runtime, "bootLayer") ? Runtime.bootLayer : Runtime.layer,
);

export const clientCacheSummaryAtom = clientCacheRuntime
  .atom(
    MobileDatabase.MobileDatabase.pipe(
      Effect.flatMap((database) => database.inspectCaches),
      Effect.map(aggregateCacheSummary),
    ),
  )
  .pipe(Atom.withLabel("mobile:client-cache:summary"));

/** Clears one environment's caches or all of them, then gives the freed space back to the phone. */
export const clearClientCaches = (scope: ClientCacheClearScope) =>
  Effect.promise(() =>
    scope.type === "all"
      ? projectFaviconDatabaseCache.clearAll()
      : projectFaviconDatabaseCache.clearEnvironment(scope.environmentId),
  ).pipe(
    Effect.tap(() => Effect.sync(() => clearDisplayData(scope.type === "all" ? undefined : scope.environmentId))),
    Effect.andThen(MobileDatabase.MobileDatabase),
    Effect.flatMap((database) =>
      (scope.type === "all"
        ? database.clearAllCaches
        : database.clearEnvironmentCache(scope.environmentId)
      ).pipe(
        // Deleted rows only free pages inside the file. The clear already succeeded, so a VACUUM
        // that cannot run now (another write holds the database) leaves the file its old size.
        Effect.andThen(
          (database.reclaimSpace ?? Effect.void).pipe(
            Effect.catch((cause) =>
              Effect.logWarning("Could not reclaim the space of cleared caches.", { cause }),
            ),
          ),
        ),
      ),
    ),
    // Clearing everything also drops the direct addresses paired nodes told this phone (they are a cache too).
    Effect.andThen(() =>
      scope.type === "all"
        ? Effect.tryPromise(() => clearPenDirectAddrs()).pipe(
            Effect.catch((cause) =>
              Effect.logWarning("Could not clear the Pen direct addresses.", { cause }),
            ),
          )
        : Effect.void,
    ),
    // The conversation cache holds thread baselines too.
    Effect.andThen(() =>
      Effect.tryPromise(() => clearConversationCache(scope)).pipe(
        Effect.catch((cause) =>
          Effect.logWarning("Could not clear the conversation cache.", { cause }),
        ),
      ),
    ),
  );

export const clearClientCacheAtom = clientCacheRuntime
  .fn((scope: ClientCacheClearScope, get) =>
    clearClientCaches(scope).pipe(
      Effect.tap(() =>
        Effect.sync(() => {
          get.refresh(clientCacheSummaryAtom);
        }),
      ),
    ),
  )
  .pipe(Atom.withLabel("mobile:client-cache:clear"));
