// The native subagents and workflows that run now (`ThreadView.liveWork`, the host's `thread_live_work`) as the rows,
// agents and stop targets a client draws. A thread's log holds them only once they end.
import {
  isKnownTurnItem,
  type LiveWorkItem,
  type LogLine,
  type StopAgentTarget,
  type ThreadLiveWork,
  type TurnItem,
  type WorkflowRunSnapshot,
} from "@goat2/contracts-rs";

type SubagentItem = Extract<TurnItem, { readonly type: "subagent" }>;
type RunningItems = Readonly<Record<string, TurnItem>>;

export const isWorkflowWork = (work: LiveWorkItem): boolean => work.kind === "workflow" || work.workflow !== undefined;

/** What to send in `stop_agents`. Null when the host does not know the run that started the task. */
export function liveWorkStopTarget(work: Pick<LiveWorkItem, "driver" | "taskId" | "runId">): StopAgentTarget | null {
  return work.runId === undefined
    ? null
    : { kind: "native", driver: work.driver, subagentId: work.taskId, expectedRunId: work.runId };
}

/** The engine's name as turn items and agent keys write it. */
export const liveWorkDriver = (work: Pick<LiveWorkItem, "driver">): string =>
  typeof work.driver === "string" ? work.driver : JSON.stringify(work.driver);

const millis = (value: string | null | undefined): number => {
  const at = value ? Date.parse(value) : Number.NaN;
  return Number.isFinite(at) ? at : 0;
};
const ENDED: ReadonlySet<string> = new Set(["completed", "failed", "interrupted", "cancelled"]);

const loggedByLines = new WeakMap<ReadonlyArray<LogLine>, ReadonlyMap<string, SubagentItem>>();

/** The newest stored item of each native subagent, by its id in the thread. */
export function loggedNativeSubagents(lines: ReadonlyArray<LogLine>): ReadonlyMap<string, SubagentItem> {
  const known = loggedByLines.get(lines);
  if (known) return known;
  const logged = new Map<string, SubagentItem>();
  for (const line of lines) {
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item) || line.item.type !== "subagent") continue;
    if (line.item.origin === "provider_native") logged.set(line.item.subagentId, line.item);
  }
  loggedByLines.set(lines, logged);
  return logged;
}

/** The stored end is newer than what the live list says: the list only has not caught up yet. */
export function endedInLog(work: LiveWorkItem, logged: ReadonlyMap<string, SubagentItem>): boolean {
  const item = logged.get(work.taskId);
  return item !== undefined && ENDED.has(item.status) && millis(item.updatedAt) >= millis(work.updatedAt);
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
 * goes on after its run is only in the live list, so it gets its row from there. A task that another listed task started
 * has no row of its own: a workflow's card shows its agents.
 */
export function runningWithLiveWork(input: {
  readonly threadId: string;
  readonly running: RunningItems;
  readonly liveWork: ThreadLiveWork | null | undefined;
  readonly lines: ReadonlyArray<LogLine>;
}): RunningItems {
  const { liveWork, running } = input;
  if (!liveWork || liveWork.items.length === 0) return running;
  const logged = loggedNativeSubagents(input.lines);
  const bySubagent = new Map<string, SubagentItem>();
  let ordinal = 0;
  for (const item of Object.values(running)) {
    ordinal = Math.max(ordinal, item.ordinal + 1);
    if (isKnownTurnItem(item) && item.type === "subagent" && item.origin === "provider_native") {
      bySubagent.set(item.subagentId, item);
    }
  }
  const listed = new Set(liveWork.items.map((work) => work.taskId));
  let merged: Record<string, TurnItem> | null = null;
  for (const work of liveWork.items) {
    if (endedInLog(work, logged)) continue;
    const row = bySubagent.get(work.taskId);
    if (!row && work.parentTaskId !== undefined && listed.has(work.parentTaskId)) continue;
    const item = liveItem(input.threadId, work, row ?? logged.get(work.taskId), ordinal++);
    merged ??= { ...running };
    merged[item.id] = item;
  }
  return merged ?? running;
}

export interface NativeWorkflow {
  readonly driver: string;
  /** The task as the host names it: a member's `parentTaskId`. */
  readonly subagentId: string;
  readonly run: WorkflowRunSnapshot;
  readonly runId: string | null;
  readonly status: string;
  /** What the engine was asked to run: the script, or its name. */
  readonly prompt: string;
  readonly live: boolean;
  readonly startedAt: string | null;
  readonly updatedAt: string;
}

/** Every workflow the thread knows, stored and running, by subagent id. The live one wins while it runs. */
export function threadWorkflows(input: {
  readonly liveWork: ThreadLiveWork | null | undefined;
  readonly running: RunningItems;
  readonly lines: ReadonlyArray<LogLine>;
}): ReadonlyMap<string, NativeWorkflow> {
  const workflows = new Map<string, NativeWorkflow>();
  const add = (item: SubagentItem) => {
    if (item.workflow === undefined) return;
    workflows.set(item.subagentId, {
      driver: item.driver, subagentId: item.subagentId, run: item.workflow, runId: item.runId, status: item.status,
      prompt: item.prompt, live: false, startedAt: item.startedAt, updatedAt: item.updatedAt,
    });
  };
  const logged = loggedNativeSubagents(input.lines);
  for (const item of logged.values()) add(item);
  for (const item of Object.values(input.running)) if (isKnownTurnItem(item) && item.type === "subagent") add(item);
  for (const work of input.liveWork?.items ?? []) {
    if (work.workflow === undefined || endedInLog(work, logged)) continue;
    const known = workflows.get(work.taskId);
    workflows.set(work.taskId, {
      driver: liveWorkDriver(work), subagentId: work.taskId, run: work.workflow, runId: work.runId ?? known?.runId ?? null,
      status: work.status, prompt: known?.prompt ?? "", live: true, startedAt: known?.startedAt ?? work.startedAt,
      updatedAt: work.updatedAt,
    });
  }
  return workflows;
}

/** One task of the live list as a list row of the sidebar needs it. */
export interface LiveWorkTask {
  readonly taskId: string;
  readonly kind: "subagent" | "workflow";
  readonly title: string | null;
}

/** The tasks that hold a thread working. A workflow counts once, without its agents. */
export function liveWorkTasks(liveWork: ThreadLiveWork | null | undefined): ReadonlyArray<LiveWorkTask> {
  if (!liveWork) return [];
  const listed = new Set(liveWork.items.map((work) => work.taskId));
  return liveWork.items
    .filter((work) => work.parentTaskId === undefined || !listed.has(work.parentTaskId))
    .map((work) => ({
      taskId: work.taskId,
      kind: isWorkflowWork(work) ? "workflow" as const : "subagent" as const,
      title: work.workflow?.workflowName ?? work.title ?? null,
    }));
}
