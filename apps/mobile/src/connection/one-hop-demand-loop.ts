import {
  EnvironmentRegistry,
  type ConnectionCatalogEntry,
  type NetworkStatus,
} from "@goat/client-runtime/connection";
import type { EnvironmentId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { mobileSocketGovernor } from "./governor-instance";
import type { MobileSocketGovernor, MobileSocketRole } from "./mobile-socket-governor";
import type { MobileOneHopDemand, MobilePeerRef } from "./one-hop-demand";

export interface MobileDemandState {
  homeEnvironmentId: EnvironmentId | null;
  focusedEnvironmentId: EnvironmentId | null;
  focusedNodeId: string | null;
}

export interface MobileDemandSyncInput {
  readonly homeEnvironmentId: EnvironmentId | null;
  readonly focusedEnvironmentId: EnvironmentId | null;
  readonly focusedNodeId: string | null;
  readonly evictedDirectNodeId?: string;
}

export interface MobileSocketEvictionInfo {
  readonly slot: MobileSocketRole;
  readonly socketId: string;
  readonly nodeId: string;
  readonly reason: "replaced" | "idle" | "switch-grace" | "background";
}

function findEnvironmentIdForPenNode(
  entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>,
  nodeId: string,
): EnvironmentId | null {
  for (const [envId, entry] of entries) {
    if (
      entry.target._tag === "Goat2PenConnectionTarget" &&
      entry.target.nodeId === nodeId
    ) {
      return envId;
    }
  }
  return null;
}

export function syncMobileRegistryDemandEffect(
  args: MobileDemandSyncInput,
  options?: {
    readonly governor?: MobileSocketGovernor;
    readonly state?: MobileDemandState;
  },
): Effect.Effect<void, never, EnvironmentRegistry.EnvironmentRegistry> {
  return Effect.gen(function* () {
    const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
    if (registry.setActiveDemand === undefined) return;
    const entries = yield* SubscriptionRef.get(registry.entries);
    const governor = options?.governor ?? mobileSocketGovernor;

    if (args.homeEnvironmentId !== null) {
      const homeEntry = entries.get(args.homeEnvironmentId);
      if (
        homeEntry?.target._tag === "Goat2PenConnectionTarget" &&
        governor.getSnapshot().homeNodeId !== homeEntry.target.nodeId
      ) {
        governor.setHomeMachine(homeEntry.target.nodeId);
      }
    }

    let resolvedFocus = args.focusedEnvironmentId;
    if (resolvedFocus === null && args.focusedNodeId !== null) {
      resolvedFocus = findEnvironmentIdForPenNode(entries, args.focusedNodeId);
    }

    if (args.evictedDirectNodeId !== undefined) {
      const evictedEnvId = findEnvironmentIdForPenNode(entries, args.evictedDirectNodeId);
      const focusMatchesEvictedNode =
        (resolvedFocus !== null && evictedEnvId !== null && resolvedFocus === evictedEnvId) ||
        (args.focusedNodeId !== null && args.focusedNodeId === args.evictedDirectNodeId);
      if (focusMatchesEvictedNode) {
        resolvedFocus = null;
        if (
          options?.state !== undefined &&
          (options.state.focusedEnvironmentId === args.focusedEnvironmentId ||
            options.state.focusedNodeId === args.focusedNodeId)
        ) {
          options.state.focusedEnvironmentId = null;
          options.state.focusedNodeId = null;
        }
      }
    }

    yield* registry.setActiveDemand({
      homeEnvironmentId: args.homeEnvironmentId,
      focusedEnvironmentId: resolvedFocus,
    });
  }).pipe(Effect.ignoreCause);
}

export function handleMobileSocketEviction(
  info: MobileSocketEvictionInfo,
  state: MobileDemandState,
  onSync: (input: MobileDemandSyncInput) => void,
): void {
  // When the governor closes Socket #2 for idle / switch-grace / background,
  // also release demand on EnvironmentRegistry so the supervisor does not redial.
  if (info.slot !== "direct" || info.reason === "replaced") {
    return;
  }
  if (state.focusedNodeId === info.nodeId || state.focusedNodeId === null) {
    state.focusedEnvironmentId = null;
    state.focusedNodeId = null;
  }
  onSync({
    homeEnvironmentId: state.homeEnvironmentId,
    focusedEnvironmentId: state.focusedEnvironmentId,
    focusedNodeId: state.focusedNodeId,
    evictedDirectNodeId: info.nodeId,
  });
}

/**
 * The governor closed a socket (idle / switch-grace / background): release that peer's demand
 * so the registry does not redial it behind the governor's back. The controller wants it
 * again on the next explicit pick, route change or return to the foreground.
 */
export function releaseEvictedPeer(
  info: MobileSocketEvictionInfo,
  state: MobileDemandState,
  demand: MobileOneHopDemand,
): void {
  const evictedEnvironmentId =
    state.focusedNodeId === info.nodeId ? state.focusedEnvironmentId : null;
  handleMobileSocketEviction(info, state, () => {
    demand.releasePeer({ environmentId: evictedEnvironmentId, nodeId: info.nodeId });
  });
}

function eligibleEnvironmentIds(
  entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>,
): ReadonlyArray<EnvironmentId> {
  const ids: Array<EnvironmentId> = [];
  for (const [environmentId, entry] of entries) {
    if (entry.enabled && entry.unsupportedReason === undefined) ids.push(environmentId);
  }
  return ids;
}

function penNodeId(entry: ConnectionCatalogEntry | undefined): string | null {
  return entry?.target._tag === "Goat2PenConnectionTarget" ? entry.target.nodeId : null;
}

function resolvePeer(
  entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>,
  peer: MobilePeerRef | null,
): { readonly environmentId: EnvironmentId | null; readonly nodeId: string | null } {
  if (peer === null) return { environmentId: null, nodeId: null };
  const environmentId =
    peer.environmentId ?? (peer.nodeId === null ? null : findEnvironmentIdForPenNode(entries, peer.nodeId));
  const nodeId =
    peer.nodeId ?? (environmentId === null ? null : penNodeId(entries.get(environmentId)));
  return { environmentId, nodeId };
}

/**
 * Applies the 1-hop policy to the registry for as long as the scope lives: one entry host,
 * plus the on-demand peer when the controller asks for one. Every controller change, catalog
 * change and entry state change re-applies it serially (the latest signal wins), and an entry
 * host that stops answering while the phone is online fails over to the next candidate.
 */
export function runMobileOneHopDemand(
  demand: MobileOneHopDemand,
  options: {
    readonly governor?: MobileSocketGovernor;
    readonly state?: MobileDemandState;
    /** Calls the listener each time the app returns to the foreground; returns unsubscribe. */
    readonly subscribeForeground?: (listener: () => void) => () => void;
  } = {},
): Effect.Effect<never, never, EnvironmentRegistry.EnvironmentRegistry | Scope.Scope> {
  return Effect.gen(function* () {
    const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
    const governor = options.governor ?? mobileSocketGovernor;
    const wake = yield* Queue.sliding<void>(1);
    const signal = () => {
      Queue.offerUnsafe(wake, undefined);
    };
    yield* Effect.acquireRelease(
      Effect.sync(() => demand.subscribe(signal)),
      (unsubscribe) => Effect.sync(unsubscribe),
    );
    const subscribeForeground = options.subscribeForeground;
    if (subscribeForeground !== undefined) {
      yield* Effect.acquireRelease(
        Effect.sync(() => subscribeForeground(() => demand.resumeForeground())),
        (unsubscribe) => Effect.sync(unsubscribe),
      );
    }
    yield* SubscriptionRef.changes(registry.entries).pipe(
      Stream.runForEach(() => Effect.sync(signal)),
      Effect.forkScoped,
    );
    let lastNetwork: NetworkStatus = yield* SubscriptionRef.get(registry.networkStatus);
    yield* SubscriptionRef.changes(registry.networkStatus).pipe(
      Stream.runForEach((status) =>
        Effect.sync(() => {
          // Back online: Home and earlier failed entries get another chance at failover.
          if (status === "online" && lastNetwork !== "online") demand.resetEntryFailures();
          lastNetwork = status;
        }),
      ),
      Effect.forkScoped,
    );

    let watchedEntryId: EnvironmentId | null = null;
    let entryWatcher: Fiber.Fiber<void> | null = null;

    const watchEntry = (environmentId: EnvironmentId) =>
      registry.stateChanges(environmentId).pipe(
        Stream.runForEach((state) =>
          Effect.sync(() => demand.reportEntryState(environmentId, state)),
        ),
        Effect.ignoreCause,
      );

    const apply = Effect.gen(function* () {
      const entries = yield* SubscriptionRef.get(registry.entries);
      const entryId = demand.selectEntry(eligibleEnvironmentIds(entries));
      const peer = resolvePeer(entries, demand.activePeer());
      if (options.state !== undefined) {
        options.state.homeEnvironmentId = entryId;
        options.state.focusedEnvironmentId = peer.environmentId;
        options.state.focusedNodeId = peer.nodeId;
      }
      if (entryId === null && governor.getSnapshot().homeNodeId !== null) {
        governor.setHomeMachine(null);
      }
      yield* syncMobileRegistryDemandEffect(
        {
          homeEnvironmentId: entryId,
          focusedEnvironmentId: peer.environmentId,
          focusedNodeId: peer.nodeId,
        },
        { governor },
      );
      if (entryId !== watchedEntryId) {
        if (entryWatcher !== null) yield* Fiber.interrupt(entryWatcher);
        watchedEntryId = entryId;
        entryWatcher = entryId === null ? null : yield* Effect.forkScoped(watchEntry(entryId));
      }
    });

    yield* apply;
    return yield* Queue.take(wake).pipe(Effect.andThen(apply), Effect.forever);
  });
}

