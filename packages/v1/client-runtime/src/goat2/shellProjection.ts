import {
  OrchestrationV2ShellSnapshot,
  OrchestrationV2ShellStreamItem,
  OrchestrationV2ThreadLauncher,
  OrchestrationV2ThreadShell,
  OrchestrationProjectShell,
} from "@goat/contracts";
import type { DecisionItem, LaunchLineage, Project, ThreadCard } from "@goat2/contracts-rs";
import * as Schema from "effect/Schema";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";

const date = (value: string | null | undefined) => value == null ? null : DateTime.makeUnsafe(value);
const decodeThreadLauncher = Schema.decodeUnknownOption(OrchestrationV2ThreadLauncher);

export interface Goat2ThreadVisitAck {
  readonly seq: number;
  readonly visitedAt: string | null;
  readonly wokeAt: string | null;
  readonly suppressCurrentWake?: {
    readonly afterSeq: number;
    readonly previousWakeAt: string | null;
  };
}

const parseTimestampMs = (value: string | null | undefined): number | null => {
  if (typeof value !== "string") return null;
  const parsed = Date.parse(value);
  return Number.isNaN(parsed) ? null : parsed;
};

function isSuppressedManualUnsnooze(
  card: ThreadCard,
  visitAck?: Goat2ThreadVisitAck,
): boolean {
  const suppress = visitAck?.suppressCurrentWake;
  return (
    card.snoozedUntil == null &&
    suppress !== undefined &&
    card.appliedSeq > suppress.afterSeq &&
    card.lastSnoozeWakeAt != null &&
    card.lastSnoozeWakeAt !== suppress.previousWakeAt
  );
}

function resolveActiveTimerWakeMs(
  card: ThreadCard,
  latestUserMessageAt: string | null | undefined,
  visitAck?: Goat2ThreadVisitAck,
): number | null {
  if (card.snoozedUntil != null) return null;
  if (isSuppressedManualUnsnooze(card, visitAck)) return null;
  const lastWakeMs = parseTimestampMs(card.lastSnoozeWakeAt);
  if (lastWakeMs === null) return null;
  const pinnedMs = parseTimestampMs(card.pinnedAt);
  if (pinnedMs !== null && pinnedMs >= lastWakeMs) return null;
  if (!card.unread) {
    for (const candidate of [
      card.lastActivityAt,
      card.latestRunCompletedAt,
      latestUserMessageAt,
      card.settledAt,
      card.unsettledAt,
    ]) {
      const candidateMs = parseTimestampMs(candidate);
      if (candidateMs !== null && candidateMs > lastWakeMs) {
        return null;
      }
    }
  }
  return lastWakeMs;
}

