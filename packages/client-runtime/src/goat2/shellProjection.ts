import { threadAnswerPreview } from "@goat2/client/goat-bot-preview-text";
import {
  OrchestrationV2ProviderGoal,
  OrchestrationV2ShellSnapshot,
  OrchestrationV2ShellStreamItem,
  OrchestrationV2ThreadLauncher,
  OrchestrationV2ThreadShell,
  OrchestrationProjectShell,
} from "@goat2/contracts";
import type { DecisionItem, LaunchLineage, Project, ThreadCard } from "@goat2/contracts-rs";
import { isFailedStartHold } from "@goat2/client";
import * as Schema from "effect/Schema";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";
import { makeLauncherOwnerIndex, type LauncherOwnerIndex } from "./launcherOwner.ts";
import { GOAT2_PLAN_MODE_ENABLED } from "@goat2/client/plan-mode-switch";
import {
  GOAT2_NO_PROJECT_ROOT,
  GOAT2_NO_PROJECT_TITLE,
  folderPlacementOf,
  projectHoldingCard,
  folderTitleOf,
  standInRepositoryIdentity,
} from "./folderPlacement.ts";

const date = (value: string | null | undefined) => value == null ? null : DateTime.makeUnsafe(value);
const decodeThreadLauncher = Schema.decodeUnknownOption(OrchestrationV2ThreadLauncher);
const decodeProviderGoal = Schema.decodeUnknownOption(OrchestrationV2ProviderGoal);
const decodeThreadShell = Schema.decodeUnknownSync(OrchestrationV2ThreadShell);
const decodeShellStreamItem = Schema.decodeUnknownSync(OrchestrationV2ShellStreamItem);
const decodeProjectShell = Schema.decodeUnknownSync(OrchestrationProjectShell);

