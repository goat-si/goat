// Lane F, gap G6 (structure/71 §1, §5) + B-F09: GOAT 2's open requests as v1's decision feed.
// When the host's canonical SubscribeInbox stream is loaded (`source.inbox?.loaded`), Web consumes host-computed
// `routedTo` ("person" | "parent"), escalation metadata, durable decisions, and projected pending requests
// directly without per-thread watch caps or local unwatched degradation. Older hosts (or demo/pre-load states)
// seamlessly fall back to per-thread watches + card placeholders.
import {
  RuntimeRequestId,
  type DecisionFeed,
  type ProviderRequestKind,
} from "@goat2/contracts";
import type {
  PendingThreadRequests,
  ThreadPendingApproval,
  ThreadPendingUserInput,
  ThreadUserInputQuestion,
} from "../lib/threadRequests.ts";
import {
  approvalRequestKind,
  decisionItemCommonFields,
  sanitizeDecisionOptions,
  sanitizeUserInputQuestion,
  trimNonEmpty,
} from "@goat2/client";
import type { DecisionItem as HostDecisionItem, MachineRef, UserInputQuestion } from "@goat2/contracts-rs";
import { resolveLauncherOwnerKey, threadKey, threadKeyParts } from "../host/threadIdentity.ts";
import {
  DECISION_QUESTION_ID,
  dockRequests,
  HANDOFF_QUESTION_ID,
  knownOptions,
  resendUserInput,
  SECRET_QUESTION_ID,
  signinUserInput,
  type Goat2DockRequests,
} from "../dock/requests.ts";
import { askText, textWasCut } from "../dock/approvalText.ts";
import { webT } from "../i18n/index.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { Goat2InboxSource, Goat2InboxThread } from "./source.ts";

/** A waiting thread's requests as the inbox lists them: the dock's list without usage limits, which show in the bot's
 * needs-you strip only (structure/71 §1). The feed's count and v1's inbox rows (seam state/decisionInbox.ts) both use it. */
export function inboxDockRequests(
  thread: Goat2InboxThread,
  settings: { readonly decisionFreeText?: boolean } = {},
) {
  return dockRequests(thread.open.filter((r) => r.kind !== "usage_limit"), thread.items, settings);
}

type FeedItem = DecisionFeed["items"][number];
type Card = Goat2InboxSource["cards"][string];



const isOpenHostInboxItem = (item: HostDecisionItem): boolean =>
  item.status === "open" && item.kind !== "usage_limit";

/** Machine-scoped Web thread key for a host SubscribeInbox DecisionItem, or null when unaddressed. */
export function scopedInboxThreadKey(item: HostDecisionItem): string | null {
  const rawThreadId =
    trimNonEmpty(item.from.threadId) ??
    trimNonEmpty(item.dock?.threadId) ??
    trimNonEmpty(item.pending?.threadId);
  return rawThreadId ? threadKey(rawThreadId, item.machine) : null;
}

/** False for another machine's ask, which the host lists as a summary without the id of the thread's own request. */
export const hasAuthoritativeHostRequestId = (item: HostDecisionItem): boolean =>
  trimNonEmpty(item.pending?.requestId) !== undefined ||
  trimNonEmpty(item.dock?.requestId) !== undefined;

const hostRequestIdOf = (item: HostDecisionItem): string =>
  trimNonEmpty(item.pending?.requestId) ?? trimNonEmpty(item.dock?.requestId) ?? item.id;

function feedItem(
  id: string,
  from: FeedItem["from"],
  title: string,
  createdAt: string,
  threadId: string,
  requestId: string,
): FeedItem {
  return {
    id,
    source: "pending_request",
    from,
    title: title.trim() || webT("dock.request.header"),
    context: "",
    options: [],
    recommended: null,
    requiredProfile: "person",
    expiresAt: null,
    status: "open",
    answer: null,
    answeredBy: null,
    createdAt,
    updatedAt: createdAt,
    humanRequired: true,
    routedTo: "person",
    pending: { threadId, requestId, questions: [] },
  } as unknown as FeedItem;
}

