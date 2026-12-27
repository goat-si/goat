// One workflow run as a card shows it, from the host's snapshot. The Rust client core has the same rules
// (crates/goat2-client-core/src/domains/workflows/view.rs).
import type {
  WorkflowAgentCounts,
  WorkflowAgentSnapshot,
  WorkflowPhaseSnapshot,
  WorkflowRunSnapshot,
  WorkflowRunStatus,
} from "@goat2/contracts-rs";

import { cleanWorkflowFailure } from "./workflowFailure.ts";

/** Agents a phase lists before "Show more". */
export const WORKFLOW_VISIBLE_AGENTS = 5;
/** Failures a collapsed phase spells out. */
export const WORKFLOW_INLINE_FAILURES = 3;

export type WorkflowAgentDisplayState = "failed" | "running" | "queued" | "completed" | "stopped" | "unknown";
export type WorkflowPhaseDisplayState = "waiting" | "running" | "completed" | "failed" | "stopped";
export type WorkflowDisplayStatus = "queued" | "running" | "waiting" | "completed" | "failed" | "interrupted" | "stopped";

export interface WorkflowAgentView {
  /** Unique in one run. */
  readonly index: number;
  /** The id the host knows the agent by. Null until the engine starts it. */
  readonly agentId: string | null;
  readonly label: string;
  readonly state: WorkflowAgentDisplayState;
  readonly phaseIndex: number | null;
  readonly model: string | null;
  /** One line without a stack trace. */
  readonly error: string | null;
  readonly lastToolName: string | null;
  readonly lastToolSummary: string | null;
  readonly tokens: number | null;
  readonly toolCalls: number | null;
  readonly durationMs: number | null;
}

export interface WorkflowPhaseView {
  /** Null for the agents that belong to no listed phase. */
  readonly index: number | null;
  /** From 1, as a person counts. */
  readonly position: number;
  readonly title: string | null;
  readonly detail: string | null;
  readonly state: WorkflowPhaseDisplayState;
  readonly counts: WorkflowAgentCounts;
  /** In display order: failed, running, queued, completed, stopped. */
  readonly agents: ReadonlyArray<WorkflowAgentView>;
  /** Agents the host counted and did not list. */
  readonly unlisted: number;
}

export interface WorkflowRunView {
  readonly taskId: string;
  readonly runId: string | null;
  readonly name: string | null;
  readonly status: WorkflowDisplayStatus;
  /** Not ended. When false no agent works, whatever its last known state was. */
  readonly isActive: boolean;
  readonly phases: ReadonlyArray<WorkflowPhaseView>;
  readonly phaseCount: number;
  readonly currentPhase: WorkflowPhaseView | null;
  /** The next phase none of whose agents started. Null once the run ended. */
  readonly nextPhase: WorkflowPhaseView | null;
  readonly counts: WorkflowAgentCounts;
  readonly tokens: number | null;
  readonly durationMs: number | null;
  readonly usageLimitResetsAt: string | null;
  readonly interruptionReason: string | null;
  readonly resumableRunId: string | null;
  readonly scriptPath: string | null;
}

const NO_COUNTS: WorkflowAgentCounts = { total: 0, queued: 0, running: 0, completed: 0, failed: 0 };
const AGENT_PRIORITY: Readonly<Record<WorkflowAgentDisplayState, number>> = {
  failed: 0, running: 1, queued: 2, completed: 3, stopped: 4, unknown: 5,
};
const ENDED: ReadonlySet<string> = new Set(["completed", "failed", "interrupted", "cancelled"]);

const text = (value: string | undefined): string | null => {
  const trimmed = value?.trim();
  return trimmed ? trimmed : null;
};

export function isWorkflowEnded(status: WorkflowRunStatus): boolean {
  return ENDED.has(status);
}

export function addWorkflowCounts(a: WorkflowAgentCounts, b: WorkflowAgentCounts): WorkflowAgentCounts {
  return {
    total: a.total + b.total,
    queued: a.queued + b.queued,
    running: a.running + b.running,
    completed: a.completed + b.completed,
    failed: a.failed + b.failed,
  };
}

/** Every agent of the run, also the ones the host left out of its list. */
export function workflowRunCounts(run: Pick<WorkflowRunSnapshot, "phases" | "unphasedCounts">): WorkflowAgentCounts {
  return run.phases.reduce((sum, phase) => addWorkflowCounts(sum, phase.counts), run.unphasedCounts ?? NO_COUNTS);
}

/** Agents that ended without a result and without failing. The host counts them in `total` only. */
export function workflowStoppedCount(counts: WorkflowAgentCounts): number {
  return Math.max(0, counts.total - counts.queued - counts.running - counts.completed - counts.failed);
}

/** An agent as shown: one that never ended in a run that did was stopped with it. */
export function workflowAgentState(state: string, runEnded: boolean): WorkflowAgentDisplayState {
  switch (state) {
    case "running":
    case "queued":
      return runEnded ? "stopped" : state;
    case "failed":
    case "completed":
    case "stopped":
      return state;
    default:
      return "unknown";
  }
}

