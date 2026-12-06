import type { SupervisorConnectionState } from "@goat/client-runtime/connection";
import type { EnvironmentId } from "@goat/contracts";

import {
  createHubFailover,
  hubHealthFromConnection,
  type HubCandidate,
  type HubFailoverOptions,
  type HubFailoverState,
} from "./hubFailover";

/**
 * Mobile 1-hop connection demand (decision D6: "wake one machine, the rest when needed").
 *
 * The phone keeps exactly one entry host connected (the Home/hub machine, else the most
 * recently active entry host, else the first saved machine) and dials any other saved machine
 * only on demand: while the Threads tab is open, while a screen bound to that machine is open,
 * or right after the user explicitly picks it. This module is the pure policy plus a small
 * controller; runtime.ts turns its answers into registry demand, and the workspace reports
 * the visible surface through setMobileConnectionSurface.
 *
 * The entry host fails over through hubFailover.ts: a preferred hub unreachable past the grace
 * hands Socket #1 to the next standby machine, and the phone moves back once it is stable again.
 */

/** A peer kept after its surface closed is released after this idle time. */
export const MOBILE_PEER_IDLE_RELEASE_MS = 60_000;
/** Persisted id of the last entry host that reached "connected". */
export const MOBILE_LAST_ENTRY_HOST_KEY = "goat2:mobile-last-entry-host";

function readOneHopSwitch(): string | undefined {
  // Direct member access so Expo inlines the EXPO_PUBLIC_ value into the bundle.
  return typeof process === "undefined" ? undefined : process.env.EXPO_PUBLIC_GOAT_MOBILE_ONE_HOP;
}

/** On unless the build sets EXPO_PUBLIC_GOAT_MOBILE_ONE_HOP=0 (restores dial-everything boot). */
export function isMobileOneHopDemandEnabled(
  env: Readonly<Record<string, string | undefined>> = {
    EXPO_PUBLIC_GOAT_MOBILE_ONE_HOP: readOneHopSwitch(),
  },
): boolean {
  return env.EXPO_PUBLIC_GOAT_MOBILE_ONE_HOP !== "0";
}

export const MOBILE_ONE_HOP_DEMAND_ENABLED: boolean = isMobileOneHopDemandEnabled();

export interface EntryCandidateInput {
  /** Enabled, supported environments in catalog order. */
  readonly eligibleIds: ReadonlyArray<EnvironmentId>;
  /** The Home/hub the user chose (stored hub), if any. */
  readonly configuredHomeId: EnvironmentId | null;
  /** The entry host that last reached "connected". */
  readonly lastActiveEntryId: EnvironmentId | null;
  /** The home the shell resolved (stored hub, else its first enabled machine). */
  readonly fallbackHomeId: EnvironmentId | null;
}

/** Entry hosts in preference order: Home, last active entry, shell home, then catalog order. */
export function orderEntryCandidates(input: EntryCandidateInput): ReadonlyArray<EnvironmentId> {
  const eligible = new Set(input.eligibleIds);
  const ordered: Array<EnvironmentId> = [];
  const add = (environmentId: EnvironmentId | null) => {
    if (environmentId === null || !eligible.has(environmentId)) return;
    if (ordered.includes(environmentId)) return;
    ordered.push(environmentId);
  };
  add(input.configuredHomeId);
  add(input.lastActiveEntryId);
  add(input.fallbackHomeId);
  for (const environmentId of input.eligibleIds) add(environmentId);
  return ordered;
}

/** Moves the entry host's saved routes first so the registry's boot dial reaches it first. */
export function orderTargetsForEntryHost<T extends { readonly environmentId: EnvironmentId }>(
  targets: ReadonlyArray<T>,
  entryId: EnvironmentId | null,
): ReadonlyArray<T> {
  if (entryId === null) return targets;
  const first = targets.filter((target) => target.environmentId === entryId);
  if (first.length === 0 || first.length === targets.length) return targets;
  return [...first, ...targets.filter((target) => target.environmentId !== entryId)];
}

/**
 * The entry host the registry's boot dial should reach (it runs before any demand is set):
 * the stored hub when it is switched on, else the last entry host that connected.
 */
export function bootEntryHostId(
  disabledIds: ReadonlyArray<EnvironmentId>,
  hubId: EnvironmentId | null,
  lastActiveEntryId: EnvironmentId | null,
): EnvironmentId | null {
  const disabled = new Set(disabledIds);
  if (hubId !== null && !disabled.has(hubId)) return hubId;
  if (lastActiveEntryId !== null && !disabled.has(lastActiveEntryId)) return lastActiveEntryId;
  return null;
}

