// W4-1 history search on the phone: the session's goat2.history.search method. The request, the method name and the
// result shapes are @goat2/client/history-search (the web dialog sends the same request,
// apps/web/src/v1/seam/goat2/historySearch/historySearch.ts).
import {
  GOAT2_HISTORY_SEARCH_METHOD,
  historySearchRequest,
  type Goat2HistoryHit,
  type Goat2HistorySearchInput,
  type Goat2HistorySearchResult,
} from "@goat2/client/history-search";
import * as Effect from "effect/Effect";
import { encodeRemoteMachineThreadId, rememberRemoteMachine } from "./remoteThreadIdentity.ts";
import { Goat2WireError, type makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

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
