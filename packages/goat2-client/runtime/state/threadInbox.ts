// @effect-diagnostics globalTimers:off - Shelf placement timers run in web and native clients, outside an Effect runtime.
import { threadRuntimeIsActive, type EnvironmentThreadShell } from "./models.ts";
import {
  threadLastPromptAt,
  toSortableTimestamp,
  type ThreadLastPromptInput,
} from "@goat2/client/thread-sort";

type WorkingThreadInput = Pick<
  EnvironmentThreadShell,
  | "hasActionableProposedPlan"
  | "hasPendingApprovals"
  | "hasPendingUserInput"
  | "pendingSubagentRequest"
  | "interactionMode"
  | "latestRun"
  | "runtime"
>;

export function isThreadWorking(thread: WorkingThreadInput): boolean {
  if (thread.hasPendingApprovals || thread.hasPendingUserInput) return false;
  if (thread.pendingSubagentRequest != null) return false;
  if (!threadRuntimeIsActive(thread.runtime) && thread.runtime?.status !== "idle") return false;
  const run = thread.latestRun;
  const runSettled =
    run !== null &&
    run.status !== "preparing" &&
    run.status !== "queued" &&
    run.status !== "starting" &&
    run.status !== "running" &&
    run.status !== "waiting" &&
    thread.runtime?.activeRunId !== run.runId;
  return !(thread.interactionMode === "plan" && thread.hasActionableProposedPlan && runSettled);
}

/**
 * A thread its own client is launching reads as preparing until its first run lands.
 * The server commits the thread before its run, so the list would otherwise place it twice.
 */
export function asLaunchingThread<T extends EnvironmentThreadShell>(thread: T): T {
  if (thread.latestRun !== null || thread.runtime !== null) return thread;
  return {
    ...thread,
    runtime: {
      status: "preparing",
      activeRunId: null,
      providerInstanceId: thread.providerInstanceId,
      providerName: null,
      lastError: null,
      updatedAt: thread.updatedAt,
    },
  };
}

export type ActiveThreadWorkInput = Pick<
  EnvironmentThreadShell,
  | "hasPendingApprovals"
  | "hasPendingUserInput"
  | "pendingSubagentRequest"
  | "runtime"
  | "pendingBackgroundTasks"
>;

/**
 * Work that is running, parked on background work, or waiting for the user, its delegated
 * children's requests included. Thread lists keep it visible whatever project filter is
 * selected: a filter arranges finished history, and must not hide work that still runs.
 */
export function isActiveThreadWork(thread: ActiveThreadWorkInput): boolean {
  if (thread.hasPendingApprovals || thread.hasPendingUserInput) return true;
  if (thread.pendingSubagentRequest != null) return true;
  if (threadRuntimeIsActive(thread.runtime)) return true;
  return thread.runtime?.status === "idle" && thread.pendingBackgroundTasks.length > 0;
}

type InboxThreadInput = Pick<
  EnvironmentThreadShell,
  "id" | "environmentId" | "createdAt" | "unsettledAt" | "latestRun"
>;

export function sortInboxThreadsByReturn<T extends InboxThreadInput>(
  threads: readonly T[],
  observedReturnAt?: (thread: T) => number | undefined,
): T[] {
  return sortNewestFirst(threads, (thread) =>
    Math.max(
      toSortableTimestamp(thread.createdAt) ?? 0,
      toSortableTimestamp(thread.unsettledAt ?? undefined) ?? 0,
      toSortableTimestamp(thread.latestRun?.requestedAt ?? undefined) ?? 0,
      toSortableTimestamp(thread.latestRun?.completedAt ?? undefined) ?? 0,
      observedReturnAt?.(thread) ?? 0,
    ),
  );
}

type WorkingSortInput = Pick<EnvironmentThreadShell, "id" | "environmentId"> &
  ThreadLastPromptInput;

export function sortWorkingThreadsBySend<T extends WorkingSortInput>(threads: readonly T[]): T[] {
  return sortNewestFirst(threads, threadLastPromptAt);
}

function sortNewestFirst<T extends Pick<EnvironmentThreadShell, "id" | "environmentId">>(
  threads: readonly T[],
  timestampOf: (thread: T) => number,
): T[] {
  return threads
    .map((thread) => ({ thread, at: timestampOf(thread) }))
    .sort(
      (left, right) =>
        right.at - left.at ||
        left.thread.id.localeCompare(right.thread.id) ||
        left.thread.environmentId.localeCompare(right.thread.environmentId),
    )
    .map(({ thread }) => thread);
}

