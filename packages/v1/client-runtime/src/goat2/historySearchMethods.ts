// W4-1 history search on the phone: the find bar's Search history asks the host's chat history index
// (search_threads with a scope, crates/goat2-host-ws/src/search) for This thread, its subtree or everything.
// The request mirrors the web dialog (apps/web/src/v1/seam/goat2/historySearch/historySearch.ts).
import { searchThreadsBody } from "@goat2/client";
import type { ThreadSearchHit, ThreadSearchScope } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import type { CommandBody } from "./frames.ts";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId, rememberRemoteMachine } from "./remoteThreadIdentity.ts";
import { Goat2WireError, type makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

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
export function historySearchRequest(input: Goat2HistorySearchInput): CommandBody | null {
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

export function searchGoat2History(wire: Wire, input: Goat2HistorySearchInput) {
  const body = historySearchRequest(input);
  if (body === null) {
    return Effect.succeed<Goat2HistorySearchResult>({ hits: [], localOnly: false, truncated: false, indexComplete: true });
  }
  return wire.command(body).pipe(
    Effect.flatMap((value) => {
      const result = value?.searchThreads;
      if (!result) return Effect.fail(new Goat2WireError({ message: "Host did not return search results" }));
      const hits = result.matches.map((hit): Goat2HistoryHit => {
        if (hit.host) rememberRemoteMachine(wire, { nodeId: hit.host, name: hit.hostName ?? hit.host });
        return {
          threadId: hit.host ? encodeRemoteMachineThreadId(hit.host, hit.threadId) : hit.threadId,
          title: hit.title,
          source: hit.source,
          snippet: hit.snippet,
          messageId: hit.messageId && hit.messageId.length > 0 ? hit.messageId : null,
          messageCreatedAt: hit.messageCreatedAt ?? null,
          hostName: hit.hostName ?? null,
        };
      });
      return Effect.succeed<Goat2HistorySearchResult>({
        hits,
        localOnly: result.localOnly === true,
        truncated: result.truncated,
        indexComplete: result.indexComplete,
      });
    }),
  );
}

export interface Goat2HistorySearchClient {
  [GOAT2_HISTORY_SEARCH_METHOD](input: Goat2HistorySearchInput): ReturnType<typeof searchGoat2History>;
}

export const registerGoat2HistorySearchMethods = () => ({
  [GOAT2_HISTORY_SEARCH_METHOD]: (wire: Wire, input: unknown) =>
    searchGoat2History(wire, input as Goat2HistorySearchInput),
});
