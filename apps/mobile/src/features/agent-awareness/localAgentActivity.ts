import type { OrchestrationV2RunStatus } from "@goat2/contracts";

import type {
  AgentActivityPhase,
  AgentActivityProps,
  AgentActivityRowProps,
} from "../../widgets/AgentActivity";
import type { WatchActivityItem, WatchSnapshotInput } from "../watch/watchPayload";

/**
 * The phone's own view of agent work on its connected machines (Part 9 P9-3), for the Live Activity
 * and the Watch: built from the thread rows the app already holds, so it needs no host call.
 */

/** A finished run stays on the card this long, so the person sees how it ended. */
export const LOCAL_ACTIVITY_RECENT_END_MS = 10 * 60_000;
/** Rows the Live Activity shows; the active count still covers every thread. */
export const LOCAL_ACTIVITY_MAX_ROWS = 4;

export interface LocalActivityThread {
  readonly environmentId: string;
  readonly threadId: string;
  readonly threadTitle: string;
  readonly projectTitle: string;
  readonly hasPendingApprovals: boolean;
  readonly hasPendingUserInput: boolean;
  readonly runStatus: OrchestrationV2RunStatus | null;
  readonly runEndedAt: string | null;
  readonly updatedAt: string;
}

export interface LocalApprovalRef {
  readonly environmentId: string;
  readonly threadId: string;
  readonly requestId: string;
}

export interface LocalApprovalAction extends LocalApprovalRef {
  readonly actionToken: string;
}

const STATUS_BY_PHASE: Record<AgentActivityPhase, string> = {
  starting: "Connecting",
  running: "Working",
  waiting_for_approval: "Approval",
  waiting_for_input: "Input",
  stale: "Waiting",
  completed: "Done",
  failed: "Failed",
};

const PHASE_RANK: Record<AgentActivityPhase, number> = {
  waiting_for_approval: 0,
  waiting_for_input: 1,
  failed: 2,
  running: 3,
  starting: 4,
  completed: 5,
  stale: 6,
};

const ACTIVE_PHASES: ReadonlySet<AgentActivityPhase> = new Set([
  "starting",
  "running",
  "waiting_for_approval",
  "waiting_for_input",
]);

function endedRecently(thread: LocalActivityThread, nowMs: number): boolean {
  const endedAtMs = thread.runEndedAt === null ? Number.NaN : Date.parse(thread.runEndedAt);
  return Number.isFinite(endedAtMs) && nowMs - endedAtMs <= LOCAL_ACTIVITY_RECENT_END_MS;
}

/** The card phase of one thread, or null when it has nothing to show. */
export function localActivityPhase(
  thread: LocalActivityThread,
  nowMs: number,
): AgentActivityPhase | null {
  if (thread.hasPendingApprovals) return "waiting_for_approval";
  if (thread.hasPendingUserInput) return "waiting_for_input";
  switch (thread.runStatus) {
    case "running":
    case "waiting":
      return "running";
    case "preparing":
    case "queued":
    case "starting":
      return "starting";
    case "failed":
      return endedRecently(thread, nowMs) ? "failed" : null;
    case "completed":
      return endedRecently(thread, nowMs) ? "completed" : null;
    default:
      return null;
  }
}

function updatedAtMs(row: AgentActivityRowProps): number {
  const ms = Date.parse(row.updatedAt);
  return Number.isFinite(ms) ? ms : 0;
}

/** The Live Activity's props, or null when no thread is working, asking or just finished. */
export function buildLocalAgentActivity(
  threads: ReadonlyArray<LocalActivityThread>,
  nowMs: number,
): AgentActivityProps | null {
  const rows: AgentActivityRowProps[] = [];
  for (const thread of threads) {
    const phase = localActivityPhase(thread, nowMs);
    if (phase === null) continue;
    rows.push({
      environmentId: thread.environmentId,
      threadId: thread.threadId,
      projectTitle: thread.projectTitle,
      threadTitle: thread.threadTitle,
      modelTitle: "",
      phase,
      status: STATUS_BY_PHASE[phase],
      updatedAt: thread.updatedAt,
      deepLink: `/threads/${encodeURIComponent(thread.environmentId)}/${encodeURIComponent(thread.threadId)}`,
    });
  }
  if (rows.length === 0) return null;
  rows.sort(
    (left, right) =>
      PHASE_RANK[left.phase] - PHASE_RANK[right.phase] || updatedAtMs(right) - updatedAtMs(left),
  );
  return {
    title: "GOAT",
    subtitle: "Agent work in progress",
    activeCount: rows.filter((row) => ACTIVE_PHASES.has(row.phase)).length,
    updatedAt: new Date(nowMs).toISOString(),
    activities: rows.slice(0, LOCAL_ACTIVITY_MAX_ROWS),
  };
}

/** The Watch's snapshot: the card's rows, with an action token on each approval the phone can answer. */
export function buildLocalWatchSnapshot(
  activity: AgentActivityProps | null,
  approvals: ReadonlyArray<LocalApprovalAction>,
  nowMs: number,
): WatchSnapshotInput {
  const items: WatchActivityItem[] = (activity?.activities ?? []).map((row) => {
    const base = {
      environmentId: row.environmentId,
      threadId: row.threadId,
      title: row.threadTitle,
      project: row.projectTitle,
      phase: row.phase,
      status: row.status,
    };
    if (row.phase !== "waiting_for_approval") return base;
    const approval = approvals.find(
      (candidate) =>
        candidate.environmentId === row.environmentId && candidate.threadId === row.threadId,
    );
    return approval === undefined
      ? base
      : { ...base, approvalId: approval.requestId, actionToken: approval.actionToken };
  });
  return {
    updatedAtMs: nowMs,
    activeCount: activity?.activeCount ?? 0,
    pendingApprovalCount: approvals.length,
    items,
  };
}
