import type { SupervisorConnectionState } from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";

/**
 * Hub (Socket #1) failover for the phone: when the preferred hub stops answering, another
 * same-account machine serves as the fleet gateway until the preferred hub is back for good.
 *
 * Pure and clock-free: callers pass the time to every call and ask nextDeadlineMs when to tick.
 * Only one machine is ever the active hub, so walking the standbys dials one at a time; a
 * failback probe of the preferred hub uses the one peer slot and never runs beside a cascade.
 */

/** The active hub must stay unreachable this long before the next standby is tried. */
export const HUB_FAILOVER_GRACE_MS = 10_000;
/** The preferred hub must stay healthy this long before the phone moves back to it. */
export const HUB_FAILBACK_STABLE_MS = 15_000;
/** A machine that failed is skipped for this long, doubling per consecutive failure. */
export const HUB_FAILOVER_RETRY_BASE_MS = 10_000;
export const HUB_FAILOVER_RETRY_MAX_MS = 300_000;
/** While a standby serves, the preferred hub is probed after this long, doubling per miss. */
export const HUB_FAILBACK_PROBE_BASE_MS = 60_000;
export const HUB_FAILBACK_PROBE_MAX_MS = 600_000;

export interface HubCandidate {
  readonly environmentId: EnvironmentId;
  /** A machine the phone reaches by itself (Pen or a saved route), not through another hub. */
  readonly desktopClass: boolean;
  /**
   * False for a machine reached only through a hub (a hub proxy): it cannot stand in for a hub
   * that is down, so it is tried only when it is the preferred hub itself. Default true.
   */
  readonly standby?: boolean;
}

/**
 * What one connection report says about a machine: "paused" while the phone itself is offline
 * (no machine is at fault), "idle" while nothing dials it (no news either way).
 */
export type HubHealth = "healthy" | "down" | "paused" | "idle";

export type HubFailoverReason = "preferred-unreachable" | "standby-unreachable";

export interface HubFailoverState {
  /** The hub the person chose (or the shell resolved), when it is still a candidate. */
  readonly preferredHubId: EnvironmentId | null;
  /** The machine Socket #1 serves the fleet through right now. */
  readonly activeHubId: EnvironmentId | null;
  readonly failedOver: boolean;
  readonly failoverReason: HubFailoverReason | null;
  /** Every other candidate, in the order failover tries them. */
  readonly standbyCandidates: ReadonlyArray<EnvironmentId>;
  /** The preferred hub, dialed on the free peer slot to learn whether it is back; at most one. */
  readonly failbackProbeId: EnvironmentId | null;
}

export interface HubFailoverOptions {
  readonly graceMs?: number;
  readonly failbackStableMs?: number;
  readonly retryBaseMs?: number;
  readonly retryMaxMs?: number;
  readonly probeBaseMs?: number;
  readonly probeMaxMs?: number;
}

export interface HubFailover {
  /** Returns true when the state changed. A new preferred hub starts over from it. */
  readonly setCandidates: (
    preferredHubId: EnvironmentId | null,
    candidates: ReadonlyArray<HubCandidate>,
    nowMs: number,
  ) => boolean;
  readonly reportHealth: (environmentId: EnvironmentId, health: HubHealth, nowMs: number) => boolean;
  readonly tick: (nowMs: number) => boolean;
  /** The network came back: every machine gets a fresh chance. */
  readonly resetFailures: (nowMs: number) => boolean;
  /**
   * Whether the peer slot is free for a failback probe. While it is taken (the person has
   * another machine open) no probe runs and no miss is counted; an overdue probe starts once free.
   */
  readonly setProbeAllowed: (allowed: boolean, nowMs: number) => boolean;
  readonly state: () => HubFailoverState;
  /** The next time a tick can change the state, after nowMs; null while nothing is pending. */
  readonly nextDeadlineMs: (nowMs: number) => number | null;
}

/** Maps a supervisor state to hub health. Only a connected socket is healthy. */
export function hubHealthFromConnection(
  state: Pick<SupervisorConnectionState, "desired" | "network" | "phase">,
): HubHealth {
  if (state.network === "offline") return "paused";
  if (state.phase === "connected") return "healthy";
  if (!state.desired) return "idle";
  return "down";
}

