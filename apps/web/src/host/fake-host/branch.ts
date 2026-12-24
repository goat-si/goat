// FakeHost helper for in-thread conversation rewind & branch switching (< 1 / 2 >).
import type { BranchExecutionMode, CheckpointRestoreAnswer } from "@goat2/contracts-rs";
import type { ClientFrame, LogLine } from "../wire.ts";

export function fakeParentOfRun(lines: ReadonlyArray<LogLine>, targetRunId: string): { readonly found: boolean; readonly parentRunId: string | null; readonly activeHeadRunId: string | null } {
  let activeHead: string | null = null;
  const parents = new Map<string, string | null>();
  for (const line of lines) {
    if (line.type === "branch.switched") {
      activeHead = line.activeHeadRunId;
    } else if (line.type === "run.started") {
      if (!parents.has(line.runId)) parents.set(line.runId, activeHead);
      activeHead = line.runId;
    }
  }
  return { found: parents.has(targetRunId), parentRunId: parents.get(targetRunId) ?? null, activeHeadRunId: activeHead };
}

export function fakeResolveBranchLeaf(lines: ReadonlyArray<LogLine>, targetRunId: string): { readonly found: boolean; readonly leafRunId: string | null; readonly activeHeadRunId: string | null } {
  let activeHead: string | null = null;
  const children = new Map<string, string[]>();
  const lastSeq = new Map<string, number>();
  const exists = new Set<string>();
  for (const line of lines) {
    if (line.type === "branch.switched") {
      activeHead = line.activeHeadRunId;
      if (activeHead) lastSeq.set(activeHead, line.seq);
    } else if (line.type === "run.started") {
      if (!exists.has(line.runId)) {
        exists.add(line.runId);
        if (activeHead !== null) {
          const list = children.get(activeHead);
          if (list) list.push(line.runId);
          else children.set(activeHead, [line.runId]);
        }
      }
      activeHead = line.runId;
      lastSeq.set(line.runId, line.seq);
    }
  }
  if (!exists.has(targetRunId)) return { found: false, leafRunId: null, activeHeadRunId: activeHead };
  let cur = targetRunId;
  const seen = new Set<string>();
  while (!seen.has(cur)) {
    seen.add(cur);
    const kids = children.get(cur);
    if (!kids || kids.length === 0) break;
    let best = kids[0];
    if (best === undefined) break;
    for (const k of kids) {
      if ((lastSeq.get(k) ?? 0) >= (lastSeq.get(best) ?? 0)) best = k;
    }
    cur = best;
  }
  return { found: true, leafRunId: cur, activeHeadRunId: activeHead };
}

export function fakeRewindExecutionMode(parentRunId: string | null): BranchExecutionMode {
  return parentRunId === null ? "fresh_root" : "context_carryover";
}

const DEMO_PLAN_HASH = "a".repeat(64);

/** The remote-checkpoints scene's restore: one file goes back to the picked turn, and Undo brings it back. */
export function fakeCheckpointAnswer(frame: Extract<ClientFrame, { type: "checkpoint_restore" | "checkpoint_redo" }>): CheckpointRestoreAnswer {
  if (frame.type === "checkpoint_restore" && frame.dryRun) {
    const path = "src/fleet-load.ts";
    return { status: "planned", plan: {
      checkpointId: frame.checkpointId, targetCommit: "1".repeat(40), created: [], modified: [{ path }], deleted: [], planHash: DEMO_PLAN_HASH,
      unifiedDiff: ["diff --git a/" + path + " b/" + path, "--- a/" + path, "+++ b/" + path, "@@ -1,2 +1,2 @@", "-const limit = 12;", "+const limit = 4;", " export { limit };", ""].join("\n"),
    } };
  }
  return { status: "restored", redoId: (frame.type === "checkpoint_redo" ? "c" : "b").repeat(40), created: 0, modified: 1, deleted: 0 };
}

export interface FakeBranchHostBridge {
  readonly activeRun: (t: FakeThread) => string | null;
  readonly append: (t: FakeThread, event: Record<string, unknown>) => void;
  readonly admitStart: (t: FakeThread, inputId: string) => void;
  readonly touch: (t: FakeThread, patch: Record<string, unknown>) => void;
  readonly fail: (code: string, message: string) => Omit<CommandResult, "reqId">;
  readonly ok: (value?: Record<string, unknown>) => Omit<CommandResult, "reqId">;
}

import type { CommandResult } from "../wire.ts";
import type { FakeThread, RunFrame } from "./types.ts";

export function runFakeBranchCommand(
  host: FakeBranchHostBridge,
  threads: Readonly<Record<string, FakeThread>>,
  frame: Extract<RunFrame, { type: "rewind_branch" | "switch_branch" }>,
): Omit<CommandResult, "reqId"> {
  const t = threads[frame.threadId];
  if (!t) return host.fail("thread_not_found", "No such thread.");
  if (frame.type === "rewind_branch") {
    if (host.activeRun(t)) return host.fail("thread_running", "Stop the current turn before rewinding.");
    const info = fakeParentOfRun(t.lines, frame.targetRunId);
    if (!info.found) return host.fail("invalid_request", "target run not found in this thread");
    const executionMode = fakeRewindExecutionMode(info.parentRunId);
    host.append(t, { type: "branch.switched", activeHeadRunId: info.parentRunId, ...(info.activeHeadRunId !== null ? { previousHeadRunId: info.activeHeadRunId } : {}), rewoundBeforeRunId: frame.targetRunId, executionMode });
    const seq = t.lines[t.lines.length - 1]?.seq ?? 0;
    let inputId: string | undefined;
    if (frame.newText && frame.newText.trim().length > 0) {
      inputId = `in-${frame.clientRequestId}`;
      host.append(t, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "steer", text: frame.newText, clientRequestId: frame.clientRequestId, startsRun: true as const });
      host.admitStart(t, inputId);
    } else host.touch(t, { engineRef: null });
    return host.ok({ threadId: t.card.id, branchSwitched: { threadId: t.card.id, seq, activeHeadRunId: info.parentRunId, executionMode, switched: true, ...(inputId ? { inputId } : {}) },
      ...(frame.restoreCheckpointTurn !== undefined ? { checkpointRestore: { status: "restored", redoId: "b".repeat(40), created: 0, modified: 1, deleted: 0 } } : {}) });
  }
  if (host.activeRun(t)) return host.fail("thread_running", "Stop the current turn before switching branches.");
  const info = fakeResolveBranchLeaf(t.lines, frame.targetRunId);
  if (!info.found || info.leafRunId === null) return host.fail("invalid_request", "target run not found in this thread");
  const switched = info.activeHeadRunId !== info.leafRunId;
  if (switched) {
    host.append(t, { type: "branch.switched", activeHeadRunId: info.leafRunId, ...(info.activeHeadRunId !== null ? { previousHeadRunId: info.activeHeadRunId } : {}), executionMode: "context_carryover" });
    host.touch(t, { engineRef: null });
  }
  return host.ok({ threadId: t.card.id, branchSwitched: { threadId: t.card.id, seq: t.lines[t.lines.length - 1]?.seq ?? 0, activeHeadRunId: info.leafRunId, executionMode: "context_carryover", switched } });
}
