import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { GOAT2_NOTIFICATIONS_METHODS, type Goat2MobilePresenceInput } from "@goat2/client/notifications";
import { isHandoffPending, type DecisionFeed, type EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { Atom, type AtomRegistry } from "effect/reactivity";
import * as Notifications from "expo-notifications";
import { AppState, Platform } from "react-native";

import { environmentCatalog } from "../../connection/catalog";
import { connectionAtomRuntime } from "../../connection/runtime";
import { connectedEnvironmentIdsAtom } from "../../state/presentation";
import { serverEnvironment } from "../../state/server";
import { environmentShell } from "../../state/shell";
import { decisionInbox, environmentThreadShells } from "../../state/threads";
import { buildMobilePresencePayload, parseThreadOnScreen } from "./mobilePresence";
import {
  createMobileNotificationDismissCoordinator,
  type AuthoritativeEnvironmentSnapshot,
  type AuthoritativeThreadSnapshot,
  type MobileNotificationDismissedFrame,
  type PresentedNotificationLike,
} from "./notificationDismissSync";

export interface MobilePresenceViewState {
  readonly threadOnScreen: string | null;
  readonly onInboxScreen: boolean;
  readonly liveEnvironmentId?: EnvironmentId | undefined;
}

type DynamicNotificationsClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown> | Stream.Stream<unknown, unknown>) | undefined
>;

function isNotificationDismissedFrame(value: unknown): value is MobileNotificationDismissedFrame {
  if (typeof value !== "object" || value === null) return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.sequence === "number" &&
    typeof record.threadId === "string" &&
    (record.reason === "request_resolved" || record.reason === "thread_read") &&
    typeof record.threadOpenAsks === "number"
  );
}

function parseTimestampMs(iso: string | null | undefined): number | null {
  if (iso === null || iso === undefined || iso.length === 0) return null;
  const parsed = Date.parse(iso);
  return Number.isFinite(parsed) ? parsed : null;
}

function isFeedComplete(feed: DecisionFeed | null): feed is DecisionFeed {
  if (feed === null) return false;
  if (
    feed.handoffsTotal !== undefined &&
    feed.handoffs !== undefined &&
    feed.handoffsTotal > feed.handoffs.length
  ) {
    return false;
  }
  return true;
}

function collectFeedOpenState(feed: DecisionFeed): {
  readonly openAskThreadIds: ReadonlySet<string>;
  readonly openRequestIds: ReadonlySet<string>;
} {
  const openAskThreadIds = new Set<string>();
  const openRequestIds = new Set<string>();
  for (const item of feed.items) {
    if (item.status !== "open") continue;
    if (item.pending !== undefined) {
      openAskThreadIds.add(item.pending.threadId);
      openRequestIds.add(item.pending.requestId);
    } else if (item.from.threadId !== undefined) {
      openAskThreadIds.add(item.from.threadId);
      openRequestIds.add(item.id);
    }
  }
  if (feed.handoffs !== undefined) {
    for (const entry of feed.handoffs) {
      if (!isHandoffPending(entry.handoff.state)) continue;
      openAskThreadIds.add(entry.handoff.requestedBy.threadId);
      openRequestIds.add(String(entry.handoff.handoffId));
    }
  }
  return { openAskThreadIds, openRequestIds };
}

/**
 * Starts the mobile cross-surface notification dismiss and badge-sync runtime (Slice N-2b):
 * - Subscribes to each paired environment's `EnvironmentSupervisor.session` (`goat2.notifications.subscribeDismissals`)
 *   BEFORE emitting `set_client_presence` on that exact session, so the host activates `notification_dismissed`
 *   forwarding on every cold start and reconnect without race gaps.
 * - Consumes `consumeDismissalsOverflow` on session attach and reconciles on overflow or sequence gaps.
 * - Listens to `Notifications.addNotificationReceivedListener` for foreground/received silent APNs & FCM `dismiss`
 *   payloads.
 * - Reconciles presented notifications and OS app icon badge fail-closed against loaded `decisionInbox` feeds and
 *   live thread shells on connect, feed/shell updates, and `AppState` resume.
 */
const AUTHORITATIVE_SYNC_COALESCE_MS = 250;

