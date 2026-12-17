import type {
  BoardAttentionKind,
  BoardOutcome,
  BoardSummaryView,
} from "../../connection/board-core";

export const boardReadOnly = (summary: Pick<BoardSummaryView, "readOnly" | "tombstoned">) =>
  summary.readOnly || summary.tombstoned;
export const visibleOutcomes = (outcomes: ReadonlyArray<BoardOutcome>, expanded: boolean) =>
  expanded ? outcomes : outcomes.slice(0, 3);
export const boardSplit = (width: number) => width >= 700;
/**
 * The steer and live-work footer under the side-by-side panes: up to 240, but never more than 40% of
 * the split, so a short landscape window (or one shortened by the keyboard) keeps the panes readable.
 */
export const boardFooterMaxHeight = (splitHeight: number) =>
  splitHeight > 0 ? Math.min(240, Math.round(splitHeight * 0.4)) : 240;
export const memberDisplay = (id: string, title?: string | null) => title || id.slice(0, 12);
export const seqLabel = (seq: number) => `#${seq}`;
export const attentionSymbol = (kind: BoardAttentionKind) =>
  kind === "ask" ? "questionmark.circle" : "exclamationmark.circle";
