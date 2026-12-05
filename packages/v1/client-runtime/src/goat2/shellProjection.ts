import {
  OrchestrationV2ProviderGoal,
  OrchestrationV2ShellSnapshot,
  OrchestrationV2ShellStreamItem,
  OrchestrationV2ThreadLauncher,
  OrchestrationV2ThreadShell,
  OrchestrationProjectShell,
  type ThreadPullRequestLink,
  type ThreadPullRequestSnapshot,
  type ThreadPullRequestWatch,
} from "@goat/contracts";
import type { DecisionItem, LaunchLineage, Project, ThreadCard } from "@goat2/contracts-rs";
import * as Schema from "effect/Schema";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";

const date = (value: string | null | undefined) => value == null ? null : DateTime.makeUnsafe(value);
const validIso = (value: string | null | undefined): string | null => {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 && Number.isFinite(Date.parse(trimmed)) ? trimmed : null;
};
const decodeThreadLauncher = Schema.decodeUnknownOption(OrchestrationV2ThreadLauncher);
const decodeProviderGoal = Schema.decodeUnknownOption(OrchestrationV2ProviderGoal);

export function extractCardGoal(
  card: ThreadCard | null | undefined,
): OrchestrationV2ProviderGoal | null {
  if (!card) return null;
  const rawGoal = Reflect.get(card, "goal");
  if (rawGoal == null) return null;
  const decoded = decodeProviderGoal(rawGoal);
  return Option.isSome(decoded) ? decoded.value : null;
}

export function projectLaunchLineage(
  lineage: LaunchLineage | null | undefined,
): OrchestrationV2ThreadLauncher | undefined {
  if (lineage == null) return undefined;
  const decoded = decodeThreadLauncher({
    kind: lineage.kind,
    threadId: lineage.threadId,
    environmentId: lineage.environmentId,
    environmentLabel: lineage.environmentLabel,
    threadTitle: lineage.threadTitle,
    ...(lineage.via !== undefined ? { via: lineage.via } : {}),
    ...(lineage.workKind !== undefined ? { workKind: lineage.workKind } : {}),
    ...(lineage.runId !== undefined ? { runId: lineage.runId } : {}),
  });
  return Option.isSome(decoded) ? decoded.value : undefined;
}

export function deriveThreadAttribution(input: {
  readonly botId?: string | null | undefined;
  readonly launchedBy?: LaunchLineage | null | undefined;
  readonly parent?: { readonly threadId: string } | null | undefined;
}): {
  readonly createdBy: "user" | "agent";
  readonly creationSource: "web" | "mcp";
} {
  const isAgent =
    (typeof input.botId === "string" && input.botId.trim().length > 0) ||
    input.launchedBy != null ||
    input.parent != null;
  const creationSource = input.launchedBy?.via !== undefined ? "mcp" : "web";
  return {
    createdBy: isAgent ? "agent" : "user",
    creationSource,
  };
}

// M-B map B/G: these values are display stand-ins, not authoritative history.
export const STAND_IN_FIELDS = ["createdAt", "latestUserMessageAt", "itemCount", "visibleItemCount", "latestVisibleMessage", "interactionMode", "lineage.rootThreadId", "createdBy", "creationSource", "workspaceRoot", "lastVisitedAt", "markedUnreadCompletionAt"] as const;
const folderPrefix = "goat2-folder:";
export const isGoat2FolderProjectId = (id: string): boolean => id.startsWith(folderPrefix);
const folderId = (card: ThreadCard) => folderPrefix + (card.engine.cwd || "");
const parentId = (card: ThreadCard) => card.parent?.threadId ?? card.forkedFrom?.threadId ?? null;
const skippedCardIds = new Set<string>();
const skippedProjectIds = new Set<string>();
export const skippedShellCardCount = () => skippedCardIds.size;
function reportSkipped(card: ThreadCard) {
  if (!skippedCardIds.has(card.id)) {
    skippedCardIds.add(card.id);
    console.warn(`GOAT 2 shell skipped invalid card ${card.id} (total ${skippedCardIds.size})`);
  }
}

