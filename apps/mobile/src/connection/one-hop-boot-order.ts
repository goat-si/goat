import { Persistence } from "@goat2/client-runtime/platform";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import {
  MOBILE_ONE_HOP_DEMAND_ENABLED,
  bootEntryHostId,
  orderTargetsForEntryHost,
} from "./one-hop-demand";
import { readLastActiveEntryHostSync } from "./one-hop-demand-instance";
import { HubEnvironmentStore } from "./storage";

/**
 * The saved-target store as the connection registry sees it: the entry host's routes first.
 * The registry's boot dial runs before mobile sets any demand and reaches the first saved
 * machine, so this makes that one dial the entry host. Only the registry gets this view;
 * every other reader of the catalog keeps the stored order.
 */
export function entryHostFirstTargetStoreLayer(
  options: {
    readonly enabled?: boolean;
    readonly readLastActiveEntry?: () => ReturnType<typeof readLastActiveEntryHostSync>;
  } = {},
) {
  const enabled = options.enabled ?? MOBILE_ONE_HOP_DEMAND_ENABLED;
  const readLastActiveEntry = options.readLastActiveEntry ?? (() => readLastActiveEntryHostSync());
  return Layer.effect(
    Persistence.ConnectionTargetStore,
    Effect.gen(function* () {
      const store = yield* Persistence.ConnectionTargetStore;
      const hubs = yield* HubEnvironmentStore;
      if (!enabled) return store;
      return Persistence.ConnectionTargetStore.of({
        ...store,
        list: Effect.gen(function* () {
          const targets = yield* store.list;
          const disabled = yield* store.listDisabled;
          // An unreadable hub only loses the boot hint; the 1-hop loop still settles on one host.
          const hub = yield* hubs.readHub.pipe(Effect.orElseSucceed(() => null));
          return orderTargetsForEntryHost(
            targets,
            bootEntryHostId(disabled, hub, readLastActiveEntry()),
          );
        }),
      });
    }),
  );
}