/** The asking thread and the thread that launched it (v1 DecisionItem.from). `localNodeId`: this machine's node id
 * (Goat2InboxSource.localNodeId); with it a remote launcher never resolves to a same-id local thread. */
function fromOf(card: Card, cards: Goat2InboxSource["cards"], localNodeId?: string | null): FeedItem["from"] {
  const directParentId = card.parent?.threadId || undefined;
  const launchedParentId =
    card.launchedBy?.threadId && card.launchedBy.threadId !== card.id
      ? card.launchedBy.threadId
      : undefined;
  const parentId = directParentId ?? launchedParentId;
  // A held launcher is keyed where this map holds it (resolveLauncherOwnerKey), also when the asking thread's host
  // named the launcher's machine by its Pen 2 node id, or this machine by its own node id; one not held yet keeps the
  // machine the host named.
  const heldLauncherKey =
    !directParentId && launchedParentId && card.launchedBy ? resolveLauncherOwnerKey(card, card.launchedBy, cards, localNodeId) : undefined;
  const launcherEnvironment = card.launchedBy?.environmentId?.trim();
  const parentKey = directParentId
    ? threadKey(directParentId, card.machine)
    : heldLauncherKey !== undefined && cards[heldLauncherKey]
      ? heldLauncherKey
      : launchedParentId
        ? threadKey(launchedParentId, launcherEnvironment ? { nodeId: launcherEnvironment } : card.machine)
        : undefined;
  const parentTitle = parentId
    ? (parentKey ? cards[parentKey]?.title : undefined) ??
      (directParentId ? undefined : card.launchedBy?.threadTitle || undefined)
    : undefined;
  return {
    environmentId: GOAT2_ENVIRONMENT_ID,
    threadId: threadKey(card.id, card.machine),
    threadTitle: card.title,
    ...(parentId
      ? {
          parentThreadId: parentKey ?? parentId,
          ...(parentTitle !== undefined ? { parentThreadTitle: parentTitle } : {}),
        }
      : {}),
  } as FeedItem["from"];
}

/** The shared question rules (@goat2/client); the web dock reads a missing multiSelect as single select. */
function sanitizeHostQuestion(question: UserInputQuestion, index: number): ThreadUserInputQuestion {
  return { ...sanitizeUserInputQuestion(question, index), multiSelect: question.multiSelect === true };
}

function projectHostDecisionItem(
  item: HostDecisionItem,
  cards: Goat2InboxSource["cards"],
  localNodeId: string | null | undefined,
): FeedItem | null {
  if (!isOpenHostInboxItem(item)) return null;
  const scopedThreadId = scopedInboxThreadKey(item);
  if (scopedThreadId === null) return null;
  const card = cards[scopedThreadId];
  const cardFrom = card ? fromOf(card, cards, localNodeId) : null;
  const rawParentId = trimNonEmpty(item.from.parentThreadId);
  let parentThreadId: string | undefined;
  if (rawParentId !== undefined) {
    const scopedParent = threadKey(rawParentId, item.machine);
    // A remote item's parent this map holds only as a local card: the asking thread's own card says where it is (its
    // launcher may be on this machine, or on a machine whose card is missing, never the same-id local thread then).
    // Without that card, a client that knows this machine's node id keeps the item's machine (fails closed); an older
    // source without it keeps the local card.
    const cardParent = cardFrom?.parentThreadId;
    const cardNamesParent =
      cardParent !== undefined && (cardParent === rawParentId || threadKeyParts(cardParent)?.threadId === rawParentId);
    parentThreadId =
      item.machine !== undefined && !cards[scopedParent] && cards[rawParentId]
        ? (cardNamesParent ? cardParent : localNodeId === undefined ? rawParentId : scopedParent)
        : scopedParent;
  } else {
    parentThreadId = cardFrom?.parentThreadId;
  }
  const threadTitle = trimNonEmpty(item.from.threadTitle) ?? card?.title;
  const parentThreadTitle =
    trimNonEmpty(item.from.parentThreadTitle) ??
    (parentThreadId !== undefined ? cards[parentThreadId]?.title : undefined) ??
    cardFrom?.parentThreadTitle;

  const from = {
    environmentId: GOAT2_ENVIRONMENT_ID,
    threadId: scopedThreadId,
    ...(threadTitle !== undefined ? { threadTitle } : {}),
    ...(parentThreadId !== undefined ? { parentThreadId } : {}),
    ...(parentThreadTitle !== undefined ? { parentThreadTitle } : {}),
  } as FeedItem["from"];

  const options = sanitizeDecisionOptions(item.options);

  const isPending = item.source === "pending_request" || item.pending !== undefined;
  const pending = isPending
    ? {
        threadId: scopedThreadId,
        requestId: hostRequestIdOf(item),
        questions: Array.isArray(item.pending?.questions)
          ? item.pending.questions.map((question, index) => sanitizeHostQuestion(question, index))
          : [],
        ...(item.pending?.approval !== undefined
          ? {
              approval: {
                kind: approvalRequestKind(item.pending.approval.kind),
                ...(typeof item.pending.approval.prompt === "string"
                  ? { prompt: item.pending.approval.prompt }
                  : {}),
              },
            }
          : {}),
      }
    : undefined;

  const routedTo = item.routedTo === "parent" || item.routedTo === "person" ? item.routedTo : "person";

  return {
    id: item.id,
    source: isPending ? "pending_request" : "decision",
    from,
    ...decisionItemCommonFields(item),
    options,
    status: "open",
    routedTo,
    ...(pending !== undefined ? { pending } : {}),
  } as unknown as FeedItem;
}