const FAILED_START_SUMMARY = "The engine could not start. Retry or drop?";

function isFailedStartHold(card: ThreadCard): boolean {
  return (
    card.needsYou?.kind === "resend" &&
    card.needsYou.summary === FAILED_START_SUMMARY &&
    card.latestRunOutcome === "failed" &&
    !card.activeRunId &&
    (card.openAsks ?? 0) === 0 &&
    (card.openResends ?? 1) <= 1
  );
}

// M-B map B/G: no request without a pending inbox dock and a known kind.
function requestKind(kind: string | undefined): "permission" | "user_input" | "auth_refresh" | null {
  switch (kind) {
    case "approval": return "permission";
    case "secret": return "permission";
    case "handoff": return "permission";
    case "question": return "user_input";
    case "signin": return "auth_refresh";
    case "decision": return "user_input";
    // Match Web cardShell.ts:7-8 & requests.ts:531-546: resend prompts surface as user_input Resend/Drop choices.
    case "resend": return "user_input";
    default: return null;
  }
}
export function isActiveChildBackgroundCard(child: ThreadCard): boolean {
  if (child.archivedAt !== null || child.fenced) return false;
  return (
    child.activeRunId != null ||
    child.status === "running" ||
    child.status === "queued" ||
    child.status === "needs_you"
  );
}

function hasActiveParentRun(card: ThreadCard): boolean {
  if (card.fenced) return false;
  // Match GOAT 1 derivePendingBackgroundWork: hide background-work rows only while the parent itself
  // is actively executing (not while waiting on user input `needs_you`, idle, or failed).
  return (
    card.status === "running" ||
    card.status === "queued" ||
    (card.activeRunId != null && card.status !== "needs_you" && card.status !== "idle" && card.status !== "failed")
  );
}

interface PendingBackgroundSubagentTask {
  readonly taskId: string;
  readonly kind: "subagent";
  readonly description: string;
  readonly childThreadId?: string;
  readonly startedAt?: string;
}

interface PendingBackgroundMonitorTask {
  readonly taskId: string;
  readonly kind: "monitor";
  readonly description: string;
  readonly startedAt?: string;
  readonly awaited?: true;
}

type PendingBackgroundTaskEntry =
  | PendingBackgroundSubagentTask
  | PendingBackgroundMonitorTask;

type CardPullRequest = NonNullable<ThreadCard["pullRequests"]>[number];

interface ProjectedCardPullRequest {
  readonly cardPr: CardPullRequest;
  readonly link: ThreadPullRequestLink;
}