/**
 * The preferred hub first, then machines the phone reaches by itself before ones behind another
 * hub, each group by the last time it was healthy (most recent first), then catalog order.
 */
export function orderHubCandidates(input: {
  readonly preferredHubId: EnvironmentId | null;
  readonly candidates: ReadonlyArray<HubCandidate>;
  readonly lastHealthyAtMs: ReadonlyMap<EnvironmentId, number>;
}): ReadonlyArray<EnvironmentId> {
  const preferred = input.candidates.find(
    (candidate) => candidate.environmentId === input.preferredHubId,
  );
  const rest = input.candidates
    .map((candidate, index) => ({ candidate, index }))
    .filter(({ candidate }) => candidate !== preferred && candidate.standby !== false)
    .sort((left, right) => {
      if (left.candidate.desktopClass !== right.candidate.desktopClass) {
        return left.candidate.desktopClass ? -1 : 1;
      }
      const leftAt = input.lastHealthyAtMs.get(left.candidate.environmentId) ?? -Infinity;
      const rightAt = input.lastHealthyAtMs.get(right.candidate.environmentId) ?? -Infinity;
      if (leftAt !== rightAt) return rightAt - leftAt;
      return left.index - right.index;
    })
    .map(({ candidate }) => candidate.environmentId);
  return preferred === undefined ? rest : [preferred.environmentId, ...rest];
}

function sameIds(left: ReadonlyArray<EnvironmentId>, right: ReadonlyArray<EnvironmentId>) {
  return left.length === right.length && left.every((value, index) => value === right[index]);
}