function resolveCardVisitedAt(
  card: ThreadCard,
  latestUserMessageAt: string | null | undefined,
  visitAck?: Goat2ThreadVisitAck,
): string {
  const updatedAtMs = Date.parse(card.updatedAt);
  const activeTimerWakeMs = resolveActiveTimerWakeMs(card, latestUserMessageAt, visitAck);
  let baseVisitMs = updatedAtMs;
  const suppressedUnsnooze = isSuppressedManualUnsnooze(card, visitAck);
  if (card.unread) {
    let earliestMs = updatedAtMs;
    for (const candidate of [
      card.snoozedUntil,
      suppressedUnsnooze ? null : card.lastSnoozeWakeAt,
      card.needsYouAt,
      card.latestRunCompletedAt,
    ]) {
      const candidateMs = parseTimestampMs(candidate);
      if (candidateMs !== null && candidateMs < earliestMs) {
        earliestMs = candidateMs;
      }
    }
    baseVisitMs = earliestMs - 1;
  } else if (activeTimerWakeMs !== null) {
    baseVisitMs = Math.min(updatedAtMs, activeTimerWakeMs) - 1;
  }
  if (visitAck && visitAck.visitedAt !== null && !(card.unread && card.appliedSeq > visitAck.seq)) {
    const ackMs = parseTimestampMs(visitAck.visitedAt);
    const currentWake =
      card.snoozedUntil != null
        ? card.snoozedUntil
        : activeTimerWakeMs !== null
          ? (card.lastSnoozeWakeAt ?? null)
          : null;
    const staleForNewWake =
      card.appliedSeq > visitAck.seq &&
      visitAck.wokeAt !== null &&
      currentWake !== null &&
      currentWake !== visitAck.wokeAt;
    if (ackMs !== null && !staleForNewWake) {
      return new Date(Math.max(baseVisitMs, ackMs)).toISOString();
    }
  }
  return new Date(baseVisitMs).toISOString();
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

// M-B map B/G: no request without a pending inbox dock and a known kind.
function requestKind(kind: string | undefined): "permission" | "user_input" | "auth_refresh" | null {
  switch (kind) {
    case "approval": return "permission";
    case "secret": return "permission";
    case "handoff": return "permission";
    case "question": return "user_input";
    case "signin": return "auth_refresh";
    case "decision": return "user_input";
    // resend is GOAT 2's unknown-run choice (resolve_request kind resend), not a question; the card still shows waiting.
    case "resend": return null;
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

export function indexActiveBackgroundChildren(
  cards: Iterable<ThreadCard>,
): Map<string, Array<PendingBackgroundSubagentTask>> {
  const byParent = new Map<string, Array<PendingBackgroundSubagentTask>>();
  for (const candidate of cards) {
    if (candidate.machine) continue;
    const parentThreadId = candidate.parent?.threadId;
    if (!parentThreadId || !isActiveChildBackgroundCard(candidate)) continue;
    let list = byParent.get(parentThreadId);
    if (list === undefined) {
      list = [];
      byParent.set(parentThreadId, list);
    }
    list.push({
      taskId: candidate.id,
      kind: "subagent",
      description: candidate.title.trim() || "Subagent",
      childThreadId: candidate.id,
      ...(candidate.activeRunStartedAt ? { startedAt: candidate.activeRunStartedAt } : {}),
    });
  }
  return byParent;
}

function pendingBackgroundTasksFor(
  card: ThreadCard,
  byId: ReadonlyMap<string, ThreadCard>,
  activeChildrenByParent?: ReadonlyMap<string, ReadonlyArray<PendingBackgroundSubagentTask>>,
): ReadonlyArray<PendingBackgroundSubagentTask> {
  // Match GOAT 1 orchestrationV2PendingBackgroundWork: hide background-work rows while the parent itself is running.
  if (hasActiveParentRun(card)) return [];
  return withCountedChildren(card, childTasksFor(card, byId, activeChildrenByParent));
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
): ReadonlyArray<PendingBackgroundSubagentTask> {
  if (activeChildrenByParent !== undefined) {
    return activeChildrenByParent.get(card.id) ?? [];
  }
  const tasks: Array<PendingBackgroundSubagentTask> = [];
  for (const candidate of byId.values()) {
    if (candidate.parent?.threadId !== card.id) continue;
    if (!isActiveChildBackgroundCard(candidate)) continue;
    tasks.push({
      taskId: candidate.id,
      kind: "subagent",
      description: candidate.title.trim() || "Subagent",
      childThreadId: candidate.id,
      ...(candidate.activeRunStartedAt ? { startedAt: candidate.activeRunStartedAt } : {}),
    });
  }
  return tasks;
}

function shell(
  card: ThreadCard,
  byId: ReadonlyMap<string, ThreadCard>,
  inbox: readonly DecisionItem[],
  activeChildrenByParent?: ReadonlyMap<string, ReadonlyArray<PendingBackgroundSubagentTask>>,
  visitAck?: Goat2ThreadVisitAck,
) {
  // M-B map B: a fence stops even a same-sequence live card; future statuses are idle.
  const timing = card as ThreadCard & { createdAt?: string | null; latestUserMessageAt?: string | null };
  const status = card.fenced ? "interrupted" : ({ idle: "idle", queued: "queued", running: "running", needs_you: "waiting", failed: "failed" } as Record<string, string>)[card.status] ?? "idle";
  const rawNeedsKind = card.needsYou?.kind;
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
  // M-B map G: v1 needs both marker and an earlier visit for the unread dot.
  const latestUserMessageAt = timing.latestUserMessageAt === undefined ? card.lastActivityAt : timing.latestUserMessageAt;
  const visit = resolveCardVisitedAt(card, latestUserMessageAt, visitAck);
  const fork = card.forkedFrom?.runId ? { type: "run", threadId: card.forkedFrom.threadId, runId: card.forkedFrom.runId } : null;
  const launchedBy = projectLaunchLineage(card.launchedBy);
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
  return Schema.decodeUnknownSync(OrchestrationV2ThreadShell)({
    id: card.id, projectId: card.projectId ?? folderId(card), title: card.title,
    providerInstanceId: card.engine.providerInstanceId,
    modelSelection: { ...card.engine.modelSelection, options: card.engine.modelSelection.options ?? undefined },
    runtimeMode: card.engine.runtimeMode, interactionMode: "default",
    branch: card.workspace?.branch ?? null, worktreePath: card.workspace?.worktreePath ?? null,
    ...(card.effectiveCwd?.trim() ? { effectiveCwd: card.effectiveCwd.trim() } : {}),
    ...(card.workspace?.mode ? { workspaceMode: card.workspace.mode } : {}),
    lineage: { parentThreadId: parent, relationshipToParent: card.parent ? "subagent" : card.forkedFrom ? "fork" : null, rootThreadId: root },
    ...(launchedBy !== undefined ? { launchedBy } : {}),
    createdBy: attribution.createdBy, creationSource: attribution.creationSource, latestAnswerExcerpt: card.latestAnswerExcerpt.slice(0, 160),
    sideChatOf: card.sideChatOf ?? null, forkedFrom: fork, activeProviderThreadId,
    // P0 "A turn waits forever when the model never answers": the run's wait on its model.
    ...(card.providerWait && !card.fenced ? { providerWait: card.providerWait } : {}),
    latestRunId: null, activeRunId: card.fenced ? null : card.activeRunId ?? null,
    activityRunStartedAt: card.fenced ? null : date(card.activeRunStartedAt),
    latestRunCompletedAt: date(card.latestRunCompletedAt), status,
    pendingBackgroundTasks: pendingBackgroundTasksFor(card, byId, activeChildrenByParent),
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
    lastSnoozeWakeAt: isSuppressedManualUnsnooze(card, visitAck) ? null : date(card.lastSnoozeWakeAt),
    pinnedAt: date(card.pinnedAt), pinOrderKey: card.pinOrderKey ?? null,
    autoSettleDisabledAt: date(card.autoSettleDisabledAt),
    notificationCompletedAt: null, markedUnreadCompletionAt: card.unread ? date(card.updatedAt) : null, lastVisitedAt: date(visit), deletedAt: null,
  });
}

// M-B map B/G: synthetic folder IDs cannot be used as real project command targets.
export function projectShellSnapshot(cards: readonly ThreadCard[], projects: readonly Project[], environmentId: string, inbox: readonly DecisionItem[] = []): OrchestrationV2ShellSnapshot {
  // M-B map I: the environment scopes the caller's cache; cardSeq alone is not a resume token.
  void environmentId;
  const candidates = cards.filter((card) => !card.machine);
  const byCandidateId = new Map(candidates.map((card) => [card.id, card]));
  const candidateChildren = indexActiveBackgroundChildren(candidates);
  const local = candidates.filter((card) => {
    try { shell(card, byCandidateId, inbox, candidateChildren); return true; }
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
  const localChildren = indexActiveBackgroundChildren(local);
  const threads = local.map((card) => shell(card, byId, inbox, localChildren));
  return { // v1 origin/dev apps/server/src/orchestration-v2/ProjectionStore.ts:926.
  schemaVersion: 2, snapshotSequence: local.reduce((n, card) => Math.max(n, card.cardSeq), 0), projects: [...real, ...synthetic], threads: threads.filter((thread) => thread.archivedAt === null), archivedThreads: threads.filter((thread) => thread.archivedAt !== null) };
}

// M-B map B: same-sequence refreshes still yield updates; remote cards never move the local cursor.
export function applyCardChanged(card: ThreadCard, cards: readonly ThreadCard[] = [card], inbox: readonly DecisionItem[] = []): OrchestrationV2ShellStreamItem | null {
  if (card.machine) return null;
  try { return { kind: "thread.updated", sequence: card.cardSeq, location: card.archivedAt ? "archive" : "active", thread: shell(card, new Map(cards.filter((c) => !c.machine).map((c) => [c.id, c])), inbox) }; }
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
  visitAck?: Goat2ThreadVisitAck,
): OrchestrationV2ThreadShell | null {
  if (card.machine) return null;
  try { return shell(card, byId, inbox, activeChildrenByParent, visitAck); } catch { reportSkipped(card); return null; }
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