function projectValidCardPullRequest(
  pr: CardPullRequest,
  cardUpdatedAt: string,
): ProjectedCardPullRequest | null {
  const host = typeof pr.host === "string" ? pr.host.trim() : "";
  const repository = typeof pr.repository === "string" ? pr.repository.trim() : "";
  const url = typeof pr.url === "string" ? pr.url.trim() : "";
  if (host.length === 0 || repository.length === 0 || url.length === 0) return null;
  if (typeof pr.number !== "number" || !Number.isInteger(pr.number) || pr.number <= 0) return null;

  const fallbackIso = validIso(cardUpdatedAt) ?? new Date(0).toISOString();
  const linkedAt = validIso(pr.linkedAt) ?? fallbackIso;
  const updatedAt = validIso(pr.updatedAt);
  const syncedAt = updatedAt ?? linkedAt;

  const title = typeof pr.title === "string" ? pr.title.trim() : "";
  const headBranch = typeof pr.headBranch === "string" ? pr.headBranch.trim() : "";
  const baseBranch = typeof pr.baseBranch === "string" ? pr.baseBranch.trim() : "";

  let snapshot: ThreadPullRequestSnapshot | null = null;
  // A state this client does not know keeps the number with no snapshot ("status pending"), never guessed as open
  // (lane goat2_pr_presentation_parity: render unknown honestly).
  const knownState: ThreadPullRequestSnapshot["state"] | null =
    pr.state === "open" ? "open" : pr.state === "closed" ? "closed" : pr.state === "merged" ? "merged" : null;
  if (knownState !== null && title.length > 0 && headBranch.length > 0 && baseBranch.length > 0) {
    const state: ThreadPullRequestSnapshot["state"] = knownState;
    const reviewDecision: ThreadPullRequestSnapshot["reviewDecision"] =
      pr.reviewDecision === "approved"
        ? "approved"
        : pr.reviewDecision === "changes-requested"
          ? "changes-requested"
          : pr.reviewDecision === "review-required"
            ? "review-required"
            : undefined;
    const checksState: ThreadPullRequestSnapshot["checksState"] =
      pr.checksState === "passing"
        ? "passing"
        : pr.checksState === "failing"
          ? "failing"
          : pr.checksState === "pending"
            ? "pending"
            : undefined;
    const mergeability: ThreadPullRequestSnapshot["mergeability"] =
      pr.mergeability === "mergeable"
        ? "mergeable"
        : pr.mergeability === "conflicting"
          ? "conflicting"
          : pr.mergeability === "unknown"
            ? "unknown"
            : undefined;

    snapshot = {
      state,
      title,
      headBranch,
      baseBranch,
      isDraft: Boolean(pr.isDraft),
      updatedAt,
      syncedAt,
      mergedAt: validIso(pr.mergedAt) ?? null,
      closedAt: validIso(pr.closedAt) ?? null,
      ...(reviewDecision !== undefined ? { reviewDecision } : {}),
      ...(checksState !== undefined ? { checksState } : {}),
      ...(mergeability !== undefined ? { mergeability } : {}),
    };
  }

  let watch: ThreadPullRequestWatch | undefined;
  if (pr.watching === true) {
    const watchStartedAt = validIso(pr.watchStartedAt) ?? linkedAt;
    watch = {
      startedAt: watchStartedAt,
      headSha: null,
      failedChecks: [],
      passed: false,
      passedChecks: [],
      remarksThrough: watchStartedAt,
      remarkIds: [],
      conflicting: pr.mergeability === "conflicting",
      wakes: 0,
      checksPending: pr.watchHolding === true,
    };
  }

  return {
    cardPr: pr,
    link: {
      host,
      repository,
      number: pr.number,
      url,
      source: "manual",
      linkedAt,
      snapshot,
      stack: null,
      ...(watch !== undefined ? { watch } : {}),
    },
  };
}

function projectCardPullRequests(card: ThreadCard): ReadonlyArray<ProjectedCardPullRequest> {
  if (!Array.isArray(card.pullRequests) || card.pullRequests.length === 0) return [];
  const projected: Array<ProjectedCardPullRequest> = [];
  for (const pr of card.pullRequests) {
    const entry = projectValidCardPullRequest(pr, card.updatedAt);
    if (entry !== null) projected.push(entry);
  }
  return projected;
}

function pullRequestWatchTasksFor(
  card: ThreadCard,
  projectedPullRequests: ReadonlyArray<ProjectedCardPullRequest>,
): ReadonlyArray<PendingBackgroundMonitorTask> {
  if (hasActiveParentRun(card) || card.fenced) return [];
  const tasks: Array<PendingBackgroundMonitorTask> = [];
  for (const { cardPr, link } of projectedPullRequests) {
    if (cardPr.watching !== true || cardPr.state === "merged") continue;
    const startedAt = validIso(cardPr.watchStartedAt);
    tasks.push({
      taskId: `pull-request-watch:${link.host.toLowerCase()}/${link.repository.toLowerCase()}#${link.number}`,
      kind: "monitor",
      description: `Watching pull request #${link.number}`,
      ...(startedAt !== null ? { startedAt } : {}),
      ...(cardPr.watchHolding === true ? { awaited: true as const } : {}),
    });
  }
  return tasks;
}

function isRemoteDelegatedChildCard(card: ThreadCard): boolean {
  if (card.parent !== null) return false;
  const launcher = card.launchedBy;
  if (!launcher || launcher.via !== "delegate_task" || !launcher.threadId) return false;
  return launcher.kind === undefined || launcher.kind === null || launcher.kind === "launch";
}

