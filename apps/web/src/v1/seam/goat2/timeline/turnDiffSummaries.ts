// GOAT 2 seam (Wave 2C): derives v1 TurnDiffSummary records from GOAT 2's projected turn items and runs so
// MessagesTimeline's ChangedFilesCard appears under assistant turns that edited files, and clicking any file opens
// the right-panel Diff surface scrolled to that turn and file.
import {
  CheckpointRef,
  MessageId,
  RunId,
  type OrchestrationV2ProjectedTurnItem,
} from "@goat/contracts";
import { workspaceRelativeFilePath } from "@goat/shared/path";
import type { TurnDiffSummary } from "../../../types.ts";
import type { Goat2RunSummary } from "./projectThread.ts";

interface AggregatedFile {
  path: string;
  kind: string;
  additions: number;
  deletions: number;
}

/**
 * Aggregates completed `file_change` items per run into v1 `TurnDiffSummary` entries linked to each run's
 * terminal assistant message. Only finished runs (or runs that already have a final assistant message) with at
 * least one changed file produce a summary card.
 */
export function deriveTurnDiffSummaries(
  visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
  runs: ReadonlyArray<Goat2RunSummary>,
  workspaceRoot?: string | undefined,
): ReadonlyArray<TurnDiffSummary> {
  const runOrder = new Map<string, { readonly turnCount: number; readonly summary: Goat2RunSummary }>();
  runs.forEach((run, index) => {
    runOrder.set(run.runId, { turnCount: index + 1, summary: run });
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
  for (const [runId, fileMap] of filesByRun) {
    if (fileMap.size === 0) continue;
    const assistantMessageId = assistantIdByRun.get(runId) ?? null;
    if (assistantMessageId === null) continue;
    const meta = runOrder.get(runId);
    const files = [...fileMap.values()];
    const additions = files.reduce((sum, f) => sum + f.additions, 0);
    const deletions = files.reduce((sum, f) => sum + f.deletions, 0);
    summaries.push({
      runId: RunId.make(runId),
      checkpointTurnCount: meta?.turnCount ?? summaries.length + 1,
      checkpointRef: CheckpointRef.make(`turn:${runId}`),
      status: "ready",
      files,
      filesTotal: {
        count: files.length,
        additions,
        deletions,
      },
      assistantMessageId,
      completedAt: meta?.summary.finishedAt ?? completedAtByRun.get(runId) ?? new Date(0).toISOString(),
    });
  }

  return summaries;
}
