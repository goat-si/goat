// The native subagents and workflows that run now (`ThreadView.liveWork`, the host's `thread_live_work`) as the rows,
// agents and stop targets a client draws. A thread's log holds them only once they end.
import {
  isKnownTurnItem,
  type LiveWorkItem,
  type TurnItem,
} from "@goat2/contracts-rs";
import { ENDED, isItemOfWork, liveWorkDriver, loggedNativeSubagents, millis, type SubagentItem, type ThreadWorkInput } from "@goat2/client/ending-work";

export { liveWorkDriver, type ThreadWorkInput } from "@goat2/client/ending-work";

type RunningItems = Readonly<Record<string, TurnItem>>;

export const isWorkflowWork = (work: LiveWorkItem): boolean => work.kind === "workflow" || work.workflow !== undefined;

/** The stored end is newer than what the live list says: the list only has not caught up yet. */
function endedInLog(work: LiveWorkItem, logged: ReturnType<typeof loggedNativeSubagents>): boolean {
  const item = logged.get(work.taskId)?.findLast(call => isItemOfWork(work, call));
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
    ...left.map((work) => ({ work, ending: true })),
    ...live.filter((work) => !endedInLog(work, logged)).map((work) => ({ work, ending: false })),
  ];
}

/** The host can name a parent before it knows the child's run. Only a unique workflow can own that child. */
export function workflowParents(items: readonly LiveWorkItem[]) {
  const parents = new Map<string, LiveWorkItem | null>();
  const key = (work: LiveWorkItem, id: string, run?: string) => JSON.stringify([liveWorkDriver(work), id, run]);
  const add = (id: string, item: LiveWorkItem) => parents.set(id, parents.has(id) ? null : item);
  for (const work of items) {
    if (!isWorkflowWork(work)) continue;
    add(key(work, work.taskId), work);
    if (work.runId !== undefined) add(key(work, work.taskId, work.runId), work);
  }
  // null means ambiguous. An absent match may still be a plain subagent's child.
  return (work: LiveWorkItem) => work.parentTaskId === undefined ? undefined
    : parents.get(key(work, work.parentTaskId, work.runId));
}

/** A workflow card stands for its members. A subagent's own subagents are shown like any other. */
function withoutWorkflowAgents(current: ReadonlyArray<CurrentWork>): ReadonlyArray<CurrentWork> {
  if (!current.some(({ work }) => work.parentTaskId !== undefined)) return current;
  const parentOf = workflowParents(current.map(({ work }) => work));
  return current.filter(({ work }) => !parentOf(work));
}

const sameWork = (work: LiveWorkItem, item: SubagentItem | undefined): SubagentItem | undefined =>
  item !== undefined && isItemOfWork(work, item) ? item : undefined;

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
    const base = sameWork(work, bySubagent.get(work.taskId)) ?? logged.get(work.taskId)?.findLast(call => isItemOfWork(work, call));
    const item = liveItem(input.threadId, work, base, ordinal++);
    merged[item.id] = item;
  }
  return merged;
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
