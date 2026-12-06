// Lane F, gap G6 (structure/71 §1, §5): GOAT 2's open requests as v1's decision feed. v1 counts the inbox from its
// environment's decision feed (client-runtime decisionInbox.ts:383-416: "a loaded feed is complete, so it alone decides
// what is counted"), one item per open request. GOAT 2 has no feed from the host yet (lane C's inbox feed), so this
// builds it from what the inbox bridge loaded: every open request of every waiting thread (approvals, questions, bot
// decisions, sign-in and resend asks, as the dock lists them), routed to the person (structure/71 I-9: parent-first
// routing not carried yet), with the launching thread named (v1 from.parentThreadId / parentThreadTitle, which v1's
// inbox shows as "Asked by an agent in"). A waiting thread whose log is not loaded yet (first watch, reconnect) counts
// its card's open asks plus open resends (at least one) until it loads, so the count stays per request while threads load; its items are
// listed once it loads (v1 shows "Loading decisions…" meanwhile).
import type { DecisionFeed } from "@goat/contracts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { dockRequests } from "../dock/requests.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { Goat2InboxSource, Goat2InboxThread } from "./source.ts";

/** A waiting thread's requests as the inbox lists them: the dock's list without usage limits, which show in the bot's
 * needs-you strip only (structure/71 §1). The feed's count and v1's inbox rows (seam state/decisionInbox.ts) both use it. */
export function inboxDockRequests(thread: Goat2InboxThread) {
  return dockRequests(thread.open.filter((r) => r.kind !== "usage_limit"), thread.items);
}

type FeedItem = DecisionFeed["items"][number];
type Card = Goat2InboxSource["cards"][string];

function feedItem(id: string, from: FeedItem["from"], title: string, createdAt: string, threadId: string, requestId: string): FeedItem {
  return {
    id,
    source: "pending_request",
    from,
    title: title.trim() || "Request",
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

/** The asking thread and the thread that launched it (v1 DecisionItem.from). */
function fromOf(card: Card, cards: Goat2InboxSource["cards"]): FeedItem["from"] {
  const directParentId = card.parent?.threadId || undefined;
  const launchedParentId =
    card.launchedBy?.threadId && card.launchedBy.threadId !== card.id
      ? card.launchedBy.threadId
      : undefined;
  const parentId = directParentId ?? launchedParentId;
  const launcherEnvironment = card.launchedBy?.environmentId;
  const machine = directParentId ? card.machine : launcherEnvironment ? { nodeId: launcherEnvironment } : card.machine;
  const scopedKey = parentId ? threadKey(parentId, machine) : undefined;
  const parentKey = !directParentId && scopedKey && parentId && machine && !cards[scopedKey] && cards[parentId]
    ? parentId : scopedKey;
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
    feedItem(JSON.stringify(["pending", threadId, request.requestId]), from, summaries.get(request.requestId) ?? "", request.createdAt, threadId, request.requestId));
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
    items.push(feedItem(JSON.stringify(["pending", threadId, "goat2-loading-" + i]), from, card.needsYou?.summary ?? "", card.updatedAt, threadId, "goat2-loading-" + i));
  }
  return items;
}

export function goat2InboxFeed(source: Goat2InboxSource): DecisionFeed {
  const cached = feeds.get(source);
  if (cached) return cached;
  const items: FeedItem[] = [];
  for (const threadId of source.waiting) {
    const card = source.cards[threadId];
    if (!card) continue;
    const from = fromOf(card, source.cards);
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
    items.push(...placeholderItems(threadId, card, fromOf(card, source.cards)));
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
  const rows: InboxCardRow[] = [];
  for (const key of source.unwatched ?? []) {
    const card = source.cards[key];
    if (!card) continue;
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
