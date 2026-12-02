// Pure size-bucketed height estimator for LegendList timeline virtualization.
// Buckets rows by kind + content geometry so a single tall assistant report or code block
// never inflates estimated heights for unmeasured short/medium sibling rows above it.
import type { MessagesTimelineRow } from "../../../components/chat/MessagesTimeline.logic.ts";

export const DEFAULT_TIMELINE_ESTIMATED_ITEM_SIZE = 90;
export const MIN_TIMELINE_ROW_ESTIMATE_PX = 28;
export const MAX_TIMELINE_ROW_ESTIMATE_PX = 420;
export const MIN_TIMELINE_WINDOW_ESTIMATE_PX = 48;
export const MAX_TIMELINE_WINDOW_ESTIMATE_PX = 160;

const MAX_SCAN_CHARS = 8_192;
const WINDOW_SAMPLE_LIMIT = 80;

export type TimelineRowSizeBucket = "xs" | "sm" | "md" | "lg" | "xl";

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

function estimateMarkdownHeightPx(
  text: string,
  options: {
    readonly charsPerLine: number;
    readonly lineHeightPx: number;
    readonly basePaddingPx: number;
    readonly maxPx: number;
  },
): number {
  const { charsPerLine, lineHeightPx, basePaddingPx, maxPx } = options;
  if (!text) return clamp(basePaddingPx + lineHeightPx, MIN_TIMELINE_ROW_ESTIMATE_PX, maxPx);

  const scanLen = Math.min(text.length, MAX_SCAN_CHARS);
  let visualLines = 1;
  let currentLineChars = 0;
  let fenceMarkers = 0;
  let tableRows = 0;
  let consecutiveBackticks = 0;
  let atLineStart = true;

  for (let i = 0; i < scanLen; i++) {
    const ch = text.charCodeAt(i);
    if (ch === 10) {
      // '\n'
      visualLines += 1;
      currentLineChars = 0;
      consecutiveBackticks = 0;
      atLineStart = true;
      continue;
    }
    if (ch === 96) {
      // '`'
      consecutiveBackticks += 1;
      if (consecutiveBackticks === 3) {
        fenceMarkers += 1;
      }
    } else {
      consecutiveBackticks = 0;
    }
    if (atLineStart && ch === 124) {
      // '|'
      tableRows += 1;
    }
    if (ch !== 32 && ch !== 9) {
      atLineStart = false;
    }
    currentLineChars += 1;
    if (currentLineChars >= charsPerLine) {
      visualLines += 1;
      currentLineChars = 0;
    }
  }

  // Account for any remaining characters past MAX_SCAN_CHARS without scanning them.
  if (text.length > scanLen) {
    visualLines += Math.ceil((text.length - scanLen) / charsPerLine);
  }

  const codeBlockCount = Math.ceil(fenceMarkers / 2);
  const codeBlockChromePx = codeBlockCount * 36;
  const tableChromePx = tableRows > 1 ? Math.min(tableRows, 10) * 8 : 0;
  const raw = basePaddingPx + visualLines * lineHeightPx + codeBlockChromePx + tableChromePx;
  return clamp(Math.round(raw), MIN_TIMELINE_ROW_ESTIMATE_PX, maxPx);
}

const rowHeightCache = new WeakMap<MessagesTimelineRow, number>();
const rowBucketCache = new WeakMap<MessagesTimelineRow, string>();

function computeTimelineRowHeightUncached(row: MessagesTimelineRow): number {
  switch (row.kind) {
    case "turn-fold":
    case "working":
    case "thinking":
      return 34;
    case "assistant-meta":
      return 32;
    case "context-compaction":
      return 40;
    case "work-toggle":
      return 38;
    case "attempt-fold":
      return 44;
    case "worktree-setup":
      return 76;
    case "cloud-run":
      return 96;
    case "mcp-app":
      return 240;
    case "viewed-images":
      return clamp(48 + Math.min(row.paths.length, 4) * 32, MIN_TIMELINE_ROW_ESTIMATE_PX, 200);
    case "thread-cards":
      return clamp(44 + Math.min(row.targets.length, 6) * 44, 68, MAX_TIMELINE_ROW_ESTIMATE_PX);
    case "html-render": {
      const requested = row.htmlRender.height;
      return clamp(
        typeof requested === "number" && Number.isFinite(requested) ? Math.round(requested) + 28 : 160,
        80,
        MAX_TIMELINE_ROW_ESTIMATE_PX,
      );
    }
    case "work": {
      const perEntry = row.isExpandedToolGroup ? 30 : 22;
      const base = row.isExpandedToolGroup ? 42 : 34;
      return clamp(base + row.groupedEntries.length * perEntry, 36, MAX_TIMELINE_ROW_ESTIMATE_PX);
    }
    case "work-live": {
      if (!row.expanded) return 44;
      return clamp(44 + row.groupedEntries.length * 24, 44, MAX_TIMELINE_ROW_ESTIMATE_PX);
    }
    case "proposed-plan":
      return estimateMarkdownHeightPx(row.proposedPlan.planMarkdown, {
        charsPerLine: 74,
        lineHeightPx: 22,
        basePaddingPx: 64,
        maxPx: MAX_TIMELINE_ROW_ESTIMATE_PX,
      });
    case "sent-message":
      return estimateMarkdownHeightPx(row.text, {
        charsPerLine: 72,
        lineHeightPx: 22,
        basePaddingPx: 36,
        maxPx: 280,
      });
    case "event": {
      if (row.subagents && row.subagents.length > 0) {
        return clamp(40 + row.subagents.length * 36, 48, MAX_TIMELINE_ROW_ESTIMATE_PX);
      }
      const itemType = row.projectedItem.item.type;
      if (itemType === "error") return 88;
      if (itemType === "checkpoint") return 46;
      return 48;
    }
    case "message": {
      const isUser = row.message.role === "user";
      const attachmentBonus = (row.message.attachments?.length ?? 0) > 0 ? 56 : 0;
      const diffBonus = !isUser && row.assistantTurnDiffSummary ? 36 : 0;
      const bodyHeight = estimateMarkdownHeightPx(row.message.text, {
        charsPerLine: isUser ? 66 : 76,
        lineHeightPx: isUser ? 22 : 23,
        basePaddingPx: isUser ? 36 : row.showAssistantMeta ? 52 : 30,
        maxPx: isUser ? 260 : MAX_TIMELINE_ROW_ESTIMATE_PX,
      });
      return clamp(bodyHeight + attachmentBonus + diffBonus, MIN_TIMELINE_ROW_ESTIMATE_PX, MAX_TIMELINE_ROW_ESTIMATE_PX);
    }
  }
}

