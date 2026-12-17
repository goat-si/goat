import { decodeRemoteMachineThreadId } from "@goat2/client";

import {
  decodeDoorbell,
  decodeSilentDismissPush,
  notificationDataCandidates,
  silentDismissFromNotification,
  type SilentDismissPush,
} from "./doorbell";
import { extractAgentNotificationDeepLink } from "./notificationPayload";

/** Wire payload of `HostFrame::NotificationDismissed` (N-2). */
export interface MobileNotificationDismissedFrame {
  readonly sequence: number;
  readonly threadId: string;
  readonly requestId?: string;
  readonly reason: "request_resolved" | "thread_read";
  readonly threadOpenAsks: number;
  readonly badgeCount?: number;
}

/** Structural subset of `expo-notifications`'s `Notification` used for matching and dismissal. */
export interface PresentedNotificationLike {
  readonly date?: number;
  readonly request: {
    readonly identifier: string;
    readonly content: {
      readonly data?: unknown;
      readonly threadIdentifier?: string | null;
      readonly badge?: number | null;
    };
    readonly trigger?: unknown;
  };
}

export interface MobileNotificationDismissPort {
  getPresentedNotificationsAsync(): Promise<ReadonlyArray<PresentedNotificationLike>>;
  dismissNotificationAsync(identifier: string): Promise<void>;
  setBadgeCountAsync(count: number): Promise<boolean>;
}

export interface AuthoritativeThreadSnapshot {
  readonly hasPendingAsk: boolean;
  readonly lastVisitedAtMs: number | null;
  readonly latestActivityAtMs: number;
  readonly markedUnread: boolean;
}

export interface AuthoritativeEnvironmentSnapshot {
  /** True only when the environment's complete decision feed has loaded (fail-closed while false). */
  readonly feedLoaded: boolean;
  /** True only when the environment's thread shells snapshot is live and caught up (fail-closed while false). */
  readonly shellsLoaded: boolean;
  /** Thread ids currently carrying at least one open ask on this environment. */
  readonly openAskThreadIds: ReadonlySet<string>;
  /** Exact request ids currently open on this environment. */
  readonly openRequestIds: ReadonlySet<string>;
  /** Known thread read/activity watermarks keyed by thread id. */
  readonly threads: ReadonlyMap<string, AuthoritativeThreadSnapshot>;
}

export interface AuthoritativeStateInput {
  readonly connectedEnvironmentIds: ReadonlyArray<string>;
  readonly summaryBadgeCount: number;
  /** True only when EVERY connected environment has a loaded decision feed (prevents partial-load transient 0). */
  readonly allConnectedFeedsLoaded: boolean;
  readonly environments: ReadonlyMap<string, AuthoritativeEnvironmentSnapshot>;
  readonly activeThreadOnScreen?: { readonly environmentId: string; readonly threadId: string } | null;
}

interface PresentedNotificationMeta {
  readonly identifier: string;
  readonly environmentId?: string;
  readonly threadId?: string;
  readonly threadIdentifier?: string;
  readonly requestId?: string;
  readonly isAsk: boolean;
  readonly dateMs?: number;
}

interface EnvWsState {
  sessionEpoch: number;
  highestSeenSeq: number;
  highestBadgeSeq: number;
  seenSequences: Set<number>;
  lastThreadReadSeq: Map<string, number>;
  lastThreadSweepSeq: Map<string, number>;
  seenRequestIds: Set<string>;
}

const MAX_SEEN_PUSH_EVENTS = 256;
const MAX_SEEN_WS_SEQUENCES = 512;
const MAX_SEEN_REQUEST_IDS = 512;
const MAX_BADGE_COUNT = 1_000_000;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function nonEmptyString(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function parseNormalizedThreadDeepLink(
  deepLink: string | null,
): { readonly environmentId: string; readonly threadId: string } | null {
  if (deepLink === null) return null;
  const match = /^\/threads\/([^/]+)\/([^/]+)$/.exec(deepLink);
  if (!match?.[1] || !match[2]) return null;
  try {
    const environmentId = decodeURIComponent(match[1]);
    const threadId = decodeURIComponent(match[2]);
    if (environmentId.length === 0 || threadId.length === 0) return null;
    return { environmentId, threadId };
  } catch {
    return null;
  }
}

function normalizeDateMs(value: unknown): number | undefined {
  if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) return undefined;
  // iOS UNNotification.date is seconds since 1970 (~1.7e9); Android Date.getTime() is milliseconds (~1.7e12).
  return value >= 1e9 && value < 1e11 ? Math.round(value * 1000) : Math.round(value);
}

