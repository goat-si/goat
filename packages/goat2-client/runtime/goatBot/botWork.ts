import {
  isGoatBotConversationThreadId,
  localChildThreadId,
  type BotRemoteWork,
  type BotThreadRow,
  type BotWorkResult,
  type ChannelChildWork,
  type ChannelTaskId,
  type ChannelTaskChip,
  type ChannelChildWorkGroup,
  type EnvironmentId,
  type ThreadId,
} from "@goat2/contracts";

import { goatBotTaskWait } from "./activity.ts";

export function newestBotTaskSummary(
  listed: Extract<BotThreadRow, { kind: "task" }>["task"] | undefined,
  work: BotWorkResult | undefined,
) {
  if (!work || !listed) return listed;
  const found = work.task.state === "known" ? work.task.row.task : work.task.task;
  if (listed.taskId !== found.taskId) return listed;
  if (found.version !== undefined && listed.version !== undefined)
    return found.version > listed.version ? found : listed;
  const generation = (found.generation ?? 1) - (listed.generation ?? 1);
  return generation > 0 ||
    (generation === 0 && Date.parse(found.updatedAt) > Date.parse(listed.updatedAt))
    ? found
    : listed;
}

/** A list refresh and the by-id lookup can arrive in either order, especially on retry. */
export function botTaskAttemptEvidence(
  work: BotWorkResult | undefined,
  task: Extract<BotThreadRow, { kind: "task" }>["task"] | undefined,
) {
  if (work?.attemptEvidence === undefined || task === undefined) return null;
  const found = work.task.state === "known" ? work.task.row.task : work.task.task;
  if (
    found.taskId !== task.taskId ||
    (found.generation ?? 1) !== (task.generation ?? 1) ||
    found.status !== task.status ||
    (found.version !== undefined && task.version !== undefined
      ? found.version !== task.version
      : found.updatedAt !== task.updatedAt)
  )
    return null;
  return { ...work.attemptEvidence, worker: work.approvalObservation?.worker };
}

export interface BotWorkTask {
  readonly row: Extract<BotThreadRow, { readonly kind: "task" }>;
  readonly subagents: ReadonlyArray<{
    readonly childWorkId: ChannelChildWork["childWorkId"];
    readonly state: ChannelChildWork["state"];
    readonly label: string;
    readonly host?: string;
    readonly destinationHint?: string;
    readonly thread?: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId };
  }>;
  readonly threads: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly threadId: ThreadId;
  }>;
  /** Threads it launched on other machines; resolveRemoteBotWork says which can be opened. */
  readonly remote: ReadonlyArray<BotRemoteWork>;
  readonly truncated: boolean;
}

/** Keep the current list's workers when a by-id lookup adds its capped details. */
export function mergeBotRemoteWorkers(
  current: ReadonlyArray<BotRemoteWork>,
  lookup: ReadonlyArray<BotRemoteWork>,
) {
  return [
    ...new Map([...current, ...lookup].map((worker) => [worker.childWorkId, worker])).values(),
  ];
}

export function groupBotWork(
  rows: ReadonlyArray<BotThreadRow>,
  groups: ReadonlyArray<ChannelChildWorkGroup>,
  environmentId: EnvironmentId,
  remoteWork: ReadonlyArray<BotRemoteWork> = [],
): { readonly inProgress: ReadonlyArray<BotWorkTask>; readonly done: ReadonlyArray<BotWorkTask> } {
  const groupByTask = new Map(groups.map((group) => [group.taskId, group]));
  const inProgress: BotWorkTask[] = [];
  const done: BotWorkTask[] = [];
  for (const row of rows) {
    if (row.kind !== "task") continue;
    const group = groupByTask.get(row.task.taskId);
    const subagents: BotWorkTask["subagents"][number][] = [];
    const threads: BotWorkTask["threads"][number][] = [];
    const seen = new Set<string>();
    const addThread = (env: EnvironmentId, threadId: ThreadId) => {
      const key = JSON.stringify([env, threadId]);
      if (!seen.has(key)) {
        seen.add(key);
        threads.push({ environmentId: env, threadId });
      }
    };
    // Lists leave the worker to the bot, so its task opens it; a bot turn's worker is the chat.
    if (row.worker !== undefined && !isGoatBotConversationThreadId(row.worker.threadId))
      addThread(row.worker.environmentId, row.worker.threadId);
    for (const coding of rows) {
      if (coding.kind === "coding" && coding.taskId === row.task.taskId)
        addThread(coding.environmentId, coding.threadId);
    }
    for (const child of group?.children ?? []) {
      if (child.surface === "delegate_local" || child.surface === "delegate_remote") {
        const threadId =
          child.surface === "delegate_local" ? localChildThreadId(child.destination) : undefined;
        subagents.push({
          ...(threadId === undefined ? {} : { thread: { environmentId, threadId } }),
          childWorkId: child.childWorkId,
          state: child.state,
          label: child.state === "unknown" ? "uncertain" : child.state,
          ...(child.destination?.host === undefined ? {} : { host: child.destination.host }),
          ...(child.destinationHint === undefined
            ? {}
            : { destinationHint: child.destinationHint }),
        });
      } else if (child.surface === "thread_launch" && child.destination?.threadId !== undefined) {
        addThread(environmentId, child.destination.threadId);
      }
    }
    const remote = remoteWork.filter((item) => item.taskId === row.task.taskId);
    const task = { row, subagents, threads, remote, truncated: group?.truncated ?? false };
    (row.view.doneAt !== null || ["completed", "failed", "cancelled"].includes(row.task.status)
      ? done
      : inProgress
    ).push(task);
  }
  return { inProgress, done };
}

