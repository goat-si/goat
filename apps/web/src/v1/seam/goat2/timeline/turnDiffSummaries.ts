// GOAT 2 seam (Wave 2C + Wave B-2): derives v1 TurnDiffSummary records from GOAT 2's projected turn items,
// runs, and host TurnCheckpoint metadata so:
// 1. MessagesTimeline's ChangedFilesCard appears under the final answer of turns that edited files, and clicking any file
//    opens the right-panel Diff surface scrolled to that turn and file.
// 2. deriveRevertTurnCountByUserMessageId maps every user message to its exact prior checkpoint turn (0 for turn 1,
//    k for turn k+1), including completed turns that made no file edits (AssistantChangedFilesSection hides empty cards).
import {
  CheckpointRef,
  MessageId,
  RunId,
  type OrchestrationV2ProjectedTurnItem,
} from "@goat2/contracts";
import { workspaceRelativeFilePath } from "../workspaceRelativePath";
import type { TurnCheckpoint } from "../../../../host/wire.ts";
import type { TurnDiffSummary } from "../../../types.ts";
import type { Goat2RunSummary } from "./projectThread.ts";

interface AggregatedFile {
  path: string;
  kind: string;
  binary?: boolean | undefined;
  additions?: number | undefined;
  deletions?: number | undefined;
}

/**
 * GOAT 2 turn diff summary: preserves changed-file metadata for `ChangedFilesCard` even before
 * `vcs_diff` loads, while keeping `checkpointTurnCount` strictly `undefined` until the host
 * provides an authoritative `TurnCheckpoint` for that run (never falling back to `index + 1`).
 */
export type Goat2TurnDiffSummary = Omit<TurnDiffSummary, "checkpointTurnCount"> & {
  readonly checkpointTurnCount: number | undefined;
};

function statusForHostTurn(hostTurn: TurnCheckpoint | undefined): TurnDiffSummary["status"] {
  if (hostTurn === undefined) return "stale";
  if (hostTurn.status === "error") return "error";
  // A cancelled capture never ran to the end; running and pending captures have not landed yet.
  if (hostTurn.status === "missing" || hostTurn.status === "cancelled") return "missing";
  if (hostTurn.status === "running" || hostTurn.status === "pending") return "stale";
  return "ready";
}

/**
 * Adapts `Goat2TurnDiffSummary` entries for v1's `MessagesTimeline`:
 * - Resolved checkpoints keep their authoritative host `checkpointTurnCount` and `status`.
 * - Unresolved summaries (`checkpointTurnCount === undefined`) are kept when they have a final
 *   answer or changed files, marked `status: "stale"` and `checkpointTurnCount: -1`
 *   so v1's `deriveRevertTurnCountByUserMessageId` ignores them completely.
 */
export function toTimelineTurnDiffSummaries(
  summaries: ReadonlyArray<Goat2TurnDiffSummary>,
): ReadonlyArray<TurnDiffSummary> {
  const adapted: TurnDiffSummary[] = [];
  for (const summary of summaries) {
    if (typeof summary.checkpointTurnCount === "number" && summary.checkpointTurnCount > 0) {
      adapted.push({
        ...summary,
        checkpointTurnCount: summary.checkpointTurnCount,
      });
    } else if (summary.files.length > 0 || summary.assistantMessageId !== null) {
      adapted.push({
        ...summary,
        checkpointTurnCount: -1,
        status: "stale",
      });
    }
  }
  return adapted;
}

/**
 * Aggregates completed `file_change` items and completed runs into `Goat2TurnDiffSummary` entries
 * aligned strictly with authoritative host `TurnCheckpoint.turn` values. When host checkpoints have
 * not loaded yet, `checkpointTurnCount` stays `undefined` and `status` stays `"stale"` so a tail
 * replay window on a `>10`-turn thread can never map Turn 41 to Turn 1.
 */