export function extractCardGoal(
  card: ThreadCard | null | undefined,
): OrchestrationV2ProviderGoal | null {
  if (!card) return null;
  if (card.goal == null) return null;
  const decoded = decodeProviderGoal(card.goal);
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
export const STAND_IN_FIELDS = ["createdAt", "latestUserMessageAt", "itemCount", "visibleItemCount", "latestVisibleMessage", "lineage.rootThreadId", "createdBy", "creationSource", "workspaceRoot", "lastVisitedAt", "markedUnreadCompletionAt"] as const;
const folderPrefix = "goat2-folder:";
export const isGoat2FolderProjectId = (id: string): boolean => id.startsWith(folderPrefix);
/** A project the host knows, by id and root: what a card without a project can be filed under (folderPlacement.ts). */
export interface PlaceableProject {
  readonly id: string;
  readonly workspaceRoot: string;
}
/** The folder project of a card without a project: its main checkout, or "No project" (folderPlacement.ts). */
export const folderProjectRootOf = (card: ThreadCard): string => {
  const placement = folderPlacementOf(card);
  return placement.kind === "checkout" ? placement.root : GOAT2_NO_PROJECT_ROOT;
};
const folderId = (card: ThreadCard) => folderPrefix + folderProjectRootOf(card);
/** The project a card shows under: its own, else the registered project holding its checkout, else its folder project. */
export function placedProjectIdOf(card: ThreadCard, realProjects: Iterable<PlaceableProject> = []): string {
  return card.projectId ?? projectHoldingCard(card, realProjects)?.id ?? folderId(card);
}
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

// The failed-start rule is shared with the web (@goat2/client failedStart.ts); shellMethod.ts imports it from here.
export { isFailedStartHold };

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

function isRemoteDelegatedChildCard(card: ThreadCard): boolean {
  if (card.parent !== null) return false;
  const launcher = card.launchedBy;
  if (!launcher || launcher.via !== "delegate_task" || !launcher.threadId) return false;
  return launcher.kind === undefined || launcher.kind === null || launcher.kind === "launch";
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
  launchers?: LauncherOwnerIndex,
  environmentId?: string,
): Map<string, Array<PendingBackgroundSubagentTask>> {
  const allCards = Array.isArray(cards) ? cards : [...cards];
  const owners = launchers ?? makeLauncherOwnerIndex(allCards, { hostNodeId: localNodeId, environmentId });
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
      const launcherId = candidate.launchedBy.threadId;
      // No launcher machine: older hosts leave it out for this host's own launches, so the raw id stays.
      const owner = candidate.launchedBy.environmentId?.trim()
        ? owners.ownerOf(candidate.launchedBy, { machine: null })
        : null;
      // undefined: the launcher id is held on more than one machine and none is named; it folds under none.
      if (owner === undefined) continue;
      if (owner === null) {
        if (!(!candidate.machine && candidate.id === launcherId)) {
          appendBackgroundTask(byParent, launcherId, backgroundTaskForCard(candidate));
        }
      } else if (!(candidate.machine?.nodeId === owner && candidate.id === launcherId)) {
        appendBackgroundTask(byParent, encodeRemoteMachineThreadId(owner, launcherId), backgroundTaskForCard(candidate));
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
  environmentId?: string,
): ReadonlyArray<PendingBackgroundSubagentTask> {
  // Match GOAT 1 orchestrationV2PendingBackgroundWork: hide background-work rows while the parent itself is running.
  if (hasActiveParentRun(card)) return [];
  return withCountedChildren(card, childTasksFor(card, byId, activeChildrenByParent, localNodeId, environmentId));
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
  environmentId?: string,
): ReadonlyArray<PendingBackgroundSubagentTask> {
  const parentLookupKey = card.machine
    ? encodeRemoteMachineThreadId(card.machine.nodeId, card.id)
    : card.id;
  if (activeChildrenByParent !== undefined) {
    return activeChildrenByParent.get(parentLookupKey) ?? [];
  }
  const parentNodeId = card.machine?.nodeId ?? null;
  const owners = makeLauncherOwnerIndex(byId.values(), { hostNodeId: localNodeId, environmentId });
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
      const owner = candidate.launchedBy.environmentId?.trim()
        ? owners.ownerOf(candidate.launchedBy, { machine: null })
        : null;
      const matchesParent =
        owner === parentNodeId &&
        !((candidate.machine?.nodeId ?? null) === parentNodeId && candidate.id === card.id);
      if (matchesParent) tasks.push(backgroundTaskForCard(candidate));
    }
  }
  return tasks;
}

export function indexOpenInboxByThreadId(inbox: readonly DecisionItem[]): Map<string, DecisionItem> {
  const byThreadId = new Map<string, DecisionItem>();
  for (const entry of inbox) {
    if (entry.machine || entry.status !== "open") continue;
    const threadId = entry.dock?.threadId;
    if (!threadId || !entry.dock?.requestId) continue;
    if (!byThreadId.has(threadId)) byThreadId.set(threadId, entry);
  }
  return byThreadId;
}