export type MobileConnectionTab = "bots" | "threads" | "inbox" | "library";

/** What the workspace shows, as far as connections care. */
export interface MobileConnectionSurface {
  readonly tab: MobileConnectionTab;
  readonly settingsOpen: boolean;
  /** The machine of the focused pushed screen (thread, notes, files...) when one is open. */
  readonly routeEnvironmentId: EnvironmentId | null;
}

export interface MobilePeerRef {
  readonly environmentId: EnvironmentId | null;
  readonly nodeId: string | null;
}

/** The app boots on Bots (decision D6), so the initial surface wants no peer. */
const INITIAL_SURFACE: MobileConnectionSurface = {
  tab: "bots",
  settingsOpen: false,
  routeEnvironmentId: null,
};

function samePeer(left: MobilePeerRef | null, right: MobilePeerRef | null): boolean {
  if (left === null || right === null) return left === right;
  return left.environmentId === right.environmentId && left.nodeId === right.nodeId;
}

function envPeer(environmentId: EnvironmentId | null): MobilePeerRef | null {
  return environmentId === null ? null : { environmentId, nodeId: null };
}

export interface MobileOneHopDemandSnapshot {
  readonly surface: MobileConnectionSurface;
  readonly activePeer: MobilePeerRef | null;
  readonly releasePending: boolean;
  readonly entryId: EnvironmentId | null;
  readonly hubFailover: HubFailoverState;
}

export interface MobileOneHopDemandOptions {
  readonly idleReleaseMs?: number;
  readonly setTimer?: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimer?: (handle: unknown) => void;
  /** The stored Home/hub, read at each entry selection. */
  readonly readConfiguredHome?: () => EnvironmentId | null;
  /** Read once, on first use. */
  readonly readLastActiveEntry?: () => EnvironmentId | null;
  readonly writeLastActiveEntry?: (environmentId: EnvironmentId) => void;
  /** The persisted focused machine, read once on first use (the Threads tab's peer at boot). */
  readonly readFocusedMachine?: () => EnvironmentId | null;
  /**
   * Hybrid socket cap build: the socket governor owns the peer socket (its focus, idle,
   * switch-grace and background closes), so the peer follows explicit focus picks only. Tab and
   * route surfaces add no peer and no idle release that could disagree with the governor.
   */
  readonly explicitPeersOnly?: boolean;
  /** Hub failover timings (tests shorten them); defaults are hubFailover.ts's constants. */
  readonly failover?: HubFailoverOptions;
  /** The clock for calls that pass no time; the connection loop passes Effect's clock. */
  readonly now?: () => number;
}

type EntryConnectionState = Pick<SupervisorConnectionState, "desired" | "network" | "phase">;

export interface MobileOneHopDemand {
  /** The home the shell resolved; a new value restarts entry selection from Home. */
  readonly setHome: (environmentId: EnvironmentId | null) => void;
  readonly setSurface: (patch: Partial<MobileConnectionSurface>) => void;
  /** An explicit pick (focus, opened thread, pairing): dial now; null releases at once. */
  readonly requestPeer: (peer: MobilePeerRef | null) => void;
  /** The socket governor closed this peer; do not redial it until it is asked for again. */
  readonly releasePeer: (peer: MobilePeerRef) => void;
  /** Back in the foreground: a peer the governor closed while away is wanted again. */
  readonly resumeForeground: () => void;
  readonly activePeer: () => MobilePeerRef | null;
  /** Enabled, supported machines in catalog order (bare ids count as desktop machines). */
  readonly selectEntry: (
    eligible: ReadonlyArray<EnvironmentId | HubCandidate>,
    nowMs?: number,
  ) => EnvironmentId | null;
  /** A connection state of the entry host, or of the preferred hub while failed over. */
  readonly reportEntryState: (
    environmentId: EnvironmentId,
    state: EntryConnectionState,
    nowMs?: number,
  ) => void;
  /** Network back: Home and earlier failed entries get another chance at the next failover. */
  readonly resetEntryFailures: (nowMs?: number) => void;
  /** Applies failover deadlines that passed (grace, cool-down, probe). */
  readonly tick: (nowMs?: number) => void;
  /** Whether the peer slot is free for a failback probe (no peer is wanted). */
  readonly setFailbackProbeAllowed: (allowed: boolean, nowMs?: number) => void;
  /** When tick should run next; null while nothing is pending. */
  readonly nextDeadlineMs: (nowMs?: number) => number | null;
  /** Machines whose connection state failover reads: the entry host and the preferred hub. */
  readonly watchedEntryIds: () => ReadonlyArray<EnvironmentId>;
  /** Stable until it changes, for useSyncExternalStore. */
  readonly hubFailover: () => HubFailoverState;
  readonly subscribe: (listener: () => void) => () => void;
  readonly snapshot: () => MobileOneHopDemandSnapshot;
  readonly dispose: () => void;
}