// Per-source index of loaded SubscribeInbox items by scoped thread key (cached for O(1) lookup).
interface HostInboxIndex {
  readonly coveredThreads: ReadonlySet<string>;
  readonly byThread: ReadonlyMap<string, ReadonlyArray<HostDecisionItem>>;
  readonly machineByThread: ReadonlyMap<string, MachineRef>;
  readonly byDecisionId: ReadonlyMap<string, HostDecisionItem>;
  readonly byPendingKey: ReadonlyMap<string, HostDecisionItem>;
}
const hostIndexes = new WeakMap<Goat2InboxSource, HostInboxIndex | null>();

function pendingHostKey(threadId: string, requestId: string): string {
  return `${threadId}\0${requestId}`;
}

function getHostInboxIndex(source: Goat2InboxSource): HostInboxIndex | null {
  if (hostIndexes.has(source)) return hostIndexes.get(source) ?? null;
  if (!source.inbox?.loaded) {
    hostIndexes.set(source, null);
    return null;
  }
  const coveredThreads = new Set<string>();
  const byThread = new Map<string, HostDecisionItem[]>();
  const machineByThread = new Map<string, MachineRef>();
  const byDecisionId = new Map<string, HostDecisionItem>();
  const byPendingKey = new Map<string, HostDecisionItem>();
  for (const item of source.inbox.items) {
    if (!isOpenHostInboxItem(item)) continue;
    const key = scopedInboxThreadKey(item);
    if (key === null) continue;
    coveredThreads.add(key);
    const list = byThread.get(key);
    if (list) list.push(item);
    else byThread.set(key, [item]);
    if (item.machine !== undefined && !machineByThread.has(key)) {
      machineByThread.set(key, item.machine);
    }
    byDecisionId.set(item.id, item);
    byPendingKey.set(pendingHostKey(key, hostRequestIdOf(item)), item);
  }
  const index: HostInboxIndex = { coveredThreads, byThread, machineByThread, byDecisionId, byPendingKey };
  hostIndexes.set(source, index);
  return index;
}

/** True when the canonical host SubscribeInbox feed has open items for this scoped thread key. */
export function inboxHasHostThread(source: Goat2InboxSource, threadId: string): boolean {
  return getHostInboxIndex(source)?.coveredThreads.has(threadId) ?? false;
}

/** Machine metadata carried on host SubscribeInbox items for a remote thread (fallback when card is absent). */
export function hostInboxMachineForThread(source: Goat2InboxSource, threadId: string): MachineRef | undefined {
  return getHostInboxIndex(source)?.machineByThread.get(threadId);
}