function collectKnownRemoteNodes(cards: Iterable<ThreadCard>): Set<string> {
  const known = new Set<string>();
  for (const candidate of cards) {
    if (candidate.machine?.nodeId) known.add(candidate.machine.nodeId);
  }
  return known;
}

function backgroundTaskForCard(candidate: ThreadCard): PendingBackgroundSubagentTask {
  const childId = candidate.machine
    ? encodeRemoteMachineThreadId(candidate.machine.nodeId, candidate.id)
    : candidate.id;
  return {
    taskId: childId,
    kind: "subagent",
    description: candidate.title.trim() || "Subagent",
    childThreadId: childId,
    ...(candidate.activeRunStartedAt ? { startedAt: candidate.activeRunStartedAt } : {}),
  };
}

function appendBackgroundTask(
  byParent: Map<string, Array<PendingBackgroundSubagentTask>>,
  parentKey: string,
  task: PendingBackgroundSubagentTask,
): void {
  let list = byParent.get(parentKey);
  if (list === undefined) {
    list = [];
    byParent.set(parentKey, list);
  }
  list.push(task);
}

export function indexActiveBackgroundChildren(
  cards: Iterable<ThreadCard>,
  localNodeId?: string,
): Map<string, Array<PendingBackgroundSubagentTask>> {
  const allCards = Array.isArray(cards) ? cards : [...cards];
  const knownRemoteNodes = collectKnownRemoteNodes(allCards);
  const byParent = new Map<string, Array<PendingBackgroundSubagentTask>>();
  for (const candidate of allCards) {
    if (!isActiveChildBackgroundCard(candidate)) continue;
    if (candidate.parent?.threadId) {
      const key = candidate.machine
        ? encodeRemoteMachineThreadId(candidate.machine.nodeId, candidate.parent.threadId)
        : candidate.parent.threadId;
      appendBackgroundTask(byParent, key, backgroundTaskForCard(candidate));
      continue;
    }
    if (isRemoteDelegatedChildCard(candidate) && candidate.launchedBy?.threadId) {
      const launcherEnv = candidate.launchedBy.environmentId;
      const belongsToLocal =
        !launcherEnv ||
        (localNodeId !== undefined ? launcherEnv === localNodeId : !knownRemoteNodes.has(launcherEnv));
      if (belongsToLocal && !(!candidate.machine && candidate.id === candidate.launchedBy.threadId)) {
        appendBackgroundTask(byParent, candidate.launchedBy.threadId, backgroundTaskForCard(candidate));
      }
      if (
        launcherEnv &&
        launcherEnv !== localNodeId &&
        !(candidate.machine?.nodeId === launcherEnv && candidate.id === candidate.launchedBy.threadId)
      ) {
        appendBackgroundTask(
          byParent,
          encodeRemoteMachineThreadId(launcherEnv, candidate.launchedBy.threadId),
          backgroundTaskForCard(candidate),
        );
      }
    }
  }
  return byParent;
}

function pendingBackgroundTasksFor(
  card: ThreadCard,
  byId: ReadonlyMap<string, ThreadCard>,
  activeChildrenByParent?: ReadonlyMap<string, ReadonlyArray<PendingBackgroundSubagentTask>>,
  localNodeId?: string,
  projectedPullRequests: ReadonlyArray<ProjectedCardPullRequest> = [],
): ReadonlyArray<PendingBackgroundTaskEntry> {
  // Match GOAT 1 orchestrationV2PendingBackgroundWork: hide background-work rows while the parent itself is running.
  if (hasActiveParentRun(card)) return [];
  const childTasks = withCountedChildren(
    card,
    childTasksFor(card, byId, activeChildrenByParent, localNodeId),
  );
  const watchTasks = pullRequestWatchTasksFor(card, projectedPullRequests);
  return watchTasks.length > 0 ? [...childTasks, ...watchTasks] : childTasks;
}

