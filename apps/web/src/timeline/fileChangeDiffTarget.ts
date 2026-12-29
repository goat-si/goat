import type { OrchestrationV2ProjectedTurnItem, RunId } from "@goat2/contracts";
import { turnItemDetailRevision } from "@goat2/client/runtime/work-log/itemDetail";
import type { DiffPanelSourceItem } from "../diffPanelStore";

/** Collapsed rows need diff targets without loading the inspector.
 * Include the edit identity for server-held patches so the panel opens that exact patch. */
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
