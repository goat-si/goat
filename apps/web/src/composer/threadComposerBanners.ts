import { webT } from "../i18n/index.ts";
// Pure derivation helpers mapping GOAT 2 host cards, logs, running items, and agents
// onto GOAT 1's ComposerBannerStack, ThreadActivityBanners, and ComposerTasksBadge inputs.
// Adapted from GOAT 1 ChatView.tsx:1027-1052, ChatView.logic.ts:833-880, and
// packages/client-runtime/src/goat2/shellProjection.ts:82-157 (@916b5ccc1b2).
import {
  EnvironmentId,
  RunId,
  ThreadId,
  type OrchestrationV2PendingBackgroundTask,
  type OrchestrationV2ProviderGoal,
} from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { RunStartHoldPresentation } from "@goat2/client/runtime/state/threadExecution";
import {
  isKnownTurnItem,
  type LogLine,
  type PlanStep,
  type StopAgentTarget,
  type ThreadCard,
  type TurnItem,
} from "@goat2/contracts-rs";
import type { AgentEntry } from "../agents/model.ts";
import {
  matchesThreadParent,
  resolveParentScope,
  resolveThreadOpenKey,
  threadKey,
  threadKeyParts,
} from "../host/threadIdentity.ts";
import type {
  ComposerTaskStep,
  ComposerTasksProgress,
} from "../components/chat/ComposerTasksBadge";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { backgroundWorkHoldsCompletion } from "@goat2/client/runtime/shared/orchestrationV2PendingBackgroundWork";
import { isRecord } from "~/lib/records.ts";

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

export type BannerProviderDriver = string | { readonly acpRegistry: { readonly agentId: string } };

export interface DeriveComposerTasksOptions {
  readonly activeRunId?: string | null | undefined;
  readonly providerDriver?: BannerProviderDriver | null | undefined;
  readonly currentProviderInstanceId?: string | null | undefined;
  readonly currentProviderThreadId?: string | null | undefined;
  readonly providers?:
    | ReadonlyArray<{ readonly instanceId: string; readonly driver: BannerProviderDriver }>
    | null
    | undefined;
}

function normalizeDriverKey(driver: BannerProviderDriver | null | undefined): string | null {
  if (typeof driver === "string") return driver;
  if (driver && typeof driver === "object" && "acpRegistry" in driver) {
    return "acpRegistry";
  }
  return null;
}

function resolveProviderDriverFromInstance(
  instanceId: string | null | undefined,
  providers?: ReadonlyArray<{ readonly instanceId: string; readonly driver: BannerProviderDriver }> | null,
): string | null {
  if (!instanceId) return null;
  const hit = normalizeDriverKey(providers?.find((p) => p.instanceId === instanceId)?.driver);
  if (hit) return hit;
  if (instanceId === "claudeAgent" || instanceId === "claude") return "claudeAgent";
  if (instanceId === "codex" || instanceId === "gemini") return instanceId;
  return null;
}

/**
 * Derives GOAT 1 ComposerTasksProgress + ComposerTaskStep[] strictly from todo_list items
 * (matching GOAT 1 session-logic.ts:265-332 and ChatView.tsx:1027-1052).
 * Settled unfinished todo_lists persist across turns for any provider that emits them
 * until completed, switched to another provider, or superseded by a newer session/run.
 */