/** Canonical host SubscribeInbox item for a durable decision id. */
export function hostInboxItemForDecision(source: Goat2InboxSource, decisionId: string): HostDecisionItem | undefined {
  return getHostInboxIndex(source)?.byDecisionId.get(decisionId);
}

/** Canonical host SubscribeInbox item for a scoped thread + requestId pair. */
export function hostInboxItemForPending(
  source: Goat2InboxSource,
  threadId: string,
  requestId: string,
): HostDecisionItem | undefined {
  return getHostInboxIndex(source)?.byPendingKey.get(pendingHostKey(threadId, requestId));
}

/** The listed approval when the host sent all of its text (a summary or a shortened item is not that), else null. */
function wholeHostApproval(item: HostDecisionItem | undefined): ThreadPendingApproval | null {
  if (item === undefined || item.truncated === true || trimNonEmpty(item.pending?.approval?.prompt) === undefined) return null;
  const projected = hostItemToPendingRequest(item);
  return projected.kind === "approval" && projected.request.responseCapability === "live" && !projected.request.incomplete ? projected.request : null;
}

/** The thread's dock, with the listed approval in place of one whose item the thread has not loaded. */
export function withWholeHostApproval(dock: Goat2DockRequests | null, item: HostDecisionItem | undefined): Goat2DockRequests | null {
  const whole = wholeHostApproval(item);
  if (dock === null || whole === null || !dock.unloaded.has(whole.requestId)) return dock;
  return { ...dock, approvals: dock.approvals.map((approval) => (approval.requestId === whole.requestId ? whole : approval)) };
}

