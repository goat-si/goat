import { resolveUserMessagePresentation } from "@goat/client-runtime/user-message";
import { isCompactionCommandFeedEntry, type ThreadFeedRow } from "./pending-thread-feed";
import type { ThreadContentPresentation } from "./threadContentPresentation";

export const AUTO_LOAD_EARLIER_THRESHOLD_PX = 240;

export function feedHeaderHidden(hasEntries: boolean, listLoaded: boolean): boolean {
  return hasEntries && !listLoaded;
}

export function feedHasLanded(input: {
  loaded: boolean;
  distanceFromEnd: number;
  followsEnd: boolean;
  jumping: boolean;
  measured?: boolean;
}): boolean {
  return (
    input.loaded &&
    (!input.followsEnd || input.jumping || (input.measured !== false && input.distanceFromEnd <= 2))
  );
}

/**
 * Shows an explicit loading overlay whenever the feed cannot display messages yet
 * (initial detail fetch or while the list is still hidden at opacity 0 during end landing).
 */
export function feedLoadingOverlayLabel(input: {
  readonly presentationKind: ThreadContentPresentation["kind"];
  readonly queuedCount: number;
  readonly settling: boolean;
}): string | null {
  if (input.presentationKind === "loading" && input.queuedCount === 0) {
    return "Loading messages…";
  }
  if (input.settling) {
    return "Loading messages…";
  }
  return null;
}

/**
 * Triggers incremental scroll-up loading only after initial landing when the user has
 * deliberately scrolled away from the bottom and approached the top of the loaded tail.
 */
export function shouldAutoLoadEarlierHistory(input: {
  readonly settling: boolean;
  readonly listLoaded: boolean;
  readonly followsEnd: boolean;
  readonly hasMoreHistory: boolean;
  readonly loading: boolean;
  readonly hasError: boolean;
  readonly distanceFromTop: number;
  readonly contentLength: number;
  readonly scrollLength: number;
  readonly threshold?: number;
}): boolean {
  if (
    input.settling ||
    !input.listLoaded ||
    input.followsEnd ||
    !input.hasMoreHistory ||
    input.loading ||
    input.hasError
  ) {
    return false;
  }
  if (input.contentLength <= input.scrollLength) {
    return false;
  }
  return input.distanceFromTop <= (input.threshold ?? AUTO_LOAD_EARLIER_THRESHOLD_PX);
}

export function maybeAutoLoadEarlierHistory(input: {
  readonly history:
    | {
        readonly cursor?: string | null;
        readonly hasMoreHistory: boolean;
        readonly loading: boolean;
        readonly error: string | null;
        readonly onLoadEarlier: () => void;
      }
    | undefined;
  readonly threadKey: string;
  readonly feedLength: number;
  readonly lastTriggeredKey: { current: string | null };
  readonly settling: boolean;
  readonly listLoaded: boolean;
  readonly followsEnd: boolean;
  readonly distanceFromTop: number;
  readonly contentLength: number;
  readonly scrollLength: number;
}): void {
  const { history } = input;
  const pageKey = `${input.threadKey}:${history?.cursor ?? input.feedLength}`;
  if (!history || input.lastTriggeredKey.current === pageKey) return;
  if (
    !shouldAutoLoadEarlierHistory({
      settling: input.settling,
      listLoaded: input.listLoaded,
      followsEnd: input.followsEnd,
      hasMoreHistory: history.hasMoreHistory,
      loading: history.loading,
      hasError: history.error !== null,
      distanceFromTop: input.distanceFromTop,
      contentLength: input.contentLength,
      scrollLength: input.scrollLength,
    })
  ) {
    return;
  }
  input.lastTriggeredKey.current = pageKey;
  history.onLoadEarlier();
}

export function resolveThreadFeedItemType(
  entry: ThreadFeedRow,
  terminalAssistantMessageIds: ReadonlySet<string>,
): string {
  if (entry.type === "pending-fold") return "run-fold";
  if (entry.type !== "message") return entry.type;
  if (isCompactionCommandFeedEntry(entry)) return "message:compaction";
  if (entry.message.role === "assistant" && !terminalAssistantMessageIds.has(entry.message.id)) {
    return "message:assistant-progress";
  }
  const { attribution } = resolveUserMessagePresentation(entry.message);
  return attribution === "automation" || attribution === "agent"
    ? `message:${attribution}`
    : `message:${entry.message.role}`;
}
