// GOAT 2 seam (Wave 2C + Wave B-2): derives v1 TurnDiffSummary records from GOAT 2's projected turn items,
// runs, and host TurnCheckpoint metadata so:
// 1. MessagesTimeline's ChangedFilesCard appears under assistant turns that edited files, and clicking any file
//    opens the right-panel Diff surface scrolled to that turn and file.
// 2. deriveRevertTurnCountByUserMessageId maps every user message to its exact prior checkpoint turn (0 for turn 1,
//    k for turn k+1), including completed turns that made no file edits (AssistantChangedFilesSection hides empty cards).
import {
  CheckpointRef,
  MessageId,
  RunId,
  type OrchestrationV2ProjectedTurnItem,
} from "@goat/contracts";
import { workspaceRelativeFilePath } from "@goat/shared/path";
import type { TurnCheckpoint } from "../../../../host/wire.ts";
import type { TurnDiffSummary } from "../../../types.ts";
import type { Goat2RunSummary } from "./projectThread.ts";

interface AggregatedFile {
  path: string;
  kind: string;
  additions: number;
  deletions: number;
}

/**
 * Aggregates completed `file_change` items and completed runs into v1 `TurnDiffSummary` entries aligned with
 * real turn numbers (`1..N`, preferring host `TurnCheckpoint.turn` when available). Completed runs with no file
 * edits still emit an empty-files summary so `deriveRevertTurnCountByUserMessageId` can resolve every predecessor
 * turn cleanly (`AssistantChangedFilesSection` suppresses empty file cards automatically).
 */
export function deriveTurnDiffSummaries(
  visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
  runs: ReadonlyArray<Goat2RunSummary>,
  workspaceRoot?: string | undefined,
  hostTurns?: ReadonlyArray<TurnCheckpoint> | undefined,
): ReadonlyArray<TurnDiffSummary> {
  const hostTurnByRunId = new Map<string, TurnCheckpoint>();
  if (hostTurns) {
    for (const checkpoint of hostTurns) {
      if (checkpoint.turn > 0 && checkpoint.runId) {
        hostTurnByRunId.set(checkpoint.runId, checkpoint);
      }
    }
  }

  const runOrder = new Map<string, { readonly turnCount: number; readonly summary: Goat2RunSummary }>();
  runs.forEach((run, index) => {
    const hostTurn = hostTurnByRunId.get(run.runId);
    runOrder.set(run.runId, { turnCount: hostTurn?.turn ?? index + 1, summary: run });
  });

  const filesByRun = new Map<string, Map<string, AggregatedFile>>();
  const assistantIdByRun = new Map<string, MessageId>();
  const completedAtByRun = new Map<string, string>();

  for (const projected of visibleTurnItems) {
    const item = projected.item;
    const runId = item.runId;
    if (!runId) continue;

    if (item.type === "assistant_message" && !item.streaming) {
      assistantIdByRun.set(runId, MessageId.make(item.messageId || item.id));
      const ts = item.completedAt ?? item.updatedAt;
      if (ts) completedAtByRun.set(runId, String(ts));
      continue;
    }

    if (item.type !== "file_change" || item.status === "cancelled") continue;

    let map = filesByRun.get(runId);
    if (!map) {
      map = new Map<string, AggregatedFile>();
      filesByRun.set(runId, map);
    }

    const targets: ReadonlyArray<{
      readonly path: string;
      readonly kind: string;
      readonly additions: number;
      readonly deletions: number;
    }> =
      Array.isArray(item.changes) && item.changes.length > 0
        ? item.changes.map((entry) => ({
            path: entry.path,
            kind: entry.kind ?? "modified",
            additions: entry.additions ?? 0,
            deletions: entry.deletions ?? 0,
          }))
        : item.fileName
          ? [
              {
                path: item.fileName,
                kind: "modified",
                additions: item.additions ?? 0,
                deletions: item.deletions ?? 0,
              },
            ]
          : [];

    for (const target of targets) {
      const normalized =
        (workspaceRoot ? workspaceRelativeFilePath(target.path, workspaceRoot) : null) ??
        target.path.replaceAll("\\", "/");
      if (!normalized) continue;
      const existing = map.get(normalized);
      if (existing) {
        existing.additions += target.additions;
        existing.deletions += target.deletions;
        if (target.kind) existing.kind = target.kind;
      } else {
        map.set(normalized, {
          path: normalized,
          kind: target.kind || "modified",
          additions: target.additions,
          deletions: target.deletions,
        });
      }
    }
  }

  const summaries: TurnDiffSummary[] = [];
  const emittedRuns = new Set<string>();

  for (const run of runs) {
    const meta = runOrder.get(run.runId);
    const assistantMessageId = assistantIdByRun.get(run.runId) ?? null;
    const fileMap = filesByRun.get(run.runId);
    const hasFiles = fileMap !== undefined && fileMap.size > 0;
    // Skip still-running turns that have neither finished nor produced a final assistant reply.
    if (run.finishedAt === null && assistantMessageId === null) continue;
    const hostTurn = hostTurnByRunId.get(run.runId);
    const files = hasFiles ? [...fileMap.values()] : [];
    const additions = files.reduce((sum, f) => sum + f.additions, 0);
    const deletions = files.reduce((sum, f) => sum + f.deletions, 0);
    const status: TurnDiffSummary["status"] =
      hostTurn?.status === "error"
        ? "error"
        : hostTurn?.status === "missing"
          ? "missing"
          : "ready";
    summaries.push({
      runId: RunId.make(run.runId),
      checkpointTurnCount: meta?.turnCount ?? summaries.length + 1,
      checkpointRef: CheckpointRef.make(`turn:${run.runId}`),
      status,
      files,
      filesTotal: {
        count: files.length,
        additions,
        deletions,
      },
      assistantMessageId,
      completedAt:
        run.finishedAt ??
        completedAtByRun.get(run.runId) ??
        hostTurn?.capturedAt ??
        new Date(0).toISOString(),
    });
    emittedRuns.add(run.runId);
  }

  // Fallback for file-change runs whose run.started/run.finished predated the replay window.
  for (const [runId, fileMap] of filesByRun) {
    if (emittedRuns.has(runId) || fileMap.size === 0) continue;
    const assistantMessageId = assistantIdByRun.get(runId) ?? null;
    if (assistantMessageId === null) continue;
    const hostTurn = hostTurnByRunId.get(runId);
    const files = [...fileMap.values()];
    const additions = files.reduce((sum, f) => sum + f.additions, 0);
    const deletions = files.reduce((sum, f) => sum + f.deletions, 0);
    summaries.push({
      runId: RunId.make(runId),
      checkpointTurnCount: hostTurn?.turn ?? summaries.length + 1,
      checkpointRef: CheckpointRef.make(`turn:${runId}`),
      status: "ready",
      files,
      filesTotal: {
        count: files.length,
        additions,
        deletions,
      },
      assistantMessageId,
      completedAt: completedAtByRun.get(runId) ?? hostTurn?.capturedAt ?? new Date(0).toISOString(),
    });
  }

  return summaries;
}
