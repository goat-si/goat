import {
  EnvironmentRegistry,
  notifyGoat2ShellIncludeRemotePolicyChanged,
  setGoat2ShellIncludeRemotePolicy,
  setViewedEnvironment,
  type ConnectionCatalogEntry,
  type NetworkStatus,
  type SupervisorConnectionState,
} from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { mobileSocketGovernor } from "./governor-instance";
import type { HubCandidate } from "./hubFailover";
import {
  MOBILE_RESUME_SETTLE_MS,
  NATIVE_BACKGROUND_MARK_TOLERANCE_MS,
  type MobileSocketGovernor,
  type MobileSocketRole,
} from "./mobile-socket-governor";
import type { MobileOneHopDemand, MobilePeerRef } from "./one-hop-demand";

export const MOBILE_BACKGROUND_PEER_RELEASE_MS = 10_000;
export { MOBILE_RESUME_SETTLE_MS };

export interface MobileDemandState {
  homeEnvironmentId: EnvironmentId | null;
  focusedEnvironmentId: EnvironmentId | null;
  focusedNodeId: string | null;
}

/**
 * Installs the mobile `includeRemote` shell policy: Socket #1 (Home/Hub) relays all fleet cards
 * (`includeRemote: true`), while direct peer sockets subscribe local-only (`includeRemote: false`).
 */
