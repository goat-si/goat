import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentThreadStructure, ThreadStructure } from "@goat2/client-runtime/state/shell";
import { resolveActiveThreadRun } from "@goat2/client-runtime/state/thread-workflows";
import type { OrchestrationV2PlanStep, RunId, ScopedThreadRef } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { useMemo } from "react";

import { environmentThreadDetails } from "../../state/threads";

export type ComposerTaskStepStatus = "pending" | "running" | "completed";

export interface ComposerTaskStep {
  readonly id: string;
  readonly text: string;
  readonly status: ComposerTaskStepStatus;
  readonly durationMs?: number;
}

export interface ComposerTasksSnapshot {
  readonly runId: RunId | null;
  readonly explanation: string | null;
  readonly steps: ReadonlyArray<ComposerTaskStep>;
  readonly completedSteps: number;
  readonly totalSteps: number;
  readonly countLabel: string;
  readonly currentStep: string;
  readonly live: boolean;
}

type PlanProjectionSlice = Pick<
  ThreadStructure,
  "plans" | "turnItems" | "runs" | "providerThreads"
>;

interface CandidatePlan {
  readonly runId: RunId | null;
  readonly explanation: string | null;
  readonly steps: ReadonlyArray<OrchestrationV2PlanStep>;
}

const EMPTY_QUIET_THREAD_ATOM = Atom.make<EnvironmentThreadStructure | null>(null).pipe(
  Atom.withLabel("mobile-composer-tasks-thread:empty"),
);

function normalizeStepStatus(status: OrchestrationV2PlanStep["status"]): ComposerTaskStepStatus {
  if (status === "completed") return "completed";
  if (status === "running") return "running";
  return "pending";
}

function mapPlanSteps(steps: ReadonlyArray<OrchestrationV2PlanStep>): ComposerTaskStep[] {
  const occurrences = new Map<string, number>();
  const mapped: ComposerTaskStep[] = [];
  for (let index = 0; index < steps.length; index += 1) {
    const raw = steps[index];
    if (!raw) continue;
    const text = raw.text.trim();
    if (text.length === 0) continue;
    const baseId = raw.id?.trim() || `${text}:${index}`;
    const seen = occurrences.get(baseId) ?? 0;
    occurrences.set(baseId, seen + 1);
    const id = seen === 0 ? baseId : `${baseId}:${seen}`;
    mapped.push({
      id,
      text,
      status: normalizeStepStatus(raw.status),
      ...(raw.durationMs === undefined ? {} : { durationMs: raw.durationMs }),
    });
  }
  return mapped;
}

function selectLatestCandidate(
  candidates: ReadonlyArray<CandidatePlan>,
  runOrdinals: ReadonlyMap<RunId | null, number>,
  preferredRunId: RunId | null,
): CandidatePlan | null {
  if (candidates.length === 0) return null;
  if (preferredRunId !== null) {
    for (let index = candidates.length - 1; index >= 0; index -= 1) {
      const candidate = candidates[index];
      if (candidate && candidate.runId === preferredRunId) return candidate;
    }
  }
  let latest: CandidatePlan | null = null;
  let latestOrdinal = -1;
  for (const candidate of candidates) {
    const ordinal = runOrdinals.get(candidate.runId) ?? -1;
    if (latest === null || ordinal >= latestOrdinal) {
      latest = candidate;
      latestOrdinal = ordinal;
    }
  }
  return latest;
}

function findLatestStartedRun(runs: PlanProjectionSlice["runs"]) {
  let latest: PlanProjectionSlice["runs"][number] | null = null;
  for (const run of runs) {
    if (run.startedAt !== null && (latest === null || run.ordinal > latest.ordinal)) {
      latest = run;
    }
  }
  return latest;
}

function isRetainedClaudePlan(
  projection: PlanProjectionSlice,
  planRunId: RunId | null,
  latestStartedRun: PlanProjectionSlice["runs"][number] | null,
): boolean {
  if (planRunId === null) return false;
  const planProviderThreadId = projection.runs.find((run) => run.id === planRunId)?.providerThreadId;
  if (planProviderThreadId === undefined || planProviderThreadId === null) return false;
  const driver = projection.providerThreads.find(
    (providerThread) => providerThread.id === planProviderThreadId,
  )?.driver;
  if (driver !== "claudeAgent") return false;
  return (
    latestStartedRun === null ||
    latestStartedRun.providerThreadId === null ||
    latestStartedRun.providerThreadId === planProviderThreadId
  );
}

