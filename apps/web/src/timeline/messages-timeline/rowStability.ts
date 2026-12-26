import { sameWorkNotices } from "../../bot-home/botWorkNotices.ts";
import * as Equal from "effect/Equal";
import { shallow } from "zustand/vanilla/shallow";
import type { HandoffTimelineRun } from "@goat2/client/runtime/handoff";
import { htmlRenderReferencesEqual } from "@goat2/client/html-render";
import { mcpAppReferencesEqual } from "@goat2/client/mcp-app";
import { turnArtifactTargetsEqual } from "../../components/chat/turnArtifactTargets";
import { turnThreadTargetsEqual } from "../../components/chat/turnThreadTargets";
import type {
  MessagesTimelineRow,
  MessagesTimelineRowsInput,
  StableMessagesTimelineRowsState,
} from "./types";

export function computeStableMessagesTimelineRows(
  rows: MessagesTimelineRow[],
  previous: StableMessagesTimelineRowsState,
): StableMessagesTimelineRowsState {
  const next = new Map<string, MessagesTimelineRow>();
  let anyChanged = rows.length !== previous.byId.size;

  const result = rows.map((row, index) => {
    const prevRow = previous.byId.get(row.id);
    const nextRow = prevRow && isRowUnchanged(prevRow, row) ? prevRow : row;
    next.set(row.id, nextRow);
    if (!anyChanged && previous.result[index] !== nextRow) {
      anyChanged = true;
    }
    return nextRow;
  });

  return anyChanged ? { byId: next, result } : previous;
}

