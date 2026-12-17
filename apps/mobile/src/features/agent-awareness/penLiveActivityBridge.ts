import type { LiveActivity, LiveActivityDismissalPolicy } from "expo-widgets";

import type { AgentActivityPhase, AgentActivityProps } from "../../widgets/AgentActivity";
import {
  dismissEndedAgentLiveActivities,
  endAgentLiveActivity,
  getAgentLiveActivities,
  startAgentLiveActivity,
  supportsLocalAgentLiveActivity,
  updateAgentLiveActivity,
} from "./agentLiveActivity";
import {
  LIVE_ACTIVITY_LOW_POWER_COALESCE_MS,
  LIVE_ACTIVITY_PROGRESS_COALESCE_MS,
} from "./liveActivityIntervals";

export { LIVE_ACTIVITY_LOW_POWER_COALESCE_MS, LIVE_ACTIVITY_PROGRESS_COALESCE_MS };

/** Default stale deadline horizon (15 minutes) so an unreachable phone never displays stale work as running. */
export const LIVE_ACTIVITY_DEFAULT_STALE_MS = 15 * 60 * 1_000;

export interface LiveActivityTimerDriver {
  readonly setTimeout: (fn: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
}

export interface PenLiveActivityBridgeDeps {
  readonly now?: () => number;
  readonly timers?: LiveActivityTimerDriver;
  readonly staleAfterMs?: number;
  readonly progressCoalesceMs?: number;
  readonly lowPowerCoalesceMs?: number;
  readonly isSupported?: () => boolean;
  readonly isEnabled?: () => boolean;
  readonly isLowPowerMode?: () => boolean;
  readonly getActivities?: () => ReadonlyArray<LiveActivity<AgentActivityProps>>;
  readonly dismissEnded?: () => void;
  readonly startActivity?: (
    props: AgentActivityProps,
    staleDate?: Date,
  ) => LiveActivity<AgentActivityProps> | null;
  readonly updateActivity?: (
    activity: LiveActivity<AgentActivityProps>,
    props: AgentActivityProps,
    staleDate?: Date,
  ) => Promise<void>;
  readonly endActivity?: (
    activity: LiveActivity<AgentActivityProps>,
    dismissalPolicy?: LiveActivityDismissalPolicy,
  ) => Promise<void>;
}

export interface PenLiveActivityBridge {
  readonly publish: (snapshot: AgentActivityProps) => Promise<void>;
  readonly clear: (dismissalPolicy?: LiveActivityDismissalPolicy) => Promise<void>;
  readonly flush: () => Promise<void>;
  readonly dispose: () => void;
}

function isImmediateFlushPhase(phase: AgentActivityPhase): boolean {
  return (
    phase === "waiting_for_approval" ||
    phase === "waiting_for_input" ||
    phase === "failed" ||
    phase === "completed"
  );
}

/**
 * Returns true when a snapshot carries an approval/input request, failure, completion, or zero active agents.
 */
export function requiresImmediateLiveActivityFlush(snapshot: AgentActivityProps): boolean {
  if (snapshot.activeCount <= 0) return true;
  return snapshot.activities.some((row) => isImmediateFlushPhase(row.phase));
}

function urgentTransitionKey(snapshot: AgentActivityProps): string {
  const parts: Array<string> = [snapshot.activeCount <= 0 ? "zero" : "active"];
  for (const row of snapshot.activities) {
    if (isImmediateFlushPhase(row.phase)) {
      parts.push(`${row.environmentId}\0${row.threadId}\0${row.phase}\0${row.status}`);
    }
  }
  return parts.join("\n");
}

function snapshotSignature(snapshot: AgentActivityProps): string {
  return JSON.stringify({
    title: snapshot.title,
    subtitle: snapshot.subtitle,
    activeCount: snapshot.activeCount,
    activities: snapshot.activities.map((row) => ({
      environmentId: row.environmentId,
      threadId: row.threadId,
      projectTitle: row.projectTitle,
      threadTitle: row.threadTitle,
      modelTitle: row.modelTitle,
      phase: row.phase,
      status: row.status,
      deepLink: row.deepLink,
    })),
  });
}

/**
 * Bridges local/Pen agent activity snapshots into iOS Live Activity & Dynamic Island with:
 * - >= 2s coalescing for routine `starting`/`running` progress updates (widened in Low Power Mode)
 * - 0ms immediate flush for `waiting_for_approval`, `waiting_for_input`, `failed`, and `completed`
 * - Single serialized operation queue + monotonic generation checks so slow updates can never
 *   complete out-of-order and overwrite a newer approval/failure state or a `clear()`
 * - Deduplication of identical snapshots and cleanup of any duplicate Live Activity cards.
 */
export function createPenLiveActivityBridge(
  deps: PenLiveActivityBridgeDeps = {},
): PenLiveActivityBridge {
  const now = deps.now ?? Date.now;
  const timers: LiveActivityTimerDriver = deps.timers ?? {
    setTimeout: (fn, ms) => setTimeout(fn, ms),
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
  };
  const staleAfterMs = deps.staleAfterMs ?? LIVE_ACTIVITY_DEFAULT_STALE_MS;
  const baseCoalesceMs = Math.max(
    LIVE_ACTIVITY_PROGRESS_COALESCE_MS,
    deps.progressCoalesceMs ?? LIVE_ACTIVITY_PROGRESS_COALESCE_MS,
  );
  const lowPowerCoalesceMs = Math.max(
    baseCoalesceMs,
    deps.lowPowerCoalesceMs ?? LIVE_ACTIVITY_LOW_POWER_COALESCE_MS,
  );
  const isSupported = deps.isSupported ?? supportsLocalAgentLiveActivity;
  const isEnabled = deps.isEnabled ?? (() => true);
  const isLowPowerMode = deps.isLowPowerMode ?? (() => false);
  const getActivities = deps.getActivities ?? getAgentLiveActivities;
  const dismissEnded = deps.dismissEnded ?? dismissEndedAgentLiveActivities;
  const startActivity = deps.startActivity ?? startAgentLiveActivity;
  const updateActivity = deps.updateActivity ?? updateAgentLiveActivity;
  const endActivity = deps.endActivity ?? endAgentLiveActivity;

  let disposed = false;
  let generation = 0;
  let inFlightCount = 0;
  let lastFlushedAtMs: number | null = null;
  let lastFlushedSignature: string | null = null;
  let lastFlushedUrgentKey: string | null = null;
  let lastSubmittedUrgentKey: string | null = null;
  let hasKnownActivity = false;
  let pendingSnapshot: AgentActivityProps | null = null;
  let pendingTimer: unknown = null;
  let opQueue: Promise<void> = Promise.resolve();

  const enqueueOp = (work: () => Promise<void>): Promise<void> => {
    inFlightCount += 1;
    const run = async () => {
      try {
        await work();
      } finally {
        inFlightCount -= 1;
      }
    };
    const next = opQueue.then(run, run);
    opQueue = next.catch(() => undefined);
    return next;
  };

  const cancelPendingTimer = () => {
    if (pendingTimer !== null) {
      timers.clearTimeout(pendingTimer);
      pendingTimer = null;
    }
  };

  const currentCoalesceMs = () => (isLowPowerMode() ? lowPowerCoalesceMs : baseCoalesceMs);

  const commitSnapshot = (snapshot: AgentActivityProps, targetGeneration: number): Promise<void> => {
    lastSubmittedUrgentKey = urgentTransitionKey(snapshot);
    return enqueueOp(async () => {
      if (disposed || targetGeneration !== generation || !isSupported() || !isEnabled()) return;
      const signature = snapshotSignature(snapshot);
      if (signature === lastFlushedSignature) return;

      dismissEnded();
      const existing = getActivities();
      const primary = existing[0] ?? null;

      if (existing.length > 1) {
        for (const duplicate of existing.slice(1)) {
          await endActivity(duplicate, "immediate").catch(() => undefined);
        }
      }

      if (disposed || targetGeneration !== generation) return;

      const staleDate = new Date(now() + staleAfterMs);
      if (primary === null) {
        hasKnownActivity = false;
        if (snapshot.activeCount <= 0 && snapshot.activities.length === 0) return;
        const started = startActivity(snapshot, staleDate);
        if (started !== null && !disposed) {
          hasKnownActivity = true;
          lastFlushedAtMs = now();
          lastFlushedSignature = signature;
          lastFlushedUrgentKey = urgentTransitionKey(snapshot);
        }
        return;
      }

      hasKnownActivity = true;
      await updateActivity(primary, snapshot, staleDate);
      if (!disposed) {
        lastFlushedAtMs = now();
        lastFlushedSignature = signature;
        lastFlushedUrgentKey = urgentTransitionKey(snapshot);
      }
    });
  };

  const flush = (): Promise<void> => {
    cancelPendingTimer();
    const next = pendingSnapshot;
    pendingSnapshot = null;
    if (next === null) return opQueue;
    const targetGeneration = ++generation;
    return commitSnapshot(next, targetGeneration);
  };

  const publish = (snapshot: AgentActivityProps): Promise<void> => {
    if (disposed || !isSupported() || !isEnabled()) return Promise.resolve();
    const signature = snapshotSignature(snapshot);
    if (inFlightCount === 0 && pendingSnapshot === null && signature === lastFlushedSignature) {
      return Promise.resolve();
    }

    const nextUrgentKey = urgentTransitionKey(snapshot);
    const baselineUrgentKey = inFlightCount > 0 ? lastSubmittedUrgentKey : lastFlushedUrgentKey;
    const hasNewUrgentTransition =
      requiresImmediateLiveActivityFlush(snapshot) && nextUrgentKey !== baselineUrgentKey;
    // Only query native getActivities() when we don't already hold a known started activity,
    // avoiding synchronous ActivityKit IPC on every coalesced progress tick.
    if (
      lastFlushedAtMs === null ||
      hasNewUrgentTransition ||
      (!hasKnownActivity && getActivities().length === 0)
    ) {
      cancelPendingTimer();
      pendingSnapshot = null;
      const targetGeneration = ++generation;
      return commitSnapshot(snapshot, targetGeneration);
    }

    const elapsedMs = Math.max(0, now() - lastFlushedAtMs);
    const coalesceWindowMs = currentCoalesceMs();
    if (elapsedMs >= coalesceWindowMs) {
      cancelPendingTimer();
      pendingSnapshot = null;
      const targetGeneration = ++generation;
      return commitSnapshot(snapshot, targetGeneration);
    }

    pendingSnapshot = snapshot;
    if (pendingTimer === null) {
      const remainingMs = Math.max(1, coalesceWindowMs - elapsedMs);
      pendingTimer = timers.setTimeout(() => {
        pendingTimer = null;
        const queued = pendingSnapshot;
        pendingSnapshot = null;
        if (queued !== null && !disposed) {
          const targetGeneration = ++generation;
          void commitSnapshot(queued, targetGeneration);
        }
      }, remainingMs);
    }
    return Promise.resolve();
  };

  const clear = (dismissalPolicy: LiveActivityDismissalPolicy = "immediate"): Promise<void> => {
    cancelPendingTimer();
    pendingSnapshot = null;
    lastSubmittedUrgentKey = null;
    const targetGeneration = ++generation;
    return enqueueOp(async () => {
      if (targetGeneration !== generation) return;
      lastFlushedSignature = null;
      lastFlushedUrgentKey = null;
      lastSubmittedUrgentKey = null;
      lastFlushedAtMs = null;
      hasKnownActivity = false;
      if (!isSupported()) return;
      const existing = getActivities();
      for (const activity of existing) {
        await endActivity(activity, dismissalPolicy).catch(() => undefined);
      }
      if (targetGeneration === generation) {
        lastFlushedSignature = null;
        lastFlushedAtMs = null;
      }
    });
  };

  const dispose = (): void => {
    disposed = true;
    generation += 1;
    cancelPendingTimer();
    pendingSnapshot = null;
  };

  return { publish, clear, flush, dispose };
}

let sharedBridge: PenLiveActivityBridge | null = null;

function readNativeLowPowerMode(): boolean {
  const host = globalThis as unknown as {
    readonly expo?: {
      readonly modules?: {
        readonly GoatBackgroundQuiesce?: { readonly isLowPowerModeEnabled?: () => boolean };
      };
    };
  };
  try {
    return host.expo?.modules?.GoatBackgroundQuiesce?.isLowPowerModeEnabled?.() === true;
  } catch {
    return false;
  }
}

export function getSharedPenLiveActivityBridge(): PenLiveActivityBridge {
  sharedBridge ??= createPenLiveActivityBridge({
    isLowPowerMode: readNativeLowPowerMode,
  });
  return sharedBridge;
}

export function publishPenLiveActivitySnapshot(snapshot: AgentActivityProps): Promise<void> {
  return getSharedPenLiveActivityBridge().publish(snapshot);
}

export function clearPenLiveActivity(
  dismissalPolicy: LiveActivityDismissalPolicy = "immediate",
): Promise<void> {
  return getSharedPenLiveActivityBridge().clear(dismissalPolicy);
}