export function deriveTurnDiffSummaries(
  visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
  runs: ReadonlyArray<Goat2RunSummary>,
  workspaceRoot?: string | undefined,
  hostTurns?: ReadonlyArray<TurnCheckpoint> | undefined,
): ReadonlyArray<Goat2TurnDiffSummary> {
  const hostTurnByRunId = new Map<string, TurnCheckpoint>();
  if (hostTurns) {
    for (const checkpoint of hostTurns) {
      if (checkpoint.turn > 0 && checkpoint.runId) {
        hostTurnByRunId.set(checkpoint.runId, checkpoint);
      }
    }
  }

  const filesByRun = new Map<string, Map<string, AggregatedFile>>();
  const unknownCountsByRun = new Set<string>();
  const assistantIdByRun = new Map<string, MessageId>();
  const fallbackAssistantIdByRun = new Map<string, MessageId>();

  for (const projected of visibleTurnItems) {
    const item = projected.item;
    const runId = item.runId;
    if (!runId) continue;

    if (item.type === "assistant_message" && !item.streaming) {
      const id = MessageId.make(item.messageId || item.id);
      fallbackAssistantIdByRun.set(runId, id);
      if (item.phase == null || item.phase === "final_answer") assistantIdByRun.set(runId, id);
      continue;
    }

    if (item.type !== "file_change" || item.status === "cancelled" || item.status === "failed" || item.status === "interrupted") continue;
    if (item.additions === undefined || item.deletions === undefined || item.changes?.some((change) => change.fileType === "binary")) {
      // Binary and unknown counts make the totals incomplete.
      unknownCountsByRun.add(runId);
    }

    let map = filesByRun.get(runId);
    if (!map) {
      map = new Map<string, AggregatedFile>();
      filesByRun.set(runId, map);
    }

    const targets: ReadonlyArray<{
      readonly path: string;
      readonly kind: string;
      readonly additions: number | undefined;
      readonly deletions: number | undefined;
      readonly oldPath?: string | undefined;
      readonly binary?: boolean | undefined;
    }> =
      Array.isArray(item.changes) && item.changes.length > 0
        ? item.changes.map((entry) => ({
            path: entry.path,
            kind: entry.operation || "modified",
            oldPath: entry.oldPath,
            binary: entry.fileType === "binary",
            // Item counts cover the entire change, never each entry of a multi-file item.
            additions: item.changes?.length === 1 && entry.fileType !== "binary" ? item.additions : undefined,
            deletions: item.changes?.length === 1 && entry.fileType !== "binary" ? item.deletions : undefined,
          }))
        : item.fileName
          ? [
              {
                path: item.fileName,
                kind: "modified",
                additions: item.additions,
                deletions: item.deletions,
              },
            ]
          : [];

    for (const target of targets) {
      const normalized =
        (workspaceRoot ? workspaceRelativeFilePath(target.path, workspaceRoot) : null) ??
        target.path.replaceAll("\\", "/");
      if (!normalized) continue;
      const previousPath = target.oldPath && ((workspaceRoot ? workspaceRelativeFilePath(target.oldPath, workspaceRoot) : null) ?? target.oldPath.replaceAll("\\", "/"));
      const renamedPrevious = previousPath ? map.get(previousPath) : undefined;
      if (previousPath && previousPath !== normalized) map.delete(previousPath);
      const existing = map.get(normalized);
      if (existing) {
        // Separate edits can cancel or overlap; summing their patches is not the turn diff.
        existing.additions = undefined;
        existing.deletions = undefined;
        if (target.kind) existing.kind = target.kind;
        if (target.binary) existing.binary = true;
      } else {
        map.set(normalized, {
          path: normalized,
          kind: target.kind || "modified",
          ...(target.binary ? { binary: true } : {}),
          additions: renamedPrevious ? undefined : target.additions,
          deletions: renamedPrevious ? undefined : target.deletions,
        });
      }
    }
  }

  const summaries: Goat2TurnDiffSummary[] = [];

  for (const run of runs) {
    // v1 anchors every checkpoint on the run's last assistant message (threadCheckpoints.ts:52-63 @916b5ccc1b2). GOAT 2
    // keeps the final answer for completed runs; a run that was stopped, failed or lost uses its last message of any phase.
    const endedEarly = run.outcome !== null && run.outcome !== "completed";
    const assistantMessageId = (endedEarly ? fallbackAssistantIdByRun.get(run.runId) : assistantIdByRun.get(run.runId)) ?? null;
    const fileMap = filesByRun.get(run.runId);
    const hasFiles = fileMap !== undefined && fileMap.size > 0;
    // A completed assistant item can be commentary while the run is still active.
    if (run.finishedAt === null) continue;
    const hostTurn = hostTurnByRunId.get(run.runId);
    const files = hasFiles ? [...fileMap.values()] : [];
    const allStatsKnown = files.every((file) => file.additions !== undefined && file.deletions !== undefined);
    const additions = allStatsKnown ? files.reduce((sum, file) => sum + (file.additions ?? 0), 0) : undefined;
    const deletions = allStatsKnown ? files.reduce((sum, file) => sum + (file.deletions ?? 0), 0) : undefined;
    const status = statusForHostTurn(hostTurn);
    summaries.push({
      runId: RunId.make(run.runId),
      checkpointTurnCount: hostTurn?.turn,
      checkpointRef: CheckpointRef.make(`turn:${run.runId}`),
      status,
      files,
      filesTotal: hostTurn?.status === "ready" && hostTurn.files && !unknownCountsByRun.has(run.runId)
        ? hostTurn.files
        : { count: files.length, additions, deletions },
      assistantMessageId,
      completedAt: run.finishedAt,
    });
  }

  return summaries;
}
