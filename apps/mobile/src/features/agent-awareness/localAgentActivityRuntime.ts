import type { LiveActivityDismissalPolicy } from "expo-widgets";
import type { Atom, AtomRegistry } from "effect/reactivity";

import type { WatchApprovalReply } from "../watch/watchApprovalHook";
import type { WatchCompanionBridge } from "../watch/watchCompanionBridge";
import {
  buildLocalAgentActivity,
  buildLocalWatchSnapshot,
  localActivityPhase,
  type LocalActivityThread,
  type LocalApprovalAction,
  type LocalApprovalRef,
} from "./localAgentActivity";
import type { PenLiveActivityBridge } from "./penLiveActivityBridge";

/** Everything the card and the Watch are built from, read in one subscription. */
export interface LocalAgentActivityInput {
  readonly threads: ReadonlyArray<LocalActivityThread>;
  readonly approvals: ReadonlyArray<LocalApprovalRef>;
  /** The person's Live Activities preference; null until it has loaded (the card is left as it is). */
  readonly liveActivitiesEnabled: boolean | null;
}

/** The parts of a thread row the card reads (EnvironmentThreadShell). */
export interface LocalActivityShell {
  readonly environmentId: string;
  readonly id: string;
  readonly projectId: string;
  readonly title: string;
  readonly archivedAt: string | null;
  readonly sideChatOf?: string | null | undefined;
  readonly hasPendingApprovals: boolean;
  readonly hasPendingUserInput: boolean;
  readonly latestRun: {
    readonly status: LocalActivityThread["runStatus"] & string;
    readonly completedAt: string | null;
  } | null;
  readonly updatedAt: string;
}

/** The parts of a machine's decision feed the Watch reads (DecisionFeed). */
export interface LocalDecisionFeed {
  readonly items: ReadonlyArray<{
    readonly status: string;
    readonly routedTo?: "parent" | "person";
    readonly pending?: {
      readonly threadId: string;
      readonly requestId: string;
      readonly approval?: unknown;
    };
  }>;
}

/**
 * Picks what the card and the Watch show: threads of connected machines only (a machine's cached rows can be
 * hours old), never archived threads or side chats, and the open approvals each machine routes to the person.
 * Project titles are read only for threads that show.
 */
export function collectLocalAgentActivityInput(input: {
  readonly shells: ReadonlyArray<LocalActivityShell>;
  readonly connectedEnvironmentIds: ReadonlyArray<string>;
  readonly projectTitle: (environmentId: string, projectId: string) => string;
  readonly decisionFeed: (environmentId: string) => LocalDecisionFeed | null;
  readonly liveActivitiesEnabled: boolean | null;
  readonly nowMs: number;
}): LocalAgentActivityInput {
  const connected = new Set(input.connectedEnvironmentIds);
  const threads: LocalActivityThread[] = [];
  for (const shell of input.shells) {
    if (!connected.has(shell.environmentId) || shell.archivedAt !== null || shell.sideChatOf) continue;
    const thread: LocalActivityThread = {
      environmentId: shell.environmentId,
      threadId: shell.id,
      threadTitle: shell.title,
      projectTitle: "",
      hasPendingApprovals: shell.hasPendingApprovals,
      hasPendingUserInput: shell.hasPendingUserInput,
      runStatus: shell.latestRun?.status ?? null,
      runEndedAt: shell.latestRun?.completedAt ?? null,
      updatedAt: shell.updatedAt,
    };
    if (localActivityPhase(thread, input.nowMs) === null) continue;
    threads.push({ ...thread, projectTitle: input.projectTitle(shell.environmentId, shell.projectId) });
  }
  const approvals: LocalApprovalRef[] = [];
  for (const environmentId of connected) {
    for (const item of input.decisionFeed(environmentId)?.items ?? []) {
      if (item.status !== "open" || item.routedTo === "parent") continue;
      if (item.pending === undefined || item.pending.approval === undefined) continue;
      approvals.push({ environmentId, threadId: item.pending.threadId, requestId: item.pending.requestId });
    }
  }
  return { threads, approvals, liveActivitiesEnabled: input.liveActivitiesEnabled };
}

export interface LocalAgentActivityRuntimeDeps {
  readonly registry: AtomRegistry.AtomRegistry;
  readonly source: Atom.Atom<LocalAgentActivityInput>;
  readonly liveActivity: Pick<PenLiveActivityBridge, "publish" | "clear" | "flush">;
  /** A build that can show a Live Activity this runtime owns (no cloud push driving the card). */
  readonly liveActivitySupported: () => boolean;
  /** Whether a card is on screen already (one an earlier run of the app left). */
  readonly hasLiveActivity: () => boolean;
  /** The Watch bridge, or null on a build without one; it gets the approval handler. */
  readonly createWatch: (
    onApprovalDecision: (reply: WatchApprovalReply) => Promise<void>,
  ) => Pick<WatchCompanionBridge, "syncSnapshot" | "startListening" | "dispose"> | null;
  readonly respondToApproval: (
    ref: LocalApprovalRef,
    decision: "accept" | "decline",
  ) => Promise<void>;
  readonly appState: { readonly subscribe: (listener: (state: string) => void) => () => void };
  readonly now: () => number;
  /** An unguessable token per advertised approval. */
  readonly newToken: () => string;
}

/** Most approvals the Watch is offered at once (the feed sends the newest). */
const MAX_WATCH_APPROVALS = 32;