function isRowUnchanged(a: MessagesTimelineRow, b: MessagesTimelineRow): boolean {
  if (a.kind !== b.kind || a.id !== b.id || a.continuesWorkLog !== b.continuesWorkLog) return false;
  if (a.botRhythm?.gap !== b.botRhythm?.gap || a.botRhythm?.group !== b.botRhythm?.group || a.botRhythm?.metaHidden !== b.botRhythm?.metaHidden) return false;

  switch (a.kind) {
    case "working":
      return shallow(a, b);
    case "thinking": {
      const bt = b as typeof a;
      return (
        a.createdAt === bt.createdAt &&
        a.groupId === bt.groupId &&
        a.expanded === bt.expanded &&
        a.label === bt.label
      );
    }
    case "worktree-setup": {
      const bw = b as typeof a;
      return a.snapshot === bw.snapshot && a.embedded === bw.embedded;
    }
    case "cloud-run":
      return a.card === (b as typeof a).card;

    case "assistant-meta": {
      const bm = b as typeof a;
      return (
        a.createdAt === bm.createdAt &&
        a.projectedItem === bm.projectedItem &&
        a.message === bm.message &&
        a.showAssistantCopyButton === bm.showAssistantCopyButton &&
        a.assistantCopyStreaming === bm.assistantCopyStreaming &&
        a.assistantCopyText === bm.assistantCopyText
      );
    }

    case "attempt-fold":
    case "turn-fold": {
      const bf = b as typeof a;
      const anchors = a.deferredWorkItemIds ?? [];
      const nextAnchors = bf.deferredWorkItemIds ?? [];
      return (
        a.createdAt === bf.createdAt &&
        (a.kind === "turn-fold" && bf.kind === "turn-fold"
          ? a.status === bf.status && a.duration === bf.duration && a.memoryUserRow?.message === bf.memoryUserRow?.message && a.memoryUserRow?.projectedItem === bf.memoryUserRow?.projectedItem
          : a.kind === "attempt-fold" && bf.kind === "attempt-fold" && a.label === bf.label) &&
        a.expanded === bf.expanded &&
        (a.kind === "turn-fold" && bf.kind === "turn-fold"
          ? a.hostFold?.loading === bf.hostFold?.loading &&
            a.hostFold?.error === bf.hostFold?.error &&
            (a.hostFold === undefined) === (bf.hostFold === undefined)
          : true) &&
        anchors.length === nextAnchors.length &&
        anchors.every((id, index) => id === nextAnchors[index])
      );
    }

    case "context-compaction": {
      const bc = b as typeof a;
      return (
        a.createdAt === bc.createdAt &&
        a.label === bc.label &&
        a.active === bc.active &&
        a.title === bc.title &&
        a.failed === bc.failed &&
        a.failure === bc.failure
      );
    }

    case "proposed-plan":
      return a.proposedPlan === (b as typeof a).proposedPlan;

    case "viewed-images": {
      const bv = b as typeof a;
      const aTool = a.toolImages ?? [];
      const bTool = bv.toolImages ?? [];
      return (
        a.createdAt === bv.createdAt &&
        a.paths.length === bv.paths.length &&
        a.paths.every((path, index) => path === bv.paths[index]) &&
        aTool.length === bTool.length &&
        aTool.every(
          (img, index) =>
            img.threadId === bTool[index]?.threadId &&
            img.itemId === bTool[index]?.itemId &&
            img.index === bTool[index]?.index &&
            img.label === bTool[index]?.label,
        )
      );
    }

    case "sent-message": {
      const next = b as typeof a;
      return a.createdAt === next.createdAt && a.text === next.text;
    }

    case "html-render": {
      // Tool updates rebuild entries; preserve frames for unchanged pages.
      const bh = b as typeof a;
      return a.createdAt === bh.createdAt && htmlRenderReferencesEqual(a.htmlRender, bh.htmlRender);
    }

    case "mcp-app": {
      const bm = b as typeof a;
      return (
        a.createdAt === bm.createdAt &&
        a.revision === bm.revision &&
        mcpAppReferencesEqual(a.mcpApp, bm.mcpApp)
      );
    }

    case "thread-cards":
      return turnThreadTargetsEqual(a.targets, (b as typeof a).targets);

    case "artifact-cards":
      return turnArtifactTargetsEqual(a.targets, (b as typeof a).targets);

    case "bot-work":
      return sameWorkNotices(a.results, (b as typeof a).results);

    case "event":
      return (
        a.projectedItem === (b as typeof a).projectedItem &&
        a.turnDiffSummary === (b as typeof a).turnDiffSummary &&
        Equal.equals(a.subagents, (b as typeof a).subagents)
      );

    case "work": {
      const bw = b as typeof a;
      return (
        a.isExpandedToolGroup === bw.isExpandedToolGroup &&
        a.displayLabel === bw.displayLabel &&
        a.repeatCount === bw.repeatCount &&
        a.turnDiffSummary === bw.turnDiffSummary &&
        Equal.equals(a.groupedEntries, bw.groupedEntries)
      );
    }

    case "work-live": {
      const bw = b as typeof a;
      return (
        a.createdAt === bw.createdAt &&
        a.groupId === bw.groupId &&
        a.expanded === bw.expanded &&
        a.active === bw.active &&
        Equal.equals(a.entry, bw.entry) &&
        Equal.equals(a.groupedEntries, bw.groupedEntries)
      );
    }

    case "work-toggle": {
      const bw = b as typeof a;
      return (
        a.createdAt === bw.createdAt &&
        a.runId === bw.runId &&
        a.groupId === bw.groupId &&
        a.hiddenCount === bw.hiddenCount &&
        a.expanded === bw.expanded &&
        a.summary === bw.summary &&
        a.summaryKind === bw.summaryKind &&
        a.toolSurface === bw.toolSurface &&
        Equal.equals(a.toolIcon, bw.toolIcon) &&
        a.hasFailure === bw.hasFailure &&
        a.durationMs === bw.durationMs &&
        a.lineCounts?.additions === bw.lineCounts?.additions &&
        a.lineCounts?.deletions === bw.lineCounts?.deletions
      );
    }

    case "message": {
      const bm = b as typeof a;
      return (
        a.message === bm.message &&
        sameMessages(a.agentUpdates, bm.agentUpdates) &&
        a.showMemoryWork === bm.showMemoryWork &&
        a.projectedItem === bm.projectedItem &&
        a.durationStart === bm.durationStart &&
        a.showAssistantMeta === bm.showAssistantMeta &&
        a.suppressEmptyResponse === bm.suppressEmptyResponse &&
        a.showAssistantCopyButton === bm.showAssistantCopyButton &&
        a.assistantCopyStreaming === bm.assistantCopyStreaming &&
        a.assistantCopyText === bm.assistantCopyText &&
        a.assistantTurnDiffSummary === bm.assistantTurnDiffSummary &&
        a.revertTurnCount === bm.revertTurnCount
      );
    }
  }
}

type AgentUpdates = Extract<MessagesTimelineRow, { kind: "message" }>["agentUpdates"];
/** A peer bot's folded messages: one more, one less or one edited is another row. */
function sameMessages(a: AgentUpdates, b: AgentUpdates): boolean {
  return a === b || (a?.length === b?.length && a?.every((message, index) => message === b?.[index]) === true);
}

export function handoffRunsSignature(runs: ReadonlyArray<HandoffTimelineRun>): string {
  return runs
    .map(
      (run) =>
        `${run.id}\0${run.providerInstanceId}\0${run.ordinal}\0${run.modelSelection.instanceId}\0${run.modelSelection.model}`,
    )
    .join("\n");
}

// Expanded-id sets can be rebuilt during render; comparing them by content keeps
// the render-time state update in useIncrementalTimelineRows from repeating forever.
export function sameRowsInput(
  left: MessagesTimelineRowsInput,
  right: MessagesTimelineRowsInput,
): boolean {
  for (const key of Object.keys(right) as Array<keyof MessagesTimelineRowsInput>) {
    const previous = left[key];
    const next = right[key];
    if (Object.is(previous, next)) continue;
    if (previous instanceof Set && next instanceof Set && shallow(previous, next)) continue;
    return false;
  }
  return Object.keys(left).length === Object.keys(right).length;
}