export function createHubFailover(options: HubFailoverOptions = {}): HubFailover {
  const graceMs = options.graceMs ?? HUB_FAILOVER_GRACE_MS;
  const failbackStableMs = options.failbackStableMs ?? HUB_FAILBACK_STABLE_MS;
  const retryBaseMs = options.retryBaseMs ?? HUB_FAILOVER_RETRY_BASE_MS;
  const retryMaxMs = options.retryMaxMs ?? HUB_FAILOVER_RETRY_MAX_MS;
  const probeBaseMs = options.probeBaseMs ?? HUB_FAILBACK_PROBE_BASE_MS;
  const probeMaxMs = options.probeMaxMs ?? HUB_FAILBACK_PROBE_MAX_MS;

  let requestedPreferredId: EnvironmentId | null = null;
  let candidates: ReadonlyArray<HubCandidate> = [];
  let order: ReadonlyArray<EnvironmentId> = [];
  let activeId: EnvironmentId | null = null;
  let reason: HubFailoverReason | null = null;
  const downSince = new Map<EnvironmentId, number>();
  const healthySince = new Map<EnvironmentId, number>();
  const lastHealthyAt = new Map<EnvironmentId, number>();
  const failedUntil = new Map<EnvironmentId, number>();
  let consecutiveFailures = 0;
  /** Every other machine failed recently: no move before this time. */
  let holdUntil: number | null = null;
  let probe: { readonly id: EnvironmentId; readonly startedAt: number } | null = null;
  let nextProbeAt: number | null = null;
  let probeMisses = 0;
  /** The last report said the phone itself is offline: no grace runs and nothing moves. */
  let phoneOffline = false;
  let probeAllowed = true;
  let snapshot: HubFailoverState = {
    preferredHubId: null,
    activeHubId: null,
    failedOver: false,
    failoverReason: null,
    standbyCandidates: [],
    failbackProbeId: null,
  };

  const preferredId = () =>
    requestedPreferredId !== null && order.includes(requestedPreferredId)
      ? requestedPreferredId
      : null;
  const isFailedOver = () => {
    const preferred = preferredId();
    return preferred !== null && activeId !== null && activeId !== preferred;
  };
  const failed = (environmentId: EnvironmentId, nowMs: number) =>
    (failedUntil.get(environmentId) ?? -Infinity) > nowMs;

  const clearProbe = () => {
    probe = null;
    nextProbeAt = null;
    probeMisses = 0;
  };

  const resetAll = () => {
    downSince.clear();
    failedUntil.clear();
    consecutiveFailures = 0;
    holdUntil = null;
    reason = null;
    clearProbe();
  };

  const pruneAbsent = (nextCandidates: ReadonlyArray<HubCandidate>) => {
    const present = new Set(nextCandidates.map((candidate) => candidate.environmentId));
    for (const map of [downSince, healthySince, lastHealthyAt, failedUntil]) {
      for (const environmentId of map.keys()) {
        if (!present.has(environmentId)) map.delete(environmentId);
      }
    }
  };

  /** Makes a machine the active hub; one that is not connected must prove itself in the grace. */
  const activate = (environmentId: EnvironmentId | null, nowMs: number) => {
    activeId = environmentId;
    holdUntil = null;
    // A drop clocked while it was not the hub says nothing about this turn: its grace starts now.
    if (environmentId !== null && !healthySince.has(environmentId) && !phoneOffline) {
      downSince.set(environmentId, nowMs);
    } else if (environmentId !== null) {
      downSince.delete(environmentId);
    }
    if (probe !== null && probe.id === environmentId) probe = null;
  };

  /** The next machine after the active one in failover order that has not failed recently. */
  const nextEligible = (nowMs: number): EnvironmentId | null => {
    const start = activeId === null ? -1 : order.indexOf(activeId);
    for (let step = 1; step <= order.length; step += 1) {
      const candidate = order[(start + step + order.length) % order.length]!;
      if (candidate !== activeId && !failed(candidate, nowMs)) return candidate;
    }
    return null;
  };

  const evaluate = (nowMs: number) => {
    order = orderHubCandidates({
      preferredHubId: requestedPreferredId,
      candidates,
      lastHealthyAtMs: lastHealthyAt,
    });
    if (activeId !== null && !order.includes(activeId)) {
      const vanished = activeId;
      activeId = null;
      downSince.delete(vanished);
    }
    if (activeId === null && order.length > 0) {
      const first = order.find((candidate) => !failed(candidate, nowMs)) ?? order[0]!;
      activate(first, nowMs);
    }

    // The active hub stayed unreachable past the grace: move to the next machine, one at a time.
    const since = activeId === null ? undefined : downSince.get(activeId);
    if (
      activeId !== null &&
      !phoneOffline &&
      since !== undefined &&
      nowMs - since >= graceMs &&
      (holdUntil === null || nowMs >= holdUntil)
    ) {
      const delayMs = Math.min(retryBaseMs * 2 ** consecutiveFailures, retryMaxMs);
      if (!failed(activeId, nowMs)) {
        failedUntil.set(activeId, nowMs + delayMs);
        consecutiveFailures += 1;
      }
      const next = nextEligible(nowMs);
      if (next !== null) {
        const leaving = activeId;
        reason = leaving === preferredId() ? "preferred-unreachable" : "standby-unreachable";
        activate(next, nowMs);
      } else {
        // Every other machine failed recently: wait for the first to come off its backoff.
        const others = order
          .filter((candidate) => candidate !== activeId)
          .map((candidate) => failedUntil.get(candidate) ?? nowMs);
        holdUntil = others.length > 0 ? Math.min(...others) : nowMs + delayMs;
      }
    }

    // Fail back once the preferred hub has been healthy through the cool-down.
    const preferred = preferredId();
    if (preferred !== null && activeId !== preferred) {
      const healthyAt = healthySince.get(preferred);
      if (healthyAt !== undefined && nowMs - healthyAt >= failbackStableMs) {
        failedUntil.delete(preferred);
        consecutiveFailures = 0;
        reason = null;
        clearProbe();
        activate(preferred, nowMs);
      }
    }
    if (!isFailedOver()) {
      reason = null;
      clearProbe();
    } else {
      updateProbe(nowMs);
    }
  };

  /** While a standby serves, look at the preferred hub now and then (one probe, backing off). */
  const updateProbe = (nowMs: number) => {
    const preferred = preferredId();
    if (preferred === null || activeId === null) return;
    if (!probeAllowed) {
      // Cut short by a peer the person opened: not a miss, and due again as soon as the slot frees.
      if (probe !== null) {
        probe = null;
        nextProbeAt = nowMs;
      }
      return;
    }
    if (probe !== null) {
      if (!healthySince.has(probe.id) && nowMs - probe.startedAt >= graceMs) {
        probe = null;
        probeMisses += 1;
        nextProbeAt = nowMs + Math.min(probeBaseMs * 2 ** probeMisses, probeMaxMs);
      }
      return;
    }
    if (phoneOffline || !healthySince.has(activeId) || healthySince.has(preferred)) return;
    if (nextProbeAt === null) nextProbeAt = nowMs + probeBaseMs;
    if (nowMs >= nextProbeAt) probe = { id: preferred, startedAt: nowMs };
  };

  const publish = (): boolean => {
    const preferred = preferredId();
    const next: HubFailoverState = {
      preferredHubId: preferred,
      activeHubId: activeId,
      failedOver: isFailedOver(),
      failoverReason: isFailedOver() ? reason : null,
      standbyCandidates: order.filter((candidate) => candidate !== preferred),
      failbackProbeId: probe?.id ?? null,
    };
    const changed =
      next.preferredHubId !== snapshot.preferredHubId ||
      next.activeHubId !== snapshot.activeHubId ||
      next.failedOver !== snapshot.failedOver ||
      next.failoverReason !== snapshot.failoverReason ||
      next.failbackProbeId !== snapshot.failbackProbeId ||
      !sameIds(next.standbyCandidates, snapshot.standbyCandidates);
    if (changed) snapshot = next;
    return changed;
  };

  const run = (nowMs: number, change: () => void): boolean => {
    change();
    evaluate(nowMs);
    return publish();
  };

  return {
    setCandidates: (nextPreferredId, nextCandidates, nowMs) =>
      run(nowMs, () => {
        pruneAbsent(nextCandidates);
        candidates = nextCandidates;
        if (nextPreferredId !== requestedPreferredId) {
          requestedPreferredId = nextPreferredId;
          resetAll();
          activeId = null;
          const preferred = nextCandidates.find(
            (candidate) => candidate.environmentId === nextPreferredId,
          );
          if (preferred !== undefined) activate(preferred.environmentId, nowMs);
        }
      }),
    reportHealth: (environmentId, health, nowMs) =>
      run(nowMs, () => {
        switch (health) {
          case "healthy":
            phoneOffline = false;
            downSince.delete(environmentId);
            if (!healthySince.has(environmentId)) healthySince.set(environmentId, nowMs);
            lastHealthyAt.set(environmentId, nowMs);
            if (environmentId === activeId) {
              failedUntil.delete(environmentId);
              consecutiveFailures = 0;
              holdUntil = null;
            }
            return;
          case "down":
            phoneOffline = false;
            healthySince.delete(environmentId);
            if (!downSince.has(environmentId)) downSince.set(environmentId, nowMs);
            return;
          case "paused":
            // The phone is offline: no machine is at fault, so no grace runs.
            phoneOffline = true;
            healthySince.delete(environmentId);
            downSince.clear();
            return;
          case "idle":
            healthySince.delete(environmentId);
            return;
        }
      }),
    tick: (nowMs) => run(nowMs, () => {}),
    resetFailures: (nowMs) =>
      run(nowMs, () => {
        failedUntil.clear();
        consecutiveFailures = 0;
        holdUntil = null;
        probeMisses = 0;
        nextProbeAt = null;
      }),
    setProbeAllowed: (allowed, nowMs) =>
      run(nowMs, () => {
        probeAllowed = allowed;
      }),
    state: () => snapshot,
    nextDeadlineMs: (nowMs) => {
      const deadlines: Array<number> = [];
      const since = activeId === null ? undefined : downSince.get(activeId);
      if (since !== undefined) deadlines.push(Math.max(since + graceMs, holdUntil ?? -Infinity));
      const preferred = preferredId();
      if (isFailedOver() && preferred !== null) {
        const healthyAt = healthySince.get(preferred);
        if (healthyAt !== undefined) deadlines.push(healthyAt + failbackStableMs);
        if (probe !== null) deadlines.push(probe.startedAt + graceMs);
        else if (nextProbeAt !== null && probeAllowed) deadlines.push(nextProbeAt);
      }
      const pending = deadlines.filter((deadline) => deadline > nowMs);
      return pending.length === 0 ? null : Math.min(...pending);
    },
  };
}

