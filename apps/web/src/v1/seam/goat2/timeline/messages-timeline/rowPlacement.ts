import type { CloudRunCard } from "@goat2/client-runtime/state/cloud-task";
import { worktreeSetupAgentStarted } from "@goat2/client-runtime/worktree-setup";
import type { RunId, WorktreeSetupSnapshot } from "@goat2/contracts";
import { workLogEntryIsToolLike, type WorkLogEntry } from "../../../../session-logic";
import type { TimelineLatestRun } from "../../../../components/chat/timelineLatestRun";
import type { MessagesTimelineRow } from "./types";

export function attachTrailingToolGroupsToAssistant(
  rows: ReadonlyArray<MessagesTimelineRow>,
): MessagesTimelineRow[] {
  const messageRowsWithoutMeta = new Set<string>();
  const metaRowsAfterIndex = new Map<
    number,
    Extract<MessagesTimelineRow, { kind: "assistant-meta" }>
  >();

  for (const [messageIndex, row] of rows.entries()) {
    const runId = row.kind === "message" ? (row.message.runId ?? null) : null;
    if (
      row.kind !== "message" ||
      row.message.role !== "assistant" ||
      !row.showAssistantMeta ||
      runId === null
    ) {
      continue;
    }

    let lastTrailingWorkIndex = -1;
    let hasTrailingToolGroup = false;
    for (let index = messageIndex + 1; index < rows.length; index += 1) {
      const candidate = rows[index];
      if (!candidate || candidate.kind === "message") {
        break;
      }
      if (candidate.kind === "work-toggle" && candidate.runId === runId) {
        hasTrailingToolGroup = true;
        lastTrailingWorkIndex = index;
        continue;
      }
      if (
        (candidate.kind === "thread-cards" || candidate.kind === "artifact-cards") &&
        candidate.runId === runId
      ) {
        hasTrailingToolGroup = true;
        lastTrailingWorkIndex = index;
        continue;
      }
      if (
        candidate.kind === "work" &&
        candidate.groupedEntries.some((entry) => entry.runId === runId)
      ) {
        if (
          !candidate.isExpandedToolGroup &&
          candidate.groupedEntries.some(
            (entry) =>
              workLogEntryIsToolLike(entry) ||
              (entry.projectedItem?.item.type === "error" &&
                entry.projectedItem.item.status === "failed"),
          )
        ) {
          hasTrailingToolGroup = true;
        }
        if (hasTrailingToolGroup) {
          lastTrailingWorkIndex = index;
        }
      }
    }

    if (lastTrailingWorkIndex < 0) {
      continue;
    }

    messageRowsWithoutMeta.add(row.id);
    metaRowsAfterIndex.set(lastTrailingWorkIndex, {
      kind: "assistant-meta",
      id: `assistant-meta:${row.message.id}`,
      ...(row.projectedItem === undefined ? {} : { projectedItem: row.projectedItem }),
      createdAt: rows[lastTrailingWorkIndex]?.createdAt ?? row.message.updatedAt,
      message: row.message,
      showAssistantCopyButton: row.showAssistantCopyButton,
      assistantCopyStreaming: row.assistantCopyStreaming,
      ...(row.assistantCopyText === undefined ? {} : { assistantCopyText: row.assistantCopyText }),
    });
  }

  const result: MessagesTimelineRow[] = [];
  for (const [index, row] of rows.entries()) {
    if (row.kind === "message" && messageRowsWithoutMeta.has(row.id)) {
      result.push({ ...row, showAssistantMeta: false, showAssistantCopyButton: false });
    } else {
      result.push(row);
    }
    const metaRow = metaRowsAfterIndex.get(index);
    if (metaRow) {
      result.push(metaRow);
    }
  }
  return result;
}

function timelineRowIsWorkLog(row: MessagesTimelineRow | undefined): boolean {
  return (
    row !== undefined &&
    (row.kind === "work" ||
      row.kind === "work-toggle" ||
      row.kind === "work-live" ||
      row.kind === "thinking")
  );
}

const WORKTREE_SETUP_ROW_ID = "worktree-setup-row";
const CLOUD_RUN_ROW_ID = "cloud-run-row";

/** Places the worktree setup row and reports whether setup owns the working row's slot. */
export function insertWorktreeSetupRow(
  nextRows: MessagesTimelineRow[],
  worktreeSetup: WorktreeSetupSnapshot | null | undefined,
  latestRun: TimelineLatestRun | null | undefined,
): boolean {
  const setupHandedOff =
    worktreeSetup !== null &&
    worktreeSetup !== undefined &&
    worktreeSetupAgentStarted(worktreeSetup) &&
    latestRun?.startedAt != null;
  const setupOwnsWorkingSlot =
    !setupHandedOff &&
    (worktreeSetup?.phase === "running" || worktreeSetup?.phase === "done");
  if (worktreeSetup && (!setupHandedOff || worktreeSetup.phase !== "running")) {
    const setupRow = {
      kind: "worktree-setup",
      id: WORKTREE_SETUP_ROW_ID,
      createdAt: worktreeSetup.startedAt,
      snapshot: worktreeSetup,
      embedded: setupHandedOff,
    } as const;
    const firstUserRowIndex = nextRows.findIndex(
      (row) => row.kind === "message" && row.message.role === "user",
    );
    const workingRowIndex = setupOwnsWorkingSlot
      ? nextRows.findIndex((row) => row.kind === "working")
      : -1;
    if (workingRowIndex >= 0) {
      nextRows.splice(workingRowIndex + 1, 0, setupRow);
    } else {
      const insertAt = firstUserRowIndex >= 0 ? firstUserRowIndex + 1 : nextRows.length;
      nextRows.splice(
        insertAt,
        0,
        ...(setupOwnsWorkingSlot
          ? [
              {
                kind: "working",
                id: "working-indicator-row",
                createdAt: worktreeSetup.startedAt,
              } as const,
              setupRow,
            ]
          : [setupRow]),
      );
    }
  }
  return setupOwnsWorkingSlot;
}