function hostItemToPendingRequest(
  item: HostDecisionItem,
): { readonly kind: "approval"; readonly request: ThreadPendingApproval } | { readonly kind: "user_input"; readonly request: ThreadPendingUserInput } {
  const requestId = RuntimeRequestId.make(hostRequestIdOf(item));
  const named = trimNonEmpty(item.title);
  const title = named ?? webT("dock.request.header");
  const context = trimNonEmpty(item.context);
  if (item.kind === "approval" || item.pending?.approval !== undefined) {
    const prompt = trimNonEmpty(item.pending?.approval?.prompt);
    // The prompt is what is approved, as in the dock: the title is a summary that the host cuts.
    const asked = prompt === undefined ? askText(named === "Request" ? "" : item.title, item.context) : null;
    const detail = prompt ?? trimNonEmpty(asked?.text) ?? context ?? title;
    const reason = context && context !== detail ? context : prompt && named && !detail.startsWith(named) ? named : undefined;
    const incomplete = item.truncated !== true && (textWasCut(prompt) || textWasCut(context) || asked?.cut === true);
    const options = item.pending?.approval?.options;
    // Never enable live approval actions when the Hub-forwarded summary lacks an authoritative
    // pending/dock requestId or is marked truncated (open-thread-only until live detail resolves).
    const canRespond = hasAuthoritativeHostRequestId(item) && item.truncated !== true;
    return {
      kind: "approval",
      request: {
        requestId,
        requestKind: approvalRequestKind(item.pending?.approval?.kind ?? "permission"),
        createdAt: item.createdAt,
        detail,
        ...(reason !== undefined ? { reason } : {}),
        options: incomplete ? [{ decision: "decline", label: webT("inbox.approval.deny") }] : options && options.length > 0 ? knownOptions(options) : [],
        responseCapability: canRespond ? "live" : "not_resumable",
        supportsFeedback: false,
        ...(incomplete ? { incomplete: "cut" as const } : {}),
      },
    };
  }
  if (item.kind === "decision") {
    const decisionOptions = Array.isArray(item.options)
      ? item.options.flatMap((option) => {
          const id = trimNonEmpty(option.id);
          const label = trimNonEmpty(option.label);
          if (id === undefined || label === undefined) return [];
          const consequence = typeof option.consequence === "string" ? option.consequence : "";
          return [
            {
              label,
              value: id,
              description:
                item.recommended === id
                  ? webT("dock.decision.recommended", { consequence })
                  : consequence,
            },
          ];
        })
      : [];
    const prompt = context && context !== title ? `${title}\n\n${context}` : title;
    return {
      kind: "user_input",
      request: {
        requestId,
        createdAt: item.createdAt,
        questions: [
          {
            id: DECISION_QUESTION_ID,
            header: webT("dock.decision.header"),
            question: prompt,
            options: decisionOptions,
            multiSelect: false,
            allowCustomAnswer: true,
          },
        ],
        responseCapability: "live",
        dismissible: true,
      },
    };
  }
  // Only the thread's own request can be answered: a summary or a shortened item waits for its live request.
  const addressable = hasAuthoritativeHostRequestId(item) && item.truncated !== true;
  const gate = (request: ThreadPendingUserInput) => ({
    kind: "user_input" as const,
    request: {
      ...request,
      responseCapability: addressable ? request.responseCapability : ("not_resumable" as const),
      dismissible: addressable && request.dismissible === true,
    },
  });
  const base = { requestId, createdAt: item.createdAt };
  const fixedChoice = { ...base, summary: title, context: context !== title ? context : undefined };
  if (item.kind === "resend") return gate(resendUserInput(fixedChoice));
  if (item.kind === "signin") return gate(signinUserInput(fixedChoice));
  const hostQuestions = Array.isArray(item.pending?.questions) ? item.pending.questions : [];
  if (item.kind !== "secret" && item.kind !== "handoff" && hostQuestions.length > 0) {
    return gate({
      ...base,
      questions: hostQuestions.map((question, index) => sanitizeHostQuestion(question, index)),
      responseCapability: "live",
      dismissible: true,
    });
  }
  // A secret or handoff has its own card, loaded with its thread. A question without its questions, or a kind this
  // client does not know, can only be dismissed, as in the dock. None of them takes typed words here.
  const [id, header] =
    item.kind === "secret"
      ? [SECRET_QUESTION_ID, webT("dock.secret.header")]
      : item.kind === "handoff"
        ? [HANDOFF_QUESTION_ID, webT("dock.handoff.header")]
        : ["unloaded:" + requestId, item.kind === "question" ? webT("dock.question.header") : webT("dock.request.header")];
  return gate({
    ...base,
    questions: [
      { id, header, question: context && context !== title ? title + "\n\n" + context : title, options: [], multiSelect: false, allowCustomAnswer: false },
    ],
    responseCapability: item.kind === "secret" || item.kind === "handoff" ? "live" : "not_resumable",
    dismissible: true,
  });
}

function threadToPendingRequests(thread: Goat2InboxThread): PendingThreadRequests {
  const dock = inboxDockRequests(thread);
  const summaryById = new Map(thread.open.map((r) => [r.requestId, r.summary] as const));
  const cuaApprovals: ThreadPendingApproval[] = [
    ...dock.computerUsePermissions.map((request) => ({
      requestId: request.requestId,
      requestKind: "permission" as ProviderRequestKind,
      createdAt: request.createdAt,
      detail: summaryById.get(request.requestId) ?? request.missingPermissions ?? request.detail ?? "",
      ...(request.detail ? { reason: request.detail } : {}),
      options: [],
      responseCapability: "live" as const,
      supportsFeedback: false,
    })),
    ...dock.computerUseResumes.map((request) => ({
      requestId: request.requestId,
      requestKind: "permission" as ProviderRequestKind,
      createdAt: request.createdAt,
      detail: request.summary || summaryById.get(request.requestId) || "",
      ...(request.detail ? { reason: request.detail } : {}),
      options: [],
      responseCapability: "live" as const,
      supportsFeedback: false,
    })),
  ];
  return {
    approvals: [...cuaApprovals, ...dock.approvals],
    userInputs: dock.userInputs,
  };
}

const pendingByThread = new WeakMap<Goat2InboxThread, PendingThreadRequests>();
const hostPendingBySource = new WeakMap<Goat2InboxSource, Map<string, PendingThreadRequests | null>>();

