import { resolveUserMessagePresentation } from "@goat/client-runtime/user-message";
import { isCompactionCommandFeedEntry, type ThreadFeedRow } from "./pending-thread-feed";
import type { ThreadContentPresentation } from "./threadContentPresentation";

export const AUTO_LOAD_EARLIER_THRESHOLD_PX = 240;
export const FEED_LANDED_DISTANCE_TOLERANCE_PX = 8;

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
    (!input.followsEnd ||
      input.jumping ||
      (input.measured !== false && input.distanceFromEnd <= FEED_LANDED_DISTANCE_TOLERANCE_PX))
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

export type MessageSizeBucket = "s" | "m" | "l" | "xl";

/**
 * Buckets messages by estimated rendered height so LegendList tracks average
 * item sizes per bucket instead of letting one tall assistant report inflate
 * the estimate of every unmeasured short message above the viewport.
 */
export function resolveMessageSizeBucket(text: string): MessageSizeBucket {
  const length = text.length;
  if (length === 0) return "s";
  if (length >= 2_400) return "xl";

  let newlines = 0;
  let fenceMarkers = 0;
  let tableRows = 0;
  let pipesInLine = 0;

  for (let index = 0; index < length; index += 1) {
    const code = text.charCodeAt(index);
    if (code === 10) {
      newlines += 1;
      if (pipesInLine >= 2) tableRows += 1;
      pipesInLine = 0;
    } else if (code === 124) {
      pipesInLine += 1;
    } else if (
      code === 96 &&
      text.charCodeAt(index + 1) === 96 &&
      text.charCodeAt(index + 2) === 96
    ) {
      fenceMarkers += 1;
      index += 2;
    }
  }
  if (pipesInLine >= 2) tableRows += 1;

  const codeBlocks = Math.ceil(fenceMarkers / 2);
  const visualUnits = Math.ceil(length / 50) + newlines + codeBlocks * 4 + tableRows * 2;

  if (newlines >= 40 || visualUnits >= 60) {
    return "xl";
  }
  if (length >= 800 || newlines >= 15 || codeBlocks >= 2 || tableRows >= 4 || visualUnits >= 22) {
    return "l";
  }
  if (length >= 220 || newlines >= 4 || codeBlocks >= 1 || tableRows >= 2 || visualUnits >= 7) {
    return "m";
  }
  return "s";
}

/**
 * Triggers incremental scroll-up loading only after initial landing when the user is
 * actively scrolling away from the bottom and approaches the top of the loaded tail.
 * Requires a fresh armed scroll gesture so completing one page cannot cascade into
 * consecutive pages before MVCP settles or when a page collapses to compact folds.
 */
export function shouldAutoLoadEarlierHistory(input: {
  readonly settling: boolean;
  readonly listLoaded: boolean;
  readonly followsEnd: boolean;
  readonly hasMoreHistory: boolean;
  readonly loading: boolean;
  readonly hasError: boolean;
  readonly userScrolling: boolean;
  readonly autoLoadArmed?: boolean;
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
    input.hasError ||
    !input.userScrolling ||
    input.autoLoadArmed === false
  ) {
    return false;
  }
  if (input.contentLength <= input.scrollLength) {
    return false;
  }
  return input.distanceFromTop <= (input.threshold ?? AUTO_LOAD_EARLIER_THRESHOLD_PX);
}

export function nextAutoLoadEarlierPageKey(input: {
  readonly cursor?: string | null;
  readonly hasMoreHistory: boolean;
  readonly loading: boolean;
  readonly hasError: boolean;
  readonly userScrolling: boolean;
  readonly autoLoadArmed?: boolean;
  readonly threadKey: string;
  readonly feedLength: number;
  readonly lastTriggeredKey: string | null;
  readonly settling: boolean;
  readonly listLoaded: boolean;
  readonly followsEnd: boolean;
  readonly distanceFromTop: number;
  readonly contentLength: number;
  readonly scrollLength: number;
}): string | null {
  const pageKey = `${input.threadKey}:${input.cursor ?? input.feedLength}`;
  if (input.lastTriggeredKey === pageKey) return null;
  return shouldAutoLoadEarlierHistory(input) ? pageKey : null;
}

const messageSizeBucketCache = new WeakMap<
  object,
  { readonly text: string; readonly bucket: MessageSizeBucket }
>();

function cachedMessageSizeBucket(message: { readonly text: string }): MessageSizeBucket {
  const cached = messageSizeBucketCache.get(message);
  if (cached && cached.text === message.text) return cached.bucket;
  const bucket = resolveMessageSizeBucket(message.text);
  messageSizeBucketCache.set(message, { text: message.text, bucket });
  return bucket;
}

export function resolveThreadFeedItemType(
  entry: ThreadFeedRow,
  terminalAssistantMessageIds: ReadonlySet<string>,
): string {
  if (entry.type === "pending-fold") return "run-fold";
  if (entry.type !== "message") return entry.type;
  if (isCompactionCommandFeedEntry(entry)) return "message:compaction";
  const bucket = cachedMessageSizeBucket(entry.message);
  if (entry.message.role === "assistant" && !terminalAssistantMessageIds.has(entry.message.id)) {
    return `message:assistant-progress:${bucket}`;
  }
  const { attribution } = resolveUserMessagePresentation(entry.message);
  const baseType =
    attribution === "automation" || attribution === "agent"
      ? `message:${attribution}`
      : `message:${entry.message.role}`;
  return `${baseType}:${bucket}`;
}
