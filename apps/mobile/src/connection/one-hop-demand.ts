import type { SupervisorConnectionState } from "@goat/client-runtime/connection";
import type { EnvironmentId } from "@goat/contracts";

/**
 * Mobile 1-hop connection demand (decision D6: "wake one machine, the rest when needed").
 *
 * The phone keeps exactly one entry host connected (the Home/hub machine, else the most
 * recently active entry host, else the first saved machine) and dials any other saved machine
 * only on demand: while the Threads tab is open, while a screen bound to that machine is open,
 * or right after the user explicitly picks it. This module is the pure policy plus a small
 * controller; runtime.ts turns its answers into registry demand, and the workspace reports
 * the visible surface through setMobileConnectionSurface.
 */

/** A peer kept after its surface closed is released after this idle time. */
export const MOBILE_PEER_IDLE_RELEASE_MS = 60_000;
/** Consecutive failed attempts (while the phone is online) before the entry host fails over. */
export const MOBILE_ENTRY_FAILOVER_FAILURES = 3;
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

/**
 * Picks the one entry host to keep connected. A healthy current entry stays (no flapping back
 * to Home while a failover host works); a failed one moves to the next candidate that has not
 * failed. When every candidate failed, the current one stays so its own backoff keeps growing
 * instead of the phone cycling fresh dials across all machines.
 */
export function selectEntryEnvironment(input: {
  readonly candidates: ReadonlyArray<EnvironmentId>;
  readonly failedIds: ReadonlySet<EnvironmentId>;
  readonly currentEntryId: EnvironmentId | null;
}): EnvironmentId | null {
  const current = input.currentEntryId;
  const currentIsCandidate = current !== null && input.candidates.includes(current);
  if (currentIsCandidate && !input.failedIds.has(current)) return current;
  const next = input.candidates.find((environmentId) => !input.failedIds.has(environmentId));
  if (next !== undefined) return next;
  if (currentIsCandidate) return current;
  return input.candidates[0] ?? null;
}

/** True when the entry host itself is unreachable (never when the phone is offline). */
export function isEntryUnreachable(
  state: Pick<SupervisorConnectionState, "desired" | "network" | "phase" | "attempt">,
): boolean {
  if (!state.desired || state.network === "offline") return false;
  if (state.phase === "blocked") return true;
  return state.phase === "backoff" && state.attempt >= MOBILE_ENTRY_FAILOVER_FAILURES;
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
  readonly failedEntryIds: ReadonlyArray<EnvironmentId>;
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
}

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
  readonly selectEntry: (eligibleIds: ReadonlyArray<EnvironmentId>) => EnvironmentId | null;
  readonly reportEntryState: (
    environmentId: EnvironmentId,
    state: Pick<SupervisorConnectionState, "desired" | "network" | "phase" | "attempt">,
  ) => void;
  /** Network back: Home and earlier failed entries get another chance at the next failover. */
  readonly resetEntryFailures: () => void;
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
  let entryId: EnvironmentId | null = null;
  const failedEntryIds = new Set<EnvironmentId>();
  const persistedLastActiveEntry = lazy(options.readLastActiveEntry, null);
  let lastActiveEntryId: EnvironmentId | null | undefined = undefined;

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
      entryId = null;
      failedEntryIds.clear();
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
    selectEntry: (eligibleIds) => {
      if (lastActiveEntryId === undefined) lastActiveEntryId = persistedLastActiveEntry();
      const candidates = orderEntryCandidates({
        eligibleIds,
        configuredHomeId: options.readConfiguredHome?.() ?? null,
        lastActiveEntryId,
        fallbackHomeId: shellHomeId,
      });
      entryId = selectEntryEnvironment({
        candidates,
        failedIds: failedEntryIds,
        currentEntryId: entryId,
      });
      return entryId;
    },
    reportEntryState: (environmentId, state) => {
      if (environmentId !== entryId) return;
      if (state.phase === "connected") {
        failedEntryIds.delete(environmentId);
        if (lastActiveEntryId !== environmentId) {
          lastActiveEntryId = environmentId;
          options.writeLastActiveEntry?.(environmentId);
        }
        return;
      }
      if (isEntryUnreachable(state) && !failedEntryIds.has(environmentId)) {
        failedEntryIds.add(environmentId);
        notify();
      }
    },
    resetEntryFailures: () => {
      if (failedEntryIds.size === 0) return;
      failedEntryIds.clear();
      notify();
    },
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
      entryId,
      failedEntryIds: [...failedEntryIds],
    }),
    dispose: () => {
      cancelRelease();
      listeners.clear();
    },
  };
}
