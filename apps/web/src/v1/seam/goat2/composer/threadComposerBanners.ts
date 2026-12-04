// Pure derivation helpers mapping GOAT 2 host cards, logs, running items, and agents
// onto GOAT 1's ComposerBannerStack, ThreadActivityBanners, and ComposerTasksBadge inputs.
// Adapted from GOAT 1 ChatView.tsx:1027-1052, ChatView.logic.ts:833-880, and
// packages/v1/client-runtime/src/goat2/shellProjection.ts:82-157 (@916b5ccc1b2).
import {
  EnvironmentId,
  RunId,
  ThreadId,
  type OrchestrationV2PendingBackgroundTask,
  type OrchestrationV2ProviderGoal,
} from "@goat/contracts";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";
import type { RunStartHoldPresentation } from "@goat/client-runtime/state/thread-execution";
import {
  isKnownTurnItem,
  type LogLine,
  type PlanStep,
  type StopAgentTarget,
  type ThreadCard,
  type TurnItem,
} from "@goat2/contracts-rs";
import type { AgentEntry } from "../../../../agents/model.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import type {
  ComposerTaskStep,
  ComposerTasksProgress,
} from "../../../components/chat/ComposerTasksBadge";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { backgroundWorkHoldsCompletion } from "@goat/shared/orchestrationV2PendingBackgroundWork";

export interface DerivedComposerTasks {
  readonly progress: ComposerTasksProgress;
  readonly steps: ReadonlyArray<ComposerTaskStep>;
}

function normalizeTaskStatus(status: string): ComposerTaskStep["status"] {
  const lowered = status.toLowerCase();
  if (lowered === "completed" || lowered === "done") return "completed";
  if (lowered === "running" || lowered === "in_progress" || lowered === "inprogress") {
    return "inProgress";
  }
  return "pending";
}

function mapTodoSteps(steps: ReadonlyArray<PlanStep>): ComposerTaskStep[] {
  const mapped: ComposerTaskStep[] = [];
  for (const step of steps) {
    const text = step.text.trim();
    if (text.length === 0) continue;
    mapped.push({
      step: text,
      status: normalizeTaskStatus(step.status),
      ...(step.durationMs !== undefined ? { durationMs: step.durationMs } : {}),
    });
  }
  return mapped;
}

/**
 * Derives GOAT 1 ComposerTasksProgress + ComposerTaskStep[] strictly from todo_list items
 * (matching GOAT 1 session-logic.ts:265-322 and ChatView.tsx:1027-1052).
 */
export function deriveComposerTasksPresentation(
  lines: ReadonlyArray<LogLine> | null | undefined,
  running: Readonly<Record<string, TurnItem>> | null | undefined,
  isRunning: boolean,
): DerivedComposerTasks | null {
  let latestSteps: ReadonlyArray<ComposerTaskStep> = [];

  const extractSteps = (item: TurnItem): ReadonlyArray<ComposerTaskStep> | null => {
    if (!isKnownTurnItem(item) || item.type !== "todo_list") return null;
    const mapped = mapTodoSteps(item.steps);
    return mapped.length > 0 ? mapped : null;
  };

  if (lines) {
    for (const line of lines) {
      if (line.type === "item.completed") {
        const next = extractSteps(line.item);
        if (next) latestSteps = next;
      }
    }
  }
  if (running) {
    const runningItems = Object.values(running).sort((a, b) => a.ordinal - b.ordinal);
    for (const item of runningItems) {
      const next = extractSteps(item);
      if (next) latestSteps = next;
    }
  }

  if (latestSteps.length === 0) return null;
  const completedSteps = latestSteps.filter((step) => step.status === "completed").length;
  if (!isRunning && completedSteps === latestSteps.length) return null;

  const active =
    latestSteps.find((step) => step.status === "inProgress") ??
    latestSteps.find((step) => step.status === "pending") ??
    latestSteps[latestSteps.length - 1];
  if (!active) return null;

  return {
    progress: {
      step: active.step,
      completedSteps,
      totalSteps: latestSteps.length,
      live: isRunning,
    },
    steps: latestSteps,
  };
}