function shell(
  card: ThreadCard,
  byId: ReadonlyMap<string, ThreadCard>,
  inbox: readonly DecisionItem[],
  activeChildrenByParent?: ReadonlyMap<string, ReadonlyArray<PendingBackgroundSubagentTask>>,
  localNodeId?: string,
  realProjects: Iterable<PlaceableProject> = [],
  environmentId?: string,
  inboxByThreadId?: ReadonlyMap<string, DecisionItem>,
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
  const item = kind
    ? inboxByThreadId !== undefined
      ? inboxByThreadId.get(card.id)
      : inbox.find((entry) => !entry.machine && entry.status === "open" && entry.dock?.threadId === card.id && entry.dock.requestId)
    : undefined;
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
  return decodeThreadShell({
    id: card.id, projectId: placedProjectIdOf(card, realProjects), title: card.title,
    providerInstanceId: card.engine.providerInstanceId,
    modelSelection: { ...card.engine.modelSelection, options: card.engine.modelSelection.options ?? undefined },
    runtimeMode: card.engine.runtimeMode,
    interactionMode: GOAT2_PLAN_MODE_ENABLED && (card.interactionMode ?? card.engine.interactionMode) === "plan" ? "plan" : "default",
    branch: card.workspace?.branch ?? null, worktreePath: card.workspace?.worktreePath ?? null,
    ...(card.effectiveCwd?.trim() ? { effectiveCwd: card.effectiveCwd.trim() } : {}),
    ...(card.workspace?.mode ? { workspaceMode: card.workspace.mode } : {}),
    lineage: { parentThreadId: parent, relationshipToParent: card.parent ? "subagent" : card.forkedFrom ? "fork" : null, rootThreadId: root },
    ...(launchedBy !== undefined ? { launchedBy } : {}),
    createdBy: attribution.createdBy, creationSource: attribution.creationSource, latestAnswerExcerpt: threadAnswerPreview(card.latestAnswerExcerpt),
    sideChatOf: card.sideChatOf ?? null, forkedFrom: fork, activeProviderThreadId,
    // P0 "A turn waits forever when the model never answers": the run's wait on its model.
    ...(card.providerWait && !card.fenced ? { providerWait: card.providerWait } : {}),
    // A malformed kind from a broken peer drops the kind; the thread still projects.
    ...(typeof card.botWorkKind === "string" ? { botWorkKind: card.botWorkKind } : {}),
    ...(typeof card.botId === "string" && card.botId.trim() ? { botId: card.botId } : {}),
    ...(card.kind === "bot" ? { botSession: true } : {}),
    latestRunId: null, activeRunId: card.fenced ? null : card.activeRunId ?? null,
    persistencePausedRunId:
      !card.fenced && typeof card.persistencePausedRunId === "string" &&
      card.persistencePausedRunId.length > 0 && card.persistencePausedRunId.trim() === card.persistencePausedRunId
        ? card.persistencePausedRunId
        : null,
    activityRunStartedAt: card.fenced ? null : date(card.activeRunStartedAt),
    latestRunCompletedAt: date(card.latestRunCompletedAt), status,
    goal,
    pendingBackgroundTasks: pendingBackgroundTasksFor(card, byId, activeChildrenByParent, localNodeId, environmentId),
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

function lineageTouchesAny(
  card: ThreadCard,
  byCandidateId: ReadonlyMap<string, ThreadCard>,
  skippedIds: ReadonlySet<string>,
): boolean {
  let next = parentId(card);
  if (!next) return false;
  const seen = new Set<string>([card.id]);
  while (next && !seen.has(next)) {
    if (skippedIds.has(next)) return true;
    seen.add(next);
    const parentCard = byCandidateId.get(next);
    next = parentCard ? parentId(parentCard) : null;
  }
  return false;
}

// M-B map B/G: synthetic folder IDs cannot be used as real project command targets.
export function projectShellSnapshot(cards: readonly ThreadCard[], projects: readonly Project[], environmentId: string, inbox: readonly DecisionItem[] = [], localNodeId?: string): OrchestrationV2ShellSnapshot {
  const real = realProjectShells(projects);
  const candidates: ThreadCard[] = [];
  const remoteCards: ThreadCard[] = [];
  const byCandidateId = new Map<string, ThreadCard>();
  for (const card of cards) {
    if (card.machine) {
      remoteCards.push(card);
    } else {
      candidates.push(card);
      byCandidateId.set(card.id, card);
    }
  }
  const candidateChildren = indexActiveBackgroundChildren(
    remoteCards.length > 0 ? [...candidates, ...remoteCards] : candidates,
    localNodeId,
    undefined,
    environmentId,
  );
  const inboxByThreadId = inbox.length > 0 ? indexOpenInboxByThreadId(inbox) : undefined;
  const local: ThreadCard[] = [];
  const projectedThreads: OrchestrationV2ThreadShell[] = [];
  const skippedIds = new Set<string>();
  const skippedActiveChildParentKeys = new Set<string>();
  let skippedHadActiveChild = false;
  for (const card of candidates) {
    try {
      const projected = shell(card, byCandidateId, inbox, candidateChildren, localNodeId, real, environmentId, inboxByThreadId);
      local.push(card);
      projectedThreads.push(projected);
    } catch {
      reportSkipped(card);
      skippedIds.add(card.id);
      if (isActiveChildBackgroundCard(card)) {
        skippedHadActiveChild = true;
        if (card.parent?.threadId) skippedActiveChildParentKeys.add(card.parent.threadId);
        if (isRemoteDelegatedChildCard(card) && card.launchedBy?.threadId) {
          skippedActiveChildParentKeys.add(card.launchedBy.threadId);
        }
      }
    }
  }
  const folders = new Map<string, ThreadCard[]>();
  for (const card of local) {
    const id = folderProjectIdOf(card, real);
    if (id === null) continue;
    const group = folders.get(id);
    if (group !== undefined) group.push(card);
    else folders.set(id, [card]);
  }
  const synthetic = [...folders.entries()].sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0).flatMap(([id, group]) => {
    const folder = folderProjectShell(id, group);
    return folder ? [folder] : [];
  });
  if (skippedIds.size > 0) {
    const byId = new Map<string, ThreadCard>();
    for (const card of local) byId.set(card.id, card);
    const localChildren = skippedHadActiveChild
      ? indexActiveBackgroundChildren(
          remoteCards.length > 0 ? [...local, ...remoteCards] : local,
          localNodeId,
          undefined,
          environmentId,
        )
      : candidateChildren;
    for (let i = 0; i < local.length; i += 1) {
      const card = local[i]!;
      const affected =
        skippedActiveChildParentKeys.has(card.id) ||
        lineageTouchesAny(card, byCandidateId, skippedIds);
      if (affected) {
        projectedThreads[i] = shell(card, byId, inbox, localChildren, localNodeId, real, environmentId, inboxByThreadId);
      }
    }
  }
  const threads: OrchestrationV2ThreadShell[] = [];
  const archivedThreads: OrchestrationV2ThreadShell[] = [];
  let snapshotSequence = 0;
  for (let i = 0; i < local.length; i += 1) {
    const seq = local[i]!.cardSeq;
    if (seq > snapshotSequence) snapshotSequence = seq;
    const thread = projectedThreads[i]!;
    if (thread.archivedAt === null) threads.push(thread);
    else archivedThreads.push(thread);
  }
  return { // v1 origin/dev apps/server/src/orchestration-v2/ProjectionStore.ts:926.
    schemaVersion: 2,
    snapshotSequence,
    projects: [...real, ...synthetic],
    threads,
    archivedThreads,
  };
}

// M-B map B: same-sequence refreshes still yield updates; remote cards never move the local cursor.
export function applyCardChanged(card: ThreadCard, cards: readonly ThreadCard[] = [card], inbox: readonly DecisionItem[] = [], localNodeId?: string, environmentId?: string): OrchestrationV2ShellStreamItem | null {
  if (card.machine) return null;
  try {
    const byId = new Map(cards.filter((c) => !c.machine).map((c) => [c.id, c]));
    const activeChildren = indexActiveBackgroundChildren(cards, localNodeId, undefined, environmentId);
    return { kind: "thread.updated", sequence: card.cardSeq, location: card.archivedAt ? "archive" : "active", thread: shell(card, byId, inbox, activeChildren, localNodeId, [], environmentId) };
  }
  catch { reportSkipped(card); return null; }
}
export function applyCardRemoved(card: ThreadCard, sequence: number = card.cardSeq): OrchestrationV2ShellStreamItem | null {
  if (card.machine) return null;
  return decodeShellStreamItem({ kind: "thread.removed", sequence, location: card.archivedAt ? "archive" : "active", threadId: card.id });
}

// Incremental helpers for the live shell stream (shellMethod.ts): one card, one folder, the real projects.
export function projectThreadShell(
  card: ThreadCard,
  byId: ReadonlyMap<string, ThreadCard>,
  inbox: readonly DecisionItem[],
  activeChildrenByParent?: ReadonlyMap<string, ReadonlyArray<PendingBackgroundSubagentTask>>,
  localNodeId?: string,
  realProjects: Iterable<PlaceableProject> = [],
  environmentId?: string,
  inboxByThreadId?: ReadonlyMap<string, DecisionItem>,
): OrchestrationV2ThreadShell | null {
  if (card.machine) return null;
  try { return shell(card, byId, inbox, activeChildrenByParent, localNodeId, realProjects, environmentId, inboxByThreadId); } catch { reportSkipped(card); return null; }
}
/** The folder project a card joins: null when it has a project or a registered project holds its checkout. */
export const folderProjectIdOf = (card: ThreadCard, realProjects: Iterable<PlaceableProject> = []): string | null =>
  card.projectId === null && projectHoldingCard(card, realProjects) === null ? folderId(card) : null;
/** The folder project of a card relayed from another machine (its projects are not known here): its checkout there. */
export const remoteFolderProjectIdOf = (card: ThreadCard, nodeId: string): string | null =>
  card.projectId === null ? `${folderPrefix}remote:${encodeURIComponent(nodeId)}:${folderProjectRootOf(card)}` : null;
export function folderProjectShell(id: string, members: Iterable<ThreadCard>): OrchestrationProjectShell | null {
  const group = [...members];
  if (group.length === 0) return null;
  const placement = folderPlacementOf(group[0]!);
  const root = placement.kind === "checkout" ? placement.root : GOAT2_NO_PROJECT_ROOT;
  // Shell titles participate in machine selection. Only scopeProject substitutes a display label.
  const title = placement.kind === "checkout" ? folderTitleOf(root) : GOAT2_NO_PROJECT_TITLE;
  // GOAT 1 merges a repository's checkouts by identity (projectGrouping.ts:120-167); "No project" has none.
  const repositoryIdentity =
    placement.kind === "checkout"
      ? standInRepositoryIdentity(
          group.find((card) => card.repositoryKey)?.repositoryKey,
          placement.exact ? root : undefined,
        )
      : null;
  let minAt = group[0]!.updatedAt;
  let maxAt = minAt;
  let minMs = Date.parse(minAt);
  let maxMs = minMs;
  for (let i = 1; i < group.length; i += 1) {
    const at = group[i]!.updatedAt;
    const ms = Date.parse(at);
    if (Number.isNaN(minMs) || (!Number.isNaN(ms) && ms < minMs)) {
      minAt = at;
      minMs = ms;
    }
    if (Number.isNaN(maxMs) || (!Number.isNaN(ms) && ms > maxMs)) {
      maxAt = at;
      maxMs = ms;
    }
  }
  try {
    return decodeProjectShell({ id, title, workspaceRoot: root, ...(repositoryIdentity ? { repositoryIdentity } : {}), scripts: [], defaultModelSelection: null, createdAt: minAt, updatedAt: maxAt });
  } catch {
    if (!skippedProjectIds.has(id)) { skippedProjectIds.add(id); console.warn("GOAT 2 shell skipped invalid folder project " + id); }
    return null;
  }
}
export function realProjectShells(projects: readonly Project[]): OrchestrationProjectShell[] {
  return projects.filter((project) => !project.deletedAt).flatMap((project) => {
    try { return [decodeProjectShell({ ...project, defaultModelSelection: project.defaultModelSelection ? { ...project.defaultModelSelection, options: project.defaultModelSelection.options ?? undefined } : null })]; }
    catch { if (!skippedProjectIds.has(project.id)) { skippedProjectIds.add(project.id); console.warn("GOAT 2 shell skipped invalid project " + project.id); } return []; }
  });
}
