// search_threads in the demo host (P5-S): a plain substring search over the demo world's titles and finished messages,
// shaped like goat2-host's answer (crates/goat2-host/src/search/ws.rs). The real host searches its SQLite FTS5 index with
// GOAT 1's word rules; this keeps the palette and sidebar working against the demo host without them.
import type { ClientFrame, ThreadSearchHit, ThreadSearchResults, TurnItemBody } from "@goat2/contracts-rs";
import type { FakeThread } from "./fakeHost.ts";

type SearchFrame = Extract<ClientFrame, { type: "search_threads" }>;

const SNIPPET_CHARS = 240;

function snippet(text: string, at: number): string {
  const start = Math.max(0, Math.min(at - 40, text.length - SNIPPET_CHARS));
  return text.slice(start, start + SNIPPET_CHARS).trim();
}

/** The thread's best hit: its newest matching finished message (a person's message first in the same line), else its title. */
function bestHit(thread: FakeThread, needle: string, titlesOnly: boolean): ThreadSearchHit | null {
  const { card } = thread;
  const base = {
    threadId: card.id,
    ...(card.projectId ? { projectId: card.projectId } : {}),
    title: card.title,
    status: card.status,
    updatedAt: card.updatedAt,
    archived: Boolean(card.archivedAt),
    kind: card.kind,
    ...(card.sideChatOf ? { sideChat: true } : {}),
    ...(card.machine ? { host: card.machine.nodeId, hostName: card.machine.name } : {}),
  };
  if (!titlesOnly) {
    for (const line of [...thread.lines].reverse()) {
      if (line.type !== "item.completed") continue;
      // Demo items of kinds this build does not know have no body.
      const body = (line.item as { body?: TurnItemBody }).body;
      if (!body) continue;
      // TurnItemBody is an open union (unknown kinds pass through), so its `type` does not narrow it.
      let message: { text: string; messageId: string; answer: boolean } | null = null;
      if (body.type === "user_message") {
        const user = body as Extract<TurnItemBody, { type: "user_message" }>;
        if (user.createdBy === "user") message = { text: user.text, messageId: user.messageId, answer: false };
      } else if (body.type === "assistant_message") {
        const answer = body as Extract<TurnItemBody, { type: "assistant_message" }>;
        if (!answer.streaming) message = { text: answer.text, messageId: answer.messageId, answer: true };
      }
      if (!message) continue;
      const at = message.text.toLowerCase().indexOf(needle);
      if (at < 0) continue;
      return {
        ...base,
        source: message.answer ? "assistant" : "user",
        snippet: snippet(message.text, at),
        messageId: message.messageId,
        messageCreatedAt: line.at,
        ...(message.answer ? { runId: line.runId } : {}),
      };
    }
  }
  const at = card.title.toLowerCase().indexOf(needle);
  if (at < 0) return null;
  return { ...base, source: "title", snippet: snippet(card.title, at) };
}

export function searchFakeThreads(threads: FakeThread[], frame: SearchFrame): ThreadSearchResults {
  const needle = frame.query.trim().toLowerCase();
  const projects = frame.projectIds ? new Set<string>(frame.projectIds) : null;
  const kinds = frame.kinds ? new Set<string>(frame.kinds) : null;
  const hosts = frame.hosts ? new Set<string>(frame.hosts) : null;
  const hits = threads
    .filter((t) => frame.includeArchived === true || !t.card.archivedAt)
    .filter((t) => !kinds || kinds.has(t.card.kind))
    .filter((t) => frame.excludeSideChats !== true || !t.card.sideChatOf)
    .filter((t) => !hosts || (t.card.machine != null && hosts.has(t.card.machine.nodeId)))
    .filter((t) => !projects || (typeof t.card.projectId === "string" && projects.has(t.card.projectId)))
    .flatMap((t) => {
      const hit = bestHit(t, needle, frame.titlesOnly === true);
      return hit ? [hit] : [];
    })
    .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt) || b.threadId.localeCompare(a.threadId));
  const offset = frame.offset ?? 0;
  const limit = frame.limit ?? 50;
  const next = offset + limit < hits.length ? offset + limit : null;
  return {
    matches: hits.slice(offset, offset + limit),
    total: hits.length,
    hasMore: next !== null,
    nextOffset: next,
    truncated: false,
    indexComplete: true,
  };
}