function clampBadge(value: number): number {
  if (!Number.isFinite(value) || value <= 0) return 0;
  return Math.min(Math.floor(value), MAX_BADGE_COUNT);
}

function rememberBounded<T>(set: Set<T>, value: T, max: number): void {
  set.add(value);
  if (set.size > max) {
    const oldest = set.values().next().value;
    if (oldest !== undefined) set.delete(oldest);
  }
}

/** Normalizes remote-encoded thread ids (`goat2-remote:<node>:<thread>`) for comparison with host thread ids. */
function threadIdsMatch(candidate: string | undefined, target: string): boolean {
  if (candidate === undefined) return false;
  if (candidate === target) return true;
  const decodedCandidate = decodeRemoteMachineThreadId(candidate);
  if (decodedCandidate && decodedCandidate.threadId === target) return true;
  const decodedTarget = decodeRemoteMachineThreadId(target);
  if (decodedTarget && decodedTarget.threadId === candidate) return true;
  return false;
}

function extractPresentedMeta(notification: PresentedNotificationLike): PresentedNotificationMeta {
  const identifier = notification.request.identifier;
  const threadIdentifier = nonEmptyString(notification.request.content.threadIdentifier);
  const dateMs = normalizeDateMs(notification.date);

  for (const data of notificationDataCandidates(notification)) {
    const doorbell = decodeDoorbell(data);
    if (doorbell !== null) {
      return {
        identifier,
        ...(doorbell.environmentId === undefined ? {} : { environmentId: doorbell.environmentId }),
        ...(doorbell.threadId === undefined ? {} : { threadId: doorbell.threadId }),
        ...(threadIdentifier === undefined ? {} : { threadIdentifier }),
        isAsk: doorbell.kind === "needs_you",
        ...(dateMs === undefined ? {} : { dateMs }),
      };
    }

    if (data.kind === "goat-bot-attention") {
      const requestObj = isRecord(data.request) ? data.request : undefined;
      const environmentId = nonEmptyString(data.environmentId);
      const threadId =
        nonEmptyString(data.threadId) ??
        nonEmptyString(requestObj?.threadId) ??
        nonEmptyString(data.taskId);
      const requestId = nonEmptyString(data.requestId) ?? nonEmptyString(requestObj?.requestId);
      return {
        identifier,
        ...(environmentId === undefined ? {} : { environmentId }),
        ...(threadId === undefined ? {} : { threadId }),
        ...(threadIdentifier === undefined ? {} : { threadIdentifier }),
        ...(requestId === undefined ? {} : { requestId }),
        isAsk: requestId !== undefined || requestObj !== undefined,
        ...(dateMs === undefined ? {} : { dateMs }),
      };
    }

    const deepLink = extractAgentNotificationDeepLink({ notification });
    const parsedLink = parseNormalizedThreadDeepLink(deepLink);
    const environmentId = nonEmptyString(data.environmentId) ?? parsedLink?.environmentId;
    const threadId = nonEmptyString(data.threadId) ?? parsedLink?.threadId;
    const requestId = nonEmptyString(data.requestId);
    if (environmentId !== undefined || threadId !== undefined || requestId !== undefined) {
      return {
        identifier,
        ...(environmentId === undefined ? {} : { environmentId }),
        ...(threadId === undefined ? {} : { threadId }),
        ...(threadIdentifier === undefined ? {} : { threadIdentifier }),
        ...(requestId === undefined ? {} : { requestId }),
        isAsk: data.kind === "needs_you" || requestId !== undefined,
        ...(dateMs === undefined ? {} : { dateMs }),
      };
    }
  }

  return {
    identifier,
    ...(threadIdentifier === undefined ? {} : { threadIdentifier }),
    isAsk: false,
    ...(dateMs === undefined ? {} : { dateMs }),
  };
}

