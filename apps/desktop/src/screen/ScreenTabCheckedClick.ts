// A tab click with { checked }: after the click, the target's checked state decides the answer, read within a short
// fixed budget. When the first click left the state unchanged on the same page under agent control, the click is sent
// once more (stopped before anything goes out once the budget is spent). A state that still differs answers
// suspected_noop with the state read back (a page can cancel the toggle, e.g. preventDefault on click); a read that
// does not come back in time leaves the click unverifiable. Nothing here waits on the cell deadline.
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { raceWithTimeout } from "./ScreenTabInput.ts";
import {
  attachVerification,
  captureActionSnapshot,
  checkPendingDialogOutcome,
  classifyBrowserActionOutcome,
  hasPendingDialogBefore,
  isRefusal,
  POST_ACTION_SETTLE_MS,
  type ScreenTabOutcome,
} from "./ScreenTabVerify.ts";

/** How long a checked click may spend after its first click: state reads, one retry and its read. */
export const CHECKED_CLICK_VERIFY_MS = 2_500;

type Snapshot = Awaited<ReturnType<typeof captureActionSnapshot>>;

export interface CheckedClickRetry {
  /** The retry click; it must refuse (send nothing) once `retryDeadline` has passed. */
  readonly done: Promise<ScreenTabOutcome>;
  /** Whether the retry sent anything to the page. */
  readonly sent: () => boolean;
}

const withChecked = (outcome: ScreenTabOutcome, checked: boolean): ScreenTabOutcome => {
  if (outcome.kind !== "ok") return outcome;
  const base = typeof outcome.value === "object" && outcome.value !== null && !Array.isArray(outcome.value) ? (outcome.value as Record<string, unknown>) : {};
  return { ...outcome, value: { ...base, pressed: true, checked } };
};

/** Sent, yet the checked state read back is still the other one. */
export function suspectedNoopChecked(outcome: ScreenTabOutcome, checkedNow: boolean): ScreenTabOutcome {
  const read = withChecked(outcome, checkedNow);
  if (read.kind !== "ok") return read;
  const base = read.value as Record<string, unknown>;
  return { ...read, value: { ...base, _verification: { verdict: "suspected_noop", evidence: ["observed:checked_unchanged"] } } };
}

export async function settleCheckedClick(input: {
  readonly port: AutomationPort;
  readonly tabRef: AgentTabRef;
  readonly checked: boolean;
  /** The first click's ok outcome. */
  readonly outcome: ScreenTabOutcome;
  readonly hadDialogBefore: boolean;
  readonly before: Snapshot;
  readonly target: { readonly backendNodeId?: number; readonly frameId?: string } | undefined;
  readonly deadline: number;
  readonly now: () => number;
  readonly retry: (retryDeadline: number) => CheckedClickRetry;
  readonly budgetMs?: number;
}): Promise<ScreenTabOutcome> {
  const { port, tabRef, checked, outcome, hadDialogBefore, before, target, now } = input;
  const until = Math.min(input.deadline, now() + (input.budgetMs ?? CHECKED_CLICK_VERIFY_MS));
  const LATE = Symbol("late");
  const within = async <T>(promise: Promise<T>): Promise<T | typeof LATE> => {
    const left = until - now();
    if (left <= 0) return LATE;
    const raced = await raceWithTimeout(promise, left);
    return raced.timedOut ? LATE : raced.value;
  };
  const readAfter = (): Promise<Snapshot | typeof LATE> =>
    within(
      captureActionSnapshot(port, tabRef, {
        ...(target?.backendNodeId !== undefined ? { targetBackendNodeId: target.backendNodeId } : {}),
        ...(target?.frameId !== undefined ? { targetFrameId: target.frameId } : {}),
        ...(before?.witness !== undefined ? { witnessSince: before.witness } : {}),
        phase: "after",
        settleMs: POST_ACTION_SETTLE_MS,
        deadline: until,
        now,
      }),
    );
  const confirmedOrPlain = (sent: ScreenTabOutcome, after: Snapshot): ScreenTabOutcome =>
    before ? attachVerification(withChecked(sent, checked), classifyBrowserActionOutcome("click", before, after)) : withChecked(sent, checked);

  const dialog = await within(checkPendingDialogOutcome(port, tabRef, outcome, hadDialogBefore));
  if (dialog === LATE) return outcome;
  if (dialog) return dialog;
  const afterFirst = await readAfter();
  if (afterFirst === LATE) return outcome;
  const firstRead = afterFirst?.target?.checked;
  if (firstRead === checked) return confirmedOrPlain(outcome, afterFirst);
  if (typeof firstRead !== "boolean") return before ? attachVerification(outcome, classifyBrowserActionOutcome("click", before, afterFirst)) : outcome;

  // The state read back is the other one. Click once more only on the same page, still under agent control, with no
  // dialog open; otherwise (a navigation or the person took over) the first click's own evidence answers.
  const sameSurface = before?.surfaceGeneration !== undefined && afterFirst?.surfaceGeneration === before.surfaceGeneration;
  if (!sameSurface) return before ? attachVerification(outcome, classifyBrowserActionOutcome("click", before, afterFirst)) : outcome;
  const status = typeof port.tabStatus === "function" ? await within(port.tabStatus(tabRef)) : null;
  if (status === LATE) return suspectedNoopChecked(outcome, firstRead);
  const agentHolds = status !== null && !isRefusal(status) && status.controller === "agent" && status.surfaceGeneration === before?.surfaceGeneration;
  if (!agentHolds) return before ? attachVerification(outcome, classifyBrowserActionOutcome("click", before, afterFirst)) : outcome;
  const dialogOpened = await within(hasPendingDialogBefore(port, tabRef));
  if (dialogOpened === LATE || dialogOpened) return suspectedNoopChecked(outcome, firstRead);

  const retry = input.retry(until);
  const retried = await within(retry.done);
  if (retried === LATE) return retry.sent() ? { kind: "unknown", reason: "lost_channel" } : suspectedNoopChecked(outcome, firstRead);
  if (retried.kind !== "ok") return retry.sent() ? retried : suspectedNoopChecked(outcome, firstRead);
  const retryDialog = await within(checkPendingDialogOutcome(port, tabRef, retried, hadDialogBefore));
  if (retryDialog === LATE) return retried;
  if (retryDialog) return retryDialog;
  const afterRetry = await readAfter();
  if (afterRetry === LATE) return retried;
  const retryRead = afterRetry?.target?.checked;
  if (retryRead === checked) return confirmedOrPlain(retried, afterRetry);
  if (typeof retryRead === "boolean") return suspectedNoopChecked(retried, retryRead);
  return retried;
}