/**
 * Pending approvals and user inputs for one scoped thread key, consumed by v1's `createDecisionInboxAtoms`.
 * When `SubscribeInbox` is loaded, projects directly from host `DecisionItem`s without requiring per-thread log watches.
 */
export function inboxPendingRequestsForThread(
  source: Goat2InboxSource,
  threadId: string,
): PendingThreadRequests | null {
  const index = getHostInboxIndex(source);
  if (index !== null) {
    let cache = hostPendingBySource.get(source);
    if (!cache) {
      cache = new Map();
      hostPendingBySource.set(source, cache);
    }
    if (cache.has(threadId)) return cache.get(threadId) ?? null;

    const hostItems = index.byThread.get(threadId);
    if (hostItems && hostItems.length > 0) {
      const loadedThread = source.threads[threadId];
      const loadedPending = loadedThread ? threadToPendingRequests(loadedThread) : null;
      const loadedApprovalsById = new Map(
        (loadedPending?.approvals ?? []).map((req) => [req.requestId as string, req] as const),
      );
      const loadedInputsById = new Map(
        (loadedPending?.userInputs ?? []).map((req) => [req.requestId as string, req] as const),
      );
      const approvals: ThreadPendingApproval[] = [];
      const userInputs: ThreadPendingUserInput[] = [];
      for (const item of hostItems) {
        const isPending = item.source === "pending_request" || item.pending !== undefined;
        if (!isPending) continue;
        const reqId = hostRequestIdOf(item);
        const existingApproval = loadedApprovalsById.get(reqId);
        if (existingApproval) {
          // The list has no reason of the request, so it never stands in for an item that the thread holds.
          const isItemMissing = loadedThread?.items[reqId] === undefined;
          approvals.push((existingApproval.incomplete && isItemMissing ? wholeHostApproval(item) : null) ?? existingApproval);
          continue;
        }
        const existingInput = loadedInputsById.get(reqId);
        if (existingInput) {
          userInputs.push(existingInput);
          continue;
        }
        const projected = hostItemToPendingRequest(item);
        if (projected.kind === "approval") approvals.push(projected.request);
        else userInputs.push(projected.request);
      }
      const result: PendingThreadRequests = { approvals, userInputs };
      cache.set(threadId, result);
      return result;
    }
  }

  const thread = source.threads[threadId];
  if (!thread) return null;
  let pending = pendingByThread.get(thread);
  if (!pending) {
    pending = threadToPendingRequests(thread);
    pendingByThread.set(thread, pending);
  }
  return pending;
}

// One item list per loaded thread entry and naming, so an unchanged thread is not rebuilt on every card frame.
const byThread = new WeakMap<Goat2InboxThread, { readonly key: string; readonly items: ReadonlyArray<FeedItem> }>();
function loadedItems(threadId: string, thread: Goat2InboxThread, from: FeedItem["from"]): ReadonlyArray<FeedItem> {
  const key = JSON.stringify(from);
  const hit = byThread.get(thread);
  if (hit && hit.key === key) return hit.items;
  const requests = inboxDockRequests(thread);
  const summaries = new Map(thread.open.map((r) => [r.requestId, r.summary] as const));
  const items = [
    ...requests.computerUsePermissions,
    ...requests.computerUseResumes,
    ...requests.approvals,
    ...requests.userInputs,
  ].map((request) =>
    feedItem(
      JSON.stringify(["pending", threadId, request.requestId]),
      from,
      summaries.get(request.requestId) ?? "",
      request.createdAt,
      threadId,
      request.requestId,
    ),
  );
  byThread.set(thread, { key, items });
  return items;
}

const feeds = new WeakMap<Goat2InboxSource, DecisionFeed>();

/** Open asks plus open resends (card.openResends; openAsks leaves resends out), as the bell counts them, at least one. */
const cardAsks = (card: Card) => Math.max(1, (card.openAsks ?? 0) + (card.openResends ?? 0));

