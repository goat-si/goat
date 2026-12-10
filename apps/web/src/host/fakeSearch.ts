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

/** The thread's hits: its newest matching finished messages that `keep` lets through (at most `max`, newest first),
 *  else its title (not when `keep` filters messages). */
function threadHits(
  thread: FakeThread,
  needle: string,
  titlesOnly: boolean,
  max: number,
  keep: ((source: "user" | "assistant", at: string) => boolean) | null,
): ThreadSearchHit[] {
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
  const found: ThreadSearchHit[] = [];
  if (!titlesOnly) {
    for (const line of [...thread.lines].reverse()) {
      if (found.length >= max) break;
      if (line.type !== "item.completed") continue;
      // A line's item carries its kind's fields itself (TurnItem is the common fields & TurnItemBody, flattened on the wire).
      const body = line.item as TurnItemBody;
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
      if (keep && !keep(message.answer ? "assistant" : "user", line.at)) continue;
      found.push({
        ...base,
        source: message.answer ? "assistant" : "user",
        snippet: snippet(message.text, at),
        messageId: message.messageId,
        messageCreatedAt: line.at,
        ...(message.answer ? { runId: line.runId } : {}),
      });
    }
  }
  if (found.length > 0 || keep) return found;
  const at = card.title.toLowerCase().indexOf(needle);
  return at < 0 ? [] : [{ ...base, source: "title", snippet: snippet(card.title, at) }];
}

/** A `subtree` scope's threads: the root and every thread whose parent, launcher or fork source is in it. */
function subtreeIds(threads: FakeThread[], root: string): Set<string> {
  const ids = new Set([root]);
  for (let grew = true; grew; ) {
    grew = false;
    for (const { card } of threads) {
      if (ids.has(card.id)) continue;
      const ups = [card.parent?.threadId, card.launchedBy?.threadId, card.forkedFrom?.threadId];
      if (ups.some((up) => up !== undefined && ids.has(up))) {
        ids.add(card.id);
        grew = true;
      }
    }
  }
  return ids;
}

export function searchFakeThreads(threads: FakeThread[], frame: SearchFrame): ThreadSearchResults {
  const needle = frame.query.trim().toLowerCase();
  const projects = frame.projectIds ? new Set<string>(frame.projectIds) : null;
  const kinds = frame.kinds ? new Set<string>(frame.kinds) : null;
  const hosts = frame.hosts ? new Set<string>(frame.hosts) : null;
  // Message filters as the host reads them: a role or time bound matches messages only, `until` as a bare date
  // covers that whole day.
  const roles = frame.roles ? new Set<string>(frame.roles) : null;
  const after = frame.since ? Date.parse(dayOrTime(frame.since, false)) : null;
  const before = frame.until ? Date.parse(dayOrTime(frame.until, true)) : null;
  const keep =
    roles !== null || after !== null || before !== null
      ? (source: string, at: string) => {
          const time = Date.parse(at);
          return (!roles || roles.has(source)) && (after === null || time >= after) && (before === null || time < before);
        }
      : null;
  const only =
    frame.threadId === undefined
      ? null
      : frame.scope === "subtree"
        ? subtreeIds(threads, frame.threadId)
        : new Set<string>([frame.threadId]);
  const perThread = frame.hitsPerThread ?? 1;
  const hits = threads
    .filter((t) => frame.includeArchived === true || !t.card.archivedAt)
    .filter((t) => !kinds || kinds.has(t.card.kind))
    .filter((t) => frame.excludeSideChats !== true || !t.card.sideChatOf)
    .filter((t) => !hosts || (t.card.machine != null && hosts.has(t.card.machine.nodeId)))
    .filter((t) => !projects || (typeof t.card.projectId === "string" && projects.has(t.card.projectId)))
    .filter((t) => !only || only.has(t.card.id))
    .flatMap((t) => threadHits(t, needle, frame.titlesOnly === true, perThread, keep))
    .sort((a, b) =>
      perThread > 1
        ? (b.messageCreatedAt ?? b.updatedAt).localeCompare(a.messageCreatedAt ?? a.updatedAt)
        : b.updatedAt.localeCompare(a.updatedAt) || b.threadId.localeCompare(a.threadId),
    );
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

/** A `since` / `until` bound as a time: a bare `YYYY-MM-DD` is midnight UTC, the next one for `until`. */
function dayOrTime(raw: string, until: boolean): string {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(raw)) return raw;
  const day = new Date(raw + "T00:00:00Z");
  if (until) day.setUTCDate(day.getUTCDate() + 1);
  return day.toISOString();
}
