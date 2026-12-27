// Native work that left a thread's live list and whose stored item is still to come (`ThreadView.endingWork`).
import { isKnownTurnItem, type LiveWorkItem, type LogLine, type ThreadLiveWork, type TurnItem } from "@goat2/contracts-rs";

export type SubagentItem = Extract<TurnItem, { readonly type: "subagent" }>;

export const millis = (value: string | null | undefined): number => {
  const at = value ? Date.parse(value) : Number.NaN;
  return Number.isFinite(at) ? at : 0;
};
export const ENDED: ReadonlySet<string> = new Set(["completed", "failed", "interrupted", "cancelled"]);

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

/** Tasks one thread keeps between the end of their live row and their stored item. */
const ENDING_WORK_MAX = 64;

/**
 * Whether an item is of this very call. An engine may use an agent's id again for a later one, also in the same run. The
 * host stores an end for each started item, so the run decides only where an item id is not known.
 */
export function isItemOfWork(work: Pick<LiveWorkItem, "itemId" | "runId">, item: { readonly id: string; readonly runId: string | null }): boolean {
  if (work.itemId !== undefined && item.id !== "") return item.id === work.itemId;
  return work.runId === undefined || item.runId === work.runId;
}

/**
 * Whether `line` says that nothing more comes for work that left the live list. That is its stored item. It is also the
 * end of a turn that was cut short, for work that had reported nothing by then: the host drops it with the turn. Other
 * work goes on after such a turn, and the host stores an end for it.
 */
function settles(work: LiveWorkItem, line: LogLine): boolean {
  if (line.type === "run.finished") return line.runId === work.runId && line.outcome !== "completed" && work.updatedAt === work.startedAt;
  if (line.type !== "item.completed" || !isKnownTurnItem(line.item) || line.item.type !== "subagent") return false;
  const item = line.item;
  return item.origin === "provider_native" && item.subagentId === work.taskId && ENDED.has(item.status) && isItemOfWork(work, item) &&
    millis(item.updatedAt) >= millis(work.startedAt);
}

export interface ThreadWorkInput {
  readonly liveWork?: ThreadLiveWork | null | undefined;
  /** `ThreadView.endingWork`. */
  readonly endingWork?: ReadonlyArray<LiveWorkItem> | null | undefined;
  readonly lines: ReadonlyArray<LogLine>;
}

const some = (waiting: ReadonlyArray<LiveWorkItem>): ReadonlyArray<LiveWorkItem> | null => (waiting.length === 0 ? null : waiting);

/**
 * What waits for its stored end once `next` replaced the live list. Null when nothing does. An engine reports an end first
 * and may write the item seconds later, and the work must not vanish in between. Work without an item of its own does not
 * wait, since the host may store nothing for it.
 */
export function endingWorkAfter(view: ThreadWorkInput, next: ThreadLiveWork): ReadonlyArray<LiveWorkItem> | null {
  const listed = new Set(next.items.map((work) => work.taskId));
  const left = (view.liveWork?.items ?? []).filter((work) => !listed.has(work.taskId) && work.itemId !== undefined && !view.lines.some((line) => settles(work, line)));
  const gone = new Set(left.map((work) => work.taskId));
  const waiting = (view.endingWork ?? []).filter((work) => !listed.has(work.taskId) && !gone.has(work.taskId));
  return some([...waiting, ...left].slice(-ENDING_WORK_MAX));
}

/** What still waits after `line`. It goes for good here, since the line itself may leave the window later. */
export function endingWorkWithLine(endingWork: ReadonlyArray<LiveWorkItem> | null | undefined, line: LogLine): ReadonlyArray<LiveWorkItem> | null | undefined {
  if (!endingWork || (line.type !== "item.completed" && line.type !== "run.finished")) return endingWork;
  const waiting = endingWork.filter((work) => !settles(work, line));
  return waiting.length === endingWork.length ? endingWork : some(waiting);
}
