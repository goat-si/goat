import { useAtomValue } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import {
  HELD_TURN_STOP_NOTE,
  presentPendingBackgroundWork,
  presentProviderGoal,
  type PendingBackgroundWorkItem,
  type PendingBackgroundWorkPresentation,
  type RunStartHoldPresentation,
  type RunStopPresentation,
} from "@goat2/client-runtime/state/thread-execution";
import type { SubagentPillSegment } from "@goat2/client-runtime/state/thread-subagents";
import * as Dialog from "../../components/ui/Dialog";
import { environmentThreadDetails } from "../../state/threads";
import type {
  EnvironmentId,
  OrchestrationV2PendingBackgroundTask,
  OrchestrationV2ProviderSession,
  ScopedThreadRef,
  ThreadId,
  ThreadPullRequestLink,
} from "@goat2/contracts";
import { orchestrationEnvironment } from "../../state/orchestration";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import type { ConnectionFloatingStatus } from "./connection-floating-status";

export interface FloatingStatusAction {
  readonly label: string;
  readonly accessibilityLabel: string;
  readonly disabled: boolean;
  readonly onPress: () => void;
}

export type FloatingWorkingStatus =
  | { readonly kind: "working"; readonly startedAt: string }
  | { readonly kind: "compacting" }
  | {
      readonly kind: "child-input";
      readonly label: string;
      readonly accessibilityLabel: string;
      readonly onPress: () => void;
    }
  | {
      readonly kind: "background";
      readonly label: string;
      readonly icon: "hourglass" | "eye" | "terminal";
      readonly accessibilityLabel: string;
      readonly onPress: () => void;
      readonly action: FloatingStatusAction | null;
    }
  | {
      readonly kind: "stop";
      readonly label: string;
      readonly unresponsive: boolean;
      readonly action: FloatingStatusAction | null;
    }
  | { readonly kind: "goal"; readonly label: string; readonly accessibilityLabel: string }
  | { readonly kind: "extension"; readonly label: string; readonly onPress: () => void }
  | { readonly kind: "preparing"; readonly label: string }
  | {
      readonly kind: "held";
      readonly label: string;
      readonly accessibilityLabel: string;
      readonly onPress: () => void;
    }
  | ConnectionFloatingStatus;

export const NO_RUN_STOP_ATOM = Atom.make<RunStopPresentation | null>(null).pipe(
  Atom.withLabel("mobile-thread-run-stop:empty"),
);
const NO_START_HOLD_ATOM = Atom.make<RunStartHoldPresentation | null>(null).pipe(
  Atom.withLabel("mobile-thread-start-hold:empty"),
);

/** The thread's unfinished Stop, and the Codex turn its newest message waits behind. */
export function useRunStopAndStartHold(ref: ScopedThreadRef | null, environmentId: EnvironmentId) {
  const runStop = useAtomValue(
    ref === null ? NO_RUN_STOP_ATOM : environmentThreadDetails.runStopAtom(ref),
  );
  const hold = useAtomValue(
    ref === null ? NO_START_HOLD_ATOM : environmentThreadDetails.startHoldAtom(ref),
  );
  const stopHeldTurn = useAtomCommand(orchestrationEnvironment.stopHeldTurn, {
    reportFailure: false,
  });
  const stop = async (target: ScopedThreadRef, nativeTurnId: string) => {
    const result = await stopHeldTurn({
      environmentId: target.environmentId,
      input: { threadId: target.threadId, nativeTurnId },
    });
    if (result._tag === "Failure") {
      if (isAtomCommandInterrupted(result)) return;
      const error = squashAtomCommandFailure(result);
      Dialog.alert("Could not stop the Codex turn", error instanceof Error ? error.message : "");
    } else if (result.value.outcome === "stopping")
      Dialog.alert("Codex is stopping the turn", "Your message starts once it ends.");
    else if (result.value.outcome === "none")
      Dialog.alert("That Codex turn no longer holds this thread");
  };
  const canStop = useAtomValue(orchestrationEnvironment.stopHeldTurn.permissionAtom(environmentId));
  const startHold: FloatingWorkingStatus | null =
    hold === null
      ? null
      : {
          kind: "held",
          label: hold.title,
          accessibilityLabel: `${hold.title}. ${hold.description}`,
          // A turn an earlier run started stops with its own run; only an unowned one stops here.
          onPress: () => {
            const turnId = hold.nativeTurnId;
            return ref !== null && canStop && hold.reason === "unowned_turn" && turnId
              ? Dialog.confirm({
                  title: hold.title,
                  message: `${hold.description} ${HELD_TURN_STOP_NOTE}`,
                  cancelText: "Keep waiting",
                  confirmText: "Stop that turn",
                  destructive: true,
                  onConfirm: () => void stop(ref, turnId),
                })
              : Dialog.alert(hold.title, hold.description);
          },
        };
  return { runStop, startHold };
}
export function goalFloatingStatus(
  goal: Parameters<typeof presentProviderGoal>[0],
  working = false,
): FloatingWorkingStatus {
  const display = presentProviderGoal(goal, working);
  const label = display.usage === null ? display.title : `${display.title} · ${display.usage}`;
  return {
    kind: "goal",
    label,
    accessibilityLabel: `${label}: ${display.objective}`,
  };
}