function lazy<T>(read: (() => T) | undefined, fallback: T): () => T {
  let loaded = false;
  let value = fallback;
  return () => {
    if (!loaded) {
      loaded = true;
      value = read?.() ?? fallback;
    }
    return value;
  };
}

export function createMobileOneHopDemand(
  options: MobileOneHopDemandOptions = {},
): MobileOneHopDemand {
  const idleReleaseMs = options.idleReleaseMs ?? MOBILE_PEER_IDLE_RELEASE_MS;
  const explicitPeersOnly = options.explicitPeersOnly ?? false;
  const setTimer = options.setTimer ?? ((callback, delayMs) => setTimeout(callback, delayMs));
  const clearTimer =
    options.clearTimer ??
    ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout> | undefined));
  const listeners = new Set<() => void>();

  let surface = INITIAL_SURFACE;
  let explicitPeer: MobilePeerRef | null = null;
  const persistedFocus = lazy(options.readFocusedMachine, null);
  let focusedPeer: MobilePeerRef | null | undefined = undefined;
  let releasedPeer: MobilePeerRef | null = null;
  let activePeer: MobilePeerRef | null = null;
  let surfaceDrivenBefore = false;
  let releaseTimer: unknown = null;

  let shellHomeId: EnvironmentId | null = null;
  const nowFn = options.now ?? (() => Date.now());
  const failover = createHubFailover(options.failover);
  const persistedLastActiveEntry = lazy(options.readLastActiveEntry, null);
  /** Written when an entry host connects, for the next launch's boot dial. */
  let lastActiveEntryId: EnvironmentId | null | undefined = undefined;
  const entryId = () => failover.state().activeHubId;
  /**
   * The loop re-arms its failover timer on every notify, so a change of the next deadline must
   * notify too: a healthy hub dropping moves only the deadline, not the published state.
   */
  let armedDeadlineMs: number | null = null;
  const afterFailover = (changed: boolean, nowMs: number) => {
    const deadline = failover.nextDeadlineMs(nowMs);
    if (deadline === armedDeadlineMs && !changed) return;
    armedDeadlineMs = deadline;
    notify();
  };

  const notify = () => {
    for (const listener of [...listeners]) listener();
  };

  const cancelRelease = () => {
    if (releaseTimer === null) return;
    clearTimer(releaseTimer);
    releaseTimer = null;
  };

  const threadsPeer = () => (focusedPeer === undefined ? envPeer(persistedFocus()) : focusedPeer);

  const surfaceDriven = () =>
    !explicitPeersOnly &&
    (surface.routeEnvironmentId !== null || (surface.tab === "threads" && !surface.settingsOpen));

  const wantedPeer = (): MobilePeerRef | null => {
    if (explicitPeersOnly) return samePeer(explicitPeer, releasedPeer) ? null : explicitPeer;
    const routePeer = envPeer(surface.routeEnvironmentId);
    const wanted =
      routePeer ??
      explicitPeer ??
      (surface.tab === "threads" && !surface.settingsOpen ? threadsPeer() : null);
    return samePeer(wanted, releasedPeer) ? null : wanted;
  };

  const startRelease = () => {
    releaseTimer = setTimer(() => {
      releaseTimer = null;
      explicitPeer = null;
      const lingering = activePeer;
      activePeer = surfaceDriven() ? wantedPeer() : null;
      if (!samePeer(lingering, activePeer)) notify();
    }, idleReleaseMs);
  };

  const recompute = (explicitPick = false) => {
    const before = activePeer;
    const driven = surfaceDriven();
    if (driven) {
      cancelRelease();
    } else if (surfaceDrivenBefore && activePeer !== null && releaseTimer === null) {
      // Leaving Threads or a machine screen keeps the peer for a while (quick return).
      startRelease();
    }
    surfaceDrivenBefore = driven;
    const wanted = wantedPeer();
    activePeer = releaseTimer !== null ? (wanted ?? activePeer) : wanted;
    // An explicit pick (pairing, a picked machine) that no peer surface keeps open is idle too.
    if (
      !explicitPeersOnly &&
      explicitPick &&
      !driven &&
      activePeer !== null &&
      releaseTimer === null
    ) {
      startRelease();
    }
    if (!samePeer(before, activePeer)) notify();
  };

  return {
    setHome: (environmentId) => {
      if (environmentId === shellHomeId) return;
      shellHomeId = environmentId;
      // Entry selection starts over from Home at the next selectEntry.
      failover.setCandidates(null, [], nowFn());
      notify();
    },
    setSurface: (patch) => {
      const next = { ...surface, ...patch };
      if (
        next.tab === surface.tab &&
        next.settingsOpen === surface.settingsOpen &&
        next.routeEnvironmentId === surface.routeEnvironmentId
      ) {
        return;
      }
      if (next.routeEnvironmentId !== surface.routeEnvironmentId) releasedPeer = null;
      surface = next;
      recompute();
    },
    requestPeer: (peer) => {
      releasedPeer = null;
      explicitPeer = peer;
      focusedPeer = peer;
      // A fresh request is the user's intent: it outlives any pending idle release.
      cancelRelease();
      recompute(peer !== null);
    },
    releasePeer: (peer) => {
      const matches =
        activePeer !== null &&
        ((peer.environmentId !== null && peer.environmentId === activePeer.environmentId) ||
          (peer.nodeId !== null && peer.nodeId === activePeer.nodeId));
      if (!matches) return;
      releasedPeer = activePeer;
      // The pick stays; the release mark hides it until a new pick, route or foreground.
      cancelRelease();
      recompute();
    },
    resumeForeground: () => {
      if (releasedPeer === null) return;
      releasedPeer = null;
      recompute();
    },
    activePeer: () => activePeer,
    selectEntry: (eligible, nowMs = nowFn()) => {
      const candidates = eligible.map((entry) =>
        typeof entry === "string" ? { environmentId: entry, desktopClass: true } : entry,
      );
      // The launch's last active entry, never this session's: a standby that connects must not
      // become the preferred hub and end the failover it serves.
      const preferredId =
        orderEntryCandidates({
          eligibleIds: candidates.map((candidate) => candidate.environmentId),
        configuredHomeId: options.readConfiguredHome?.() ?? null,
          lastActiveEntryId: persistedLastActiveEntry(),
        fallbackHomeId: shellHomeId,
        })[0] ?? null;
      afterFailover(failover.setCandidates(preferredId, candidates, nowMs), nowMs);
      return entryId();
    },
    reportEntryState: (environmentId, state, nowMs = nowFn()) => {
      const changed = failover.reportHealth(environmentId, hubHealthFromConnection(state), nowMs);
      if (state.phase === "connected" && environmentId === entryId()) {
        if (lastActiveEntryId === undefined) lastActiveEntryId = persistedLastActiveEntry();
        if (lastActiveEntryId !== environmentId) {
          lastActiveEntryId = environmentId;
          options.writeLastActiveEntry?.(environmentId);
        }
      }
      afterFailover(changed, nowMs);
    },
    resetEntryFailures: (nowMs = nowFn()) => {
      afterFailover(failover.resetFailures(nowMs), nowMs);
    },
    tick: (nowMs = nowFn()) => {
      afterFailover(failover.tick(nowMs), nowMs);
    },
    setFailbackProbeAllowed: (allowed, nowMs = nowFn()) => {
      afterFailover(failover.setProbeAllowed(allowed, nowMs), nowMs);
    },
    nextDeadlineMs: (nowMs = nowFn()) => failover.nextDeadlineMs(nowMs),
    watchedEntryIds: () => {
      const state = failover.state();
      const ids: Array<EnvironmentId> = [];
      if (state.activeHubId !== null) ids.push(state.activeHubId);
      if (state.failedOver && state.preferredHubId !== null) ids.push(state.preferredHubId);
      return ids;
    },
    hubFailover: () => failover.state(),
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    snapshot: () => ({
      surface,
      activePeer,
      releasePending: releaseTimer !== null,
      entryId: entryId(),
      hubFailover: failover.state(),
    }),
    dispose: () => {
      cancelRelease();
      listeners.clear();
    },
  };
}
