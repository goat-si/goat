import type {
  DecisionFeed,
  DecisionHandoff,
  DecisionItem as DurableDecision,
  Handoff,
  OrchestrationV2TurnItem,
  ScopedThreadRef,
} from "@goat2/contracts";
import {
  BotId,
  ChannelTaskId,
  EnvironmentId,
  isHandoffPending,
  RuntimeRequestId,
  ThreadId,
  TurnItemId,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { Atom } from "effect/reactivity";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "../goat2/remoteThreadIdentity.ts";
import type { EnvironmentPresentation } from "../connection/presentation.ts";
import type { EnvironmentCatalogState } from "./connections.ts";
import { parseThreadKey, threadKey, threadRefsEqual } from "./entities.ts";
import type { EnvironmentThreadShell } from "./models.ts";
import type { createEnvironmentThreadDetailAtoms } from "./threadDetail.ts";
import type {
  ThreadPendingApproval,
  ThreadPendingSecret,
  ThreadPendingUserInput,
} from "./threadRequests.ts";

/** Who is asked first, and the names the server resolved; person when the server said nothing. */
export type DecisionRouting = {
  readonly routedTo: "parent" | "person";
  readonly threadTitle?: string;
  readonly parentRef?: ScopedThreadRef;
  readonly parentTitle?: string;
  readonly escalation?: { readonly by: string; readonly at: string; readonly reason: string };
};

export type DecisionItem = {
  readonly id: string;
  readonly ref: ScopedThreadRef;
  readonly createdAt: string;
  readonly routing: DecisionRouting;
} & (
  | { readonly kind: "approval"; readonly request: ThreadPendingApproval }
  | { readonly kind: "user_input"; readonly request: ThreadPendingUserInput }
  | { readonly kind: "decision"; readonly decision: DurableDecision }
  /** An approval handoff; its card answers it through the handoff RPCs. */
  | { readonly kind: "handoff"; readonly handoff: Handoff }
  /** A pending secret request; answered directly through SecretRequestCard without exposing values. */
  | { readonly kind: "secret"; readonly item: ThreadPendingSecret }
);

export type DecisionRequestTarget = ScopedThreadRef & {
  readonly requestId: RuntimeRequestId;
  readonly requestKind?: "handoff";
  readonly originEnvironmentId?: EnvironmentId;
  readonly originTaskId?: ChannelTaskId;
  readonly originBotId?: BotId;
  readonly originDetail?: "external";
};

export function readDecisionRequestTarget(
  search: Readonly<Record<string, unknown>> | undefined,
): DecisionRequestTarget | undefined {
  const { environmentId, threadId, requestId } = search ?? {};
  if (
    typeof environmentId !== "string" ||
    !environmentId ||
    typeof threadId !== "string" ||
    !threadId ||
    typeof requestId !== "string" ||
    !requestId
  )
    return undefined;
  return {
    environmentId: EnvironmentId.make(environmentId),
    threadId: ThreadId.make(threadId),
    requestId: RuntimeRequestId.make(requestId),
    ...(search?.requestKind === "handoff"
      ? {
          requestKind: "handoff",
          ...(typeof search.originEnvironmentId === "string" &&
          search.originEnvironmentId &&
          typeof search.originTaskId === "string" &&
          search.originTaskId
            ? {
                originEnvironmentId: EnvironmentId.make(search.originEnvironmentId),
                originTaskId: ChannelTaskId.make(search.originTaskId),
                ...(typeof search.originBotId === "string" && search.originBotId
                  ? { originBotId: BotId.make(search.originBotId) }
                  : {}),
                ...(search.originDetail === "external" ? { originDetail: "external" } : {}),
              }
            : {}),
        }
      : {}),
  };
}

export function targetedHandoffRead(target: DecisionRequestTarget | undefined) {
  return target?.requestKind === "handoff"
    ? {
        environmentId: target.environmentId,
        input: { threadId: target.threadId, itemId: TurnItemId.make(target.requestId) },
      }
    : undefined;
}

export function targetedHandoffItem(
  target: DecisionRequestTarget,
  item: OrchestrationV2TurnItem | null,
): DecisionItem | undefined {
  if (
    item?.type !== "human_handoff" ||
    item.threadId !== target.threadId ||
    item.handoff.requestedBy.threadId !== target.threadId ||
    item.handoff.handoffId !== String(target.requestId) ||
    item.handoff.kind !== "approval" ||
    !isHandoffPending(item.handoff.state)
  )
    return undefined;
  return handoffDecision(target.environmentId, item.handoff, PERSON);
}

export function matchesDecisionRequest(item: DecisionItem, target: DecisionRequestTarget) {
  return (
    item.ref.environmentId === target.environmentId &&
    item.ref.threadId === target.threadId &&
    (item.kind === "handoff"
      ? String(item.handoff.handoffId) === target.requestId
      : item.kind === "secret"
        ? String(item.item.id) === target.requestId
        : item.kind !== "decision" && item.request.requestId === target.requestId)
  );
}

const PERSON: DecisionRouting = { routedTo: "person" };

/** What the inbox says about approvals open beyond the ones its capped feed lists. */
export function unlistedApprovalsNotice(count: number) {
  return count === 1
    ? "1 older approval is not listed here. It is docked in its thread, which the thread list shows as waiting for you."
    : `${count} older approvals are not listed here. Each is docked in its thread, which the thread list shows as waiting for you.`;
}

/**
 * The reason sent with a person's answer. The server requires one: a projected request passes it
 * to its asking thread's response, a durable decision drops it. A blank reason names the choice.
 */
export function decisionAnswerReason(reason: string, choice: string) {
  const typed = reason.trim();
  return typed.length > 0 ? typed : `Chose ${choice}.`.slice(0, 2000);
}

/** A durable decision delivers only the chosen option, so clients ask for no reason. */
export function durableDecisionAnswer(decision: DurableDecision, optionId: string) {
  const option = decision.options.find((entry) => entry.id === optionId);
  if (option === undefined) return null;
  return {
    id: decision.id,
    optionId,
    reason: decisionAnswerReason("", option.label),
    ...(decision.from.host !== undefined ? { host: decision.from.host } : {}),
  };
}
const compareStrings = (left: string, right: string) => (left < right ? -1 : left > right ? 1 : 0);
const pendingKey = (environmentId: string, threadId: string, requestId: string) =>
  JSON.stringify([environmentId, threadId, requestId]);
const decisionKey = (environmentId: string, id: string, host?: string) =>
  host === undefined
    ? JSON.stringify(["decision", environmentId, id])
    : JSON.stringify(["decision", environmentId, id, host]);
const handoffKey = (environmentId: string, id: string) =>
  JSON.stringify(["handoff", environmentId, id]);

const handoffDecision = (
  environmentId: EnvironmentId,
  handoff: Handoff,
  routing: DecisionRouting,
): DecisionItem => ({
  id: handoffKey(environmentId, handoff.handoffId),
  ref: { environmentId, threadId: handoff.requestedBy.threadId },
  kind: "handoff",
  createdAt: DateTime.formatIso(handoff.createdAt),
  routing,
  handoff,
});

function handoffRouting(environmentId: EnvironmentId, entry: DecisionHandoff): DecisionRouting {
  return {
    routedTo: "person",
    threadTitle: entry.threadTitle,
    ...(entry.parentThreadId === undefined
      ? {}
      : { parentRef: { environmentId, threadId: entry.parentThreadId } }),
    ...(entry.parentThreadTitle === undefined ? {} : { parentTitle: entry.parentThreadTitle }),
  };
}

function routingOf(
  environmentId: EnvironmentId,
  item: DurableDecision,
  relayHost?: string,
): DecisionRouting {
  const rawParentThreadId = item.from.parentThreadId;
  const parentThreadId =
    rawParentThreadId === undefined
      ? undefined
      : relayHost !== undefined
        ? ThreadId.make(encodeRemoteMachineThreadId(relayHost, rawParentThreadId))
        : ThreadId.make(rawParentThreadId);
  return {
    routedTo: item.routedTo ?? "person",
    ...(item.from.threadTitle === undefined ? {} : { threadTitle: item.from.threadTitle }),
    ...(parentThreadId === undefined
      ? {}
      : { parentRef: { environmentId, threadId: parentThreadId } }),
    ...(item.from.parentThreadTitle === undefined
      ? {}
      : { parentTitle: item.from.parentThreadTitle }),
    ...(item.escalation === undefined ? {} : { escalation: item.escalation }),
  };
}

/** Feed items the inbox lists: open, from a thread here, and durable, a projected request, or a
 * Hub-forwarded remote pending request (projected from a remote peer's `needs_you` card). */
function listedFeedItems(feed: DecisionFeed) {
  return feed.items.filter(
    (item) =>
      item.status === "open" &&
      (item.source === "pending_request"
        ? item.pending !== undefined ||
          (item.from.host !== undefined &&
            item.from.host.trim().length > 0 &&
            item.from.threadId !== undefined)
        : item.from.threadId !== undefined),
  );
}

const forwardedRemoteHost = (
  item: DurableDecision,
  environmentId: EnvironmentId,
): string | undefined => {
  const host = item.from.host?.trim();
  return host !== undefined && host.length > 0 && host !== environmentId ? host : undefined;
};

/** Thread id for a Hub-forwarded remote pending_request item (with or without an inline `pending` body). */
const forwardedPendingThreadId = (
  item: DurableDecision,
  environmentId: EnvironmentId,
): ThreadId | undefined => {
  if (item.pending !== undefined) return item.pending.threadId;
  if (item.source === "pending_request" && forwardedRemoteHost(item, environmentId) !== undefined) {
    return item.from.threadId;
  }
  return undefined;
};

function environmentOwnerId(
  catalog: EnvironmentCatalogState,
  environmentId: EnvironmentId,
): string {
  const entry = catalog.entries.get(environmentId);
  if (entry !== undefined) {
    if (entry.target._tag === "Goat2PenConnectionTarget") {
      return entry.target.nodeId;
    }
    if (
      entry.profile._tag === "Some" &&
      entry.profile.value._tag === "HubProxyConnectionProfile"
    ) {
      return entry.profile.value.nodeId;
    }
  }
  return environmentId;
}

function canonicalThreadKey(
  catalog: EnvironmentCatalogState,
  ref: ScopedThreadRef,
): string {
  const decoded = decodeRemoteMachineThreadId(ref.threadId);
  if (decoded !== null) {
    return JSON.stringify([decoded.nodeId, decoded.threadId]);
  }
  return JSON.stringify([environmentOwnerId(catalog, ref.environmentId), ref.threadId]);
}

function canonicalOwnerThreadKey(ownerId: string, rawThreadId: string): string {
  return JSON.stringify([ownerId, rawThreadId]);
}

function selectRelayByCanonicalThread(
  connectedSorted: ReadonlyArray<EnvironmentId>,
  feedsByEnvironment: ReadonlyMap<EnvironmentId, DecisionFeed | null>,
  remoteHints: ReadonlyArray<EnvironmentThreadShell>,
): ReadonlyMap<string, EnvironmentId> {
  const chosen = new Map<string, EnvironmentId>();
  // Pass 1: loaded feeds in sorted environment order (preferred over hint-only Hubs).
  for (const environmentId of connectedSorted) {
    const feed = feedsByEnvironment.get(environmentId) ?? null;
    if (feed === null) continue;
    for (const item of listedFeedItems(feed)) {
      const host = forwardedRemoteHost(item, environmentId);
      const rawThreadId =
        item.pending?.threadId ??
        forwardedPendingThreadId(item, environmentId) ??
        item.from.threadId;
      if (!host || !rawThreadId) continue;
      const key = canonicalOwnerThreadKey(host, rawThreadId);
      if (!chosen.has(key)) chosen.set(key, environmentId);
    }
  }
  // Pass 2: shell remoteHints sorted by Hub environmentId so shell array order never flips routes.
  const sortedHints = [...remoteHints].sort((left, right) =>
    compareStrings(left.environmentId, right.environmentId),
  );
  for (const thread of sortedHints) {
    const machine = thread.source.remoteMachine;
    if (machine === undefined) continue;
    const decoded = decodeRemoteMachineThreadId(thread.id);
    const rawThreadId = decoded?.threadId ?? thread.id;
    const key = canonicalOwnerThreadKey(machine.nodeId, rawThreadId);
    if (!chosen.has(key)) chosen.set(key, thread.environmentId);
  }
  return chosen;
}

function resolveConnectedRemoteEnvironment(
  catalog: EnvironmentCatalogState,
  connected: ReadonlyArray<EnvironmentId>,
  host: string,
): EnvironmentId | undefined {
  for (const candidate of connected) {
    if (candidate === host) return candidate;
    const entry = catalog.entries.get(candidate);
    if (entry === undefined) continue;
    if (entry.target._tag === "Goat2PenConnectionTarget" && entry.target.nodeId === host) {
      return candidate;
    }
    if (
      entry.profile._tag === "Some" &&
      entry.profile.value._tag === "HubProxyConnectionProfile" &&
      entry.profile.value.nodeId === host
    ) {
      return candidate;
    }
  }
  return undefined;
}

export function isDecisionItemRemoved(
  snapshot: {
    readonly items: ReadonlyArray<DecisionItem>;
    readonly authoritativeRefs: ReadonlyArray<ScopedThreadRef>;
    readonly feedEnvironments?: ReadonlyArray<EnvironmentId>;
    readonly catalogEnvironments?: ReadonlyArray<EnvironmentId>;
  },
  id: string,
): boolean {
  if (snapshot.items.some((item) => item.id === id)) return false;
  // Pending ids are [environmentId, threadId, requestId]; feed-owned ones [kind, environmentId, id].
  const [first, second] = JSON.parse(id) as [string, string, string];
  if (first === "decision" || first === "handoff")
    return (
      (snapshot.feedEnvironments ?? []).some((environmentId) => environmentId === second) ||
      (snapshot.catalogEnvironments !== undefined &&
        !snapshot.catalogEnvironments.some((environmentId) => environmentId === second))
    );
  return snapshot.authoritativeRefs.some(
    (ref) => ref.environmentId === first && ref.threadId === second,
  );
}

/**
 * Whether an item cannot be answered yet but has not gone: a feed-owned item (durable decision or
 * approval handoff) while its still-enabled environment's feed is away, a thread request while its
 * thread loads or fails to. An environment removed or disabled has taken its items with it.
 */
export function isDecisionItemWaiting(
  snapshot: {
    readonly feedEnvironments: ReadonlyArray<EnvironmentId>;
    readonly catalogEnvironments?: ReadonlyArray<EnvironmentId>;
    readonly loadingRefs: ReadonlyArray<ScopedThreadRef>;
    readonly errors: ReadonlyArray<{ readonly ref: ScopedThreadRef }>;
  },
  item: DecisionItem,
): boolean {
  if (item.kind === "decision" || item.kind === "handoff")
    return (
      !snapshot.feedEnvironments.includes(item.ref.environmentId) &&
      (snapshot.catalogEnvironments === undefined ||
        snapshot.catalogEnvironments.includes(item.ref.environmentId))
    );
  return (
    snapshot.loadingRefs.some((ref) => threadRefsEqual([ref], [item.ref])) ||
    snapshot.errors.some(({ ref }) => threadRefsEqual([ref], [item.ref]))
  );
}

/** Same approvals in the same states: feed updates decode fresh objects, so compare what shows. */
function sameHandoffs(left: ReadonlyArray<Handoff>, right: ReadonlyArray<Handoff>) {
  return (
    left.length === right.length &&
    left.every(
      (handoff, index) =>
        handoff.handoffId === right[index]?.handoffId && handoff.state === right[index]?.state,
    )
  );
}

export function orderDecisionQueue(
  items: ReadonlyArray<DecisionItem>,
  skipOrder: ReadonlyArray<string>,
): ReadonlyArray<DecisionItem> {
  const skipped = new Map<string, number>();
  for (const id of skipOrder) {
    if (!skipped.has(id)) skipped.set(id, skipped.size);
  }
  const rank = (item: DecisionItem) => (item.routing.routedTo === "person" ? 0 : 1);
  return [...items].sort((left, right) => {
    const leftSkip = skipped.get(left.id);
    const rightSkip = skipped.get(right.id);
    if (leftSkip !== undefined || rightSkip !== undefined) {
      if (leftSkip === undefined) return -1;
      if (rightSkip === undefined) return 1;
      return leftSkip - rightSkip;
    }
    return (
      rank(left) - rank(right) ||
      compareStrings(left.createdAt, right.createdAt) ||
      compareStrings(left.id, right.id)
    );
  });
}

export function skipDecisionItem(
  items: ReadonlyArray<DecisionItem>,
  skipOrder: ReadonlyArray<string>,
  id: string,
): ReadonlyArray<string> {
  const liveIds = new Set(items.map((item) => item.id));
  const next = [...new Set(skipOrder)].filter((key) => liveIds.has(key) && key !== id);
  if (liveIds.has(id)) next.push(id);
  return next;
}

const REMOTE_WATCH_LIMIT = 200;

type Summary = {
  /** Items the person should act on now. */
  readonly count: number;
  /** Everything listed, including items a parent agent is handling first. */
  readonly total: number;
  readonly refs: ReadonlyArray<ScopedThreadRef>;
};

export function createDecisionInboxAtoms(input: {
  readonly catalogValueAtom: Atom.Atom<EnvironmentCatalogState>;
  readonly threadShellsAtom: Atom.Atom<ReadonlyArray<EnvironmentThreadShell>>;
  readonly presentationAtom: (
    environmentId: EnvironmentId,
  ) => Atom.Atom<EnvironmentPresentation | null>;
  readonly details: Pick<
    ReturnType<typeof createEnvironmentThreadDetailAtoms>,
    "pendingRequestsAtom" | "pendingHandoffsAtom" | "statusAtom" | "errorAtom"
  > & Partial<Pick<ReturnType<typeof createEnvironmentThreadDetailAtoms>, "stateAtom">>;
  /** GOAT 2 on mobile projects durable thread decisions as answerable user inputs too. */
  readonly threadBackedDecisions?: boolean;
  /** The environment's decision feed; null while unavailable (older servers, no read scope). */
  readonly feedAtom?: (environmentId: EnvironmentId) => Atom.Atom<DecisionFeed | null>;
}) {
  // Use the live thread for a local decision even while the next feed snapshot is in flight.
  const projectedRequest = (item: DurableDecision, environmentId: EnvironmentId) => {
    if (item.pending) return item.pending;
    const threadId = item.from.threadId;
    if (!input.threadBackedDecisions || !threadId || forwardedRemoteHost(item, environmentId)) return;
    const prefix = `decision:${threadId}:`;
    if (!item.id.startsWith(prefix) || item.id.length === prefix.length) return;
    return { threadId, requestId: RuntimeRequestId.make(item.id.slice(prefix.length)) };
  };
  // Kept while the same environments are connected in the same order: a presentation change that connects or
  // disconnects nothing (a stage, a retry time) then leaves every reader below as it is.
  let previousConnected: ReadonlyArray<EnvironmentId> = [];
  const connectedAtom = Atom.make((get) => {
    const catalog = get(input.catalogValueAtom);
    const connected: EnvironmentId[] = [];
    for (const [id, entry] of catalog.entries) {
      if (entry.enabled && get(input.presentationAtom(id))?.connection.phase === "connected") {
        connected.push(id);
      }
    }
    if (
      previousConnected.length === connected.length &&
      connected.every((id, index) => previousConnected[index] === id)
    ) {
      return previousConnected;
    }
    previousConnected = connected;
    return previousConnected;
  }).pipe(Atom.withLabel("decision-inbox-connected"));
  // Membership for the loops over every thread and every environment below (a list scan per thread before).
  const connectedSetAtom = Atom.make(
    (get): ReadonlySet<EnvironmentId> => new Set(get(connectedAtom)),
  ).pipe(Atom.withLabel("decision-inbox-connected-set"));

  // The last approval list each enabled environment's feed gave. A disconnected environment keeps
  // its list, so an approval stays listed (and cannot be answered) until a loaded feed drops it.
  // A loaded feed that cannot list approvals (an older server) confirms none, so it forgets them.
  type Known = { readonly handoffs: ReadonlyArray<DecisionHandoff>; readonly open: number };
  let knownHandoffs: ReadonlyMap<EnvironmentId, Known> = new Map();
  const knownHandoffsAtom = Atom.make((get) => {
    const connected = get(connectedSetAtom);
    const next = new Map<EnvironmentId, Known>();
    for (const [id, entry] of get(input.catalogValueAtom).entries) {
      if (!entry.enabled) continue;
      const feed =
        input.feedAtom !== undefined && connected.has(id) ? get(input.feedAtom(id)) : null;
      // A feed that sends only the newest approvals says how many are open in all.
      const known: Known | undefined =
        feed === null
          ? knownHandoffs.get(id)
          : feed.handoffs === undefined
            ? undefined
            : { handoffs: feed.handoffs, open: feed.handoffsTotal ?? feed.handoffs.length };
      if (known !== undefined && known.open > 0) next.set(id, known);
    }
    knownHandoffs = next;
    return next;
  }).pipe(Atom.withLabel("decision-inbox-known-handoffs"));

  let previousSummary: Summary = { count: 0, total: 0, refs: [] };
  const summaryAtom = Atom.make((get) => {
    const catalog = get(input.catalogValueAtom);
    const connected = [...get(connectedAtom)].sort(compareStrings);
    const isConnected = get(connectedSetAtom);
    const unique = new Map<string, ScopedThreadRef>();
    const setUniqueRef = (ref: ScopedThreadRef) => {
      const key = canonicalThreadKey(catalog, ref);
      const existing = unique.get(key);
      if (existing === undefined) {
        unique.set(key, ref);
        return;
      }
      // Prefer a direct owner ref over a Hub-relayed ref for the same canonical owner/thread.
      if (
        decodeRemoteMachineThreadId(existing.threadId) !== null &&
        decodeRemoteMachineThreadId(ref.threadId) === null
      ) {
        unique.set(key, ref);
      }
    };
    const flagged = new Map<EnvironmentId, ScopedThreadRef[]>();
    // Threads flagged only for an approval; a known approval handoff may already count them.
    const approvalOnly = new Set<string>();
    const remoteHints: EnvironmentThreadShell[] = [];
    for (const thread of get(input.threadShellsAtom)) {
      if (isConnected.has(thread.environmentId) && thread.source.remoteMachine && thread.source.remoteNeedsYou) {
        remoteHints.push(thread);
        continue;
      }
      if (
        !isConnected.has(thread.environmentId) ||
        (!thread.hasPendingApprovals && !thread.hasPendingUserInput)
      )
        continue;
      const ref = { environmentId: thread.environmentId, threadId: thread.id };
      const canonKey = canonicalThreadKey(catalog, ref);
      if (!unique.has(canonKey)) {
        const refs = flagged.get(thread.environmentId);
        if (refs === undefined) flagged.set(thread.environmentId, [ref]);
        else refs.push(ref);
      }
      if (!thread.hasPendingUserInput) approvalOnly.add(threadKey(ref));
      setUniqueRef(ref);
    }
    const known = get(knownHandoffsAtom);
    const feedsByEnvironment = new Map<EnvironmentId, DecisionFeed | null>();
    const hasLoadedFeed = new Set<EnvironmentId>();
    for (const environmentId of connected) {
      const feed = input.feedAtom === undefined ? null : get(input.feedAtom(environmentId));
      feedsByEnvironment.set(environmentId, feed);
      if (feed !== null) hasLoadedFeed.add(environmentId);
    }
    // Choose one deterministic relay Hub per canonical (owner, thread) across loaded feeds and hints.
    const chosenRelayByThread = selectRelayByCanonicalThread(
      connected,
      feedsByEnvironment,
      remoteHints,
    );
    const forwardedCounts = new Map<string, number>();
    for (const environmentId of connected) {
      const feed = feedsByEnvironment.get(environmentId) ?? null;
      if (feed === null) continue;
      for (const item of listedFeedItems(feed)) {
        const host = forwardedRemoteHost(item, environmentId);
        const pendingThreadId = forwardedPendingThreadId(item, environmentId);
        if (!host || !pendingThreadId) continue;
        const key = canonicalOwnerThreadKey(host, pendingThreadId);
        if (chosenRelayByThread.get(key) !== environmentId) continue;
        forwardedCounts.set(key, (forwardedCounts.get(key) ?? 0) + 1);
      }
    }
    let count = 0;
    let total = 0;
    // Strongest explicit open-ask count from remote hints per canonical thread (used to reconcile
    // direct-loading shells that only carry a boolean pending flag until their feed loads).
    const hintOpenAsksByCanon = new Map<string, number>();
    // Card counts are hints; opening the Inbox reads the actual requests, including load errors.
    // Older peers only supply a per-thread hint.
    for (const thread of remoteHints) {
      const machine = thread.source.remoteMachine;
      if (machine === undefined) continue;
      const remoteEnv = resolveConnectedRemoteEnvironment(catalog, connected, machine.nodeId);
      if (remoteEnv !== undefined && hasLoadedFeed.has(remoteEnv)) continue;
      const decoded = decodeRemoteMachineThreadId(thread.id);
      const rawThreadId = decoded?.threadId ?? thread.id;
      const canonKey = canonicalOwnerThreadKey(machine.nodeId, rawThreadId);
      const hintAsks = thread.source.remoteOpenAsks ?? 1;
      hintOpenAsksByCanon.set(canonKey, Math.max(hintOpenAsksByCanon.get(canonKey) ?? 0, hintAsks));
      if (unique.has(canonKey)) continue;
      const chosenHub = chosenRelayByThread.get(canonKey) ?? thread.environmentId;
      const ref =
        remoteEnv !== undefined
          ? { environmentId: remoteEnv, threadId: ThreadId.make(rawThreadId) }
          : {
              environmentId: chosenHub,
              threadId: ThreadId.make(encodeRemoteMachineThreadId(machine.nodeId, rawThreadId)),
            };
      setUniqueRef(ref);
      const forwarded = forwardedCounts.get(canonKey) ?? 0;
      const remaining = Math.max(hintAsks - forwarded, 0);
      count += remaining;
      total += remaining;
    }
    for (const environmentId of connected) {
      const feed = feedsByEnvironment.get(environmentId) ?? null;
      if (feed === null) {
        const handoffThreads = new Set(
          (known.get(environmentId)?.handoffs ?? []).map((entry) =>
            threadKey({ environmentId, threadId: entry.handoff.requestedBy.threadId }),
          ),
        );
        for (const ref of flagged.get(environmentId) ?? []) {
          if (approvalOnly.has(threadKey(ref)) && handoffThreads.has(threadKey(ref))) continue;
          const canonKey = canonicalThreadKey(catalog, ref);
          const asks = Math.max(
            1,
            hintOpenAsksByCanon.get(canonKey) ?? 1,
            forwardedCounts.get(canonKey) ?? 1,
          );
          count += asks;
          total += asks;
        }
        continue;
      }
      // A loaded feed is complete, so it alone decides what is counted.
      for (const item of listedFeedItems(feed)) {
        const remoteHost = forwardedRemoteHost(item, environmentId);
        const remoteEnvId =
          remoteHost === undefined
            ? undefined
            : resolveConnectedRemoteEnvironment(catalog, connected, remoteHost);
        if (remoteEnvId !== undefined && hasLoadedFeed.has(remoteEnvId)) {
          continue;
        }
        const threadId =
          projectedRequest(item, environmentId)?.threadId ??
          forwardedPendingThreadId(item, environmentId);
        const relayThreadId = threadId ?? item.from.threadId;
        if (
          remoteHost !== undefined &&
          relayThreadId !== undefined &&
          chosenRelayByThread.get(canonicalOwnerThreadKey(remoteHost, relayThreadId)) !==
            environmentId
        ) {
          continue;
        }
        const alreadyFlaggedOnRemote =
          remoteEnvId !== undefined &&
          threadId !== undefined &&
          (flagged.get(remoteEnvId) ?? []).some((ref) => ref.threadId === threadId);
        if (!alreadyFlaggedOnRemote) {
          total += 1;
          if ((item.routedTo ?? "person") === "person") count += 1;
        }
        if (threadId !== undefined) {
          if (remoteHost === undefined) {
            setUniqueRef({ environmentId, threadId });
          } else if (remoteEnvId !== undefined) {
            setUniqueRef({ environmentId: remoteEnvId, threadId });
          } else {
            setUniqueRef({
              environmentId,
              threadId: ThreadId.make(encodeRemoteMachineThreadId(remoteHost, threadId)),
            });
          }
        }
      }
    }
    // Approval handoffs always wait on the person, including while their environment is away.
    for (const entry of known.values()) {
      count += entry.open;
      total += entry.open;
    }
    const refs = [...unique.values()].sort((left, right) =>
      compareStrings(threadKey(left), threadKey(right)),
    );
    if (
      previousSummary.count === count &&
      previousSummary.total === total &&
      threadRefsEqual(previousSummary.refs, refs)
    )
      return previousSummary;
    previousSummary = { count, total, refs };
    return previousSummary;
  }).pipe(Atom.withLabel("decision-inbox-summary"));

  const makeItemsAtom = (bot?: ScopedThreadRef) => Atom.make((get) => {
    const items: DecisionItem[] = [];
    const authoritativeRefs: ScopedThreadRef[] = [];
    const loadingRefs: ScopedThreadRef[] = [];
    const errors: { readonly ref: ScopedThreadRef; readonly message: string; readonly code?: string | undefined }[] = [];
    const feedEnvironments: EnvironmentId[] = [];
    const catalogEnvironments: EnvironmentId[] = [];
    const catalog = get(input.catalogValueAtom);
    const connected = [...get(connectedAtom)]
      .filter((id) => !bot || id === bot.environmentId)
      .sort(compareStrings);
    for (const [id, entry] of catalog.entries) {
      if (entry.enabled) catalogEnvironments.push(id);
    }
    const feedsByEnvironment = new Map<EnvironmentId, DecisionFeed | null>();
    const hasLoadedFeed = new Set<EnvironmentId>();
    for (const environmentId of connected) {
      const feed = input.feedAtom === undefined ? null : get(input.feedAtom(environmentId));
      feedsByEnvironment.set(environmentId, feed);
      if (feed !== null) hasLoadedFeed.add(environmentId);
    }
    const isConnected = get(connectedSetAtom);
    const remoteHints = get(input.threadShellsAtom).filter(
      (thread) =>
        isConnected.has(thread.environmentId) &&
        thread.source.remoteMachine &&
        thread.source.remoteNeedsYou,
    );
    const chosenRelayByThread = selectRelayByCanonicalThread(
      connected,
      feedsByEnvironment,
      remoteHints,
    );
    const remoteOpenedAt = new Map<string, string>();
    const pendingRouting = new Map<string, DecisionRouting>();
    const pendingThreadRouting = new Map<string, DecisionRouting>();
    const seenCanonicalDecisions = new Set<string>();
    for (const environmentId of connected) {
      const feed = feedsByEnvironment.get(environmentId) ?? null;
      if (feed === null) continue;
      feedEnvironments.push(environmentId);
      for (const item of listedFeedItems(feed)) {
        const remoteHost = forwardedRemoteHost(item, environmentId);
        const remoteEnvId =
          remoteHost === undefined
            ? undefined
            : resolveConnectedRemoteEnvironment(catalog, connected, remoteHost);
        if (remoteEnvId !== undefined && hasLoadedFeed.has(remoteEnvId)) {
          continue;
        }
        const relayThreadId =
          projectedRequest(item, environmentId)?.threadId ??
          forwardedPendingThreadId(item, environmentId) ??
          item.from.threadId;
        if (
          remoteHost !== undefined &&
          relayThreadId !== undefined &&
          chosenRelayByThread.get(canonicalOwnerThreadKey(remoteHost, relayThreadId)) !==
            environmentId
        ) {
          continue;
        }
        const pending = projectedRequest(item, environmentId);
        if (pending !== undefined) {
          if (remoteHost === undefined) {
            pendingRouting.set(
              pendingKey(environmentId, pending.threadId, pending.requestId),
              routingOf(environmentId, item),
            );
            continue;
          }
          const scopedRef = remoteEnvId === undefined
            ? { environmentId, threadId: ThreadId.make(encodeRemoteMachineThreadId(remoteHost, pending.threadId)) }
            : undefined;
          if (scopedRef !== undefined) {
            const key = threadKey(scopedRef);
            const earlier = remoteOpenedAt.get(key);
            if (!earlier || item.createdAt < earlier) remoteOpenedAt.set(key, item.createdAt);
            pendingRouting.set(
              pendingKey(environmentId, scopedRef.threadId, pending.requestId),
              routingOf(environmentId, item, remoteHost),
            );
            continue;
          }
          if (remoteEnvId !== undefined) {
            pendingRouting.set(
              pendingKey(remoteEnvId, pending.threadId, pending.requestId),
              routingOf(remoteEnvId, item),
            );
            continue;
          }
        }
        if (
          item.source === "pending_request" &&
          remoteHost !== undefined &&
          item.from.threadId !== undefined
        ) {
          const scopedRef =
            remoteEnvId === undefined
              ? {
                  environmentId,
                  threadId: ThreadId.make(
                    encodeRemoteMachineThreadId(remoteHost, item.from.threadId),
                  ),
                }
              : { environmentId: remoteEnvId, threadId: item.from.threadId };
          const key = threadKey(scopedRef);
          if (remoteEnvId === undefined) {
            const earlier = remoteOpenedAt.get(key);
            if (!earlier || item.createdAt < earlier) remoteOpenedAt.set(key, item.createdAt);
          }
          pendingThreadRouting.set(
            key,
            routingOf(
              scopedRef.environmentId,
              item,
              remoteEnvId === undefined ? remoteHost : undefined,
            ),
          );
          continue;
        }
        const threadId = item.from.threadId ?? item.pending?.threadId;
        if (threadId === undefined || (bot && (threadId !== bot.threadId || remoteHost !== undefined))) continue;
        const ownerId = remoteHost ?? environmentOwnerId(catalog, environmentId);
        const canonicalDecisionKey = JSON.stringify(["decision", ownerId, item.id]);
        if (seenCanonicalDecisions.has(canonicalDecisionKey)) continue;
        seenCanonicalDecisions.add(canonicalDecisionKey);
        items.push({
          id: decisionKey(environmentId, item.id, item.from.host),
          ref:
            remoteHost !== undefined && remoteEnvId === undefined
              ? { environmentId, threadId: ThreadId.make(encodeRemoteMachineThreadId(remoteHost, threadId)) }
              : { environmentId: remoteEnvId ?? environmentId, threadId },
          kind: "decision",
          createdAt: item.createdAt,
          routing: routingOf(
            remoteEnvId ?? environmentId,
            item,
            remoteHost !== undefined && remoteEnvId === undefined ? remoteHost : undefined,
          ),
          decision: item,
        });
      }
    }
    // Approvals open beyond what the capped feeds list; each stays docked in its own thread.
    let unlistedApprovals = 0;
    const seenHandoffIds = new Set<string>();
    for (const [environmentId, known] of bot ? [] : get(knownHandoffsAtom)) {
      unlistedApprovals += Math.max(known.open - known.handoffs.length, 0);
      for (const entry of known.handoffs) {
        const dec = handoffDecision(environmentId, entry.handoff, handoffRouting(environmentId, entry));
        seenHandoffIds.add(dec.id);
        items.push(dec);
      }
    }
    const refs = bot ? (connected.length ? [bot] : []) : get(summaryAtom).refs;
    const relayed = refs.filter((ref) => decodeRemoteMachineThreadId(ref.threadId) !== null);
    const overflow = new Map<string, ScopedThreadRef>();
    if (relayed.length > REMOTE_WATCH_LIMIT) {
      for (const shell of get(input.threadShellsAtom)) {
        if (!shell.source.remoteMachine) continue;
        const key = threadKey({ environmentId: shell.environmentId, threadId: shell.id });
        if (!remoteOpenedAt.has(key)) remoteOpenedAt.set(key, shell.pendingUserInputAt ?? shell.updatedAt);
      }
      const byAge = relayed.map((ref) => {
        const key = threadKey(ref);
        return { ref, key, at: remoteOpenedAt.get(key) ?? "" };
      }).sort((a, b) => compareStrings(a.at, b.at) || compareStrings(a.key, b.key));
      for (const entry of byAge.slice(REMOTE_WATCH_LIMIT)) overflow.set(entry.key, entry.ref);
    }
    const seenCanonicalRequests = new Set<string>();
    for (const ref of refs) {
      if (overflow.size && overflow.has(threadKey(ref))) continue;
      const pending = get(input.details.pendingRequestsAtom(ref));
      const status = get(input.details.statusAtom(ref));
      const error = get(input.details.errorAtom(ref));
      if (status === "deleted") continue;
      if (error !== null) {
        const code = input.details.stateAtom && get(input.details.stateAtom(ref)).errorCode;
        errors.push({ ref, message: error, code });
        if (code === "remote_outdated") continue;
      } else if (status !== "live") {
        loadingRefs.push(ref);
      }
      if (pending === null) continue;
      if (status === "live" && error === null) authoritativeRefs.push(ref);
      const threadRouting = pendingThreadRouting.get(threadKey(ref));
      const refCanonKey = canonicalThreadKey(catalog, ref);
      for (const request of pending.approvals) {
        const canonReqKey = JSON.stringify(["approval", refCanonKey, request.requestId]);
        if (seenCanonicalRequests.has(canonReqKey)) continue;
        seenCanonicalRequests.add(canonReqKey);
        const id = pendingKey(ref.environmentId, ref.threadId, request.requestId);
        items.push({
          id,
          ref,
          kind: "approval",
          createdAt: request.createdAt,
          routing: pendingRouting.get(id) ?? threadRouting ?? PERSON,
          request,
        });
      }
      for (const request of pending.userInputs) {
        const canonReqKey = JSON.stringify(["user_input", refCanonKey, request.requestId]);
        if (seenCanonicalRequests.has(canonReqKey)) continue;
        seenCanonicalRequests.add(canonReqKey);
        const id = pendingKey(ref.environmentId, ref.threadId, request.requestId);
        items.push({
          id,
          ref,
          kind: "user_input",
          createdAt: request.createdAt,
          routing: pendingRouting.get(id) ?? threadRouting ?? PERSON,
          request,
        });
      }
      for (const secret of pending.secrets ?? []) {
        const canonReqKey = JSON.stringify(["secret", refCanonKey, String(secret.id)]);
        if (seenCanonicalRequests.has(canonReqKey)) continue;
        seenCanonicalRequests.add(canonReqKey);
        const id = pendingKey(ref.environmentId, ref.threadId, String(secret.id));
        items.push({
          id,
          ref,
          kind: "secret",
          createdAt: DateTime.formatIso(secret.startedAt ?? secret.updatedAt),
          routing: pendingRouting.get(id) ?? threadRouting ?? PERSON,
          item: secret,
        });
      }
      for (const handoff of pending.handoffs ?? []) {
        const id = handoffKey(ref.environmentId, handoff.handoffId);
        if (seenHandoffIds.has(id)) continue;
        seenHandoffIds.add(id);
        const routingId = pendingKey(ref.environmentId, ref.threadId, String(handoff.handoffId));
        items.push(handoffDecision(ref.environmentId, handoff, pendingRouting.get(routingId) ?? threadRouting ?? PERSON));
      }
    }
    return {
      items: orderDecisionQueue(bot ? items.filter((item) =>
        item.routing.routedTo === "person" && (item.kind === "decision" || item.kind === "user_input"),
      ) : items, []),
      ...(overflow.size ? { overflowRefs: [...overflow.values()] } : {}),
      authoritativeRefs,
      feedEnvironments,
      catalogEnvironments,
      unlistedApprovals,
      loadingRefs,
      errors,
      isLoading: loadingRefs.length > 0,
    };
  }).pipe(Atom.setIdleTTL(0), Atom.withLabel("decision-inbox-items"));

  const itemsAtom = makeItemsAtom();
  const botQuestions = Atom.family((key: string) => makeItemsAtom(parseThreadKey(key)));

  /**
   * A thread's open approval handoffs for its composer. Reading it keeps the environment's feed
   * subscribed. A loaded feed that cannot list them all (an older server, or more open than it
   * sends) falls back to the thread's loaded items, which keep every waiting approval; reading
   * those loads the thread.
   */
  const openApprovalsAtomFamily = Atom.family((key: string) => {
    const ref = parseThreadKey(key);
    let value: ReadonlyArray<Handoff> = [];
    return Atom.make((get) => {
      // Observed even while the feed is loaded, so a dock alone still remembers it.
      const known = get(knownHandoffsAtom);
      const feed = input.feedAtom === undefined ? null : get(input.feedAtom(ref.environmentId));
      const forThread = (handoffs: ReadonlyArray<DecisionHandoff>) =>
        handoffs.flatMap((entry) =>
          entry.handoff.requestedBy.threadId === ref.threadId ? [entry.handoff] : [],
        );
      // While the feed is away, the last list it gave stays docked; feedAwayAtom disables it.
      let next: ReadonlyArray<Handoff>;
      // A cached or failed thread detail can still hold an approval answered elsewhere.
      const liveLoaded = () =>
        get(input.details.statusAtom(ref)) === "live" && get(input.details.errorAtom(ref)) === null
          ? get(input.details.pendingHandoffsAtom(ref))
          : [];
      if (feed === null) next = forThread(known.get(ref.environmentId)?.handoffs ?? []);
      else if (feed.handoffs === undefined) next = liveLoaded();
      else if ((feed.handoffsTotal ?? feed.handoffs.length) > feed.handoffs.length) {
        // Capped: the thread's loaded approvals plus the feed's, since a server without snapshot
        // retention can leave a listed one outside the loaded history.
        const loaded = liveLoaded();
        const ids = new Set(loaded.map((handoff) => handoff.handoffId));
        next = [...loaded, ...forThread(feed.handoffs).filter((h) => !ids.has(h.handoffId))];
      } else next = forThread(feed.handoffs);
      if (!sameHandoffs(value, next)) value = next;
      return value;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`decision-inbox-open-approvals:${key}`));
  });

  /**
   * Whether the environment's approvals cannot be answered yet: it is disconnected, or its feed has
   * not loaded since. Known approvals stay shown but disabled until a loaded feed confirms them.
   */
  const feedAwayAtomFamily = Atom.family((environmentId: EnvironmentId) =>
    Atom.make(
      (get) =>
        !get(connectedSetAtom).has(environmentId) ||
        (input.feedAtom !== undefined && get(input.feedAtom(environmentId)) === null),
    ).pipe(Atom.withLabel("decision-inbox-feed-away:" + environmentId)),
  );

  return {
    summaryAtom,
    itemsAtom,
    botQuestionsAtom: (ref: ScopedThreadRef) => botQuestions(threadKey(ref)),
    openApprovalsAtom: (ref: ScopedThreadRef) => openApprovalsAtomFamily(threadKey(ref)),
    feedAwayAtom: (environmentId: EnvironmentId) => feedAwayAtomFamily(environmentId),
  };
}
