import { isGoatBotTurn, type GoatBotActivity, type GoatBotWaitKind } from "@goat/client-runtime/goatBot";
import type {
  ChannelTaskChip,
  OrchestrationV2ProjectedTurnItem,
  OrchestrationV2ThreadProjection,
  OrchestrationV2ThreadShell,
} from "@goat/contracts";

import type { GoatBotKeptWork } from "./useKeptWhileOffline";

export type MobileBotLivePhase = "thinking" | "working" | "wrapping_up";

export type MobileBotLiveStatus =
  | {
      readonly kind: "phase";
      readonly phase: MobileBotLivePhase;
      readonly label: "Thinking" | "Working" | "Wrapping up";
    }
  | {
      readonly kind: "background";
      readonly count: number;
      readonly label: string;
    };

const ACTIVE_RUN_STATUSES = new Set(["preparing", "queued", "starting", "running"]);
const ACTIVE_TASK_STATUSES = new Set(["received", "dispatching", "running"]);
const NON_TOOL_ITEM_TYPES = new Set([
  "user_message",
  "assistant_message",
  "reasoning",
  "approval_request",
  "user_input_request",
  "notification",
  "run_interrupt_request",
  "run_interrupt_result",
]);

function hasRunningTool(items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>): boolean {
  for (const entry of items) {
    const { item } = entry;
    if (item.status === "running" && !NON_TOOL_ITEM_TYPES.has(item.type)) {
      return true;
    }
  }
  return false;
}

function hasWaitingRequestItem(items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>): boolean {
  for (const entry of items) {
    const { item } = entry;
    if (
      (item.type === "approval_request" || item.type === "user_input_request") &&
      (item.status === "waiting" || item.status === "running")
    ) {
      return true;
    }
  }
  return false;
}

export function deriveMobileBotLiveStatus(input: {
  readonly chatRunStatus: string | null;
  readonly hasPendingRequest: boolean;
  readonly turnsWaitingCount: number;
  readonly reading: boolean;
  readonly streamingReplyCount: number;
  readonly visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>;
  readonly activeBackgroundCount: number;
  readonly activityWait: GoatBotWaitKind | null;
}): MobileBotLiveStatus | null {
  // 1. Waiting on person (or usage-limit pause): stay quiet so the approval/question card speaks.
  if (
    input.hasPendingRequest ||
    input.turnsWaitingCount > 0 ||
    input.activityWait === "you" ||
    input.activityWait === "usage_limit" ||
    hasWaitingRequestItem(input.visibleTurnItems)
  ) {
    return null;
  }

  const hasActiveRun =
    (input.chatRunStatus !== null && ACTIVE_RUN_STATUSES.has(input.chatRunStatus)) ||
    input.streamingReplyCount > 0 ||
    input.reading;

  if (hasActiveRun) {
    // 4. Streaming / wrapping up.
    if (input.streamingReplyCount > 0) {
      return { kind: "phase", phase: "wrapping_up", label: "Wrapping up" };
    }
    // 3. Tool working (never expose raw tool names).
    if (hasRunningTool(input.visibleTurnItems)) {
      return { kind: "phase", phase: "working", label: "Working" };
    }
    // 2. Thinking (active run before tool or stream).
    return { kind: "phase", phase: "thinking", label: "Thinking" };
  }

  // 5. Idle with active background work.
  if (input.activeBackgroundCount > 0) {
    return {
      kind: "background",
      count: input.activeBackgroundCount,
      label: `Working · ${input.activeBackgroundCount}`,
    };
  }

  return null;
}

function countActiveBackgroundWork(
  keptWork: GoatBotKeptWork | null,
  taskChips: ReadonlyMap<string, ChannelTaskChip>,
): number {
  const activeIds = new Set<string>();
  if (keptWork !== null) {
    for (const row of keptWork.list.rows) {
      if (row.kind === "task" && ACTIVE_TASK_STATUSES.has(row.task.status)) {
        activeIds.add(row.task.taskId);
      }
    }
  }
  for (const chip of taskChips.values()) {
    if (!isGoatBotTurn(chip) && ACTIVE_TASK_STATUSES.has(chip.status)) {
      activeIds.add(chip.taskId);
    }
  }
  return activeIds.size;
}

export function deriveSessionLiveStatus(input: {
  readonly visible: boolean;
  readonly chatShell: { readonly source?: Pick<OrchestrationV2ThreadShell, "activityRunStatus" | "pendingRuntimeRequest"> | null } | null;
  readonly historyProjection: OrchestrationV2ThreadProjection | null;
  readonly visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>;
  readonly streamingReplyCount: number;
  readonly reading: boolean;
  readonly turnsWaitingCount: number;
  readonly keptWork: GoatBotKeptWork | null;
  readonly taskChips: ReadonlyMap<string, ChannelTaskChip>;
  readonly activity: GoatBotActivity | null;
}): MobileBotLiveStatus | null {
  if (!input.visible) return null;
  const projectionRun = input.historyProjection?.runs.findLast((run) =>
    ACTIVE_RUN_STATUSES.has(run.status),
  );
  const chatRunStatus =
    input.chatShell?.source?.activityRunStatus ?? projectionRun?.status ?? null;
  const pendingShellRequest = input.chatShell?.source?.pendingRuntimeRequest ?? null;
  const hasPendingRequest =
    (pendingShellRequest !== null &&
      pendingShellRequest.blocking !== false &&
      pendingShellRequest.kind !== "dynamic_tool_call") ||
    (input.historyProjection?.runtimeRequests.some((req) => req.status === "pending") ?? false);

  return deriveMobileBotLiveStatus({
    chatRunStatus,
    hasPendingRequest,
    turnsWaitingCount: input.turnsWaitingCount,
    reading: input.reading,
    streamingReplyCount: input.streamingReplyCount,
    visibleTurnItems: input.visibleTurnItems,
    activeBackgroundCount: countActiveBackgroundWork(input.keptWork, input.taskChips),
    activityWait: input.activity?.wait ?? null,
  });
}
