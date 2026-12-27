// The native subagents and workflows that run now (`ThreadView.liveWork`, the host's `thread_live_work`) as the rows,
// agents and stop targets a client draws. A thread's log holds them only once they end.
import {
  isKnownTurnItem,
  type LiveWorkItem,
  type ThreadLiveWork,
  type TurnItem,
  type WorkflowRunSnapshot,
} from "@goat2/contracts-rs";
import { awaitsStoredEnd, ENDED, loggedNativeSubagents, millis, type SubagentItem, type ThreadWorkInput } from "@goat2/client/ending-work";

export type { ThreadWorkInput } from "@goat2/client/ending-work";

type RunningItems = Readonly<Record<string, TurnItem>>;

export const isWorkflowWork = (work: LiveWorkItem): boolean => work.kind === "workflow" || work.workflow !== undefined;

/** The engine's name as turn items and agent keys write it. */
export const liveWorkDriver = (work: Pick<LiveWorkItem, "driver">): string =>
  typeof work.driver === "string" ? work.driver : JSON.stringify(work.driver);

/** The stored end is newer than what the live list says: the list only has not caught up yet. */
function endedInLog(work: LiveWorkItem, logged: ReadonlyMap<string, SubagentItem>): boolean {
  const item = logged.get(work.taskId);
  return item !== undefined && ENDED.has(item.status) && millis(item.updatedAt) >= millis(work.updatedAt);
}

export interface CurrentWork {
  readonly work: LiveWorkItem;
  /** It ended, and its stored item is still to come. Nothing is left to stop. */
  readonly ending: boolean;
}

/** All native work a thread still has to show as running, in start order. */
export function currentWork(view: ThreadWorkInput): ReadonlyArray<CurrentWork> {
  const live = view.liveWork?.items ?? [];
  const left = view.endingWork ?? [];
  if (live.length === 0 && left.length === 0) return [];
  const logged = loggedNativeSubagents(view.lines);
  return [
    ...left.filter((work) => awaitsStoredEnd(work, logged, view.lines)).map((work) => ({ work, ending: true })),
    ...live.filter((work) => !endedInLog(work, logged)).map((work) => ({ work, ending: false })),
  ];
}

/** The tasks a workflow started: its card stands for them. A subagent's own subagents are shown like any other. */
function withoutWorkflowAgents(current: ReadonlyArray<CurrentWork>): ReadonlyArray<CurrentWork> {
  const workflows = new Set(current.flatMap(({ work }) => (isWorkflowWork(work) ? [work.taskId] : [])));
  return workflows.size === 0 ? current : current.filter(({ work }) => work.parentTaskId === undefined || !workflows.has(work.parentTaskId));
}

/** The stored item of the same piece of work. An engine may use an agent's id again for a later call. */
function sameWork(work: LiveWorkItem, item: SubagentItem | undefined): SubagentItem | undefined {
  if (item === undefined) return undefined;
  return (work.itemId === undefined ? item.runId === (work.runId ?? null) : item.id === work.itemId) ? item : undefined;
}

function liveItem(threadId: string, work: LiveWorkItem, base: SubagentItem | undefined, ordinal: number): SubagentItem {
  const title = work.workflow?.workflowName ?? work.title ?? base?.title ?? null;
  const progress = work.progress ?? work.lastToolSummary ?? base?.progress;
  return {
    id: base?.id ?? work.itemId ?? `live-work:${liveWorkDriver(work)}:${work.taskId}`,
    threadId: base?.threadId ?? threadId,
    runId: base?.runId ?? work.runId ?? null,
    providerThreadId: base?.providerThreadId ?? null,
    providerTurnId: base?.providerTurnId ?? null,
    nativeItemRef: base?.nativeItemRef ?? null,
    parentItemId: base?.parentItemId ?? null,
    ordinal: base?.ordinal ?? ordinal,
    status: work.status,
    title,
    startedAt: base?.startedAt ?? work.startedAt,
    completedAt: null,
    updatedAt: work.updatedAt,
    type: "subagent",
    subagentId: work.taskId,
    origin: "provider_native",
    driver: base?.driver ?? liveWorkDriver(work),
    providerInstanceId: base?.providerInstanceId ?? liveWorkDriver(work),
    childThreadId: base?.childThreadId ?? null,
    prompt: base?.prompt ?? "",
    ...(progress === undefined ? {} : { progress }),
    result: null,
    ...(base?.model === undefined ? {} : { model: base.model }),
    ...(work.workflow ? { workflow: work.workflow } : base?.workflow ? { workflow: base.workflow } : {}),
  } as SubagentItem;
}