/**
 * Derives the composer's tasks progress snapshot from a v1 or GOAT 2 thread projection.
 * Reads `projection.plans` (`kind: "todo_list"`, v1) and falls back to `projection.turnItems`
 * (`type: "todo_list"`, GOAT 2). Matches GOAT 1 `session-logic.ts:259-322` and GOAT 2 desktop
 * `ComposerTasksBadge.tsx:69-158`: hides once the turn settles with all steps completed.
 */
export function deriveComposerTasksFromProjection(
  projection: PlanProjectionSlice | null,
  activeThreadBusy: boolean,
): ComposerTasksSnapshot | null {
  if (projection === null) return null;

  const activeRun = resolveActiveThreadRun(projection);
  const latestStartedRun = findLatestStartedRun(projection.runs);
  const preferredRunId = activeRun?.id ?? latestStartedRun?.id ?? null;
  const runOrdinals = new Map<RunId | null, number>(
    projection.runs.map((run) => [run.id, run.ordinal]),
  );

  const planCandidates: CandidatePlan[] = [];
  for (const plan of projection.plans) {
    if (plan.kind !== "todo_list" || plan.status === "superseded") continue;
    if (plan.steps.length === 0) continue;
    planCandidates.push({
      runId: plan.runId,
      explanation: plan.explanation ?? null,
      steps: plan.steps,
    });
  }

  let selected = selectLatestCandidate(planCandidates, runOrdinals, preferredRunId);
  if (selected === null) {
    const itemCandidates: CandidatePlan[] = [];
    for (const item of projection.turnItems) {
      if (item.type !== "todo_list" || item.steps.length === 0) continue;
      itemCandidates.push({
        runId: item.runId,
        explanation: item.explanation ?? null,
        steps: item.steps,
      });
    }
    selected = selectLatestCandidate(itemCandidates, runOrdinals, preferredRunId);
  }

  if (selected === null) return null;
  const steps = mapPlanSteps(selected.steps);
  if (steps.length === 0) return null;

  const completedSteps = steps.filter((step) => step.status === "completed").length;
  const totalSteps = steps.length;
  const allCompleted = completedSteps === totalSteps;
  const live =
    activeThreadBusy &&
    (activeRun === null || selected.runId === null || selected.runId === activeRun.id);

  if (!live && allCompleted) return null;

  // Drop stale unfinished tasks once a later run starts on a non-Claude session.
  const newerRunStarted =
    selected.runId !== null &&
    preferredRunId !== null &&
    selected.runId !== preferredRunId &&
    (runOrdinals.get(preferredRunId) ?? -1) > (runOrdinals.get(selected.runId) ?? -1);
  if (newerRunStarted && !isRetainedClaudePlan(projection, selected.runId, latestStartedRun)) {
    return null;
  }

  const current =
    steps.find((step) => step.status === "running") ??
    steps.find((step) => step.status === "pending") ??
    steps[steps.length - 1];

  return {
    runId: selected.runId,
    explanation: selected.explanation,
    steps,
    completedSteps,
    totalSteps,
    countLabel: `${completedSteps}/${totalSteps} ${totalSteps === 1 ? "task" : "tasks"}`,
    currentStep: current?.text ?? "",
    live,
  };
}

export function useThreadComposerTasks(
  ref: ScopedThreadRef | null,
  activeThreadBusy: boolean,
): ComposerTasksSnapshot | null {
  const thread = useAtomValue(
    ref === null ? EMPTY_QUIET_THREAD_ATOM : environmentThreadDetails.quietThreadAtom(ref),
  );
  const projection = thread?.projection ?? null;
  return useMemo(
    () => deriveComposerTasksFromProjection(projection, activeThreadBusy),
    [projection, activeThreadBusy],
  );
}