function isActiveBackgroundChildCard(child: ThreadCard): boolean {
  if (child.archivedAt !== null || child.fenced !== undefined) return false;
  return (
    child.activeRunId !== undefined && child.activeRunId !== null ||
    child.status === "running" ||
    child.status === "queued" ||
    child.status === "needs_you"
  );
}

function isDirectOrDelegatedChild(child: ThreadCard, parentThreadId: string): boolean {
  if (child.id === parentThreadId) return false;
  if (child.parent?.threadId === parentThreadId) return true;
  return (
    child.launchedBy?.threadId === parentThreadId &&
    child.launchedBy.via === "delegate_task"
  );
}

/**
 * Derives GOAT 1 pending background work tasks for an idle parent thread:
 * active direct/delegated child threads, active provider-native subagents,
 * and any lingering background command/tool items.
 * Hidden while the parent itself has an active run (matching GOAT 1).
 */
export function derivePendingBackgroundWorkTasks(input: {
  readonly parentThreadId: string;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly agents?: ReadonlyArray<AgentEntry>;
  readonly runningItems?: Readonly<Record<string, TurnItem>> | null;
  readonly isParentRunning: boolean;
  readonly fenced: boolean;
}): ReadonlyArray<OrchestrationV2PendingBackgroundTask> {
  if (input.isParentRunning || input.fenced) return [];

  const tasks: OrchestrationV2PendingBackgroundTask[] = [];
  const seenChildIds = new Set<string>();

  const childCards = Object.values(input.cards)
    .filter(
      (candidate) =>
        isDirectOrDelegatedChild(candidate, input.parentThreadId) &&
        isActiveBackgroundChildCard(candidate),
    )
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt));

  for (const child of childCards) {
    const key = threadKey(child.id, child.machine);
    seenChildIds.add(child.id);
    seenChildIds.add(key);
    tasks.push({
      taskId: key,
      kind: "subagent",
      description: child.title.trim() || "Subagent",
      childThreadId: ThreadId.make(key),
      ...(child.activeRunStartedAt ? { startedAt: child.activeRunStartedAt } : {}),
    });
  }

  if (input.agents) {
    for (const agent of input.agents) {
      if (agent.lifecycle !== "running" && agent.lifecycle !== "queued") continue;
      const agentChildId = agent.viewThreadId ?? agent.childThreadId;
      if (agentChildId && seenChildIds.has(agentChildId)) continue;
      if (agent.childThreadId && seenChildIds.has(agent.childThreadId)) continue;
      const label = agent.title?.trim() || agent.task?.trim() || "Subagent";
      tasks.push({
        taskId: agent.key,
        kind: "subagent",
        description: label,
        ...(agentChildId ? { childThreadId: ThreadId.make(agentChildId) } : {}),
        ...(agent.createdAt !== null ? { startedAt: new Date(agent.createdAt).toISOString() } : {}),
      });
    }
  }

  if (input.runningItems) {
    const runningList = Object.values(input.runningItems).sort((a, b) => a.ordinal - b.ordinal);
    for (const item of runningList) {
      if (!isKnownTurnItem(item)) continue;
      if (item.status !== "running" && item.status !== "waiting") continue;
      if (item.type === "command_execution") {
        const command = typeof item.input === "string" && item.input.trim().length > 0 ? item.input.trim() : undefined;
        const description = item.title?.trim() || command;
        tasks.push({
          taskId: item.id,
          kind: "command",
          ...(description ? { description } : {}),
          ...(command ? { command } : {}),
          ...(item.startedAt ? { startedAt: item.startedAt } : {}),
        });
      } else if (item.type === "dynamic_tool") {
        const description = item.title?.trim() || item.toolSummary?.trim() || item.toolName?.trim();
        tasks.push({
          taskId: item.id,
          kind: "background_task",
          ...(description ? { description } : {}),
          ...(item.startedAt ? { startedAt: item.startedAt } : {}),
        });
      }
    }
  }

  return tasks;
}

/** Whether provider work an idle turn left running still holds the turn open (P0 "A running thread looks finished"):
 * GOAT 1 lists such a thread as waiting (threadListView.ts:238-240) and keeps its working row, and stops it from the
 * background-work banner (useThreadLifecycle.tsx:451-500 @ 916b5ccc1b2). Same tasks as that banner; subagents and
 * background tasks hold, commands and monitors only when awaited (backgroundWorkHoldsCompletion). */