export function deriveComposerTasksPresentation(
  lines: ReadonlyArray<LogLine> | null | undefined,
  running: Readonly<Record<string, TurnItem>> | null | undefined,
  isRunning: boolean,
  options?: DeriveComposerTasksOptions,
): DerivedComposerTasks | null {
  interface RunMeta {
    readonly instanceId: string | null;
    readonly driver: string | null;
    readonly providerThreadId: string | null;
  }

  let currentInstanceId: string | null = null;
  let lastSwitchIndex = -1;
  const runMetaByRunId = new Map<string, RunMeta>();
  let latestStartedRunId: string | null = null;
  interface CurrentTodo {
    readonly runId: string | null;
    readonly lineIndex: number;
    readonly planId: string;
    readonly steps: ReadonlyArray<ComposerTaskStep>;
  }
  let latestTodo: CurrentTodo | null = null;
  // A list written without steps is over (the agent emptied or removed it), and ends the shown one if it is the same.
  const readTodo = (
    current: CurrentTodo | null,
    item: TurnItem,
    runId: string | null,
    lineIndex: number,
  ): CurrentTodo | null => {
    if (!isKnownTurnItem(item) || item.type !== "todo_list") return current;
    const steps = mapTodoSteps(item.steps);
    if (steps.length > 0) return { runId, lineIndex, planId: item.planId, steps };
    return current?.planId === item.planId ? null : current;
  };

  if (lines) {
    for (let i = 0; i < lines.length; i += 1) {
      const line = lines[i];
      if (!line) continue;
      if (line.type === "thread.created") {
        currentInstanceId = line.engine.providerInstanceId;
      } else if (line.type === "checkpoint") {
        currentInstanceId = line.card.engine.providerInstanceId;
      } else if (line.type === "thread.changed") {
        const nextInst = line.providerInstanceId ?? line.modelSelection?.instanceId ?? null;
        if (nextInst && nextInst !== currentInstanceId) {
          currentInstanceId = nextInst;
          lastSwitchIndex = i;
        }
      } else if (line.type === "provider.switched") {
        if (line.providerInstanceId !== currentInstanceId || line.fromProviderInstanceId !== line.providerInstanceId) {
          lastSwitchIndex = i;
        }
        currentInstanceId = line.providerInstanceId;
      } else if (line.type === "run.started") {
        const inst = currentInstanceId ?? options?.currentProviderInstanceId ?? null;
        const driver =
          normalizeDriverKey(line.engineRef?.driver) ??
          resolveProviderDriverFromInstance(inst, options?.providers) ??
          (options?.currentProviderInstanceId && options.currentProviderInstanceId === inst
            ? normalizeDriverKey(options.providerDriver)
            : null);
        const providerThreadId = line.engineRef?.id ?? null;
        runMetaByRunId.set(line.runId, { instanceId: inst, driver, providerThreadId });
        latestStartedRunId = line.runId;
      } else if (line.type === "item.completed") {
        if (
          isKnownTurnItem(line.item) &&
          line.item.type === "handoff" &&
          line.item.toProviderInstanceId &&
          line.item.toProviderInstanceId !== currentInstanceId
        ) {
          currentInstanceId = line.item.toProviderInstanceId;
          lastSwitchIndex = i;
        }
        latestTodo = readTodo(latestTodo, line.item, line.runId, i);
      }
    }
  }

  if (running) {
    const runningItems = Object.values(running).sort((a, b) => a.ordinal - b.ordinal);
    for (const item of runningItems) {
      latestTodo = readTodo(latestTodo, item, options?.activeRunId ?? latestStartedRunId, Number.POSITIVE_INFINITY);
    }
  }

  if (!latestTodo || latestTodo.steps.length === 0) return null;
  const latestSteps = latestTodo.steps;
  const completedSteps = latestSteps.filter((step) => step.status === "completed").length;

  const effectiveActiveRunId = options?.activeRunId ?? (isRunning ? latestStartedRunId : null);
  const isActiveRunTodo =
    isRunning &&
    (latestTodo.lineIndex === Number.POSITIVE_INFINITY ||
      (effectiveActiveRunId !== null
        ? latestTodo.runId === effectiveActiveRunId
        : latestTodo.runId === latestStartedRunId || latestTodo.runId !== null));

  if (!isActiveRunTodo) {
    if (completedSteps === latestSteps.length) return null;
    const currentDriver =
      normalizeDriverKey(options?.providerDriver) ??
      resolveProviderDriverFromInstance(options?.currentProviderInstanceId ?? currentInstanceId, options?.providers);
    if (lastSwitchIndex > latestTodo.lineIndex) return null;

    const emittingRun = latestTodo.runId ? runMetaByRunId.get(latestTodo.runId) : undefined;
    if (emittingRun?.driver && currentDriver && emittingRun.driver !== currentDriver) return null;
    if (
      emittingRun?.instanceId &&
      options?.currentProviderInstanceId &&
      emittingRun.instanceId !== options.currentProviderInstanceId
    ) {
      return null;
    }
    if (latestStartedRunId && latestTodo.runId && latestStartedRunId !== latestTodo.runId) {
      const latestRun = runMetaByRunId.get(latestStartedRunId);
      if (emittingRun?.driver && latestRun?.driver && emittingRun.driver !== latestRun.driver) {
        return null;
      }
      if (
        emittingRun?.instanceId &&
        latestRun?.instanceId &&
        emittingRun.instanceId !== latestRun.instanceId
      ) {
        return null;
      }
      if (emittingRun?.providerThreadId && latestRun?.providerThreadId) {
        if (emittingRun.providerThreadId !== latestRun.providerThreadId) return null;
      } else {
        return null;
      }
    }
    if (
      emittingRun?.providerThreadId &&
      options?.currentProviderThreadId &&
      emittingRun.providerThreadId !== options.currentProviderThreadId
    ) {
      return null;
    }
  }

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

export function isDirectOrDelegatedChild(
  child: ThreadCard,
  parentThreadId: string,
  cards: Readonly<Record<string, ThreadCard>>,
  parentCard?: ThreadCard | null,
  localNodeId?: string | null,
): boolean {
  return matchesThreadParent(child, parentThreadId, cards, {
    parentCard,
    matchMode: "direct_or_delegated",
    localNodeId,
  });
}

/**
 * The store key an agent row opens (banners hand ThreadMode store keys, opened as they are): an app-owned agent's
 * viewThreadId (its threadKey), else its raw childThreadId placed on the parent thread's machine first, as a thread id
 * from that thread's surfaces resolves (resolveThreadOpenKey; a provider-native agent of a remote thread stays there).
 */
function agentThreadKey(
  agent: Pick<AgentEntry, "viewThreadId" | "childThreadId">,
  cards: Readonly<Record<string, ThreadCard>>,
  parentNodeId: string | null,
): string | undefined {
  if (agent.viewThreadId) return agent.viewThreadId;
  return agent.childThreadId ? resolveThreadOpenKey(cards, agent.childThreadId, parentNodeId).key : undefined;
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
  readonly parentCard?: ThreadCard | null | undefined;
  readonly agents?: ReadonlyArray<AgentEntry>;
  readonly runningItems?: Readonly<Record<string, TurnItem>> | null;
  readonly isParentRunning: boolean;
  readonly fenced: boolean;
  /** This machine's node id (useLocalNodeId): a task another machine delegated never counts for a same-id thread here. */
  readonly localNodeId?: string | null | undefined;
}): ReadonlyArray<OrchestrationV2PendingBackgroundTask> {
  if (input.isParentRunning || input.fenced) return [];

  const tasks: OrchestrationV2PendingBackgroundTask[] = [];
  const seenChildIds = new Set<string>();
  const childCards = Object.values(input.cards)
    .filter(
      (candidate) =>
        isDirectOrDelegatedChild(
          candidate,
          input.parentThreadId,
          input.cards,
          input.parentCard,
          input.localNodeId,
        ) && isActiveBackgroundChildCard(candidate),
    )
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt));

  for (const child of childCards) {
    const key = threadKey(child.id, child.machine);
    seenChildIds.add(child.id);
    seenChildIds.add(key);
    tasks.push({
      taskId: key,
      kind: "subagent",
      description: child.title.trim() || webT("chat.subagent"),
      childThreadId: ThreadId.make(key),
      ...(child.activeRunStartedAt ? { startedAt: child.activeRunStartedAt } : {}),
    });
  }

  if (input.agents) {
    const parentNodeId = resolveParentScope(input.parentThreadId, input.cards, input.parentCard).nodeId;
    for (const agent of input.agents) {
      if (agent.lifecycle !== "running" && agent.lifecycle !== "queued") continue;
      // A workflow counts once, without its agents.
      if (agent.workflowKey !== undefined) continue;
      const agentChildId = agentThreadKey(agent, input.cards, parentNodeId);
      if (agentChildId && seenChildIds.has(agentChildId)) continue;
      if (agent.childThreadId && seenChildIds.has(agent.childThreadId)) continue;
      const label = agent.title?.trim() || agent.task?.trim() || webT("chat.subagent");
      tasks.push({
        taskId: agent.key,
        kind: agent.isWorkflow ? "workflow" : "subagent",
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

  if (input.parentCard?.activeBackgroundProcesses) {
    for (const proc of input.parentCard.activeBackgroundProcesses) {
      tasks.push({
        taskId: proc.processId,
        kind: proc.mode === "monitor" ? "monitor" : "command",
        description: proc.label,
        startedAt: proc.startedAt,
        awaited: true,
      });
    }
  }

  return tasks;
}

/** Whether open requests include a blocking ask that pauses the thread (excludes usage_limit and non-blocking async asks). */
export function hasBlockingOpenRequest(
  openRequests: ReadonlyArray<{ readonly kind: string; readonly responseMode?: string | null | undefined }>,
): boolean {
  return openRequests.some(
    (request) => request.kind !== "usage_limit" && request.responseMode !== "async",
  );
}

/** Whether provider work an idle turn left running still holds the turn open: GOAT 1 lists such a thread as waiting
 * (threadListView.ts:238-240), parks its runtime at idle so the timeline shows no live row (models.ts:252-266), and
 * stops it from the background-work banner (useThreadLifecycle.tsx:451-500 @ 916b5ccc1b2). Same tasks as that banner;
 * subagents and background tasks hold, commands and monitors only when awaited (backgroundWorkHoldsCompletion). */
export function pendingBackgroundWorkHoldsTurn(input: Parameters<typeof derivePendingBackgroundWorkTasks>[0]): boolean {
  return backgroundWorkHoldsCompletion(derivePendingBackgroundWorkTasks(input));
}

/**
 * Builds StopAgentTarget[] for stopping active direct child threads from the background-work banner. Ids are per
 * machine: a child counts only on its parent's machine (`parentScope` card or machine ref, none for a local parent),
 * and `stop_agents` then goes to that machine with the children's own ids.
 */
export function deriveStopAgentsTargetsForChildren(
  parentThreadId: string,
  cards: Readonly<Record<string, ThreadCard>>,
  parentScopeInput?: ThreadCard | { readonly nodeId: string } | null,
): ReadonlyArray<StopAgentTarget> {
  const parentScope =
    parentScopeInput != null && "nodeId" in parentScopeInput
      ? { rawId: threadKeyParts(parentThreadId)?.threadId ?? parentThreadId, nodeId: parentScopeInput.nodeId }
      : resolveParentScope(parentThreadId, cards, parentScopeInput);
  const targets: StopAgentTarget[] = [];
  for (const child of Object.values(cards)) {
    if (child.parent?.threadId !== parentScope.rawId) continue;
    if ((child.machine?.nodeId ?? null) !== parentScope.nodeId) continue;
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

/** Collects active pending child cards not covered by same-machine `stop_agents` (cross-machine delegated children or children without an activeRunId). */
export function deriveRemoteBackgroundStopCards(
  parentThreadId: string,
  cards: Readonly<Record<string, ThreadCard>>,
  parentCard?: ThreadCard | null,
  localNodeId?: string | null,
): ReadonlyArray<ThreadCard> {
  const parentScope = resolveParentScope(parentThreadId, cards, parentCard);
  return Object.values(cards)
    .filter((child) => {
      if (!isDirectOrDelegatedChild(child, parentThreadId, cards, parentCard, localNodeId)) return false;
      if (!isActiveBackgroundChildCard(child)) return false;
      const sameMachineDirectWithRun =
        child.parent?.threadId === parentScope.rawId &&
        (child.machine?.nodeId ?? null) === parentScope.nodeId &&
        Boolean(child.activeRunId);
      return !sameMachineDirectWithRun;
    })
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt));
}

export async function stopParentBackgroundWork(input: {
  readonly parentCard: ThreadCard;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  /** This machine's node id: a task another machine delegated from a same-id thread is never stopped from here. */
  readonly localNodeId?: string | null | undefined;
  readonly run: (
    frame:
      | { readonly type: "stop_agents"; readonly threadId: string; readonly targets: StopAgentTarget[]; readonly machine?: import("@goat2/contracts-rs").MachineRef }
      | { readonly type: "stop_thread"; readonly threadId: string; readonly machine?: import("@goat2/contracts-rs").MachineRef },
  ) => Promise<unknown>;
}): Promise<void> {
  const parentKey = threadKey(input.parentCard.id, input.parentCard.machine);
  const sameMachineTargets = deriveStopAgentsTargetsForChildren(parentKey, input.cards, input.parentCard);
  const otherChildren = deriveRemoteBackgroundStopCards(parentKey, input.cards, input.parentCard, input.localNodeId);
  const hasParentProcesses = (input.parentCard.activeBackgroundProcesses?.length ?? 0) > 0;
  if (sameMachineTargets.length === 0 && otherChildren.length === 0) {
    await input.run({
      type: "stop_thread",
      threadId: input.parentCard.id,
      ...(input.parentCard.machine ? { machine: input.parentCard.machine } : {}),
    });
    return;
  }
  if (sameMachineTargets.length > 0) {
    await input.run({
      type: "stop_agents",
      threadId: input.parentCard.id,
      targets: [...sameMachineTargets],
      ...(input.parentCard.machine ? { machine: input.parentCard.machine } : {}),
    });
  }
  for (const child of otherChildren) {
    await input.run({
      type: "stop_thread",
      threadId: child.id,
      ...(child.machine ? { machine: child.machine } : {}),
    });
  }
  if (hasParentProcesses) {
    await input.run({
      type: "stop_thread",
      threadId: input.parentCard.id,
      ...(input.parentCard.machine ? { machine: input.parentCard.machine } : {}),
    });
  }
}

function cardNeedsUserInput(card: ThreadCard): boolean {
  if (card.archivedAt !== null || card.fenced !== undefined) return false;
  return (
    card.status === "needs_you" ||
    (card.needsYou !== undefined && card.needsYou !== null) ||
    (card.openAsks ?? 0) > 0
  );
}

function isChildOrLaunchedThread(
  card: ThreadCard,
  parentThreadId: string,
  cards: Readonly<Record<string, ThreadCard>>,
  parentCard?: ThreadCard | null,
  localNodeId?: string | null,
): boolean {
  return matchesThreadParent(card, parentThreadId, cards, {
    parentCard,
    matchMode: "any",
    localNodeId,
  });
}

function isApprovalKind(kind: string | undefined): boolean {
  return kind === undefined || kind === "approval" || kind === "secret" || kind === "handoff";
}

export type ChildInputShellEntry = Pick<
  EnvironmentThreadShell,
  "id" | "environmentId" | "title" | "hasPendingApprovals"
> & {
  /** The child asks for a password, a key or a code, so the parent says so instead of "approval". */
  readonly needsSecret?: boolean;
};

/**
 * Derives waiting child thread shells for GOAT 1's childInputBannerItem.
 * Supports local subagents, delegated remote tasks, launched threads, and agent entries.
 */
export function deriveChildInputShells(input: {
  readonly parentThreadId: string;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly parentCard?: ThreadCard | null | undefined;
  readonly agents?: ReadonlyArray<Pick<AgentEntry, "childThreadId" | "viewThreadId" | "title" | "needsYou">>;
  /** As derivePendingBackgroundWorkTasks. */
  readonly localNodeId?: string | null | undefined;
}): ReadonlyArray<ChildInputShellEntry> {
  const entriesByKey = new Map<string, ChildInputShellEntry>();
  const envId = EnvironmentId.make(GOAT2_ENVIRONMENT_ID);
  const matchingCards = Object.values(input.cards)
    .filter(
      (card) =>
        isChildOrLaunchedThread(card, input.parentThreadId, input.cards, input.parentCard, input.localNodeId) &&
        cardNeedsUserInput(card),
    )
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt));

  for (const card of matchingCards) {
    const key = threadKey(card.id, card.machine);
    entriesByKey.set(key, {
      id: ThreadId.make(key),
      environmentId: envId,
      title: card.title.trim() || webT("childApprovals.defaultTitle"),
      hasPendingApprovals: isApprovalKind(card.needsYou?.kind),
      ...(card.needsYou?.kind === "secret" ? { needsSecret: true } : {}),
    });
  }

  if (input.agents) {
    const parentNodeId = resolveParentScope(input.parentThreadId, input.cards, input.parentCard).nodeId;
    for (const agent of input.agents) {
      if (!agent.needsYou) continue;
      const targetKey = agentThreadKey(agent, input.cards, parentNodeId);
      if (!targetKey || entriesByKey.has(targetKey)) continue;
      const card = input.cards[targetKey] ?? (agent.childThreadId ? input.cards[agent.childThreadId] : undefined);
      if (card && (card.archivedAt !== null || card.fenced !== undefined)) continue;
      entriesByKey.set(targetKey, {
        id: ThreadId.make(targetKey),
        environmentId: envId,
        title: card?.title.trim() || agent.title?.trim() || webT("childApprovals.defaultTitle"),
        hasPendingApprovals: isApprovalKind(card?.needsYou?.kind),
        ...(card?.needsYou?.kind === "secret" ? { needsSecret: true } : {}),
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
 * Unknown goal statuses remain hidden until the client understands them.
 */
export function extractThreadGoal(card: ThreadCard | null | undefined): OrchestrationV2ProviderGoal | null {
  if (!card || !isRecord(card)) return null;
  return parseProviderGoal(card.goal);
}

/**
 * Reads a Codex start hold attached to a GOAT 2 card and projects GOAT 1's `presentRunStartHold`
 * copy (`packages/client-runtime/src/state/threadExecution.ts:666-696` @ origin/dev).
 */
export function extractThreadStartHold(card: ThreadCard | null | undefined): RunStartHoldPresentation | null {
  if (!card || !isRecord(card) || card.fenced !== undefined) return null;
  const raw = card.startHold;
  if (!raw || !isRecord(raw)) return null;
  const reason =
    raw.reason === "restart_survivor"
      ? "restart_survivor"
      : raw.reason === "unowned_turn"
        ? "unowned_turn"
        : null;
  const runId = typeof raw.runId === "string" && raw.runId.length > 0 ? raw.runId : null;
  const activeRunId = typeof card.activeRunId === "string" && card.activeRunId.length > 0 ? card.activeRunId : null;
  if (runId === null || runId !== activeRunId || reason === null) {
    return null;
  }
  const nativeTurnId =
    typeof raw.nativeTurnId === "string" && raw.nativeTurnId.length > 0 ? raw.nativeTurnId : undefined;
  const title = webT(reason === "restart_survivor" ? "composer.holdEarlier" : "composer.holdOther");
  const key = reason === "restart_survivor"
    ? nativeTurnId === undefined ? "composer.holdEarlierUnnamed" : "composer.holdEarlierNamed"
    : nativeTurnId === undefined ? "composer.holdOtherUnnamed" : "composer.holdOtherNamed";
  const description = webT(key, nativeTurnId === undefined ? undefined : { turn: nativeTurnId });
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