/**
 * The thread's running items with its live work in them. The store drops a run's items when the run ends, and work that
 * goes on after its run is only in the live list, so it gets its row from there. A workflow's agents have no row of their
 * own.
 */
export function runningWithLiveWork(input: ThreadWorkInput & { readonly threadId: string; readonly running: RunningItems }): RunningItems {
  const { running } = input;
  const current = withoutWorkflowAgents(currentWork(input));
  if (current.length === 0) return running;
  const logged = loggedNativeSubagents(input.lines);
  const bySubagent = new Map<string, SubagentItem>();
  let ordinal = 0;
  for (const item of Object.values(running)) {
    ordinal = Math.max(ordinal, item.ordinal + 1);
    if (isKnownTurnItem(item) && item.type === "subagent" && item.origin === "provider_native") bySubagent.set(item.subagentId, item);
  }
  const merged: Record<string, TurnItem> = { ...running };
  for (const { work } of current) {
    const base = sameWork(work, bySubagent.get(work.taskId)) ?? sameWork(work, logged.get(work.taskId));
    const item = liveItem(input.threadId, work, base, ordinal++);
    merged[item.id] = item;
  }
  return merged;
}

export interface NativeWorkflow {
  readonly driver: string;
  /** The task as the host names it: a member's `parentTaskId`. */
  readonly subagentId: string;
  readonly run: WorkflowRunSnapshot;
  readonly runId: string | null;
  readonly status: string;
  readonly live: boolean;
  readonly updatedAt: string;
}

/** Every workflow the thread knows, stored and running, by subagent id. The live one wins while it runs. */
export function threadWorkflows(input: ThreadWorkInput & { readonly running: RunningItems }): ReadonlyMap<string, NativeWorkflow> {
  const workflows = new Map<string, NativeWorkflow>();
  const add = (item: SubagentItem) => {
    if (item.workflow === undefined) return;
    workflows.set(item.subagentId, {
      driver: item.driver, subagentId: item.subagentId, run: item.workflow, runId: item.runId, status: item.status,
      live: false, updatedAt: item.updatedAt,
    });
  };
  for (const item of loggedNativeSubagents(input.lines).values()) add(item);
  for (const item of Object.values(input.running)) if (isKnownTurnItem(item) && item.type === "subagent") add(item);
  for (const { work } of currentWork(input)) {
    if (work.workflow === undefined) continue;
    workflows.set(work.taskId, {
      driver: liveWorkDriver(work), subagentId: work.taskId, run: work.workflow, runId: work.runId ?? workflows.get(work.taskId)?.runId ?? null,
      status: work.status, live: true, updatedAt: work.updatedAt,
    });
  }
  return workflows;
}

/** One running task as a list row of the sidebar needs it. */
export interface LiveWorkTask {
  readonly taskId: string;
  readonly kind: "subagent" | "workflow";
  readonly title: string | null;
}

/** The tasks that hold a thread working. A workflow counts once, without its agents. */
export function liveWorkTasks(view: ThreadWorkInput): ReadonlyArray<LiveWorkTask> {
  return withoutWorkflowAgents(currentWork(view)).map(({ work }) => ({
    taskId: work.taskId,
    kind: isWorkflowWork(work) ? "workflow" as const : "subagent" as const,
    title: work.workflow?.workflowName ?? work.title ?? null,
  }));
}