export function installMobileShellIncludeRemotePolicy(state: MobileDemandState): void {
  setGoat2ShellIncludeRemotePolicy(
    (environmentId) =>
      state.homeEnvironmentId === null || String(state.homeEnvironmentId) === environmentId,
  );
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

    // The machine the person looks at: hydration and pull-to-refresh rank it first.
    setViewedEnvironment(resolvedFocus ?? args.homeEnvironmentId ?? null);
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

/**
 * Enabled, supported machines in catalog order. A cloud relay machine stands by after every
 * machine the phone reaches by itself; a hub proxy (reached through a hub) never stands by.
 */
export function hubCandidatesFromEntries(
  entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>,
): ReadonlyArray<HubCandidate> {
  const candidates: Array<HubCandidate> = [];
  for (const [environmentId, entry] of entries) {
    if (!entry.enabled || entry.unsupportedReason !== undefined) continue;
    const tag = entry.target._tag;
    candidates.push({
      environmentId,
      desktopClass: tag !== "HubProxyConnectionTarget" && tag !== "RelayConnectionTarget",
      standby: tag !== "HubProxyConnectionTarget",
    });
  }
  return candidates;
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
 * host that stops answering while the phone is online fails over to the next candidate
 * (hubFailover.ts). Failover deadlines run on Effect's clock; a failback probe of the preferred
 * hub takes the peer slot only while no peer is wanted, so the registry never holds more than
 * the entry host and one other machine.
 */
export function runMobileOneHopDemand(
  demand: MobileOneHopDemand,
  options: {
    readonly governor?: MobileSocketGovernor;
    readonly state?: MobileDemandState;
    /** Calls the listener each time the app returns to the foreground; returns unsubscribe. */
    readonly subscribeForeground?: (listener: () => void) => () => void;
    readonly subscribeBackground?: (listener: (state: "background" | "active") => void) => () => void;
    /**
     * Native background marks (Android pauses JS timers with the host, so the release timer below cannot fire
     * there); each mark runs the release once its deadline passed. Returns unsubscribe.
     */
    readonly subscribeBackgroundQuiesce?: (listener: () => void) => () => void;
    /** Wall clock for the background release deadline (tests). */
    readonly now?: () => number;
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
    let backgroundTimer: ReturnType<typeof setTimeout> | null = null;
    let backgroundReleaseAtMs = 0;
    /** The late timer already waited once for the return in this background stay: the next run releases. */
    let deferredForResume = false;
    const now = options.now ?? Date.now;
    const releaseInBackground = () => {
      if (backgroundTimer !== null) clearTimeout(backgroundTimer);
      backgroundTimer = null;
      const peer = demand.activePeer();
      if (peer !== null) demand.releasePeer(peer);
    };
    const onBackgroundTimer = () => {
      backgroundTimer = null;
      const nowMs = now();
      if (!deferredForResume) {
        // iOS suspends JS a few seconds into the background and restarts its timers before it reports "active",
        // so this run is often the return itself, a moment before the "active" event (also when it is only a
        // little late, a return 10-12 s in). Releasing now would drop the machine on screen and redial it a
        // moment later; confirm once after the settle window, which "active" cancels.
        deferredForResume = true;
        backgroundReleaseAtMs = nowMs + MOBILE_RESUME_SETTLE_MS;
        backgroundTimer = setTimeout(onBackgroundTimer, MOBILE_RESUME_SETTLE_MS);
        return;
      }
      releaseInBackground();
    };
    const subscribeBackground = options.subscribeBackground;
    if (subscribeBackground !== undefined) {
      yield* Effect.acquireRelease(
        Effect.sync(() => subscribeBackground((state) => {
          if (backgroundTimer !== null) clearTimeout(backgroundTimer);
          backgroundTimer = null;
          if (state === "active") {
            demand.resumeForeground();
            return;
          }
          backgroundReleaseAtMs = now() + MOBILE_BACKGROUND_PEER_RELEASE_MS;
          deferredForResume = false;
          backgroundTimer = setTimeout(onBackgroundTimer, MOBILE_BACKGROUND_PEER_RELEASE_MS);
        })),
        (unsubscribe) => Effect.sync(() => {
          if (backgroundTimer !== null) clearTimeout(backgroundTimer);
          unsubscribe();
        }),
      );
    }
    const subscribeBackgroundQuiesce = options.subscribeBackgroundQuiesce;
    if (subscribeBackgroundQuiesce !== undefined) {
      yield* Effect.acquireRelease(
        Effect.sync(() => subscribeBackgroundQuiesce(() => {
          // A pending timer means the app is in the background and the peer is not released yet.
          if (
            backgroundTimer !== null &&
            now() + NATIVE_BACKGROUND_MARK_TOLERANCE_MS >= backgroundReleaseAtMs
          ) {
            releaseInBackground();
          }
        })),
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
        Effect.flatMap(Clock.currentTimeMillis, (now) =>
          Effect.sync(() => {
          // Back online: Home and earlier failed entries get another chance at failover.
          if (status === "online" && lastNetwork !== "online") demand.resetEntryFailures(now);
          lastNetwork = status;
          }),
        ),
      ),
      Effect.forkScoped,
    );

    const watchers = new Map<EnvironmentId, Fiber.Fiber<void>>();
    let deadlineTimer: Fiber.Fiber<void> | null = null;

    const report = (environmentId: EnvironmentId, state: SupervisorConnectionState) =>
      Effect.flatMap(Clock.currentTimeMillis, (now) =>
        Effect.sync(() => demand.reportEntryState(environmentId, state, now)),
      );
    // The current state first: a machine that never changes (an offline phone) still counts.
    const watchEntry = (environmentId: EnvironmentId) =>
      registry.state(environmentId).pipe(
        Effect.flatMap((state) => report(environmentId, state)),
        Effect.andThen(
          registry
            .stateChanges(environmentId)
            .pipe(Stream.runForEach((state) => report(environmentId, state))),
        ),
        Effect.ignoreCause,
      );

    const apply = Effect.gen(function* () {
      const now = yield* Clock.currentTimeMillis;
      demand.tick(now);
      const entries = yield* SubscriptionRef.get(registry.entries);
      const entryId = demand.selectEntry(hubCandidatesFromEntries(entries), now);
      const wantedPeer = demand.activePeer();
      demand.setFailbackProbeAllowed(wantedPeer === null, now);
      const probeId = demand.hubFailover().failbackProbeId;
      const peer = resolvePeer(
        entries,
        wantedPeer ?? (probeId === null ? null : { environmentId: probeId, nodeId: null }),
      );
      if (options.state !== undefined) {
        const previousHome = options.state.homeEnvironmentId;
        options.state.homeEnvironmentId = entryId;
        options.state.focusedEnvironmentId = peer.environmentId;
        options.state.focusedNodeId = peer.nodeId;
        if (previousHome !== entryId) {
          notifyGoat2ShellIncludeRemotePolicyChanged();
        }
      }
      if (entryId === null && governor.getSnapshot().homeNodeId !== null) {
        governor.setHomeMachine(null);
      }
      if (wantedPeer === null && probeId !== null) {
        const governorSnapshot = governor.getSnapshot();
        if (
          governorSnapshot.focusedNodeId !== null &&
          governorSnapshot.directSocket?.nodeId !== peer.nodeId
        ) {
          governor.focusMachine(null);
        }
      }
      yield* syncMobileRegistryDemandEffect(
        {
          homeEnvironmentId: entryId,
          focusedEnvironmentId: peer.environmentId,
          focusedNodeId: peer.nodeId,
        },
        { governor },
      );
      const watched = new Set(demand.watchedEntryIds());
      for (const [environmentId, fiber] of [...watchers]) {
        if (watched.has(environmentId)) continue;
        watchers.delete(environmentId);
        yield* Fiber.interrupt(fiber);
      }
      for (const environmentId of watched) {
        if (!watchers.has(environmentId)) {
          watchers.set(environmentId, yield* Effect.forkScoped(watchEntry(environmentId)));
        }
      }
      if (deadlineTimer !== null) yield* Fiber.interrupt(deadlineTimer);
      const deadline = demand.nextDeadlineMs(now);
      deadlineTimer =
        deadline === null
          ? null
          : yield* Effect.forkScoped(
              Effect.sleep(Math.max(0, deadline - now)).pipe(Effect.andThen(Effect.sync(signal))),
            );
    });

    yield* apply;
    return yield* Queue.take(wake).pipe(Effect.andThen(apply), Effect.forever);
  });
}