export function piExtensionStatus(statuses: OrchestrationV2ProviderSession["extensionStatuses"]) {
  return statuses?.length
    ? {
        label: `Pi · ${statuses.map((status) => status.text).join(" · ")}`,
        onPress: () => Dialog.alert("Pi", statuses.map((status) => status.text).join("\n\n")),
      }
    : null;
}
export function piExtensionForControl(
  status: FloatingWorkingStatus | null,
  extension: ReturnType<typeof piExtensionStatus>,
) {
  return status !== null && ["working", "compacting", "goal", "background"].includes(status.kind)
    ? extension
    : null;
}

const PULL_REQUEST_WATCH_TASK_PREFIX = "pull-request-watch:";
const PULL_REQUEST_WATCH_LABEL_PATTERN = /^Watching pull request (#\d+)$/i;
export const MIN_CAPSULE_BACKGROUND_LABEL_WIDTH = 96;

export function isPullRequestWatchTaskId(taskId: string): boolean {
  return taskId.startsWith(PULL_REQUEST_WATCH_TASK_PREFIX);
}

/**
 * Combines explicit pending background tasks with active explicit PR watches
 * on the thread shell when the thread itself is not running.
 */
export function collectPendingBackgroundTasks(
  pendingBackgroundTasks: ReadonlyArray<OrchestrationV2PendingBackgroundTask>,
  pullRequests: ReadonlyArray<ThreadPullRequestLink> | undefined,
  activeThreadBusy: boolean,
): ReadonlyArray<OrchestrationV2PendingBackgroundTask> {
  if (activeThreadBusy || !pullRequests || pullRequests.length === 0) {
    return pendingBackgroundTasks;
  }
  const seen = new Set(pendingBackgroundTasks.map((task) => task.taskId));
  const extras: Array<OrchestrationV2PendingBackgroundTask> = [];
  for (const link of pullRequests) {
    if (
      link.watch === undefined ||
      link.watch.automatic === true ||
      link.source === "stack-dismissed" ||
      link.snapshot?.state === "merged" ||
      link.snapshot?.state === "closed"
    ) {
      continue;
    }
    const taskId = `${PULL_REQUEST_WATCH_TASK_PREFIX}${link.host.toLowerCase()}/${link.repository.toLowerCase()}#${link.number}`;
    if (seen.has(taskId)) continue;
    seen.add(taskId);
    const waitingForChecks = link.watch.checksPending !== false;
    const waitingForReview = link.snapshot?.reviewDecision === "review-required";
    const description = waitingForChecks
      ? `PR #${link.number} checks`
      : waitingForReview
        ? `PR #${link.number} review`
        : `PR #${link.number}`;
    extras.push({
      taskId,
      kind: "monitor",
      description,
      ...(waitingForChecks || waitingForReview ? { awaited: true as const } : {}),
    });
  }
  return extras.length === 0 ? pendingBackgroundTasks : [...pendingBackgroundTasks, ...extras];
}

function compactBackgroundItemLabel(item: PendingBackgroundWorkItem): string {
  const prWatchMatch = PULL_REQUEST_WATCH_LABEL_PATTERN.exec(item.label);
  if (prWatchMatch !== null) {
    return `PR ${prWatchMatch[1]}`;
  }
  return item.label;
}

function primaryBackgroundWorkItem(
  items: ReadonlyArray<PendingBackgroundWorkItem>,
): PendingBackgroundWorkItem | null {
  const subagent = items.find((item) => item.kind === "subagent");
  if (subagent !== undefined) return subagent;
  const prWatch = items.find((item) => isPullRequestWatchTaskId(item.taskId));
  if (prWatch !== undefined) return prWatch;
  return items[0] ?? null;
}

export function backgroundFloatingStatus(input: {
  readonly presentation: PendingBackgroundWorkPresentation;
  readonly canOperateThread: boolean;
  readonly stopping: boolean;
  readonly onOpen: () => void;
  readonly onStop: () => void;
}): Extract<FloatingWorkingStatus, { readonly kind: "background" }> {
  const { presentation } = input;
  const primary = primaryBackgroundWorkItem(presentation.items);
  const primaryLabel = primary !== null ? compactBackgroundItemLabel(primary) : null;
  const unnamed =
    primary !== null &&
    primaryLabel !== null &&
    (primaryLabel === primary.kind ||
      (primary.kind === "background_task" && primaryLabel === "background task"));
  const prefix = presentation.waiting ? "Waiting" : "Running";
  const extraCount = Math.max(0, presentation.items.length - 1);
  const label =
    primary === null || primaryLabel === null || unnamed
      ? presentation.title
      : extraCount > 0
        ? `${prefix} · ${primaryLabel} +${extraCount}`
        : `${prefix} · ${primaryLabel}`;
  // Waiting uses an hourglass: the agents chip beside it already carries the people icon.
  const icon: "hourglass" | "eye" | "terminal" =
    primary !== null && isPullRequestWatchTaskId(primary.taskId)
      ? "eye"
      : presentation.waiting
        ? "hourglass"
        : "terminal";
  const accessibilityLabel = `${presentation.title}: ${presentation.items.map((item) => item.label).join(", ")}`;
  return {
    kind: "background",
    label,
    icon,
    accessibilityLabel,
    onPress: input.onOpen,
    action: {
      label: input.stopping ? "Stopping..." : "Stop",
      accessibilityLabel: "Stop background work",
      disabled: !input.canOperateThread || input.stopping,
      onPress: input.onStop,
    },
  };
}

/**
 * Resolves which thread IDs Stop must interrupt for pending background work.
 * On GOAT 2, `stop_thread` on a `Phase::Idle` parent holds the parent's queue
 * (`core/actor.rs:7447-7449`) without cascading to running children, so an idle
 * parent waiting on active children must interrupt every active child thread
 * AND the parent itself.
 */
export function backgroundStopThreadIds(
  parentThreadId: ThreadId,
  tasks: ReadonlyArray<OrchestrationV2PendingBackgroundTask>,
  activeThreadBusy: boolean,
): ReadonlyArray<ThreadId> {
  if (activeThreadBusy || tasks.length === 0) {
    return [parentThreadId];
  }
  const childIds: Array<ThreadId> = [];
  const seen = new Set<ThreadId>([parentThreadId]);
  for (const task of tasks) {
    if (task.kind === "subagent" && task.childThreadId !== undefined) {
      if (!seen.has(task.childThreadId)) {
        seen.add(task.childThreadId);
        childIds.push(task.childThreadId);
      }
    }
  }
  return [...childIds, parentThreadId];
}

export interface BackgroundStopTargetOutcome<TResult extends { readonly _tag: string }> {
  readonly threadId: ThreadId;
  readonly label: string;
  readonly result: TResult;
}

export function formatBackgroundStopSummary<TResult extends { readonly _tag: string }>(input: {
  readonly outcomes: ReadonlyArray<BackgroundStopTargetOutcome<TResult>>;
  readonly isInterrupted: (result: TResult) => boolean;
  readonly formatFailure?: (result: TResult) => string;
}): string | null {
  const failures = input.outcomes.filter(
    (entry) => entry.result._tag === "Failure" && !input.isInterrupted(entry.result),
  );
  if (failures.length === 0) return null;
  if (input.outcomes.length <= 1) {
    return input.formatFailure ? input.formatFailure(failures[0]!.result) : null;
  }
  const stoppedCount = input.outcomes.filter((entry) => entry.result._tag !== "Failure").length;
  const failedList = failures
    .map((entry) => {
      const detail = input.formatFailure?.(entry.result)?.trim();
      return detail ? `${entry.label}: ${detail}` : entry.label;
    })
    .join("; ");
  return stoppedCount > 0
    ? `Stopped ${stoppedCount} of ${input.outcomes.length}; could not stop ${failedList}`
    : `Could not stop ${failedList}`;
}

export async function stopBackgroundWorkTargets<
  TResult extends { readonly _tag: string },
>(input: {
  readonly environmentId: EnvironmentId;
  readonly parentThreadId: ThreadId;
  readonly tasks: ReadonlyArray<OrchestrationV2PendingBackgroundTask>;
  readonly activeThreadBusy: boolean;
  readonly interruptThreadTurn: (target: {
    readonly environmentId: EnvironmentId;
    readonly input: { readonly threadId: ThreadId };
  }) => Promise<TResult>;
  readonly isInterrupted: (result: TResult) => boolean;
  readonly formatFailure?: (result: TResult) => string;
  readonly delegateChildStopToParent?: boolean | undefined;
}): Promise<TResult & { readonly targetSummary?: string }> {
  const targetIds =
    input.delegateChildStopToParent === true
      ? [input.parentThreadId]
      : backgroundStopThreadIds(
          input.parentThreadId,
          input.tasks,
          input.activeThreadBusy,
        );
  const labelByThreadId = new Map<ThreadId, string>([[input.parentThreadId, "this thread"]]);
  for (const task of input.tasks) {
    if (task.kind === "subagent" && task.childThreadId !== undefined) {
      labelByThreadId.set(
        task.childThreadId,
        task.description?.trim() || String(task.childThreadId),
      );
    }
  }
  const results = await Promise.all(
    targetIds.map((threadId) =>
      input.interruptThreadTurn({
        environmentId: input.environmentId,
        input: { threadId },
      }),
    ),
  );
  const outcomes: Array<BackgroundStopTargetOutcome<TResult>> = targetIds.map((threadId, idx) => ({
    threadId,
    label: labelByThreadId.get(threadId) ?? String(threadId),
    result: results[idx]!,
  }));
  const failure = outcomes.find(
    (entry) => entry.result._tag === "Failure" && !input.isInterrupted(entry.result),
  )?.result;
  if (failure !== undefined) {
    if (input.delegateChildStopToParent === true) {
      return failure;
    }
    const targetSummary = formatBackgroundStopSummary({
      outcomes,
      isInterrupted: input.isInterrupted,
      formatFailure: input.formatFailure,
    });
    return targetSummary !== null ? { ...failure, targetSummary } : failure;
  }
  return (
    results[0] ??
    (await input.interruptThreadTurn({
      environmentId: input.environmentId,
      input: { threadId: input.parentThreadId },
    }))
  );
}

export function canFitBackgroundWorkInCapsule(input: {
  readonly availableWidth: number;
  readonly showScrollToEnd: boolean;
  readonly agents: SubagentPillSegment | null;
  readonly queuedCount: number;
  readonly devicePreviewCount: number;
  readonly browserTabCount: number;
  readonly stopping: boolean;
  readonly extensionLabel?: string | null;
}): boolean {
  const scrollButtonReserve = input.showScrollToEnd ? 44 + 32 : 16;
  // Stop is a pill button (px-3 inside a 44pt target, 4pt trailing inset): "Stop" ~62pt, "Stopping..." ~96pt.
  const stopReserve = input.stopping ? 96 : 62;
  const agentsReserve =
    input.agents === null ? 0 : 40 + Math.ceil(input.agents.label.length * 7);
  const queueReserve =
    input.queuedCount > 0 ? 44 + Math.ceil(`${input.queuedCount} queued`.length * 6.5) : 0;
  const previewReserve =
    (input.devicePreviewCount > 0 ? 44 : 0) + (input.browserTabCount > 0 ? 44 : 0);
  const extensionReserve =
    input.extensionLabel && input.extensionLabel.length > 0
      ? Math.min(input.availableWidth * 0.5, 24 + Math.ceil(input.extensionLabel.length * 6.5))
      : 0;
  const remaining =
    input.availableWidth -
    scrollButtonReserve -
    stopReserve -
    agentsReserve -
    queueReserve -
    previewReserve -
    extensionReserve;
  return remaining >= MIN_CAPSULE_BACKGROUND_LABEL_WIDTH;
}

/**
 * Decides whether pending background work rides inside the single floating capsule
 * or falls back to the separate card when the phone width cannot fit the label.
 * Guarantees at most one Stop action and prevents stacked status rows.
 */
export function resolveComposerBackgroundPlacement(input: {
  readonly baseStatus: FloatingWorkingStatus | null;
  readonly suppressed: boolean;
  readonly pendingBackgroundTasks: ReadonlyArray<OrchestrationV2PendingBackgroundTask>;
  readonly pullRequests?: ReadonlyArray<ThreadPullRequestLink> | undefined;
  readonly activeThreadBusy: boolean;
  readonly canOperateThread: boolean;
  readonly stopping: boolean;
  readonly availableWidth: number;
  readonly showScrollToEnd: boolean;
  readonly agents: SubagentPillSegment | null;
  readonly queuedCount: number;
  readonly devicePreviewCount: number;
  readonly browserTabCount: number;
  readonly extensionLabel?: string | null;
  readonly onOpenBackgroundWork: () => void;
  readonly onStopBackgroundWork: () => void;
}): {
  readonly floatingStatus: FloatingWorkingStatus | null;
  readonly cardBackgroundTasks: ReadonlyArray<OrchestrationV2PendingBackgroundTask>;
  readonly effectiveBackgroundTasks: ReadonlyArray<OrchestrationV2PendingBackgroundTask>;
} {
  const effectiveBackgroundTasks = collectPendingBackgroundTasks(
    input.pendingBackgroundTasks,
    input.pullRequests,
    input.activeThreadBusy,
  );
  const presentation = input.suppressed
    ? null
    : presentPendingBackgroundWork(effectiveBackgroundTasks);
  if (presentation === null) {
    return {
      floatingStatus: input.baseStatus,
      cardBackgroundTasks: [],
      effectiveBackgroundTasks,
    };
  }
  const canPreemptBase = input.baseStatus === null || input.baseStatus.kind === "extension";
  if (!canPreemptBase) {
    return {
      floatingStatus: input.baseStatus,
      cardBackgroundTasks: [],
      effectiveBackgroundTasks,
    };
  }
  const extensionLabel =
    input.extensionLabel ?? (input.baseStatus?.kind === "extension" ? input.baseStatus.label : null);
  if (
    canFitBackgroundWorkInCapsule({
      availableWidth: input.availableWidth,
      showScrollToEnd: input.showScrollToEnd,
      agents: input.agents,
      queuedCount: input.queuedCount,
      devicePreviewCount: input.devicePreviewCount,
      browserTabCount: input.browserTabCount,
      stopping: input.stopping,
      extensionLabel,
    })
  ) {
    return {
      floatingStatus: backgroundFloatingStatus({
        presentation,
        canOperateThread: input.canOperateThread,
        stopping: input.stopping,
        onOpen: input.onOpenBackgroundWork,
        onStop: input.onStopBackgroundWork,
      }),
      cardBackgroundTasks: [],
      effectiveBackgroundTasks,
    };
  }
  return {
    floatingStatus: input.baseStatus,
    cardBackgroundTasks: effectiveBackgroundTasks,
    effectiveBackgroundTasks,
  };
}

export { connectionFloatingStatus } from "./connection-floating-status";