/** A bot's Home work, in the order Home shows it: going, then waiting on a person, then finished. */
export interface BotHomeWork {
  readonly running: ReadonlyArray<BotWorkTask>;
  readonly waiting: ReadonlyArray<BotWorkTask>;
  readonly finished: ReadonlyArray<BotWorkTask>;
}

/** Newest activity first, which is the order the server's list is already in. */
const newestFirst = (tasks: ReadonlyArray<BotWorkTask>): BotWorkTask[] =>
  tasks
    .map((task) => ({ task, at: Date.parse(task.row.lastActivityAt) }))
    .sort((a, b) => b.at - a.at)
    .map(({ task }) => task);

const NO_CHIPS: ReadonlyMap<ChannelTaskId, ChannelTaskChip> = new Map();

/**
 * What a listed task waits on the person for, or null: the row's status with the needs of the
 * task's newest chip in the conversation, which the face and activity line read. Without a chip
 * only waiting_input waits. A task the person marked done waits on nothing.
 */
export function botTaskWait(
  row: BotWorkTask["row"],
  chip: ChannelTaskChip | undefined,
): string | null {
  if (row.view.doneAt !== null) return null;
  return goatBotTaskWait({
    status: row.task.status,
    openQuestionCount: chip?.openQuestionCount ?? 0,
    observed: chip?.observed,
  });
}

/**
 * Home's Work groups. A task a person marked done is finished whatever its run says; otherwise a
 * task waits when botTaskWait names something it asks of the person, including a running task
 * whose worker asks and finished work with an approval still open. Running and waiting are newest
 * first; finished keeps the server's order, so recent work reads top to bottom.
 */
export function botHomeWork(
  rows: ReadonlyArray<BotThreadRow>,
  groups: ReadonlyArray<ChannelChildWorkGroup>,
  environmentId: EnvironmentId,
  remoteWork: ReadonlyArray<BotRemoteWork> = [],
  chips: ReadonlyMap<ChannelTaskId, ChannelTaskChip> = NO_CHIPS,
): BotHomeWork {
  const work = groupBotWork(rows, groups, environmentId, remoteWork);
  const running: BotWorkTask[] = [];
  const waiting: BotWorkTask[] = [];
  const finished: BotWorkTask[] = [];
  const waits = (task: BotWorkTask) =>
    botTaskWait(task.row, chips.get(task.row.task.taskId)) !== null;
  for (const task of work.inProgress) (waits(task) ? waiting : running).push(task);
  for (const task of work.done) (waits(task) ? waiting : finished).push(task);
  return { running: newestFirst(running), waiting: newestFirst(waiting), finished };
}

/** Finished work past this many rows waits behind Show more. */
export const COLLAPSED_FINISHED = 5;

/** Whether a task's row now sits behind Show more, so a view opens the list to give it focus. */
export function workRowCollapsed(
  rows: ReadonlyArray<BotThreadRow>,
  environmentId: EnvironmentId,
  remoteWork: ReadonlyArray<BotRemoteWork>,
  taskId: ChannelTaskId,
  chips: ReadonlyMap<ChannelTaskId, ChannelTaskChip> = NO_CHIPS,
): boolean {
  return botHomeWork(rows, [], environmentId, remoteWork, chips)
    .finished.slice(COLLAPSED_FINISHED)
    .some((task) => task.row.task.taskId === taskId);
}

/** A refusal that reading again cannot change, so no retry is offered for it. */
export function accessDenied(failure: unknown): boolean {
  return (
    typeof failure === "object" &&
    failure !== null &&
    (failure as { readonly _tag?: unknown })._tag === "EnvironmentAuthorizationError"
  );
}

/**
 * The thread a listed task is, when the task is its own thread: a host without ledger tasks (GOAT 2's
 * channel.listBotThreads) lists each thread a bot started as a task named by that thread's id, with
 * the thread as its coding row. Such a task has no task screen and no task-scoped chat, so opening it
 * opens the thread. Null for a ledger task, whose id never names a thread.
 */
export function goatBotTaskOwnThread(
  rows: ReadonlyArray<BotThreadRow>,
  taskId: ChannelTaskId,
): { readonly environmentId: EnvironmentId; readonly threadId: ThreadId } | null {
  for (const row of rows) {
    // Different brands of one id: the task is named by its thread.
    if (row.kind === "coding" && row.taskId === taskId && (row.threadId as string) === taskId)
      return { environmentId: row.environmentId, threadId: row.threadId };
  }
  return null;
}