/** The host counts its running children (card.children.running) even when it has not sent their cards (a peer's
 * children not relayed): the missing ones still hold the thread, as in the web sidebar (cardShell.ts). */
function withCountedChildren(
  card: ThreadCard,
  tasks: ReadonlyArray<PendingBackgroundSubagentTask>,
): ReadonlyArray<PendingBackgroundSubagentTask> {
  if (card.fenced) return tasks;
  const running = card.children?.running ?? 0;
  if (tasks.length >= running) return tasks;
  const counted: PendingBackgroundSubagentTask[] = [...tasks];
  for (let i = tasks.length; i < running; i++) {
    counted.push({ taskId: `goat2-child-count:${card.id}:${i}`, kind: "subagent", description: "Subagent" });
  }
  return counted;
}

function childTasksFor(
  card: ThreadCard,
  byId: ReadonlyMap<string, ThreadCard>,
  activeChildrenByParent?: ReadonlyMap<string, ReadonlyArray<PendingBackgroundSubagentTask>>,
  localNodeId?: string,
): ReadonlyArray<PendingBackgroundSubagentTask> {
  const parentLookupKey = card.machine
    ? encodeRemoteMachineThreadId(card.machine.nodeId, card.id)
    : card.id;
  if (activeChildrenByParent !== undefined) {
    return activeChildrenByParent.get(parentLookupKey) ?? [];
  }
  const parentNodeId = card.machine?.nodeId ?? null;
  const knownRemoteNodes = collectKnownRemoteNodes(byId.values());
  const tasks: Array<PendingBackgroundSubagentTask> = [];
  for (const candidate of byId.values()) {
    if (!isActiveChildBackgroundCard(candidate)) continue;
    if (
      candidate.parent?.threadId === card.id &&
      (candidate.machine?.nodeId ?? null) === parentNodeId
    ) {
      tasks.push(backgroundTaskForCard(candidate));
      continue;
    }
    if (isRemoteDelegatedChildCard(candidate) && candidate.launchedBy?.threadId === card.id) {
      const launcherEnv = candidate.launchedBy.environmentId;
      const matchesParent =
        parentNodeId !== null
          ? launcherEnv === parentNodeId &&
            !(candidate.machine?.nodeId === parentNodeId && candidate.id === card.id)
          : (!launcherEnv ||
              (localNodeId !== undefined ? launcherEnv === localNodeId : !knownRemoteNodes.has(launcherEnv))) &&
            !(!candidate.machine && candidate.id === card.id);
      if (matchesParent) tasks.push(backgroundTaskForCard(candidate));
    }
  }
  return tasks;
}