function placeholderItems(threadId: string, card: Card, from: FeedItem["from"]): FeedItem[] {
  const asks = cardAsks(card);
  const items: FeedItem[] = [];
  for (let i = 0; i < asks; i++) {
    items.push(
      feedItem(
        JSON.stringify(["pending", threadId, "goat2-loading-" + i]),
        from,
        card.needsYou?.summary ?? "",
        card.updatedAt,
        threadId,
        "goat2-loading-" + i,
      ),
    );
  }
  return items;
}

export function goat2InboxFeed(source: Goat2InboxSource): DecisionFeed {
  const cached = feeds.get(source);
  if (cached) return cached;
  const items: FeedItem[] = [];
  const hostIndex = getHostInboxIndex(source);
  if (hostIndex !== null && source.inbox) {
    for (const hostItem of source.inbox.items) {
      const projected = projectHostDecisionItem(hostItem, source.cards, source.localNodeId);
      if (projected !== null) items.push(projected);
    }
    // SubscribeInbox is authoritative for all local threads (no watch cap). Keep fallback only for remote
    // waiting threads not yet included in SubscribeInbox (e.g. outdated peers or hosts prior to B-F08).
    for (const threadId of source.waiting) {
      if (hostIndex.coveredThreads.has(threadId)) continue;
      const card = source.cards[threadId];
      if (!card || card.machine === undefined) continue;
      const from = fromOf(card, source.cards, source.localNodeId);
      const thread = source.threads[threadId];
      if (thread?.caughtUp) {
        items.push(...loadedItems(threadId, thread, from));
        continue;
      }
      items.push(...placeholderItems(threadId, card, from));
    }
    for (const threadId of source.unwatched ?? []) {
      if (hostIndex.coveredThreads.has(threadId)) continue;
      const card = source.cards[threadId];
      if (!card || card.machine === undefined) continue;
      items.push(...placeholderItems(threadId, card, fromOf(card, source.cards, source.localNodeId)));
    }
    const feed: DecisionFeed = { items };
    feeds.set(source, feed);
    return feed;
  }

  for (const threadId of source.waiting) {
    const card = source.cards[threadId];
    if (!card) continue;
    const from = fromOf(card, source.cards, source.localNodeId);
    const thread = source.threads[threadId];
    if (thread?.caughtUp) {
      items.push(...loadedItems(threadId, thread, from));
      continue;
    }
    items.push(...placeholderItems(threadId, card, from));
  }
  // Waiting threads the bridge does not watch (past a watch limit or on an outdated peer) count per ask too; the inbox
  // lists them as card rows (InboxScreen), so the count and the list agree at any fleet size.
  for (const threadId of source.unwatched ?? []) {
    const card = source.cards[threadId];
    if (!card) continue;
    items.push(...placeholderItems(threadId, card, fromOf(card, source.cards, source.localNodeId)));
  }
  const feed: DecisionFeed = { items };
  feeds.set(source, feed);
  return feed;
}

/** One row per unwatched waiting thread, oldest first: its title, machine (remote only), what it waits on, since when. */
export interface InboxCardRow {
  readonly key: string;
  readonly title: string;
  readonly machineName: string | null;
  readonly summary: string;
  readonly at: string;
  /** Requests the thread waits on (counted like the feed's placeholders, so the inbox header and the rail agree). */
  readonly asks: number;
  readonly outdated: boolean;
}
export function inboxCardRows(source: Goat2InboxSource): ReadonlyArray<InboxCardRow> {
  const hostIndex = getHostInboxIndex(source);
  const rows: InboxCardRow[] = [];
  for (const key of source.unwatched ?? []) {
    const card = source.cards[key];
    if (!card) continue;
    if (hostIndex !== null) {
      // SubscribeInbox covers all local threads without a watch cap, and any remote thread it already delivered.
      if (card.machine === undefined || hostIndex.coveredThreads.has(key)) continue;
    }
    rows.push({
      key,
      title: card.title,
      machineName: card.machine ? card.machine.name || card.machine.nodeId : null,
      summary: card.needsYou?.summary ?? "",
      at: card.updatedAt,
      asks: cardAsks(card),
      outdated: source.outdated?.includes(key) ?? false,
    });
  }
  return rows;
}
