import {
  OrchestrationV2ShellSnapshot,
  OrchestrationV2ShellStreamItem,
  OrchestrationV2ThreadShell,
  OrchestrationProjectShell,
} from "@goat/contracts";
import type { DecisionItem, Project, ThreadCard } from "@goat2/contracts-rs";
import * as Schema from "effect/Schema";
import * as DateTime from "effect/DateTime";

const date = (value: string | null | undefined) => value == null ? null : DateTime.makeUnsafe(value);

// M-B map B/G: these values are display stand-ins, not authoritative history. createdAt and latestUserMessageAt
// are real card fields since C5-34 (lane A fold, goat2 80faa5aaa2b); an older card without them uses updatedAt / lastActivityAt.
export const STAND_IN_FIELDS = ["itemCount", "visibleItemCount", "latestVisibleMessage", "interactionMode", "lineage.rootThreadId", "createdBy", "creationSource", "workspaceRoot", "lastVisitedAt", "markedUnreadCompletionAt"] as const;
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
    case "question": return "user_input";
    case "signin": return "auth_refresh";
    case "decision": return "user_input";
    // resend is GOAT 2's unknown-run choice (resolve_request kind resend), not a question; the card still shows waiting.
    case "resend": return null;
    default: return null;
  }
}
function shell(card: ThreadCard, byId: ReadonlyMap<string, ThreadCard>, inbox: readonly DecisionItem[]) {
  // M-B map B: a fence stops even a same-sequence live card; future statuses are idle.
  const timing = card as ThreadCard & { createdAt?: string | null; latestUserMessageAt?: string | null };
  const status = card.fenced ? "interrupted" : ({ idle: "idle", queued: "queued", running: "running", needs_you: "waiting", failed: "failed" } as Record<string, string>)[card.status] ?? "idle";
  const kind = requestKind(card.needsYou?.kind);
  const item = kind && inbox.find((entry) => !entry.machine && entry.status === "open" && entry.dock?.threadId === card.id && entry.dock.requestId);
  const parent = parentId(card);
  // M-B map G: traverse available ancestors; an absent ancestor is the best known root.
  let root = card.id;
  const seen = new Set<string>([root]);
  let next = parent;
  while (next && !seen.has(next)) {
    root = next;
    seen.add(next);
    next = byId.get(next) ? parentId(byId.get(next)!) : null;
  }
  // M-B map G: v1 needs both marker and an earlier visit for the unread dot.
  const visit = card.unread ? new Date(Date.parse(card.updatedAt) - 1).toISOString() : card.updatedAt;
  const fork = card.forkedFrom?.runId ? { type: "run", threadId: card.forkedFrom.threadId, runId: card.forkedFrom.runId } : null;
  return Schema.decodeUnknownSync(OrchestrationV2ThreadShell)({
    id: card.id, projectId: card.projectId ?? folderId(card), title: card.title,
    providerInstanceId: card.engine.providerInstanceId,
    modelSelection: { ...card.engine.modelSelection, options: card.engine.modelSelection.options ?? undefined },
    runtimeMode: card.engine.runtimeMode, interactionMode: "default",
    branch: card.workspace?.branch ?? null, worktreePath: card.workspace?.worktreePath ?? null,
    lineage: { parentThreadId: parent, relationshipToParent: card.parent ? "subagent" : card.forkedFrom ? "fork" : null, rootThreadId: root },
    createdBy: "user", creationSource: "web", latestAnswerExcerpt: card.latestAnswerExcerpt.slice(0, 160),
    sideChatOf: card.sideChatOf ?? null, forkedFrom: fork, activeProviderThreadId: null,
    latestRunId: null, activeRunId: card.fenced ? null : card.activeRunId ?? null,
    activityRunStartedAt: card.fenced ? null : date(card.activeRunStartedAt),
    latestRunCompletedAt: date(card.latestRunCompletedAt), status,
    pendingRuntimeRequest: item && kind ? { id: item.dock!.requestId, kind, createdAt: date(card.needsYouAt ?? item.createdAt) } : null,
    latestVisibleMessage: null, latestUserMessageAt: date(timing.latestUserMessageAt === undefined ? card.lastActivityAt : timing.latestUserMessageAt),
    // M-B map G: mobile compares itemCount as a change signal, so use appliedSeq.
    // visibleItemCount stays zero: its positivity means known visible history.
    hasActionableProposedPlan: false, itemCount: card.appliedSeq, visibleItemCount: 0,
    createdAt: date(timing.createdAt ?? card.updatedAt), updatedAt: date(card.updatedAt), archivedAt: date(card.archivedAt),
    settledOverride: card.settledOverride ?? null, settledAt: date(card.settledAt),
    unsettledAt: date(card.unsettledAt), snoozedUntil: date(card.snoozedUntil), snoozedAt: date(card.snoozedAt),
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
  const local = candidates.filter((card) => {
    try { shell(card, byCandidateId, inbox); return true; }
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
  const threads = local.map((card) => shell(card, byId, inbox));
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
export function projectThreadShell(card: ThreadCard, byId: ReadonlyMap<string, ThreadCard>, inbox: readonly DecisionItem[]): OrchestrationV2ThreadShell | null {
  if (card.machine) return null;
  try { return shell(card, byId, inbox); } catch { reportSkipped(card); return null; }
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
