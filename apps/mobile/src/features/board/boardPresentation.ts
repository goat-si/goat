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
export const memberDisplay = (id: string, title?: string | null) => title || id.slice(0, 12);
export const seqLabel = (seq: number) => `#${seq}`;
export const attentionSymbol = (kind: BoardAttentionKind) =>
  kind === "ask" ? "questionmark.circle" : "exclamationmark.circle";