export function pendingBackgroundWorkHoldsTurn(input: Parameters<typeof derivePendingBackgroundWorkTasks>[0]): boolean {
  return backgroundWorkHoldsCompletion(derivePendingBackgroundWorkTasks(input));
}

/**
 * Builds StopAgentTarget[] for stopping active direct child threads from the background-work banner. Ids are per
 * machine: a child counts only on its parent's machine (parentMachine for a thread on another machine, none for a
 * local one), and stop_agents then goes to that machine with the children's own ids.
 */
export function deriveStopAgentsTargetsForChildren(
  parentThreadId: string,
  cards: Readonly<Record<string, ThreadCard>>,
  parentMachine?: { readonly nodeId: string } | null,
): ReadonlyArray<StopAgentTarget> {
  const targets: StopAgentTarget[] = [];
  for (const child of Object.values(cards)) {
    if (child.parent?.threadId !== parentThreadId) continue;
    if ((child.machine?.nodeId ?? null) !== (parentMachine?.nodeId ?? null)) continue;
    if (!isActiveBackgroundChildCard(child)) continue;
    if (!child.activeRunId) continue;
    targets.push({
      kind: "thread",
      threadId: child.id,
      expectedRunId: child.activeRunId,
    });
  }
  return targets;
}

function cardNeedsUserInput(card: ThreadCard): boolean {
  if (card.archivedAt !== null || card.fenced !== undefined) return false;
  return (
    card.status === "needs_you" ||
    (card.needsYou !== undefined && card.needsYou !== null) ||
    (card.openAsks ?? 0) > 0
  );
}

function isChildOrLaunchedThread(card: ThreadCard, parentThreadId: string): boolean {
  if (card.id === parentThreadId) return false;
  return card.parent?.threadId === parentThreadId || card.launchedBy?.threadId === parentThreadId;
}

function isApprovalKind(kind: string | undefined): boolean {
  return kind === undefined || kind === "approval" || kind === "secret" || kind === "handoff";
}

export type ChildInputShellEntry = Pick<
  EnvironmentThreadShell,
  "id" | "environmentId" | "title" | "hasPendingApprovals"
>;

/**
 * Derives waiting child thread shells for GOAT 1's childInputBannerItem.
 * Supports local subagents, delegated remote tasks, launched threads, and agent entries.
 */
export function deriveChildInputShells(input: {
  readonly parentThreadId: string;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly agents?: ReadonlyArray<Pick<AgentEntry, "childThreadId" | "viewThreadId" | "title" | "needsYou">>;
}): ReadonlyArray<ChildInputShellEntry> {
  const entriesByKey = new Map<string, ChildInputShellEntry>();
  const envId = EnvironmentId.make(GOAT2_ENVIRONMENT_ID);

  const matchingCards = Object.values(input.cards)
    .filter((card) => isChildOrLaunchedThread(card, input.parentThreadId) && cardNeedsUserInput(card))
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt));

  for (const card of matchingCards) {
    const key = threadKey(card.id, card.machine);
    entriesByKey.set(key, {
      id: ThreadId.make(key),
      environmentId: envId,
      title: card.title.trim() || "Subagent thread",
      hasPendingApprovals: isApprovalKind(card.needsYou?.kind),
    });
  }

  if (input.agents) {
    for (const agent of input.agents) {
      if (!agent.needsYou) continue;
      const targetKey = agent.viewThreadId ?? agent.childThreadId;
      if (!targetKey || entriesByKey.has(targetKey)) continue;
      const card = input.cards[targetKey] ?? (agent.childThreadId ? input.cards[agent.childThreadId] : undefined);
      if (card && (card.archivedAt !== null || card.fenced !== undefined)) continue;
      entriesByKey.set(targetKey, {
        id: ThreadId.make(targetKey),
        environmentId: envId,
        title: card?.title.trim() || agent.title?.trim() || "Subagent thread",
        hasPendingApprovals: isApprovalKind(card?.needsYou?.kind),
      });
    }
  }

  return Array.from(entriesByKey.values());
}