/** A run that answers in several visible messages copies all of them from its last copy button. */
export function joinRunAssistantCopyTexts(nextRows: MessagesTimelineRow[]): void {
  const visibleAssistantTextsByRunId = new Map<RunId, string[]>();
  for (const row of nextRows) {
    if (row.kind !== "message" || row.message.role !== "assistant" || !row.message.runId) {
      continue;
    }
    const text = row.message.text?.trim();
    if (!text) continue;
    const bucket = visibleAssistantTextsByRunId.get(row.message.runId);
    if (bucket) {
      bucket.push(text);
    } else {
      visibleAssistantTextsByRunId.set(row.message.runId, [text]);
    }
  }
  for (let i = 0; i < nextRows.length; i++) {
    const row = nextRows[i];
    if (!row || row.kind !== "message" || !row.showAssistantCopyButton || !row.message.runId) {
      continue;
    }
    const segments = visibleAssistantTextsByRunId.get(row.message.runId);
    if (segments && segments.length > 1) {
      nextRows[i] = { ...row, assistantCopyText: segments.join("\n\n") };
    }
  }
}

/** Marks the rows that show a run's memory work and the work-log rows that continue below. */
export function markMemoryAndWorkLogRows(result: MessagesTimelineRow[]): MessagesTimelineRow[] {
  const userByRun = new Map<RunId, Extract<MessagesTimelineRow, { kind: "message" }>>();
  for (const row of result) {
    if (row.kind === "message" && row.message.role === "user" && row.message.runId &&
        row.message.inputIntent !== "steer" && row.message.inputIntent !== "promoted_queued_to_steer") {
      userByRun.set(row.message.runId, row);
    }
  }
  const foldedRuns = new Set(result.flatMap((row) => row.kind === "turn-fold" ? [row.runId] : []));
  const withMemory = result.map((row): MessagesTimelineRow => {
    if (row.kind === "turn-fold" && row.expanded) {
      const memoryUserRow = userByRun.get(row.runId);
      return memoryUserRow ? { ...row, memoryUserRow } : row;
    }
    if (row.kind === "message" && row.message.role === "user" && row.message.runId &&
        !foldedRuns.has(row.message.runId) && userByRun.get(row.message.runId) === row) {
      return { ...row, showMemoryWork: true };
    }
    return row;
  });
  return withMemory.map((row, index) =>
    timelineRowIsWorkLog(row) && timelineRowIsWorkLog(withMemory[index + 1])
      ? { ...row, continuesWorkLog: true }
      : row,
  );
}

/**
 * Shows a cloud run as one card. Its generic failure row, workspace preparation row and
 * failed result message repeat what the card says, so they are dropped. Rows are
 * filtered after folding so fold anchors and failed-run detection keep their inputs,
 * and the card takes the failed message's place in the timeline.
 */
export function placeCloudRunCard(
  rows: MessagesTimelineRow[],
  card: CloudRunCard | null,
): MessagesTimelineRow[] {
  if (card === null) return rows;
  const cardRow: MessagesTimelineRow = {
    kind: "cloud-run",
    id: CLOUD_RUN_ROW_ID,
    createdAt: card.startedAt,
    card,
  };
  let placed = false;
  const hiddenEntry = (entry: WorkLogEntry) =>
    entry.projectedItem !== undefined && card.hiddenItemIds.has(entry.projectedItem.item.id);
  const next = rows.flatMap((row): MessagesTimelineRow[] => {
    switch (row.kind) {
      case "message":
        if (!card.hiddenMessageIds.has(row.message.id)) {
          if (row.message.id !== card.resultMessageId || placed) return [row];
          placed = true;
          return [cardRow, row];
        }
        if (placed) return [];
        placed = true;
        return [cardRow];
      case "assistant-meta":
        return card.hiddenMessageIds.has(row.message.id) ? [] : [row];
      case "event":
        return card.hiddenItemIds.has(row.projectedItem.item.id) ? [] : [row];
      case "work": {
        const groupedEntries = row.groupedEntries.filter((entry) => !hiddenEntry(entry));
        if (groupedEntries.length === row.groupedEntries.length) return [row];
        return groupedEntries.length === 0 ? [] : [{ ...row, groupedEntries }];
      }
      case "work-live":
        return hiddenEntry(row.entry) ? [] : [row];
      case "working":
      case "thinking":
        // The running card shows the live stage and elapsed time in their place.
        if (card.phase !== "running") return [row];
        if (placed) return [];
        placed = true;
        return [cardRow];
      default:
        return [row];
    }
  });
  return placed ? next : [...next, cardRow];
}
