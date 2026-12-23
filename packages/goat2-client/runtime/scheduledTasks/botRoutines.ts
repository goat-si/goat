// Parity-Pair: crates/goat2-client-core/src/domains/bot_session/store.rs
import type { ScheduledTask, ScheduledTaskId, ThreadId } from "@goat2/contracts";
import { scheduledTaskRunPresentation } from "@goat2/client/scheduled-task-run";
import { formatTimeUntil, scheduleLabel } from "./scheduleLabel.ts";

export type BotRoutineSource = Pick<
  ScheduledTask,
  | "id"
  | "title"
  | "prompt"
  | "enabled"
  | "schedule"
  | "threadId"
  | "nextRunAt"
  | "lastRunAt"
  | "lastRunStatus"
  | "lastRunError"
> &
  Partial<
    Pick<
      ScheduledTask,
      "lastRun" | "recentRuns" | "recentRunsIncomplete" | "routineMode" | "webhook"
    >
  >;

export interface BotRoutineRow {
  readonly id: ScheduledTaskId;
  readonly title: string;
  readonly prompt: string;
  readonly enabled: boolean;
  readonly scheduleText: string;
  readonly nextText: string;
  readonly lastText: string;
  readonly lastFailed: boolean;
  readonly workTrigger: boolean;
}

/** Routines bound to a bot's conversation, active and soonest first. */
export function botRoutineRows(
  tasks: readonly BotRoutineSource[],
  botThreadId: ThreadId,
  nowMs: number,
): BotRoutineRow[] {
  return tasks
    .filter((task) => task.threadId === botThreadId)
    .map((task) => ({
      task,
      nextAt: task.nextRunAt === null ? Infinity : Date.parse(task.nextRunAt),
    }))
    .sort(compareRoutines)
    .map(({ task }) => {
      const run = scheduledTaskRunPresentation(task);
      return {
        id: task.id,
        title: task.title,
        prompt: task.prompt,
        enabled: task.enabled,
        scheduleText: scheduleLabel(task.schedule),
        nextText: nextRunText(task, nowMs),
        lastText: lastRunText(task, run, nowMs),
        lastFailed: run.tone === "error",
        workTrigger: task.routineMode === "work",
      };
    });
}

interface TimedRoutine {
  readonly task: BotRoutineSource;
  /** The next run in epoch ms; Infinity without one. */
  readonly nextAt: number;
}

function compareRoutines(a: TimedRoutine, b: TimedRoutine): number {
  if (a.task.enabled !== b.task.enabled) return a.task.enabled ? -1 : 1;
  if (a.nextAt !== b.nextAt) return a.nextAt < b.nextAt ? -1 : 1;
  return a.task.title.localeCompare(b.task.title);
}

function nextRunText(task: BotRoutineSource, nowMs: number): string {
  if (!task.enabled) return "Paused";
  if (task.schedule.type === "webhook") return "Listening";
  if (task.nextRunAt === null) return "Not scheduled";
  const diffMs = Date.parse(task.nextRunAt) - nowMs;
  // Callers pass a minute-floored clock, so anything within a minute may already be past.
  return diffMs > 60_000 ? `Next run ${formatTimeUntil(diffMs)}` : "Next run due";
}

function lastRunText(
  task: BotRoutineSource,
  run: ReturnType<typeof scheduledTaskRunPresentation>,
  nowMs: number,
): string {
  if (task.lastRunAt === null && task.lastRunStatus === "never" && task.lastRun === undefined) {
    return "Not run yet";
  }
  const when = task.lastRunAt === null ? "" : ` ${timeAgo(Date.parse(task.lastRunAt), nowMs)}`;
  const error = run.error?.split("\n")[0]?.trim();
  return `Last run${when} · ${run.label.toLowerCase()}${error ? `: ${error}` : ""}`;
}

function timeAgo(atMs: number, nowMs: number): string {
  const minutes = Math.floor(Math.max(0, nowMs - atMs) / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.floor(hours / 24)}d ago`;
}