const VALID_GOAL_STATUSES = new Set<OrchestrationV2ProviderGoal["status"]>([
  "active",
  "paused",
  "blocked",
  "usage_limited",
  "budget_limited",
  "complete",
]);

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parseProviderGoal(raw: unknown): OrchestrationV2ProviderGoal | null {
  if (!isRecord(raw)) return null;
  const objective = typeof raw.objective === "string" ? raw.objective.trim() : "";
  const status = raw.status;
  if (
    objective.length === 0 ||
    typeof status !== "string" ||
    !VALID_GOAL_STATUSES.has(status as OrchestrationV2ProviderGoal["status"])
  ) {
    return null;
  }
  const tokensUsed = typeof raw.tokensUsed === "number" && Number.isFinite(raw.tokensUsed) ? raw.tokensUsed : undefined;
  const tokenBudget =
    raw.tokenBudget === null
      ? null
      : typeof raw.tokenBudget === "number" && Number.isFinite(raw.tokenBudget)
        ? raw.tokenBudget
        : undefined;
  const timeUsedSeconds =
    typeof raw.timeUsedSeconds === "number" && Number.isFinite(raw.timeUsedSeconds)
      ? raw.timeUsedSeconds
      : undefined;
  const checks = typeof raw.checks === "number" && Number.isFinite(raw.checks) ? raw.checks : undefined;

  return {
    objective,
    status: status as OrchestrationV2ProviderGoal["status"],
    ...(tokensUsed !== undefined ? { tokensUsed } : {}),
    ...(tokenBudget !== undefined ? { tokenBudget } : {}),
    ...(timeUsedSeconds !== undefined ? { timeUsedSeconds } : {}),
    ...(checks !== undefined ? { checks } : {}),
  };
}

/**
 * Forward-compatible reader for a provider goal attached to a GOAT 2 card or fold.
 * Returns null until the host/engine emits goal state on the thread frame.
 */
export function extractThreadGoal(card: ThreadCard | null | undefined): OrchestrationV2ProviderGoal | null {
  if (!card || !isRecord(card)) return null;
  return parseProviderGoal(Reflect.get(card, "goal"));
}

/**
 * Forward-compatible reader for a Codex start hold attached to a GOAT 2 card.
 */
export function extractThreadStartHold(card: ThreadCard | null | undefined): RunStartHoldPresentation | null {
  if (!card || !isRecord(card)) return null;
  const raw = Reflect.get(card, "startHold");
  if (!isRecord(raw)) return null;
  const reason = raw.reason;
  const title = typeof raw.title === "string" ? raw.title : "";
  const description = typeof raw.description === "string" ? raw.description : "";
  const runId = typeof raw.runId === "string" && raw.runId.length > 0 ? raw.runId : null;
  if (
    runId === null ||
    title.length === 0 ||
    description.length === 0 ||
    (reason !== "unowned_turn" && reason !== "restart_survivor")
  ) {
    return null;
  }
  const nativeTurnId = typeof raw.nativeTurnId === "string" ? raw.nativeTurnId : undefined;
  return {
    runId: RunId.make(runId),
    reason,
    nativeTurnId,
    title,
    description,
  };
}

// Lifted verbatim from GOAT 1 ChatView.logic.ts:833-880 (@916b5ccc1b2).
export function branchMismatchKey(
  threadId: string | null,
  mismatch: { readonly threadBranch: string; readonly currentBranch: string } | null,
): string | null {
  if (!threadId || !mismatch) return null;
  return `${threadId}:${mismatch.threadBranch}:${mismatch.currentBranch}`;
}

export function shouldShowBranchMismatchBanner(input: {
  readonly hasMismatch: boolean;
  readonly isDismissed: boolean;
  readonly composerHasContent: boolean;
  readonly wasShownForCurrentMismatch: boolean;
}): boolean {
  if (!input.hasMismatch || input.isDismissed) return false;
  return input.composerHasContent || input.wasShownForCurrentMismatch;
}

const sessionDismissedBranchMismatchKeys = new Set<string>();

export function dismissBranchMismatchForSession(key: string): void {
  sessionDismissedBranchMismatchKeys.add(key);
}

export function isBranchMismatchDismissedForSession(key: string | null): boolean {
  return key !== null && sessionDismissedBranchMismatchKeys.has(key);
}

export function clearDismissedBranchMismatchesForTests(): void {
  sessionDismissedBranchMismatchKeys.clear();
}