function matchesEnvironmentAndThread(
  meta: PresentedNotificationMeta,
  targetEnvironmentId: string | undefined,
  targetThreadId: string,
  pairedEnvironmentCount: number,
): boolean {
  // Never split threadIdentifier on ':'; only check exact equality.
  const exactThreadIdentifierMatch =
    targetEnvironmentId !== undefined
      ? meta.threadIdentifier === `${targetEnvironmentId}:${targetThreadId}`
      : false;

  if (targetEnvironmentId === undefined) {
    // Missing environment fails closed when more than one machine is paired, and never matches
    // a notification bound to a specific environment.
    if (pairedEnvironmentCount > 1 || meta.environmentId !== undefined) return false;
    return (
      threadIdsMatch(meta.threadId, targetThreadId) ||
      (meta.threadId === undefined && meta.threadIdentifier === targetThreadId)
    );
  }

  if (meta.environmentId !== undefined) {
    if (meta.environmentId !== targetEnvironmentId) return false;
    return threadIdsMatch(meta.threadId, targetThreadId) || exactThreadIdentifierMatch;
  }

  // Presented notification omitted environmentId: match exact `<env>:<thread>` threadIdentifier,
  // or bare threadId only when at most one machine is paired so provenance is unambiguous.
  if (exactThreadIdentifierMatch) return true;
  if (pairedEnvironmentCount > 1) return false;
  return (
    threadIdsMatch(meta.threadId, targetThreadId) ||
    (meta.threadId === undefined && meta.threadIdentifier === targetThreadId)
  );
}

function createEnvWsState(sessionEpoch = 1): EnvWsState {
  return {
    sessionEpoch,
    highestSeenSeq: 0,
    highestBadgeSeq: 0,
    seenSequences: new Set(),
    lastThreadReadSeq: new Map(),
    lastThreadSweepSeq: new Map(),
    seenRequestIds: new Set(),
  };
}

function threadStillHasOpenAsk(
  auth: AuthoritativeEnvironmentSnapshot,
  threadId: string,
): boolean {
  return (
    hasMatchingThreadInSet(auth.openAskThreadIds, threadId) ||
    findAuthoritativeThread(auth.threads, threadId)?.hasPendingAsk === true
  );
}

function nonAskContradictedByLiveReadState(
  auth: AuthoritativeEnvironmentSnapshot,
  threadId: string,
  meta: PresentedNotificationMeta,
): boolean {
  if (!auth.shellsLoaded) return false;
  const thread = findAuthoritativeThread(auth.threads, threadId);
  if (thread === undefined) return false;
  if (thread.markedUnread) return true;
  if (thread.lastVisitedAtMs !== null && meta.dateMs !== undefined && meta.dateMs > thread.lastVisitedAtMs) {
    return true;
  }
  return false;
}

export interface MobileNotificationDismissCoordinatorOptions {
  /** `"ios"` calls `setBadgeCountAsync(count)` for all `count >= 0`; `"android"` skips it so `BadgeHelper.cancelAll()` never wipes ongoing activity. */
  readonly platform: string;
  readonly notifications: MobileNotificationDismissPort;
  /** Called when a WS sequence jump suggests missed `DismissHub` events so the runtime can trigger reconciliation. */
  readonly onGapDetected?: (environmentId: string) => void;
}

export interface MobileNotificationDismissCoordinator {
  setPairedEnvironments(environmentIds: ReadonlyArray<string>): Promise<void>;
  setEnvironmentConnected(environmentId: string, connected: boolean): void;
  resetEnvironmentSession(environmentId: string): number;
  handleWsDismissal(
    environmentId: string,
    frame: MobileNotificationDismissedFrame,
    sessionEpoch?: number,
  ): Promise<boolean>;
  handleSilentDismissPush(notificationOrData: PresentedNotificationLike | Record<string, unknown>): Promise<boolean>;
  invalidateAuthoritative(): void;
  syncAuthoritativeState(input: AuthoritativeStateInput): Promise<void>;
}

/**
 * Coordinates mobile cross-device notification dismissal and OS app-icon badge sync (Slice N-2b):
 * - Live WS `HostFrame::NotificationDismissed` handling with exact sequence dedup, distinct-request safety,
 *   live revalidation, stale-sequence badge fencing, per-item session-epoch guards, and gap detection.
 * - Foreground/received silent APNs & FCM `dismiss` payload handling with dedup, strict connected live
 *   revalidation (fail-closed while feeds/shells load), timestamp guards, and fail-closed missing-env rules.
 * - Fail-closed authoritative snapshot reconciliation on connect/resume/feed+shell load.
 * - Platform-safe OS badge sync (iOS `setBadgeCountAsync` incl. 0-clear once all connected feeds load;
 *   Android skips Expo's `BadgeHelper` to avoid `cancelAll()` destroying ongoing `t3-agent-activity`).
 */