const approvalKey = (ref: LocalApprovalRef) => `${ref.environmentId}\u0000${ref.requestId}`;

let running: (() => void) | null = null;

/**
 * Feeds the Live Activity and the Watch from the phone's thread rows (Part 9 P9-3) for as long as the app
 * session lives. One instance at a time: starting again stops the one before, so nothing subscribes twice.
 *
 * - The card starts only for active work; once shown it gets the final state, and ends when nothing is left.
 *   A card an earlier run left is taken over at start, so it is updated or ended like one this run started.
 * - The person's Live Activities preference ends a shown card at once and keeps it off.
 * - Going to the background flushes the update the bridge was coalescing, so the card shows the last state
 *   before JS suspends; coming back reads again (finished runs age off the card).
 * - A Watch reply is answered only with a token this phone issued for an approval still waiting, on the same
 *   machine, thread and request.
 */
export function startLocalAgentActivity(deps: LocalAgentActivityRuntimeDeps): () => void {
  running?.();
  let stopped = false;
  let cardShown = false;
  try {
    cardShown = deps.liveActivitySupported() && deps.hasLiveActivity();
  } catch {
    cardShown = false;
  }
  let lastWatchKey: string | null = null;
  let issued = new Map<string, LocalApprovalAction>();
  let byToken = new Map<string, LocalApprovalAction>();

  const reissue = (approvals: ReadonlyArray<LocalApprovalRef>): ReadonlyArray<LocalApprovalAction> => {
    const next = new Map<string, LocalApprovalAction>();
    for (const ref of approvals.slice(0, MAX_WATCH_APPROVALS)) {
      const key = approvalKey(ref);
      if (next.has(key)) continue;
      const kept = issued.get(key);
      next.set(
        key,
        kept !== undefined && kept.threadId === ref.threadId
          ? kept
          : {
              environmentId: ref.environmentId,
              threadId: ref.threadId,
              requestId: ref.requestId,
              actionToken: deps.newToken(),
            },
      );
    }
    issued = next;
    byToken = new Map([...next.values()].map((action) => [action.actionToken, action]));
    return [...next.values()];
  };

  const watch = deps.createWatch(async (reply) => {
    const action = stopped ? undefined : byToken.get(reply.actionToken);
    if (
      action === undefined ||
      action.requestId !== reply.approvalId ||
      action.environmentId !== reply.environmentId ||
      action.threadId !== reply.threadId
    ) {
      throw new Error("This approval is no longer waiting on this phone.");
    }
    await deps.respondToApproval(
      { environmentId: action.environmentId, threadId: action.threadId, requestId: action.requestId },
      reply.decision === "approve" ? "accept" : "decline",
    );
  });
  const stopListening = watch?.startListening() ?? (() => {});

  const endCard = (policy: LiveActivityDismissalPolicy) => {
    if (!cardShown) return;
    cardShown = false;
    void deps.liveActivity.clear(policy).catch(() => undefined);
  };

  const publish = (input: LocalAgentActivityInput) => {
    if (stopped) return;
    const nowMs = deps.now();
    const activity = buildLocalAgentActivity(input.threads, nowMs);
    if (input.liveActivitiesEnabled === null) {
      // The preference has not loaded: neither start nor end a card yet.
    } else if (!deps.liveActivitySupported() || !input.liveActivitiesEnabled) {
      endCard("immediate");
    } else if (activity === null) {
      endCard("default");
    } else if (activity.activeCount > 0 || cardShown) {
      cardShown = true;
      void deps.liveActivity.publish(activity).catch(() => undefined);
    }
    if (watch !== null) {
      const approvals = reissue(input.approvals);
      const snapshot = buildLocalWatchSnapshot(activity, approvals, nowMs);
      // The snapshot's time changes on every read; only what the Watch shows decides a new context.
      const key = JSON.stringify({ ...snapshot, updatedAtMs: 0 });
      if (key !== lastWatchKey) {
        lastWatchKey = key;
        void watch.syncSnapshot(snapshot).catch(() => undefined);
      }
    }
  };

  const unsubscribeSource = deps.registry.subscribe(deps.source, publish, { immediate: true });
  const unsubscribeAppState = deps.appState.subscribe((state) => {
    if (state === "background") void deps.liveActivity.flush().catch(() => undefined);
    else if (state === "active") {
      // A Watch app installed while the phone was away gets the current context once.
      lastWatchKey = null;
      publish(deps.registry.get(deps.source));
    }
  });

  const stop = () => {
    if (stopped) return;
    stopped = true;
    unsubscribeSource();
    unsubscribeAppState();
    stopListening();
    watch?.dispose();
    issued = new Map();
    byToken = new Map();
    if (running === stop) running = null;
  };
  running = stop;
  return stop;
}

/**
 * Starts the feed once its module has loaded (it stays out of the startup graph). Stopping before the load
 * finishes means it never starts, so a screen that unmounts early leaves nothing subscribed.
 */
export function startLocalAgentActivityLazily(
  registry: AtomRegistry.AtomRegistry,
  load: () => Promise<(registry: AtomRegistry.AtomRegistry) => () => void>,
): () => void {
  let stopped = false;
  let stopStarted: (() => void) | null = null;
  void load().then(
    (start) => {
      if (!stopped) stopStarted = start(registry);
    },
    (error: unknown) => {
      console.warn("Could not start the Live Activity and Watch feed", error);
    },
  );
  return () => {
    stopped = true;
    stopStarted?.();
    stopStarted = null;
  };
}