function shell(
  card: ThreadCard,
  byId: ReadonlyMap<string, ThreadCard>,
  inbox: readonly DecisionItem[],
  activeChildrenByParent?: ReadonlyMap<string, ReadonlyArray<PendingBackgroundSubagentTask>>,
  localNodeId?: string,
) {
  // M-B map B: a fence stops even a same-sequence live card; future statuses are idle.
  const timing = card as ThreadCard & { createdAt?: string | null; latestUserMessageAt?: string | null };
  const failedStart = !card.fenced && isFailedStartHold(card);
  const status = card.fenced
    ? "interrupted"
    : failedStart
      ? "failed"
      : ({ idle: "idle", queued: "queued", running: "running", needs_you: "waiting", failed: "failed" } as Record<string, string>)[card.status] ?? "idle";
  const rawNeedsKind = card.fenced || failedStart ? undefined : card.needsYou?.kind;
  const kind = requestKind(rawNeedsKind);
  const item = kind && inbox.find((entry) => !entry.machine && entry.status === "open" && entry.dock?.threadId === card.id && entry.dock.requestId);
  const parent = parentId(card);
  // M-B map G: traverse available ancestors; an absent ancestor is the best known root.
  let root = card.id;
  const seen = new Set<string>([root]);
  let next = parent;
  while (next && !seen.has(next)) {
    root = next;
    seen.add(next);
    const parentCard = byId.get(next);
    next = parentCard ? parentId(parentCard) : null;
  }
  // M-B map G: v1 needs both marker and an earlier visit for the unread dot and active timer wake.
  const updatedAtMs = Date.parse(card.updatedAt);
  let visitMs = updatedAtMs;
  if (card.unread) {
    let earliestMs = updatedAtMs;
    for (const candidate of [
      card.snoozedUntil,
      card.wokeAt,
      card.needsYouAt,
      card.latestRunCompletedAt,
    ]) {
      if (candidate == null) continue;
      const ms = Date.parse(candidate);
      if (!Number.isNaN(ms) && ms < earliestMs) earliestMs = ms;
    }
    visitMs = earliestMs - 1;
  } else if (card.wokeAt != null) {
    const wokeMs = Date.parse(card.wokeAt);
    if (!Number.isNaN(wokeMs) && wokeMs <= visitMs) visitMs = wokeMs - 1;
  }
  const visit = new Date(visitMs).toISOString();
  const fork = card.forkedFrom?.runId ? { type: "run", threadId: card.forkedFrom.threadId, runId: card.forkedFrom.runId } : null;
  const launchedBy = projectLaunchLineage(card.launchedBy);
  const goal = extractCardGoal(card);
  const attribution = deriveThreadAttribution({
    botId: card.botId,
    launchedBy: card.launchedBy,
    parent: card.parent,
  });
  const activeProviderThreadId =
    card.engineRef && card.engineRef.id.trim().length > 0 ? card.engineRef.id.trim() : null;
  const isUserOnly = rawNeedsKind === "secret" || rawNeedsKind === "handoff";
  const handoffSummary =
    rawNeedsKind === "handoff"
      ? { kind: "approval" as const, title: card.needsYou?.summary?.trim() || "Handoff" }
      : undefined;
  const projectedPullRequests = projectCardPullRequests(card);
  const pullRequests =
    projectedPullRequests.length > 0
      ? projectedPullRequests.map((entry) => entry.link)
      : undefined;
  return Schema.decodeUnknownSync(OrchestrationV2ThreadShell)({
    id: card.id, projectId: card.projectId ?? folderId(card), title: card.title,
    providerInstanceId: card.engine.providerInstanceId,
    modelSelection: { ...card.engine.modelSelection, options: card.engine.modelSelection.options ?? undefined },
    runtimeMode: card.engine.runtimeMode, interactionMode: "default",
    branch: card.workspace?.branch ?? null, worktreePath: card.workspace?.worktreePath ?? null,
    ...(card.effectiveCwd?.trim() ? { effectiveCwd: card.effectiveCwd.trim() } : {}),
    ...(card.workspace?.mode ? { workspaceMode: card.workspace.mode } : {}),
    ...(pullRequests !== undefined ? { pullRequests } : {}),
    lineage: { parentThreadId: parent, relationshipToParent: card.parent ? "subagent" : card.forkedFrom ? "fork" : null, rootThreadId: root },
    ...(launchedBy !== undefined ? { launchedBy } : {}),
    createdBy: attribution.createdBy, creationSource: attribution.creationSource, latestAnswerExcerpt: card.latestAnswerExcerpt.slice(0, 160),
    sideChatOf: card.sideChatOf ?? null, forkedFrom: fork, activeProviderThreadId,
    // P0 "A turn waits forever when the model never answers": the run's wait on its model.
    ...(card.providerWait && !card.fenced ? { providerWait: card.providerWait } : {}),
    ...(card.backgroundWake === true ? { latestRunBackgroundWake: true } : {}),
    latestRunId: null, activeRunId: card.fenced ? null : card.activeRunId ?? null,
    activityRunStartedAt: card.fenced ? null : date(card.activeRunStartedAt),
    latestRunCompletedAt: date(card.latestRunCompletedAt), status,
    ...(goal !== null ? { goal } : {}),
    pendingBackgroundTasks: pendingBackgroundTasksFor(
      card,
      byId,
      activeChildrenByParent,
      localNodeId,
      projectedPullRequests,
    ),
    pendingRuntimeRequest:
      item && item.dock?.requestId && kind
        ? {
            id: item.dock.requestId,
            kind,
            createdAt: date(card.needsYouAt ?? item.createdAt),
            ...(isUserOnly ? { userOnly: true } : {}),
            ...(handoffSummary !== undefined ? { handoff: handoffSummary } : {}),
          }
        : null,
    latestVisibleMessage: null, latestUserMessageAt: date(timing.latestUserMessageAt === undefined ? card.lastActivityAt : timing.latestUserMessageAt),
    // M-B map G: mobile compares itemCount as a change signal, so use appliedSeq.
    // visibleItemCount stays zero: its positivity means known visible history.
    hasActionableProposedPlan: false, itemCount: card.appliedSeq, visibleItemCount: 0,
    createdAt: date(timing.createdAt ?? card.updatedAt), updatedAt: date(card.updatedAt), archivedAt: date(card.archivedAt),
    settledOverride: card.settledOverride ?? null, settledAt: date(card.settledAt),
    unsettledAt: date(card.unsettledAt), snoozedUntil: date(card.snoozedUntil), snoozedAt: date(card.snoozedAt),
    wokeAt: date(card.wokeAt),
    pinnedAt: date(card.pinnedAt), pinOrderKey: card.pinOrderKey ?? null,
    autoSettleDisabledAt: date(card.autoSettleDisabledAt),
    notificationCompletedAt: null, markedUnreadCompletionAt: card.unread ? date(card.updatedAt) : null, lastVisitedAt: date(visit), deletedAt: null,
  });
}

