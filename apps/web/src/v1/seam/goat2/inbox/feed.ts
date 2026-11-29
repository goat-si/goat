// Lane F, gap G6 (structure/71 §1, §5): GOAT 2's open requests as v1's decision feed. v1 counts the inbox from its
// environment's decision feed (client-runtime decisionInbox.ts:383-416: "a loaded feed is complete, so it alone decides
// what is counted"), one item per open request; without one it counts waiting threads. GOAT 2 has no feed from the host
// yet (lane C's inbox feed), so this builds it from what the inbox bridge loaded: every open request of every waiting
// thread (approvals, questions, bot decisions, sign-in and resend asks, as the dock lists them), routed to the person
// (structure/71 I-9: parent-first routing not carried yet). It is complete only once every waiting thread is loaded;
// until then there is no feed and v1 counts waiting threads.
import type { DecisionFeed } from "@goat/contracts";
import { dockRequests } from "../dock/requests.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { Goat2InboxSource } from "./source.ts";

type FeedItem = DecisionFeed["items"][number];

const feeds = new WeakMap<Goat2InboxSource, DecisionFeed | null>();

export function goat2InboxFeed(source: Goat2InboxSource): DecisionFeed | null {
  if (feeds.has(source)) return feeds.get(source)!;
  let feed: DecisionFeed | null = { items: [] };
  const items: FeedItem[] = [];
  for (const threadId of source.waiting) {
    const thread = source.threads[threadId];
    const card = source.cards[threadId];
    if (!thread || !thread.caughtUp) { feed = null; break; }
    if (!card) continue;
    const requests = dockRequests(thread.open, thread.items);
    const summaries = new Map(thread.open.map((r) => [r.requestId, r.summary] as const));
    for (const request of [...requests.approvals, ...requests.userInputs]) {
      const title = (summaries.get(request.requestId) ?? "").trim() || "Request";
      items.push({
        id: JSON.stringify(["pending", threadId, request.requestId]),
        source: "pending_request",
        from: { environmentId: GOAT2_ENVIRONMENT_ID, threadId, threadTitle: card.title },
        title,
        context: "",
        options: [],
        recommended: null,
        requiredProfile: "person",
        expiresAt: null,
        status: "open",
        answer: null,
        answeredBy: null,
        createdAt: request.createdAt,
        updatedAt: request.createdAt,
        humanRequired: true,
        routedTo: "person",
        pending: { threadId, requestId: request.requestId, questions: [] },
      } as unknown as FeedItem);
    }
  }
  if (feed) feed = { items };
  feeds.set(source, feed);
  return feed;
}
