// Seam (lane F): replaces v1 apps/web/src/diffPanelStore.ts @916b5cc for the seam chat components only (FileChangeInlineDiff,
// V2ItemInspector): these types, copied verbatim; the timeline gets onOpenTurnDiff undefined, so no row opens a diff yet.
// The Changes tab's lifted code reads the lifted v1 store (apps/web/src/v1/diffPanelStore.ts, lane P3-D).
// Listed in docs/PROVENANCE.md (v1 bridge table).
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