// M-B map B/G: synthetic folder IDs cannot be used as real project command targets.
export function projectShellSnapshot(cards: readonly ThreadCard[], projects: readonly Project[], environmentId: string, inbox: readonly DecisionItem[] = [], localNodeId?: string): OrchestrationV2ShellSnapshot {
  // M-B map I: the environment scopes the caller's cache; cardSeq alone is not a resume token.
  void environmentId;
  const candidates = cards.filter((card) => !card.machine);
  const byCandidateId = new Map(candidates.map((card) => [card.id, card]));
  const candidateChildren = indexActiveBackgroundChildren(cards, localNodeId);
  const local = candidates.filter((card) => {
    try { shell(card, byCandidateId, inbox, candidateChildren, localNodeId); return true; }
    catch { reportSkipped(card); return false; }
  });
  const folders = new Map<string, ThreadCard[]>();
  for (const card of local) if (card.projectId === null) {
    const id = folderId(card);
    const group = folders.get(id) ?? [];
    group.push(card);
    folders.set(id, group);
  }
  const real = projects.filter((project) => !project.deletedAt).flatMap((project) => {
    try { return [Schema.decodeUnknownSync(OrchestrationProjectShell)({ ...project, defaultModelSelection: project.defaultModelSelection ? { ...project.defaultModelSelection, options: project.defaultModelSelection.options ?? undefined } : null })]; }
    catch { if (!skippedProjectIds.has(project.id)) { skippedProjectIds.add(project.id); console.warn(`GOAT 2 shell skipped invalid project ${project.id}`); } return []; }
  });
  const synthetic = [...folders.entries()].sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0).map(([id, group]) => {
    const cwd = group[0]!.engine.cwd.trim();
    const times = group.map((card) => card.updatedAt).sort((a, b) => Date.parse(a) - Date.parse(b));
    // The v1 schema forbids an empty root; '/' is a display stand-in for No folder.
    return Schema.decodeUnknownSync(OrchestrationProjectShell)({ id, title: cwd.replace(/[\\/]+$/, "").split(/[\\/]/).pop()?.trim() || cwd || "No folder", workspaceRoot: cwd || "/", scripts: [], defaultModelSelection: null, createdAt: times[0], updatedAt: times[times.length - 1] });
  });
  const byId = new Map(local.map((card) => [card.id, card]));
  const localChildren = indexActiveBackgroundChildren(
    [...local, ...cards.filter((card) => Boolean(card.machine))],
    localNodeId,
  );
  const threads = local.map((card) => shell(card, byId, inbox, localChildren, localNodeId));
  return { // v1 origin/dev apps/server/src/orchestration-v2/ProjectionStore.ts:926.
  schemaVersion: 2, snapshotSequence: local.reduce((n, card) => Math.max(n, card.cardSeq), 0), projects: [...real, ...synthetic], threads: threads.filter((thread) => thread.archivedAt === null), archivedThreads: threads.filter((thread) => thread.archivedAt !== null) };
}

