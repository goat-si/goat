import { isGoatBotTurn, type GoatBotActivity, type GoatBotWaitKind } from "@goat/client-runtime/goatBot";
import type {
  ChannelTaskChip,
  OrchestrationV2ProjectedTurnItem,
  OrchestrationV2ThreadProjection,
  OrchestrationV2ThreadShell,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";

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

type ProjectedItem = OrchestrationV2ProjectedTurnItem["item"];

function startedAtMillis(item: ProjectedItem): number | null {
  const at = item.startedAt ?? item.updatedAt ?? null;
  return at === null ? null : DateTime.toEpochMillis(at);
}

/** A tool started after `afterMillis` (any tool without it); the send call that delivered a result started before. */
function startedAfter(item: ProjectedItem, afterMillis: number | null | undefined): boolean {
  if (afterMillis == null) return true;
  const started = startedAtMillis(item);
  return started === null || started > afterMillis;
}

function hasRunningTool(
  items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
  startedAfterMillis?: number | null,
): boolean {
  for (const entry of items) {
    const { item } = entry;
    if (item.status === "running" && !NON_TOOL_ITEM_TYPES.has(item.type) && startedAfter(item, startedAfterMillis)) {
      return true;
    }
  }
  return false;
}

/**
 * When the active run already answered every message it carries (the projection marks the `goat_send_to_user`
 * result that does so `final_answer`, threadProjection.ts): that bubble's time, else null. A message steered in,
 * anything the bot says after it, or a tool started after it reopens the run; a follow-up still queued does not.
 */
export function mobileBotDeliveredResultAt(
  items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
  activeRunId: string | null,
): number | null {
  if (activeRunId === null) return null;
  let at: number | null = null;
  for (const { item, visibility } of items) {
    if (item.runId !== activeRunId) continue;
    if (item.type === "assistant_message") {
      // Only the projection's own result bubble (synthetic, from user.notified) says the run is answered; an
      // engine's final_answer message is the engine's word, not a delivered result.
      at =
        visibility === "synthetic" && !item.streaming && item.phase === "final_answer"
          ? (startedAtMillis(item) ?? at)
          : null;
      continue;
    }
    if (at === null) continue;
    if (item.type === "user_message") {
      if (item.status !== "pending" && item.inputIntent !== "queued_turn") at = null;
      continue;
    }
    if (!NON_TOOL_ITEM_TYPES.has(item.type) && startedAfter(item, at)) at = null;
  }
  return at;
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
  /** The active run's delivered result (mobileBotDeliveredResultAt): the answer is in, so no Thinking under it. */
  readonly resultDeliveredAt?: number | null;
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
    if (input.resultDeliveredAt != null) {
      // Only new work after the delivered result speaks; the model closing its turn does not.
      return hasRunningTool(input.visibleTurnItems, input.resultDeliveredAt)
        ? { kind: "phase", phase: "working", label: "Working" }
        : null;
    }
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
    resultDeliveredAt: mobileBotDeliveredResultAt(input.visibleTurnItems, projectionRun?.id ?? null),
  });
}
