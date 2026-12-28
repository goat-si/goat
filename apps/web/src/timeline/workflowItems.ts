// Workflow facts on timeline items. The v1 item schema the timeline decodes with does not know them, so the decoder drops
// them and they are carried over to the decoded item here (projectThreadDecode.ts).
import type { ContinuationTrigger, WorkflowRunSnapshot } from "@goat2/contracts-rs";
import type { OrchestrationV2ProjectedTurnItem, OrchestrationV2TurnItem } from "@goat2/contracts";

interface Goat2ItemFacts {
  readonly workflow?: WorkflowRunSnapshot | undefined;
  readonly trigger?: ContinuationTrigger | undefined;
}

/** The decoded item with the workflow facts of the host's own item. */
export function withWorkflowFacts(encoded: object, decoded: OrchestrationV2ProjectedTurnItem): OrchestrationV2ProjectedTurnItem {
  const { workflow, trigger } = encoded as Goat2ItemFacts;
  if (workflow === undefined && trigger === undefined) return decoded;
  const facts: Goat2ItemFacts = { ...(workflow ? { workflow } : {}), ...(trigger ? { trigger } : {}) };
  return { ...decoded, item: { ...decoded.item, ...facts } } as OrchestrationV2ProjectedTurnItem;
}

/** The workflow run a subagent item is, if it is one. */
export function workflowOfItem(item: OrchestrationV2TurnItem): WorkflowRunSnapshot | undefined {
  return item.type === "subagent" ? (item as Goat2ItemFacts).workflow : undefined;
}

// What an engine writes for a turn it began after background work, without saying which work (hosts before the trigger).
const WAKE_TEXT = /^(?:Claude|The agent) continued after background work finished\.$/u;

export interface BackgroundWake {
  /** The work that ended. Null when the host did not say. */
  readonly trigger: ContinuationTrigger | null;
}

/** Set for the line of a turn the engine began because background work ended. */
export function backgroundWakeOf(item: OrchestrationV2TurnItem | undefined): BackgroundWake | null {
  if (item?.type !== "system_notice") return null;
  const { trigger } = item as Goat2ItemFacts;
  if (trigger) return { trigger };
  return WAKE_TEXT.test(item.message) ? { trigger: null } : null;
}

/**
 * Puts the running rows, drawn after the `settled` first ones, where their finished item will stand: over the row they
 * already have, or after the last row of the run that started them. A row then never jumps when its work ends. The rows
 * around it keep their identity, so a progress update draws one row.
 */
export function placeRunningRows(
  items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
  settled: number,
  activeRunId: string | null,
): OrchestrationV2ProjectedTurnItem[] {
  const placed = items.slice(0, settled);
  for (const row of items.slice(settled)) {
    const { item } = row;
    if (item.type !== "subagent" || item.origin !== "provider_native") {
      placed.push(row);
      continue;
    }
    const known = placed.findIndex((other) => other.item.id === item.id);
    if (known >= 0) {
      placed[known] = row;
      continue;
    }
    const lastOfRun = item.runId === null || item.runId === activeRunId ? -1 : placed.findLastIndex((other) => other.item.runId === item.runId);
    if (lastOfRun >= 0) placed.splice(lastOfRun + 1, 0, row);
    else placed.push(row);
  }
  return placed;
}
