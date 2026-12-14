import { type HydrationScheduler, withHydrationSlot } from "@goat2/client-runtime/connection";
import { Persistence } from "@goat2/client-runtime/platform";
import type { EnvironmentId, OrchestrationV2ShellSnapshot } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";

/**
 * Reads one sleeping machine's cached shell through the hydration slot: the viewed machine
 * decodes at once, the others one at a time, so many paired machines never decode in one frame.
 * A failed read keeps the snapshot loaded earlier.
 */
export function loadCachedShellSnapshot(
  environmentId: EnvironmentId,
  loaded: Map<EnvironmentId, OrchestrationV2ShellSnapshot>,
  scheduler?: HydrationScheduler,
  current: () => boolean = () => true,
): Effect.Effect<OrchestrationV2ShellSnapshot | null, never, Persistence.EnvironmentCacheStore> {
  return Effect.flatMap(Persistence.EnvironmentCacheStore, (store) =>
    store.loadShell(environmentId),
  ).pipe(
    withHydrationSlot(environmentId, "sleeping", scheduler),
    Effect.map((option) => {
      if (!current()) return null;
      const snapshot = Option.getOrNull(option);
      if (snapshot !== null) loaded.set(environmentId, snapshot);
      return snapshot;
    }),
    Effect.catch(() =>
      Effect.succeed<OrchestrationV2ShellSnapshot | null>(current() ? loaded.get(environmentId) ?? null : null),
    ),
  );
}

