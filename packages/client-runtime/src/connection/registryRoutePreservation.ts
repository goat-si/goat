import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Equal from "effect/Equal";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import type { ConnectionCatalogEntry } from "./catalog.ts";
import type { PreparedConnection, SupervisorConnectionState } from "./model.ts";
import { connectionRouteId, connectionRoutes } from "./routes.ts";
import type * as EnvironmentSupervisor from "./supervisor.ts";

/**
 * Returns true when an already-connected supervisor's active route is unchanged and keeps
 * its priority rank after a secondary/fallback route is registered, so the live session can
 * stay open and absorb the updated entry in-place.
 */
export function canPreserveConnectedActiveRoute(input: {
  readonly previous: ConnectionCatalogEntry;
  readonly next: ConnectionCatalogEntry;
  readonly state: SupervisorConnectionState;
  readonly prepared: Option.Option<PreparedConnection>;
  readonly registeredRouteId: string;
}): boolean {
  if (
    input.previous.enabled !== input.next.enabled ||
    input.previous.unsupportedReason !== input.next.unsupportedReason ||
    input.state.phase !== "connected" ||
    input.state.refusedRouteIds.includes(input.registeredRouteId) ||
    Option.isNone(input.prepared)
  ) {
    return false;
  }
  const activeRouteId = connectionRouteId(input.prepared.value.target);
  if (activeRouteId === input.registeredRouteId) return false;
  const prevRoutes = connectionRoutes(input.previous);
  const nextRoutes = connectionRoutes(input.next);
  const prevIndex = prevRoutes.findIndex(
    (candidate) => connectionRouteId(candidate.target) === activeRouteId,
  );
  const nextIndex = nextRoutes.findIndex(
    (candidate) => connectionRouteId(candidate.target) === activeRouteId,
  );
  return (
    prevIndex !== -1 &&
    nextIndex !== -1 &&
    nextIndex <= prevIndex &&
    Equal.equals(prevRoutes[prevIndex], nextRoutes[nextIndex])
  );
}

export const tryPreserveConnectedScope = Effect.fn("EnvironmentRegistry.tryPreserveConnectedScope")(
  function* <
    TScope extends {
      readonly entry: ConnectionCatalogEntry;
      readonly supervisor: EnvironmentSupervisor.EnvironmentSupervisor["Service"];
    },
  >(input: {
    readonly previous: ConnectionCatalogEntry | undefined;
    readonly entry: ConnectionCatalogEntry;
    readonly existingScope: TScope | undefined;
    readonly registeredRouteId: string | undefined;
    readonly serviceScopes: SubscriptionRef.SubscriptionRef<ReadonlyMap<EnvironmentId, TScope>>;
    readonly entries: SubscriptionRef.SubscriptionRef<
      ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>
    >;
  }) {
    const { previous, entry, existingScope, registeredRouteId, serviceScopes, entries } = input;
    if (
      registeredRouteId === undefined ||
      previous === undefined ||
      existingScope === undefined ||
      existingScope.supervisor.updateEntry === undefined
    ) {
      return false;
    }
    if (
      !canPreserveConnectedActiveRoute({
        previous,
        next: entry,
        state: yield* SubscriptionRef.get(existingScope.supervisor.state),
        prepared: yield* SubscriptionRef.get(existingScope.supervisor.prepared),
        registeredRouteId,
      })
    ) {
      return false;
    }
    const environmentId = entry.target.environmentId;
    yield* existingScope.supervisor.updateEntry(entry);
    yield* SubscriptionRef.update(serviceScopes, (current) =>
      new Map(current).set(environmentId, { ...existingScope, entry }),
    );
    yield* SubscriptionRef.update(entries, (current) => new Map(current).set(environmentId, entry));
    return true;
  },
);
