// Rereading a thread after the host took a secret out of it.
import type { HostFrame } from "@goat2/contracts-rs";
import { botResultWatermarkSeed } from "./botNotifyDedup.ts";
import { planThreadSubscribe } from "./commandDispatch.ts";
import { dropToolOutput, emptyThread, type ApplyResult, type HostState, type ThreadView } from "./hostStore.ts";

/** Retain the previous event-log lineage ID when omitted on same-boot resume; resets clear it. */
export function nextEventLogId(
  previous: string | null | undefined,
  incoming: string | undefined,
): string | null | undefined {
  return incoming !== undefined ? incoming : previous;
}

/** The view emptied for a new replay. Bot results it already counted stay counted. */
export function resetThreadView(view: ThreadView): ThreadView {
  const botResultSeed = view.botResultSeed !== undefined || view.lines.some((line) => line.type === "user.notified") ? botResultWatermarkSeed(view.botResultSeed, view.lines) : undefined;
  return { ...emptyThread(view.threadId, view.subId), resetCount: view.resetCount + 1, ...(botResultSeed !== undefined ? { botResultSeed } : {}) };
}

/**
 * How far the host's log went when the oldest held copy was read. A resumed view keeps its first answer, and one from the
 * cache starts at its cursor. Undefined during a first replay, whose lines are all current.
 */
export function readThroughSeq(view: ThreadView, caughtUpSeq?: number): number | undefined {
  return view.readThroughSeq ?? view.cursor?.seq ?? (caughtUpSeq === undefined ? undefined : Math.max(caughtUpSeq, view.lines.at(-1)?.seq ?? 0));
}

function threadLines(frame: HostFrame) {
  if (frame.type === "thread_event") return [frame.line];
  return frame.type === "thread_event_batch" || frame.type === "page" || frame.type === "history_backfill" ? frame.lines : [];
}

/**
 * secret.scrubbed means that the host rewrote earlier lines, so every copy read before it may still show the secret. The
 * view drops them all, the remembered bot results too, and subscribes again without a cursor. The new replay has the same line, which is then not newer
 * than what was read, so it does not start another one. Null when the frame needs no reread.
 */
export function rereadScrubbedThread(state: HostState, frame: HostFrame): ApplyResult | null {
  const scrubbed = threadLines(frame).findLast((line) => line.type === "secret.scrubbed");
  if (!scrubbed || !("threadId" in frame) || typeof frame.threadId !== "string") return null;
  const view = state.threads[frame.threadId];
  if (!view?.subId || scrubbed.seq <= (readThroughSeq(view) ?? scrubbed.seq)) return null;
  if ("subId" in frame && frame.subId !== view.subId) return null;
  const resetCount = view.resetCount + 1;
  // A new id, so that frames still on their way for the old subscription are dropped.
  const subId = view.subId.split("~")[0] + "~" + resetCount;
  const owner = "machine" in frame ? frame.machine : undefined;
  const plan = planThreadSubscribe({ ...emptyThread(view.threadId, subId), resetCount }, state.cards, owner ? { owner } : undefined);
  return {
    state: dropToolOutput({ ...state, threads: { ...state.threads, [view.threadId]: plan.view } }, view.threadId),
    outgoing: [{ type: "unsubscribe", subId: view.subId }, ...(plan.frame ? [plan.frame] : [])],
  };
}
