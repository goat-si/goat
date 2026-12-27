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
 * Work that left the live list and whose stored item is still to come. An engine reports an end first and may write the
 * item seconds later, and the work must not vanish in between. Only work with an item of its own waits, since the host
 * stores an end for that one in any case, but for a turn that was cut short, which drops its work.
 */
export function awaitsStoredEnd(work: LiveWorkItem, logged: ReadonlyMap<string, SubagentItem>, lines: ReadonlyArray<LogLine>): boolean {
  if (work.itemId === undefined) return false;
  const item = logged.get(work.taskId);
  if (item && ENDED.has(item.status) && millis(item.updatedAt) >= millis(work.startedAt)) return false;
  const end = lines.findLast((line) => line.type === "run.finished" && line.runId === work.runId);
  return end?.type !== "run.finished" || end.outcome === "completed";
}

export interface ThreadWorkInput {
  readonly liveWork?: ThreadLiveWork | null | undefined;
  /** `ThreadView.endingWork`. */
  readonly endingWork?: ReadonlyArray<LiveWorkItem> | null | undefined;
  readonly lines: ReadonlyArray<LogLine>;
}

/** What waits for its stored end once `next` replaced the live list. Null when nothing does. */
export function endingWorkAfter(view: ThreadWorkInput, next: ThreadLiveWork): ReadonlyArray<LiveWorkItem> | null {
  const listed = new Set(next.items.map((work) => work.taskId));
  const left = new Map([...(view.endingWork ?? []), ...(view.liveWork?.items ?? [])].map((work) => [work.taskId, work]));
  const logged = loggedNativeSubagents(view.lines);
  const waiting = [...left.values()].filter((work) => !listed.has(work.taskId) && awaitsStoredEnd(work, logged, view.lines));
  return waiting.length === 0 ? null : waiting.slice(-ENDING_WORK_MAX);
}