// M-B map B: same-sequence refreshes still yield updates; remote cards never move the local cursor.
export function applyCardChanged(card: ThreadCard, cards: readonly ThreadCard[] = [card], inbox: readonly DecisionItem[] = [], localNodeId?: string): OrchestrationV2ShellStreamItem | null {
  if (card.machine) return null;
  try {
    const byId = new Map(cards.filter((c) => !c.machine).map((c) => [c.id, c]));
    const activeChildren = indexActiveBackgroundChildren(cards, localNodeId);
    return { kind: "thread.updated", sequence: card.cardSeq, location: card.archivedAt ? "archive" : "active", thread: shell(card, byId, inbox, activeChildren, localNodeId) };
  }
  catch { reportSkipped(card); return null; }
}
export function applyCardRemoved(card: ThreadCard, sequence: number = card.cardSeq): OrchestrationV2ShellStreamItem | null {
  if (card.machine) return null;
  return Schema.decodeUnknownSync(OrchestrationV2ShellStreamItem)({ kind: "thread.removed", sequence, location: card.archivedAt ? "archive" : "active", threadId: card.id });
}

// Incremental helpers for the live shell stream (shellMethod.ts): one card, one folder, the real projects.
export function projectThreadShell(
  card: ThreadCard,
  byId: ReadonlyMap<string, ThreadCard>,
  inbox: readonly DecisionItem[],
  activeChildrenByParent?: ReadonlyMap<string, ReadonlyArray<PendingBackgroundSubagentTask>>,
  localNodeId?: string,
): OrchestrationV2ThreadShell | null {
  if (card.machine) return null;
  try { return shell(card, byId, inbox, activeChildrenByParent, localNodeId); } catch { reportSkipped(card); return null; }
}
export const folderProjectIdOf = (card: ThreadCard): string | null => card.projectId === null ? folderId(card) : null;
export function folderProjectShell(id: string, members: Iterable<ThreadCard>): OrchestrationProjectShell | null {
  const group = [...members];
  if (group.length === 0) return null;
  const cwd = group[0]!.engine.cwd.trim();
  const times = group.map((card) => card.updatedAt).sort((a, b) => Date.parse(a) - Date.parse(b));
  // The v1 schema forbids an empty root; '/' is a display stand-in for No folder.
  try {
    return Schema.decodeUnknownSync(OrchestrationProjectShell)({ id, title: cwd.replace(/[\\/]+$/, "").split(/[\\/]/).pop()?.trim() || cwd || "No folder", workspaceRoot: cwd || "/", scripts: [], defaultModelSelection: null, createdAt: times[0], updatedAt: times[times.length - 1] });
  } catch {
    if (!skippedProjectIds.has(id)) { skippedProjectIds.add(id); console.warn("GOAT 2 shell skipped invalid folder project " + id); }
    return null;
  }
}
export function realProjectShells(projects: readonly Project[]): OrchestrationProjectShell[] {
  return projects.filter((project) => !project.deletedAt).flatMap((project) => {
    try { return [Schema.decodeUnknownSync(OrchestrationProjectShell)({ ...project, defaultModelSelection: project.defaultModelSelection ? { ...project.defaultModelSelection, options: project.defaultModelSelection.options ?? undefined } : null })]; }
    catch { if (!skippedProjectIds.has(project.id)) { skippedProjectIds.add(project.id); console.warn("GOAT 2 shell skipped invalid project " + project.id); } return []; }
  });
}