export function createMobileNotificationDismissCoordinator(
  options: MobileNotificationDismissCoordinatorOptions,
): MobileNotificationDismissCoordinator {
  const pairedEnvs = new Set<string>();
  const connectedEnvs = new Set<string>();
  const wsStateByEnv = new Map<string, EnvWsState>();
  const seenPushEvents = new Set<string>();
  const lastPushSeqByEnv = new Map<string, number>();
  const disconnectedPushBadgeByEnv = new Map<string, number>();
  const authoritativeByEnv = new Map<string, AuthoritativeEnvironmentSnapshot>();
  let liveSummaryBadgeCount: number | null = null;
  let lastAppliedBadge: number | null = null;
  let authoritativeSyncGen = 0;
  let authoritativeDirty = false;
  let queue: Promise<void> = Promise.resolve();

  const enqueue = <T>(work: () => Promise<T>): Promise<T> => {
    const next = queue.then(work, work);
    queue = next.then(
      () => undefined,
      () => undefined,
    );
    return next;
  };

  const envStateOf = (environmentId: string): EnvWsState => {
    let state = wsStateByEnv.get(environmentId);
    if (state === undefined) {
      state = createEnvWsState(1);
      wsStateByEnv.set(environmentId, state);
    }
    return state;
  };

  const isSessionEpochCurrent = (environmentId: string, sessionEpoch: number | undefined): boolean =>
    sessionEpoch === undefined || sessionEpoch === envStateOf(environmentId).sessionEpoch;

  const applyBadgeCount = async (rawCount: number): Promise<void> => {
    // On Android, expo-notifications's BadgeHelper.setBadgeCount(0) calls NotificationManager.cancelAll(),
    // which destroys ongoing t3-agent-activity Live Updates and unrelated alerts, while positive ShortcutBadger
    // writes would stay stuck non-zero if 0 is skipped. Android launchers derive dots/counts natively from active
    // tray notifications cleared by dismissNotificationAsync.
    if (options.platform !== "ios") return;
    const count = clampBadge(rawCount);
    if (lastAppliedBadge === count) return;
    try {
      const ok = await options.notifications.setBadgeCountAsync(count);
      if (ok !== false) {
        lastAppliedBadge = count;
      }
    } catch {
      // Ignore permission/simulator badge errors without poisoning lastAppliedBadge.
    }
  };

  const computeAndApplyBestEffortBadge = async (explicitSingleConnectedBadge?: number): Promise<void> => {
    if (pairedEnvs.size === 0 && connectedEnvs.size === 0 && disconnectedPushBadgeByEnv.size === 0) {
      await applyBadgeCount(0);
      return;
    }

    if (connectedEnvs.size > 0) {
      let connectedCount: number | null = null;
      if (connectedEnvs.size === 1 && explicitSingleConnectedBadge !== undefined) {
        connectedCount = clampBadge(explicitSingleConnectedBadge);
      } else if (liveSummaryBadgeCount !== null) {
        connectedCount = clampBadge(liveSummaryBadgeCount);
      }
      if (connectedCount === null) return;

      // Best-effort multi-host merge when some paired environments are offline: use Math.max across
      // disconnected push hints and live summary so overlapping mesh peers are never double-counted
      // and one host's 0 cannot clear another offline host's pending badge.
      let total = connectedCount;
      for (const [envId, hint] of disconnectedPushBadgeByEnv) {
        if (!connectedEnvs.has(envId)) {
          total = Math.max(total, hint);
        }
      }
      await applyBadgeCount(total);
      return;
    }

    if (disconnectedPushBadgeByEnv.size > 0) {
      let maxHint = 0;
      for (const hint of disconnectedPushBadgeByEnv.values()) {
        maxHint = Math.max(maxHint, hint);
      }
      await applyBadgeCount(maxHint);
    }
  };

  const dismissIdentifiers = async (
    identifiers: ReadonlyArray<string>,
    stillValid?: () => boolean,
  ): Promise<boolean> => {
    for (const id of identifiers) {
      if (stillValid !== undefined && !stillValid()) {
        return false;
      }
      try {
        await options.notifications.dismissNotificationAsync(id);
      } catch {
        // Continue dismissing remaining notifications even if one identifier fails.
      }
    }
    return stillValid === undefined || stillValid();
  };

  const resetEnvironmentSession = (environmentId: string): number => {
    const prev = wsStateByEnv.get(environmentId);
    const nextEpoch = (prev?.sessionEpoch ?? 0) + 1;
    wsStateByEnv.set(environmentId, createEnvWsState(nextEpoch));
    return nextEpoch;
  };

  const setPairedEnvironments = (environmentIds: ReadonlyArray<string>): Promise<void> =>
    enqueue(async () => {
      const next = new Set(environmentIds);
      for (const existing of [...pairedEnvs]) {
        if (!next.has(existing)) {
          pairedEnvs.delete(existing);
          connectedEnvs.delete(existing);
          wsStateByEnv.delete(existing);
          lastPushSeqByEnv.delete(existing);
          disconnectedPushBadgeByEnv.delete(existing);
          authoritativeByEnv.delete(existing);
        }
      }
      for (const id of next) pairedEnvs.add(id);
      if (pairedEnvs.size === 0) {
        liveSummaryBadgeCount = 0;
        disconnectedPushBadgeByEnv.clear();
        await applyBadgeCount(0);
      }
    });

  const setEnvironmentConnected = (environmentId: string, connected: boolean): void => {
    if (connected) {
      connectedEnvs.add(environmentId);
      disconnectedPushBadgeByEnv.delete(environmentId);
    } else {
      connectedEnvs.delete(environmentId);
      authoritativeByEnv.delete(environmentId);
      // Invalidate any queued WS operations from the ended session immediately on disconnect.
      resetEnvironmentSession(environmentId);
    }
  };

  const handleWsDismissal = (
    environmentId: string,
    frame: MobileNotificationDismissedFrame,
    sessionEpoch?: number,
  ): Promise<boolean> =>
    enqueue(async () => {
      if (!Number.isSafeInteger(frame.sequence) || frame.sequence < 1) return false;
      const state = envStateOf(environmentId);
      if (!isSessionEpochCurrent(environmentId, sessionEpoch)) {
        return false;
      }
      if (state.seenSequences.has(frame.sequence)) {
        return false;
      }
      rememberBounded(state.seenSequences, frame.sequence, MAX_SEEN_WS_SEQUENCES);

      const previousHighest = state.highestSeenSeq;
      if (
        (previousHighest === 0 && frame.sequence > 1) ||
        (previousHighest > 0 && frame.sequence > previousHighest + 1)
      ) {
        options.onGapDetected?.(environmentId);
      }
      if (frame.sequence > state.highestSeenSeq) {
        state.highestSeenSeq = frame.sequence;
      }

      const prevSweepSeq = state.lastThreadSweepSeq.get(frame.threadId) ?? 0;
      const prevReadSeq = state.lastThreadReadSeq.get(frame.threadId) ?? 0;
      const isFresherForThreadSweep = frame.sequence > prevSweepSeq;
      const isFresherRead = frame.sequence > prevReadSeq;

      let shouldSweepNonAsks = false;
      let shouldSweepThreadAsks = false;
      let exactRequestIdToDismiss: string | undefined;

      if (frame.reason === "thread_read") {
        if (isFresherRead) {
          state.lastThreadReadSeq.set(frame.threadId, frame.sequence);
          shouldSweepNonAsks = true;
        }
        if (isFresherForThreadSweep) {
          state.lastThreadSweepSeq.set(frame.threadId, frame.sequence);
          if (frame.threadOpenAsks === 0) {
            shouldSweepThreadAsks = true;
          }
        }
      } else {
        // reason === "request_resolved": always allow distinct requestId dismissal even if an older host
        // emitted seq 2 before seq 1 concurrently, while fencing thread-wide 0-ask sweeps by sequence!
        if (frame.requestId !== undefined && !state.seenRequestIds.has(frame.requestId)) {
          rememberBounded(state.seenRequestIds, frame.requestId, MAX_SEEN_REQUEST_IDS);
          exactRequestIdToDismiss = frame.requestId;
        }
        if (isFresherForThreadSweep) {
          state.lastThreadSweepSeq.set(frame.threadId, frame.sequence);
          if (frame.threadOpenAsks === 0) {
            shouldSweepThreadAsks = true;
          }
        }
      }

      if (shouldSweepNonAsks || shouldSweepThreadAsks || exactRequestIdToDismiss !== undefined) {
        const authGenBefore = authoritativeSyncGen;
        const presented = await options.notifications.getPresentedNotificationsAsync();
        if (!isSessionEpochCurrent(environmentId, sessionEpoch)) {
          return false;
        }
        const authDirty = authoritativeDirty || authoritativeSyncGen !== authGenBefore;
        const auth = authoritativeByEnv.get(environmentId);
        const toDismiss: Array<string> = [];
        for (const item of presented) {
          const meta = extractPresentedMeta(item);
          if (!matchesEnvironmentAndThread(meta, environmentId, frame.threadId, pairedEnvs.size)) {
            continue;
          }
          if (exactRequestIdToDismiss !== undefined && meta.requestId === exactRequestIdToDismiss) {
            if (authDirty || (auth?.feedLoaded && auth.openRequestIds.has(exactRequestIdToDismiss))) {
              continue;
            }
            toDismiss.push(meta.identifier);
            continue;
          }
          if (shouldSweepThreadAsks && meta.isAsk) {
            // If authoritative tracking is dirty or active for this environment, require loaded
            // feed/shells and revalidate so a stale WS sweep cannot erase a newer ask.
            if (authDirty) continue;
            if (auth !== undefined) {
              if (!auth.feedLoaded) continue;
              if (meta.requestId !== undefined) {
                if (auth.openRequestIds.has(meta.requestId)) continue;
              } else {
                if (!auth.shellsLoaded || threadStillHasOpenAsk(auth, frame.threadId)) continue;
              }
            }
            toDismiss.push(meta.identifier);
            continue;
          }
          if (shouldSweepNonAsks && !meta.isAsk) {
            if (authDirty) continue;
            if (auth !== undefined) {
              if (!auth.shellsLoaded || nonAskContradictedByLiveReadState(auth, frame.threadId, meta)) {
                continue;
              }
            }
            toDismiss.push(meta.identifier);
          }
        }
        const completed = await dismissIdentifiers(
          toDismiss,
          () =>
            isSessionEpochCurrent(environmentId, sessionEpoch) &&
            !authoritativeDirty &&
            authoritativeSyncGen === authGenBefore,
        );
        if (!completed) return false;
      }

      if (!isSessionEpochCurrent(environmentId, sessionEpoch)) {
        return false;
      }

      if (
        frame.badgeCount !== undefined &&
        Number.isFinite(frame.badgeCount) &&
        frame.sequence > state.highestBadgeSeq
      ) {
        state.highestBadgeSeq = frame.sequence;
        const clamped = clampBadge(frame.badgeCount);
        const auth = authoritativeByEnv.get(environmentId);
        // Never flash a transient 0 from a single host's WS frame while its authoritative feed is dirty or loading.
        if (
          connectedEnvs.size <= 1 &&
          !(clamped === 0 && (authoritativeDirty || (auth !== undefined && !auth.feedLoaded)))
        ) {
          await computeAndApplyBestEffortBadge(clamped);
        }
      }

      return true;
    });

  const handleSilentDismissPush = (
    notificationOrData: PresentedNotificationLike | Record<string, unknown>,
  ): Promise<boolean> =>
    enqueue(async () => {
      let push: SilentDismissPush | null = null;
      let pushDateMs: number | undefined;
      if ("request" in notificationOrData && isRecord(notificationOrData.request)) {
        const notif = notificationOrData as PresentedNotificationLike;
        push = silentDismissFromNotification(notif);
        pushDateMs = normalizeDateMs(notif.date);
      } else {
        push = decodeSilentDismissPush(notificationOrData);
      }
      if (push === null) return false;
      if (seenPushEvents.has(push.eventId)) return false;
      rememberBounded(seenPushEvents, push.eventId, MAX_SEEN_PUSH_EVENTS);

      const envKey = push.environmentId ?? "__default__";
      if (push.sequence !== undefined) {
        const prevSeq = lastPushSeqByEnv.get(envKey) ?? 0;
        if (push.sequence <= prevSeq) return false;
        lastPushSeqByEnv.set(envKey, push.sequence);
      }

      const envId = push.environmentId;
      const isConnected = envId !== undefined && connectedEnvs.has(envId);

      // Fail closed on missing environment when >1 machine is paired.
      const canMatchNotifications = envId !== undefined || pairedEnvs.size <= 1;
      if (canMatchNotifications) {
        const authGenBefore = authoritativeSyncGen;
        const presented = await options.notifications.getPresentedNotificationsAsync();
        const authDirty = authoritativeDirty || authoritativeSyncGen !== authGenBefore;
        const auth = envId !== undefined ? authoritativeByEnv.get(envId) : undefined;
        const toDismiss: Array<string> = [];

        for (const item of presented) {
          const meta = extractPresentedMeta(item);
          if (!matchesEnvironmentAndThread(meta, envId, push.threadId, pairedEnvs.size)) {
            continue;
          }

          if (isConnected) {
            // While connected, NEVER fall through to unverified disconnected dismissal: fail closed until
            // fresh authoritative live feed/shell snapshots prove the notification is actually settled.
            if (authDirty || auth === undefined) continue;
            if (push.requestId !== undefined) {
              if (meta.requestId !== push.requestId) continue;
              if (!auth.feedLoaded || auth.openRequestIds.has(push.requestId)) continue;
              toDismiss.push(meta.identifier);
              continue;
            }
            if (meta.isAsk) {
              if (!auth.feedLoaded) continue;
              if (meta.requestId !== undefined) {
                if (auth.openRequestIds.has(meta.requestId)) continue;
              } else {
                if (!auth.shellsLoaded || threadStillHasOpenAsk(auth, push.threadId)) continue;
              }
              toDismiss.push(meta.identifier);
            } else {
              if (!auth.shellsLoaded) continue;
              const thread = findAuthoritativeThread(auth.threads, push.threadId);
              if (
                thread === undefined ||
                thread.markedUnread ||
                thread.lastVisitedAtMs === null ||
                thread.lastVisitedAtMs < thread.latestActivityAtMs
              ) {
                continue;
              }
              if (meta.dateMs !== undefined && thread.lastVisitedAtMs < meta.dateMs) {
                continue;
              }
              toDismiss.push(meta.identifier);
            }
            continue;
          }

          // Disconnected path (no live WS): match explicit requestId or guard against strictly newer alerts.
          if (push.requestId !== undefined) {
            if (meta.requestId === push.requestId) {
              toDismiss.push(meta.identifier);
            }
            continue;
          }
          if (pushDateMs !== undefined && meta.dateMs !== undefined && meta.dateMs > pushDateMs) {
            continue;
          }
          toDismiss.push(meta.identifier);
        }

        await dismissIdentifiers(
          toDismiss,
          () => !isConnected || (!authoritativeDirty && authoritativeSyncGen === authGenBefore),
        );
      }

      if (push.badgeCount !== undefined) {
        // While connected, live WS / decisionInbox owns the badge (do not let delayed silent push clobber it).
        if (!isConnected) {
          disconnectedPushBadgeByEnv.set(envKey, clampBadge(push.badgeCount));
          await computeAndApplyBestEffortBadge();
        }
      }

      return true;
    });

  const syncAuthoritativeState = (input: AuthoritativeStateInput): Promise<void> => {
    const syncGen = ++authoritativeSyncGen;
    return enqueue(async () => {
      // Drop superseded queued snapshots so stale connected lists never clobber newer state.
      if (syncGen !== authoritativeSyncGen) return;
      authoritativeDirty = false;

      // Never mutate connectedEnvs or sessionEpoch here: setEnvironmentConnected owns connection lifecycle.
      // Only retain snapshots for environments that are currently connected (or in input if standalone).
      const activeConnected =
        connectedEnvs.size > 0
          ? [...connectedEnvs]
          : [...input.connectedEnvironmentIds];

      for (const [envId, snap] of input.environments) {
        if (connectedEnvs.size === 0 || connectedEnvs.has(envId)) {
          authoritativeByEnv.set(envId, snap);
        }
      }

      // Authoritative fail-closed reconciliation of presented notifications across currently connected environments.
      if (input.environments.size > 0) {
        const presented = await options.notifications.getPresentedNotificationsAsync();
        if (syncGen !== authoritativeSyncGen) return;
        const toDismiss: Array<string> = [];
        for (const item of presented) {
          const meta = extractPresentedMeta(item);
          if (meta.environmentId === undefined || meta.threadId === undefined) continue;
          if (connectedEnvs.size > 0 && !connectedEnvs.has(meta.environmentId)) continue;
          const snap = input.environments.get(meta.environmentId);
          if (snap === undefined) continue;

          const viewingNow =
            input.activeThreadOnScreen !== null &&
            input.activeThreadOnScreen !== undefined &&
            input.activeThreadOnScreen.environmentId === meta.environmentId &&
            threadIdsMatch(meta.threadId, input.activeThreadOnScreen.threadId);

          if (meta.isAsk) {
            // Fail closed unless the complete decision feed is loaded, and for thread-level asks without
            // a requestId also require live thread shells so capped/unlisted asks are never prematurely cleared.
            if (!snap.feedLoaded) continue;
            if (meta.requestId !== undefined) {
              if (!snap.openRequestIds.has(meta.requestId)) {
                toDismiss.push(meta.identifier);
              }
            } else {
              if (!snap.shellsLoaded) continue;
              if (!threadStillHasOpenAsk(snap, meta.threadId)) {
                toDismiss.push(meta.identifier);
              }
            }
          } else {
            if (viewingNow) {
              toDismiss.push(meta.identifier);
              continue;
            }
            if (!snap.shellsLoaded) continue;
            const thread = findAuthoritativeThread(snap.threads, meta.threadId);
            if (
              thread === undefined ||
              thread.markedUnread ||
              thread.lastVisitedAtMs === null ||
              thread.lastVisitedAtMs < thread.latestActivityAtMs
            ) {
              continue;
            }
            if (meta.dateMs !== undefined && thread.lastVisitedAtMs < meta.dateMs) {
              continue;
            }
            toDismiss.push(meta.identifier);
          }
        }
        const completed = await dismissIdentifiers(toDismiss, () => syncGen === authoritativeSyncGen);
        if (!completed) return;
      }

      if (syncGen !== authoritativeSyncGen) return;

      // Require ALL currently connected environments' feeds to be loaded before updating badge from summary,
      // preventing partial multi-host feed load from flashing a transient 0.
      const allActiveConnectedFeedsLoaded =
        activeConnected.length > 0 &&
        input.allConnectedFeedsLoaded &&
        activeConnected.every((envId) => authoritativeByEnv.get(envId)?.feedLoaded === true);

      if (allActiveConnectedFeedsLoaded) {
        liveSummaryBadgeCount = clampBadge(input.summaryBadgeCount);
        await computeAndApplyBestEffortBadge();
      } else if (pairedEnvs.size === 0 && activeConnected.length === 0) {
        liveSummaryBadgeCount = 0;
        await applyBadgeCount(0);
      }
    });
  };

  const invalidateAuthoritative = () => {
    authoritativeSyncGen += 1;
    authoritativeDirty = true;
  };

  return {
    setPairedEnvironments,
    setEnvironmentConnected,
    resetEnvironmentSession,
    handleWsDismissal,
    handleSilentDismissPush,
    invalidateAuthoritative,
    syncAuthoritativeState,
  };
}

function hasMatchingThreadInSet(set: ReadonlySet<string>, threadId: string): boolean {
  if (set.has(threadId)) return true;
  const decoded = decodeRemoteMachineThreadId(threadId);
  if (decoded && set.has(decoded.threadId)) return true;
  for (const entry of set) {
    if (threadIdsMatch(entry, threadId)) return true;
  }
  return false;
}

function findAuthoritativeThread(
  threads: ReadonlyMap<string, AuthoritativeThreadSnapshot>,
  threadId: string,
): AuthoritativeThreadSnapshot | undefined {
  const exact = threads.get(threadId);
  if (exact !== undefined) return exact;
  const decoded = decodeRemoteMachineThreadId(threadId);
  if (decoded) {
    const byInner = threads.get(decoded.threadId);
    if (byInner !== undefined) return byInner;
  }
  for (const [key, value] of threads) {
    if (threadIdsMatch(key, threadId)) return value;
  }
  return undefined;
}
