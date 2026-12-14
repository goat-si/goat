import { EnvironmentQueryStore } from "@goat2/client-runtime/state/query-persistence";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import * as Option from "effect/Option";
import { displayStore } from "../persistence/pairedDisplayCache";
import { MobileDatabase } from "../persistence/mobile-database";

export const layer = Layer.effect(
  EnvironmentQueryStore,
  Effect.gen(function* () {
    const database = yield* MobileDatabase;
    return {
      // v1 had no pairing proof. Refill from the host rather than adopting another account's data.
      load: (environmentId, key) =>
        database.loadCache(environmentId, "pull-request", `v2:${key}`).pipe(
          Effect.flatMap((stored) => {
            const cache = displayStore;
            if (Option.isNone(stored) || !cache) return Effect.succeedNone;
            return Effect.tryPromise(() => cache.unpack(environmentId, key, stored.value))
              .pipe(Effect.map(Option.fromNullishOr));
          }),
          Effect.catch(() => Effect.succeedNone),
        ),
      save: (environmentId, key, payload) =>
        Effect.tryPromise(async () => displayStore?.pack(environmentId, key, payload)).pipe(
          Effect.flatMap((sealed) => sealed
            ? database.saveCache(environmentId, "pull-request", `v2:${key}`, 2, sealed)
            : Effect.void),
          Effect.catch(() => Effect.logWarning("Offline query database save failed")),
        ),
    } satisfies NonNullable<typeof EnvironmentQueryStore.Service>;
  }),
);