function agentView(agent: WorkflowAgentSnapshot, runEnded: boolean): WorkflowAgentView {
  return {
    index: agent.index,
    agentId: text(agent.agentId),
    label: agent.label,
    state: workflowAgentState(agent.state, runEnded),
    phaseIndex: agent.phaseIndex ?? null,
    model: text(agent.model),
    error: agent.error === undefined ? null : cleanWorkflowFailure(agent.error),
    lastToolName: text(agent.lastToolName),
    lastToolSummary: text(agent.lastToolSummary),
    tokens: agent.tokens ?? null,
    toolCalls: agent.toolCalls ?? null,
    durationMs: agent.durationMs ?? null,
  };
}

function endedCounts(counts: WorkflowAgentCounts): WorkflowAgentCounts {
  return counts.running === 0 && counts.queued === 0 ? counts : { ...counts, running: 0, queued: 0 };
}

function phaseState(counts: WorkflowAgentCounts, runEnded: boolean): WorkflowPhaseDisplayState {
  if (!runEnded) {
    if (counts.total === counts.queued) return "waiting";
    if (counts.running > 0 || counts.queued > 0) return "running";
  }
  if (counts.failed > 0) return "failed";
  if (counts.total === 0) return "waiting";
  // The host counts a stopped agent in the total only: the phase is over, and complete when any finished.
  return counts.completed === 0 || (runEnded && counts.completed < counts.total) ? "stopped" : "completed";
}

function displayStatus(status: string, waiting: boolean): WorkflowDisplayStatus {
  switch (status) {
    case "queued":
      return "queued";
    case "completed":
    case "failed":
    case "interrupted":
      return status;
    case "cancelled":
      return "stopped";
    default:
      return waiting ? "waiting" : "running";
  }
}

/**
 * Where the run is: the furthest phase with a working agent, else the furthest one begun and not done, else the
 * furthest one begun, else the first. A completed run is at its last phase.
 */
function currentPhaseOf(phases: ReadonlyArray<WorkflowPhaseView>, status: WorkflowDisplayStatus): WorkflowPhaseView | null {
  if (status === "completed") return phases.at(-1) ?? null;
  return (
    phases.findLast((phase) => phase.counts.running > 0) ??
    phases.findLast((phase) => phase.state === "running") ??
    phases.findLast((phase) => phase.state !== "waiting") ??
    phases[0] ??
    null
  );
}

/** `taskStatus` is the status of the task that runs the workflow: only it says that a running workflow waits. */
export function projectWorkflowRun(run: WorkflowRunSnapshot, taskStatus?: string): WorkflowRunView {
  const taskEnded = taskStatus !== undefined && ENDED.has(taskStatus);
  const ended = isWorkflowEnded(run.status) || taskEnded;
  const status = displayStatus(isWorkflowEnded(run.status) || !taskEnded ? run.status : taskStatus, taskStatus === "waiting");
  const known = new Set(run.phases.map((phase) => phase.index));
  const byPhase = new Map<number | null, WorkflowAgentView[]>();
  for (const agent of run.agents) {
    const view = agentView(agent, ended);
    const key = view.phaseIndex !== null && known.has(view.phaseIndex) ? view.phaseIndex : null;
    const list = byPhase.get(key);
    if (list) list.push(view);
    else byPhase.set(key, [view]);
  }
  const phaseView = (phase: Pick<WorkflowPhaseSnapshot, "counts"> & Partial<WorkflowPhaseSnapshot>, position: number): WorkflowPhaseView => {
    const agents = (byPhase.get(phase.index ?? null) ?? []).sort(
      (a, b) => AGENT_PRIORITY[a.state] - AGENT_PRIORITY[b.state] || a.index - b.index,
    );
    const counts = ended ? endedCounts(phase.counts) : phase.counts;
    return {
      index: phase.index ?? null,
      position,
      title: text(phase.title),
      detail: text(phase.detail),
      state: phaseState(counts, ended),
      counts,
      agents,
      unlisted: Math.max(0, counts.total - agents.length),
    };
  };
  const numbered = run.phases.map((phase, i) => phaseView(phase, i + 1));
  const unphased = run.unphasedCounts ?? NO_COUNTS;
  const phases = unphased.total > 0 ? [...numbered, phaseView({ counts: unphased }, numbered.length + 1)] : numbered;
  const counts = workflowRunCounts(run);
  const resumable = text(run.resumableRunId);
  return {
    taskId: run.taskId,
    runId: text(run.runId),
    name: text(run.workflowName),
    status,
    isActive: !ended,
    phases,
    phaseCount: numbered.length,
    currentPhase: currentPhaseOf(numbered, status),
    nextPhase: ended ? null : (numbered.find((phase) => phase.state === "waiting") ?? null),
    counts: ended ? endedCounts(counts) : counts,
    tokens: run.usage?.totalTokens ?? null,
    durationMs: run.usage?.durationMs ?? null,
    usageLimitResetsAt: status === "completed" ? null : text(run.usageLimitResetsAt),
    interruptionReason: run.interruptionReason === undefined ? null : cleanWorkflowFailure(run.interruptionReason),
    resumableRunId: ended && status !== "completed" ? resumable : null,
    scriptPath: text(run.scriptPath),
  };
}
