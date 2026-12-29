import type { RunId, ThreadId, TurnItemId } from "@goat2/contracts";

/** A tool call whose own patch the server holds, read with getTurnItem. */
export interface DiffPanelSourceItem {
  readonly threadId: ThreadId;
  readonly itemId: TurnItemId;
  readonly revision: string;
}

/** Opens a turn's diff, or the edit's own patch when the server holds one. */
export type OpenTurnDiff = (
  runId: RunId,
  filePath?: string,
  sourceItem?: DiffPanelSourceItem,
) => void;
