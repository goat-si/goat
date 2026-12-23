// Parity-Pair: crates/goat2-client-core/src/domains/conversation_find/wire.rs
// W4-1 history search on the phone: the find bar's Search history asks the host's chat history index
// (search_threads with a scope, crates/goat2-host-ws/src/search) for This thread, its subtree or everything.
// The request mirrors the web dialog (apps/web/src/historySearch/historySearch.ts). The session's
// goat2.history.search method is in @goat2/client-runtime (goat2/historySearchMethods.ts).
import type { ThreadSearchHit, ThreadSearchScope } from "@goat2/contracts-rs";
import { decodeRemoteMachineThreadId } from "../threadIdentity.ts";
import type { ClientRequestCommandBody } from "../wire.ts";
import { searchThreadsBody } from "../workspaceCommands.ts";

export const GOAT2_HISTORY_SEARCH_METHOD = "goat2.history.search" as const;
/** Hits per page, as on the web. */
export const HISTORY_PAGE_SIZE = 30;
/** A thread or subtree search keeps this many hits of each thread, each with one message on either side. */
export const HISTORY_HITS_PER_THREAD = 5;
export const HISTORY_CONTEXT_MESSAGES = 1;

export type Goat2HistoryScope = Exclude<ThreadSearchScope, "project">;

export interface Goat2HistorySearchInput {
  readonly query: string;
  readonly scope: Goat2HistoryScope;
  /** The phone's id of the conversation's thread; required for `thread` and `subtree`. */
  readonly threadId?: string;
}

export interface Goat2HistoryHit {
  /** The phone's id of the hit's thread: a peer's thread keeps its machine (`goat2-remote:`). */
  readonly threadId: string;
  readonly title: string;
  readonly source: ThreadSearchHit["source"];
  readonly snippet: string;
  readonly messageId: string | null;
  readonly messageCreatedAt: string | null;
  readonly hostName: string | null;
}

export interface Goat2HistorySearchResult {
  readonly hits: ReadonlyArray<Goat2HistoryHit>;
  /** Connected machines were not asked (thread and subtree read this machine's index only). */
  readonly localOnly: boolean;
  readonly truncated: boolean;
  readonly indexComplete: boolean;
}

/**
 * The search_threads frame for a tab, or null when there is nothing to send: fewer than two characters, or This
 * thread / Subtree without a thread on the paired machine (the host refuses `thread` and `subtree` for another
 * machine's thread, and the web hides the button there).
 */
export function historySearchRequest(input: Goat2HistorySearchInput): ClientRequestCommandBody | null {
  const query = input.query.trim();
  if (Array.from(query).length < 2) return null;
  if (input.scope === "all") return searchThreadsBody({ query, scope: "all", limit: HISTORY_PAGE_SIZE });
  const threadId = input.threadId;
  if (threadId === undefined || threadId.length === 0 || decodeRemoteMachineThreadId(threadId) !== null) return null;
  return searchThreadsBody({
    query,
    scope: input.scope,
    threadId,
    hitsPerThread: HISTORY_HITS_PER_THREAD,
    contextMessages: HISTORY_CONTEXT_MESSAGES,
    limit: HISTORY_PAGE_SIZE,
  });
}
