import type { OrchestrationV2ProjectedTurnItem, RunId } from "@goat2/contracts";
import { turnItemDetailRevision } from "@goat2/client/runtime/work-log/itemDetail";
import type { DiffPanelSourceItem } from "../../diffPanelStore";

/**
 * The diff a file-change summary opens: the whole run for multi-file edits, else that file. An
 * edit whose patch the server holds names itself too, so the panel shows that edit's own patch.
 * Moved from V2ItemInspector.tsx: a collapsed row needs it without the inspector's chunk.
 */
export function fileChangeDiffTarget(projectedItem: OrchestrationV2ProjectedTurnItem): {
  readonly runId: RunId;
  readonly filePath: string | undefined;
  readonly sourceItem: DiffPanelSourceItem | undefined;
} | null {
  const item = projectedItem.item;
  if (item.type !== "file_change" || item.runId === null) return null;
  return {
    runId: item.runId,
    filePath: item.changes !== undefined && item.changes.length > 1 ? undefined : item.fileName,
    sourceItem:
      item.patchOmitted === true
        ? {
            threadId: projectedItem.sourceThreadId,
            itemId: projectedItem.sourceItemId,
            revision: turnItemDetailRevision(item),
          }
        : undefined,
  };
}
