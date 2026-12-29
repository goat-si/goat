import type { OrchestrationThreadSearchMatch, OrchestrationV2SearchThreadResult } from "@goat2/contracts";
import {
  findSearchTokenRanges,
  messagePhrase,
  messageSearchTokens,
} from "@goat2/client/runtime/shared/paletteSearch";
import { create } from "zustand";
import type { ThreadFindPositionReader, ThreadFindStart } from "./threadFind";

export interface ThreadFindLocalSelection {
  readonly base: OrchestrationV2SearchThreadResult;
  readonly baseNavigationId: number;
  readonly activeIndex: number;
  readonly match: NonNullable<OrchestrationV2SearchThreadResult["match"]>;
  readonly navigationId: number;
}

/** Find is open in at most one thread: the one the chat view shows. */
export interface ThreadFindState {
  readonly threadKey: string | null;
  readonly query: string;
  readonly positionQuery?: string | undefined;
  readonly offset: number;
  readonly start: ThreadFindStart | undefined;
  readonly focusRequestId: number;
  readonly navigationId: number;
  readonly requestId: number;
  readonly localSelection: ThreadFindLocalSelection | null;
}

export const CLOSED_THREAD_FIND: ThreadFindState = {
  threadKey: null,
  query: "",
  offset: 0,
  start: undefined,
  focusRequestId: 0,
  navigationId: 0,
  requestId: 0,
  localSelection: null,
};

export const useThreadFindStore = create<ThreadFindState>(() => CLOSED_THREAD_FIND);

interface ThreadFindTimeline {
  readonly threadKey: string;
  readonly readPosition: ThreadFindPositionReader;
  /** Opening find is manual navigation: it releases live follow. */
  readonly navigate: () => void;
}

let attachedTimeline: ThreadFindTimeline | null = null;

function timelineFor(threadKey: string): ThreadFindTimeline | null {
  return attachedTimeline?.threadKey === threadKey ? attachedTimeline : null;
}

export function attachThreadFindTimeline(timeline: ThreadFindTimeline): () => void {
  attachedTimeline = timeline;
  return () => {
    if (attachedTimeline === timeline) attachedTimeline = null;
  };
}

function readThreadFindPosition(threadKey: string, query: string): ThreadFindStart | undefined {
  return timelineFor(threadKey)?.readPosition(query);
}

/** Search can open Find before the thread mounts, in which case the timeline releases follow on mount. */
function announceOpening(previous: ThreadFindState, threadKey: string): void {
  if (previous.threadKey !== threadKey) timelineFor(threadKey)?.navigate();
}

/** Opens find, or refocuses it and restarts its search from the viewport when already open. */
export function openThreadFind(threadKey: string): void {
  const previous = useThreadFindStore.getState();
  const current = previous.threadKey === threadKey ? previous : CLOSED_THREAD_FIND;
  const query = current.positionQuery ?? current.query.trim();
  const start = query.trim() ? readThreadFindPosition(threadKey, query) : undefined;
  announceOpening(previous, threadKey);
  useThreadFindStore.setState({
    ...current,
    threadKey,
    focusRequestId: previous.focusRequestId + 1,
    ...(query.trim()
      ? {
          start,
          offset: 0,
          localSelection: null,
          navigationId: current.navigationId + 1,
          requestId: current.navigationId + 1,
        }
      : {}),
  });
}

export interface PendingThreadFind {
  readonly query: string;
  readonly start?: ThreadFindStart;
}

export function openThreadFindOnQuery(threadKey: string, find: PendingThreadFind): void {
  const previous = useThreadFindStore.getState();
  announceOpening(previous, threadKey);
  useThreadFindStore.setState({
    ...(previous.threadKey === threadKey ? previous : CLOSED_THREAD_FIND),
    threadKey,
    query: find.query,
    positionQuery: undefined,
    offset: 0,
    start: find.start,
    localSelection: null,
    focusRequestId: previous.focusRequestId + 1,
    navigationId: previous.navigationId + 1,
    requestId: previous.navigationId + 1,
  });
}

export function setThreadFindQuery(
  threadKey: string,
  query: string,
  positionQuery = query.trim(),
): void {
  const start = readThreadFindPosition(threadKey, positionQuery.trim() ? positionQuery : "");
  useThreadFindStore.setState((previous) => ({
    query,
    positionQuery,
    offset: 0,
    start,
    localSelection: null,
    navigationId: previous.navigationId + 1,
    requestId: previous.navigationId + 1,
  }));
}

export function closeThreadFind(): void {
  useThreadFindStore.setState(CLOSED_THREAD_FIND);
}

/** Prefer the full query, then its longest word. Preserve the snippet's spelling because Find distinguishes accents. */
export function findForMessageMatch(
  match: Pick<OrchestrationThreadSearchMatch, "snippet" | "messageId">,
  query: string,
): PendingThreadFind {
  const start = match.messageId ? { start: { entryId: match.messageId, occurrence: 0 } } : {};
  // Apostrophes are straight in the query; straightening keeps offsets.
  const together = messagePhrase(query)?.exec(match.snippet.replace(/[\u2018\u2019]/g, "'"));
  if (together) {
    return {
      query: match.snippet.slice(together.index, together.index + together[0].length),
      ...start,
    };
  }
  const word =
    messageSearchTokens(query).long.reduce(
      (longest, token) => (token.length > longest.length ? token : longest),
      "",
    ) || query;
  const ranges = findSearchTokenRanges(match.snippet, word);
  // A whole word first, as search ranked it: "Café", not "Cafe" in "Cafeteria".
  const shown =
    ranges.find((range) => !/[\p{L}\p{N}]/u.test(match.snippet[range.end] ?? "")) ?? ranges[0];
  return { query: shown ? match.snippet.slice(shown.start, shown.end) : word, ...start };
}