export function startMobileNotificationDismissSync(
  registry: AtomRegistry.AtomRegistry,
  readViewState: () => MobilePresenceViewState,
): () => void {
  let disposed = false;
  let syncTimer: ReturnType<typeof setTimeout> | null = null;

  const cancelScheduledSync = () => {
    if (syncTimer !== null) {
      clearTimeout(syncTimer);
      syncTimer = null;
    }
  };

  const readPresenceInput = (environmentId: EnvironmentId, appActive: boolean): Goat2MobilePresenceInput => {
    const view = readViewState();
    return buildMobilePresencePayload({
      liveEnvironmentId: view.liveEnvironmentId,
      environmentId,
      appActive,
      threadOnScreen: view.threadOnScreen,
      onInboxScreen: view.onInboxScreen,
    });
  };

  const syncAuthoritativeNow = () => {
    if (disposed) return;
    const connectedIds = registry.get(connectedEnvironmentIdsAtom);
    const summary = registry.get(decisionInbox.summaryAtom);
    const shells = registry.get(environmentThreadShells.quietThreadShellsAtom);
    const environments = new Map<string, AuthoritativeEnvironmentSnapshot>();
    let allConnectedFeedsLoaded = connectedIds.length > 0;

    const shellsByEnv = new Map<string, Map<string, AuthoritativeThreadSnapshot>>();
    for (const shell of shells) {
      let byThread = shellsByEnv.get(shell.environmentId);
      if (byThread === undefined) {
        byThread = new Map();
        shellsByEnv.set(shell.environmentId, byThread);
      }
      const lastVisitedAtMs = parseTimestampMs(shell.lastVisitedAt);
      const completedAtMs =
        parseTimestampMs(shell.notificationCompletedAt) ??
        parseTimestampMs(shell.latestRun?.completedAt) ??
        0;
      byThread.set(shell.id, {
        hasPendingAsk: shell.hasPendingApprovals || shell.hasPendingUserInput,
        lastVisitedAtMs,
        latestActivityAtMs: completedAtMs,
        markedUnread: shell.markedUnreadCompletionAt !== undefined && shell.markedUnreadCompletionAt !== null,
      });
    }

    for (const envId of connectedIds) {
      const feed = registry.get(serverEnvironment.decisionFeed(envId));
      const feedLoaded = isFeedComplete(feed);
      if (!feedLoaded) allConnectedFeedsLoaded = false;
      const shellStatus = registry.get(environmentShell.statusAtom(envId));
      const shellsLoaded = shellStatus === "live";
      const openState =
        feed !== null
          ? collectFeedOpenState(feed)
          : { openAskThreadIds: new Set<string>(), openRequestIds: new Set<string>() };
      environments.set(envId, {
        feedLoaded,
        shellsLoaded,
        openAskThreadIds: openState.openAskThreadIds,
        openRequestIds: openState.openRequestIds,
        threads: shellsByEnv.get(envId) ?? new Map(),
      });
    }

    const view = readViewState();
    const parsedActive =
      AppState.currentState === "active" ? parseThreadOnScreen(view.threadOnScreen) : null;

    void coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: connectedIds,
      summaryBadgeCount: summary.count,
      allConnectedFeedsLoaded,
      environments,
      activeThreadOnScreen: parsedActive,
    });
  };

  // Invalidate any in-flight native scan synchronously on state changes so a superseded
  // snapshot can never dismiss a newly opened request, while coalescing native IPC calls.
  const scheduleAuthoritativeSync = () => {
    if (disposed) return;
    coordinator.invalidateAuthoritative();
    if (syncTimer !== null) return;
    syncTimer = setTimeout(() => {
      syncTimer = null;
      syncAuthoritativeNow();
    }, AUTHORITATIVE_SYNC_COALESCE_MS);
  };

  const coordinator = createMobileNotificationDismissCoordinator({
    platform: Platform.OS,
    notifications: {
      getPresentedNotificationsAsync: async () =>
        (await Notifications.getPresentedNotificationsAsync()) as unknown as ReadonlyArray<PresentedNotificationLike>,
      dismissNotificationAsync: (identifier) => Notifications.dismissNotificationAsync(identifier),
      setBadgeCountAsync: (count) => Notifications.setBadgeCountAsync(count),
    },
    onGapDetected: () => {
      syncAuthoritativeNow();
    },
  });

  // Per-environment session stream: attaches `subscribeDismissals` FIRST, checks early-buffer overflow,
  // then sends `set_client_presence` on that exact session, and routes every `notification_dismissed` frame.
  const sessionWatchers = new Map<EnvironmentId, () => void>();
  const startWatchingEnvironment = (environmentId: EnvironmentId): (() => void) => {
    const atom = connectionAtomRuntime.atom(
      Stream.unwrap(
        Effect.gen(function* () {
          const envRegistry = yield* EnvironmentRegistry.EnvironmentRegistry;
          return envRegistry.followStream(
            environmentId,
            Stream.unwrap(
              Effect.gen(function* () {
                const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
                return SubscriptionRef.changes(supervisor.session).pipe(
                  Stream.switchMap((sessionOption) => {
                    if (Option.isNone(sessionOption)) {
                      coordinator.setEnvironmentConnected(environmentId, false);
                      return Stream.empty;
                    }
                    const sessionEpoch = coordinator.resetEnvironmentSession(environmentId);
                    coordinator.setEnvironmentConnected(environmentId, true);
                    const client = sessionOption.value.client as unknown as DynamicNotificationsClient;
                    const subscribeDismissals = client[GOAT2_NOTIFICATIONS_METHODS.subscribeDismissals];
                    const consumeOverflow = client[GOAT2_NOTIFICATIONS_METHODS.consumeDismissalsOverflow];
                    const setPresence = client[GOAT2_NOTIFICATIONS_METHODS.setPresence];
                    const dismissalsStream =
                      typeof subscribeDismissals === "function"
                        ? (subscribeDismissals() as Stream.Stream<unknown, unknown>).pipe(
                            Stream.tap((raw) =>
                              Effect.sync(() => {
                                if (!disposed && isNotificationDismissedFrame(raw)) {
                                  void coordinator.handleWsDismissal(environmentId, raw, sessionEpoch);
                                }
                              }),
                            ),
                            Stream.catch(() => Stream.empty),
                          )
                        : Stream.empty;
                    const presenceAndOverflowEffect = Effect.gen(function* () {
                      if (disposed) return;
                      if (typeof consumeOverflow === "function") {
                        const overflowed = yield* (
                          consumeOverflow() as Effect.Effect<unknown, unknown>
                        ).pipe(Effect.catch(() => Effect.succeed(false)));
                        if (overflowed === true) {
                          syncAuthoritativeNow();
                        }
                      }
                      if (typeof setPresence === "function") {
                        const payload = readPresenceInput(
                          environmentId,
                          AppState.currentState === "active",
                        );
                        yield* (setPresence(payload) as Effect.Effect<unknown, unknown>).pipe(
                          Effect.catch(() => Effect.void),
                        );
                      }
                    });
                    // Left branch attaches the dismissal watcher before right branch emits set_client_presence.
                    return Stream.merge(
                      dismissalsStream,
                      Stream.fromEffect(presenceAndOverflowEffect).pipe(Stream.drain),
                    );
                  }),
                );
              }),
            ),
          );
        }),
      ),
    );
    const release = registry.mount(atom);
    return () => {
      release();
      coordinator.setEnvironmentConnected(environmentId, false);
    };
  };

  const unsubscribeCatalog = registry.subscribe(
    environmentCatalog.catalogValueAtom,
    (catalog) => {
      if (!catalog.isReady) return;
      const ids = [...catalog.entries.keys()];
      void coordinator.setPairedEnvironments(ids);
      for (const [id, stop] of sessionWatchers) {
        if (!catalog.entries.has(id)) {
          stop();
          sessionWatchers.delete(id);
        }
      }
      for (const id of ids) {
        if (!sessionWatchers.has(id)) {
          sessionWatchers.set(id, startWatchingEnvironment(id));
        }
      }
      scheduleAuthoritativeSync();
    },
    { immediate: true },
  );

  // Track feed identity/completeness and shell status ONLY for connected environments
  // (bounded by MAX_ACTIVE_MOBILE_SOCKETS), preserving array identity when unchanged so
  // streaming shell updates do not trigger redundant 250 ms invalidation/rescan churn.
  type ConnectedInputTuple = {
    readonly envId: EnvironmentId;
    readonly feed: DecisionFeed | null;
    readonly shellStatus: string;
  };
  let prevConnectedInputs: ReadonlyArray<ConnectedInputTuple> = [];
  const connectedAuthoritativeInputsAtom = Atom.make((get) => {
    const connectedIds = get(connectedEnvironmentIdsAtom);
    const next: Array<ConnectedInputTuple> = connectedIds.map((envId) => ({
      envId,
      feed: get(serverEnvironment.decisionFeed(envId)),
      shellStatus: get(environmentShell.statusAtom(envId)),
    }));
    if (
      next.length === prevConnectedInputs.length &&
      next.every((entry, index) => {
        const prev = prevConnectedInputs[index];
        return (
          prev !== undefined &&
          prev.envId === entry.envId &&
          prev.feed === entry.feed &&
          prev.shellStatus === entry.shellStatus
        );
      })
    ) {
      return prevConnectedInputs;
    }
    prevConnectedInputs = next;
    return next;
  });
  const unsubscribeConnected = registry.subscribe(
    connectedAuthoritativeInputsAtom,
    () => scheduleAuthoritativeSync(),
    { immediate: false },
  );

  const summaryMountAtom = Atom.make((get) => {
    const summary = get(decisionInbox.summaryAtom);
    const shells = get(environmentThreadShells.quietThreadShellsAtom);
    return { count: summary.count, shells };
  });
  const unsubscribeSummary = registry.subscribe(
    summaryMountAtom,
    () => scheduleAuthoritativeSync(),
    { immediate: true },
  );

  const receivedSub = Notifications.addNotificationReceivedListener((notification) => {
    if (disposed) return;
    void coordinator.handleSilentDismissPush(
      notification as unknown as PresentedNotificationLike,
    );
  });

  const appStateSub = AppState.addEventListener("change", (nextState) => {
    if (nextState === "active") {
      cancelScheduledSync();
      syncAuthoritativeNow();
    }
  });

  return () => {
    disposed = true;
    cancelScheduledSync();
    appStateSub.remove();
    receivedSub.remove();
    unsubscribeSummary();
    unsubscribeConnected();
    unsubscribeCatalog();
    for (const stop of sessionWatchers.values()) stop();
    sessionWatchers.clear();
  };
}