/**
 * Pure per-row height estimate in pixels (WeakMap-cached per row object), capped safely at
 * `MAX_TIMELINE_ROW_ESTIMATE_PX` so extreme outliers never skew virtualizer geometry.
 */
export function estimateTimelineRowHeight(row: MessagesTimelineRow): number {
  const cached = rowHeightCache.get(row);
  if (cached !== undefined) return cached;
  const computed = computeTimelineRowHeightUncached(row);
  rowHeightCache.set(row, computed);
  return computed;
}

export function sizeBucketForHeight(heightPx: number): TimelineRowSizeBucket {
  if (heightPx <= 56) return "xs";
  if (heightPx <= 112) return "sm";
  if (heightPx <= 200) return "md";
  if (heightPx <= 320) return "lg";
  return "xl";
}

/**
 * Returns a size-bucketed LegendList `itemType` string.
 * LegendList maintains independent measured height averages per `itemType`, so isolating rows
 * into discrete size buckets prevents a tall assistant report or expanded tool group from
 * inflating unmeasured short/medium rows in the same list.
 */
export function getTimelineRowSizeBucket(row: MessagesTimelineRow): string {
  const cached = rowBucketCache.get(row);
  if (cached !== undefined) return cached;
  let result: string;
  switch (row.kind) {
    case "message": {
      const bucket = sizeBucketForHeight(estimateTimelineRowHeight(row));
      result = `message:${row.message.role}:${bucket}`;
      break;
    }
    case "work": {
      const bucket = sizeBucketForHeight(estimateTimelineRowHeight(row));
      result = `work:${row.isExpandedToolGroup ? "expanded" : "compact"}:${bucket}`;
      break;
    }
    case "work-live": {
      const bucket = sizeBucketForHeight(estimateTimelineRowHeight(row));
      result = `work-live:${row.expanded ? "expanded" : "compact"}:${bucket}`;
      break;
    }
    case "proposed-plan":
    case "sent-message":
    case "html-render":
    case "event":
    case "thread-cards": {
      const bucket = sizeBucketForHeight(estimateTimelineRowHeight(row));
      result = `${row.kind}:${bucket}`;
      break;
    }
    default:
      result = row.kind;
      break;
  }
  rowBucketCache.set(row, result);
  return result;
}

/**
 * Computes an outlier-resistant median `estimatedItemSize` for LegendList's fallback estimate
 * across the visible window (clamped safely to [48, 160]).
 */
export function computeEstimatedTimelineItemSize(rows: ReadonlyArray<MessagesTimelineRow>): number {
  if (rows.length === 0) return DEFAULT_TIMELINE_ESTIMATED_ITEM_SIZE;
  const start = Math.max(0, rows.length - WINDOW_SAMPLE_LIMIT);
  const estimates: number[] = [];
  for (let i = start; i < rows.length; i++) {
    const row = rows[i];
    if (row) estimates.push(estimateTimelineRowHeight(row));
  }
  if (estimates.length === 0) return DEFAULT_TIMELINE_ESTIMATED_ITEM_SIZE;
  estimates.sort((a, b) => a - b);
  const mid = estimates.length >>> 1;
  const hi = estimates[mid] ?? DEFAULT_TIMELINE_ESTIMATED_ITEM_SIZE;
  const lo = estimates[mid - 1] ?? hi;
  const median = estimates.length % 2 === 1 ? hi : Math.round((lo + hi) / 2);
  return clamp(median, MIN_TIMELINE_WINDOW_ESTIMATE_PX, MAX_TIMELINE_WINDOW_ESTIMATE_PX);
}
