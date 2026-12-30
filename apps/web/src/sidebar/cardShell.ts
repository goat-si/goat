// Decode cards as v1 shells so ranking and launch folds use the same rules.
// Fenced threads cannot accept answers after a failed log write. Suppress stale
// requests on fences and failed starts, but keep resend prompts for unconfirmed sends.
import { isSuppressedBotAssistantReply, sanitizeBotAssistantText } from "../bot-home/botReplySanitizer.ts";
import { threadAnswerPreview } from "@goat2/client/goat-bot-preview-text";
import * as Schema from "effect/Schema";
import { EnvironmentId, OrchestrationV2ThreadShell, ThreadId, type OrchestrationV2ThreadOpens } from "@goat2/contracts";
import { presentThreadShell, type EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { effectiveSnoozed, threadWokeAt, type ThreadSnoozeShell } from "@goat2/client/runtime/state/threadSettled";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { readLocalThreadOpens } from "../state/threadOpens.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { extractThreadGoal } from "../composer/threadComposerBanners.ts";
import { assignSidebarHostHues, sidebarHostHueClassName } from "../components/Sidebar.logic.ts";
import { resolveLauncherOwnerNode, threadKey } from "../host/threadIdentity.ts";
import { isFailedStartHold } from "../host/cardSelectors.ts";
import { folderPlacementOf, folderTitleOf } from "@goat2/contracts-rs";

export type Goat2EnvironmentThreadShell = EnvironmentThreadShell & {
  readonly lastSnoozeWakeAt?: string | null | undefined;
  readonly organizedParentThreadId?: string | null | undefined;
};

export interface Goat2SidebarCard {
  readonly id: string;
  readonly kind: string;
  readonly title: string;
  readonly machine?: { readonly nodeId: string; readonly name: string } | null | undefined;
  readonly botId?: string | null | undefined;
  readonly fenced?: unknown;
  readonly workspace?: {
    readonly preparation: string | null;
    readonly branch?: string | null;
    readonly mode?: string | null | undefined;
    readonly root?: string | null | undefined;
    readonly worktreePath?: string | null | undefined;
    readonly managed?: boolean | undefined;
  } | null;
  readonly projectId: string | null;
  readonly parent: { readonly threadId: string } | null;
  /** Sidebar only. Missing follows the launcher, null explicitly keeps a top-level row. */
  readonly organizedParentThreadId?: string | null | undefined;
  readonly launchedBy?: {
    readonly kind: string;
    readonly threadId: string;
    readonly environmentId?: string | null | undefined;
    readonly environmentLabel?: string | null | undefined;
    readonly threadTitle?: string | null | undefined;
    readonly via?: string | null | undefined;
    readonly workKind?: string | null | undefined;
    readonly runId?: string | null | undefined;
  } | null | undefined;
  readonly sideChatOf?: string | undefined;
  readonly forkedFrom?: {
    readonly threadId: string;
    readonly epoch?: string | undefined;
    readonly seq: number;
    readonly runId: string | null;
  } | null | undefined;
  readonly effectiveCwd?: string | undefined;
  readonly pullRequests?: ReadonlyArray<{ readonly state: string }> | null | undefined;
  /** Pull requests known by their address alone, without a state (a cloud session names one so). */
  readonly pullRequestLinks?: ReadonlyArray<{ readonly host: string; readonly repository: string; readonly number: number; readonly url: string }> | undefined;
  /** The repository grouping key of the card's folder, served by its owning host (ThreadCard.repositoryKey). */
  readonly repositoryKey?: string | undefined;
  /** Shallow-safe first-parent root commit SHA (40 lowercase hex) used as guarded 2nd-tier grouping key. */
  readonly rootCommitSha?: string | undefined;
  /** The main checkout of the card's folder, served by its owning host (absent from older hosts; folderPlacement.ts). */
  readonly checkout?: { readonly mainRoot?: string | null | undefined } | null | undefined;
  readonly engine: { readonly providerInstanceId: string; readonly modelSelection: { readonly instanceId: string; readonly model: string; readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null }; readonly runtimeMode: string; readonly cwd: string };
  readonly status: string;
  readonly needsYou: { readonly kind: string; readonly summary: string } | null;
  readonly latestAnswerExcerpt: string;
  readonly activeRunId?: string | null | undefined;
  readonly persistencePausedRunId?: string;
  /** The host's counts of this thread's local children (host ThreadCard.children, derived from its child cards). */
  readonly children?: { readonly running: number } | null | undefined;
  readonly archivedAt: string | null;
  readonly createdAt?: string | null | undefined;
  readonly latestUserMessageAt?: string | null | undefined;
  /** Maximum time of user input or run start/finish (host ThreadCard.lastActivityAt). */
  readonly lastActivityAt?: string | null | undefined;
  readonly updatedAt: string;
  /** Native subagents and workflows that run in this thread now, while this client has it open (threads/liveWorkCards.ts). */
  readonly liveWork?: ReadonlyArray<{ readonly taskId: string; readonly kind: "subagent" | "workflow"; readonly title: string | null }> | undefined;
  readonly activeRunStartedAt?: string | null | undefined;
  readonly unread?: boolean | undefined;
  readonly pinnedAt?: string | undefined;
  readonly pinOrderKey?: string | undefined;
  readonly settledOverride?: string | null | undefined;
  readonly settledAt?: string | null | undefined;
  readonly unsettledAt?: string | null | undefined;
  readonly snoozedUntil?: string | null | undefined;
  readonly snoozedAt?: string | null | undefined;
  readonly lastSnoozeWakeAt?: string | null | undefined;
  readonly goal?: unknown;
  /** What can wake a snooze early (host ThreadCard; the snooze rule in host/cardSnooze.ts reads them). */
  readonly needsYouAt?: string | null | undefined;
  readonly openAsks?: number | null | undefined;
  /** Open resend holds (host ThreadCard.openResends); with activeRunId they tell a failed start from a question. */
  readonly openResends?: number | null | undefined;
  readonly latestRunCompletedAt?: string | null | undefined;
  readonly latestRunOutcome?: string | null | undefined;
  readonly autoSettleDisabledAt?: string | null | undefined;
  readonly titleRegeneration?: { readonly requestId: string } | null | undefined;
}

const decode = Schema.decodeUnknownExit(Schema.toCodecJson(OrchestrationV2ThreadShell));
const RUN_STATUS: Record<string, string> = { queued: "queued", running: "running", needs_you: "waiting", failed: "failed" };
const LAUNCHER_KINDS: ReadonlySet<string> = new Set(["launch", "promotion"]);
const LAUNCHER_VIAS: ReadonlySet<string> = new Set(["thread_launch", "create_threads", "ssh_thread_launch", "delegate_task"]);
const LAUNCHER_WORK_KINDS: ReadonlySet<string> = new Set(["coding", "chore"]);

function nonEmptyTrimmed(value: string | null | undefined): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

/** The v1 environment id for a card: its forwarding machine's nodeId when remote, else this host's local environment id. */
export function cardEnvironmentId(card: Pick<Goat2SidebarCard, "machine">): EnvironmentId {
  const nodeId = nonEmptyTrimmed(card.machine?.nodeId);
  return nodeId !== null ? EnvironmentId.make(nodeId) : GOAT2_ENVIRONMENT_ID;
}

/** Without a project, linked worktrees share their main checkout's name. Outside a repo the key is empty. */
export function projectFolderOf(
  card: Pick<Goat2SidebarCard, "projectId" | "engine" | "workspace" | "checkout">,
): string {
  if (card.projectId !== null) return card.projectId;
  const placement = folderPlacementOf(card);
  // The shell key is also used for routing. A friendlier display name must never change it.
  return placement.kind === "checkout" ? folderTitleOf(placement.root) : "";
}

interface BackgroundChild {
  readonly id: string;
  readonly title: string;
  /** On the parent's machine, as a direct child (card.parent); else a delegate_task launch. */
  readonly direct: boolean;
  readonly sameEnvironment: boolean;
}

/** A child holds its parent while it has a live run (GOAT 2 threadComposerBanners isActiveBackgroundChildCard). */
export function isActiveBackgroundChild(child: Goat2SidebarCard): boolean {
  if (child.archivedAt !== null || (child.fenced !== undefined && child.fenced !== null)) return false;
  return (
    (child.activeRunId !== undefined && child.activeRunId !== null) ||
    child.status === "running" ||
    child.status === "queued" ||
    child.status === "needs_you"
  );
}

const parentKeyOf = (environmentId: string, threadId: string) => `${environmentId}\u0000${threadId}`;

/** Per cards map: the active children of each parent (by its environment and thread id), built in one pass for one
 * localNodeId (another one builds it again). */
const activeChildrenIndex = new WeakMap<object, { readonly localNodeId: string | null | undefined; readonly index: Map<string, BackgroundChild[]> }>();

function activeChildrenOf(cards: Readonly<Record<string, Goat2SidebarCard>>, localNodeId: string | null | undefined): Map<string, BackgroundChild[]> {
  const hit = activeChildrenIndex.get(cards);
  if (hit !== undefined && hit.localNodeId === localNodeId) return hit.index;
  const index = new Map<string, BackgroundChild[]>();
  for (const child of Object.values(cards)) {
    if (!isActiveBackgroundChild(child)) continue;
    const childEnvId = cardEnvironmentId(child);
    let parentEnvId: string;
    let parentId: string;
    let direct: boolean;
    if (child.parent !== null) {
      parentEnvId = childEnvId;
      parentId = child.parent.threadId;
      direct = true;
    } else if (child.launchedBy?.via === "delegate_task") {
      const launcher = resolveLauncher(child, cards, localNodeId);
      if (launcher === null) continue;
      parentEnvId = launcher.environmentId ?? childEnvId;
      parentId = child.launchedBy.threadId;
      direct = false;
    } else {
      continue;
    }
    if (parentId === child.id && parentEnvId === childEnvId) continue;
    const key = parentKeyOf(parentEnvId, parentId);
    let list = index.get(key);
    if (list === undefined) {
      list = [];
      index.set(key, list);
    }
    list.push({ id: child.id, title: child.title, direct, sameEnvironment: parentEnvId === childEnvId });
  }
  for (const list of index.values()) list.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  activeChildrenIndex.set(cards, { localNodeId, index });
  return index;
}

/** v1 pendingBackgroundTasks for a card: none while its own run is running/queued (v1 hides them while the parent's run
 * executes, threadExecution derivePendingBackgroundWork) or the host fenced the card. */
function backgroundTasksOf(
  card: Goat2SidebarCard,
  cards: Readonly<Record<string, Goat2SidebarCard>>,
  localNodeId: string | null | undefined,
): ReadonlyArray<Record<string, unknown>> {
  if (card.fenced !== undefined && card.fenced !== null) return [];
  if (card.status === "running" || card.status === "queued") return [];
  const children = activeChildrenOf(cards, localNodeId).get(parentKeyOf(cardEnvironmentId(card), card.id)) ?? [];
  const tasks: Array<Record<string, unknown>> = children.map((child) => ({
    taskId: `goat2-child:${child.id}`,
    kind: "subagent",
    description: child.title.trim() || "Subagent",
    ...(child.sameEnvironment ? { childThreadId: child.id } : {}),
  }));
  // The host counts its own running children even when this map does not hold their cards (a narrow lookup, a peer's
  // children not relayed): the missing ones still hold the thread.
  const direct = children.filter((child) => child.direct).length;
  const running = card.children?.running ?? 0;
  for (let i = direct; i < running; i++) {
    tasks.push({ taskId: `goat2-child-count:${card.id}:${i}`, kind: "subagent", description: "Subagent" });
  }
  for (const work of card.liveWork ?? []) {
    tasks.push({ taskId: `goat2-live:${work.taskId}`, kind: work.kind, description: work.title?.trim() || (work.kind === "workflow" ? "Workflow" : "Subagent") });
  }
  return tasks;
}

function backgroundTasksSignature(tasks: ReadonlyArray<Record<string, unknown>>): string {
  return tasks.length === 0 ? "" : JSON.stringify(tasks);
}

function rootOf(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>): string {
  let at = card;
  const seen = new Set<string>();
  while (at.parent && !seen.has(at.id)) {
    const candidate = cards[threadKey(at.parent.threadId, at.machine)] ?? cards[at.parent.threadId];
    const next = candidate && cardEnvironmentId(candidate) === cardEnvironmentId(at) ? candidate : undefined;
    if (!next) break;
    seen.add(at.id);
    at = next;
  }
  return at.id;
}

interface ResolvedLauncher {
  readonly environmentId: string | null;
  readonly threadTitle: string | undefined;
}

function resolveLauncher(
  card: Goat2SidebarCard,
  cards: Readonly<Record<string, Goat2SidebarCard>>,
  localNodeId: string | null | undefined,
): ResolvedLauncher | null {
  // Subagents (card.parent !== null) never emit launchedBy.
  if (card.parent !== null) return null;
  const launcher = card.launchedBy;
  if (launcher == null) return null;
  // Guard against unknown future launcher kinds or empty thread IDs so v1 schema decode never fails on a card.
  if (!LAUNCHER_KINDS.has(launcher.kind) || nonEmptyTrimmed(launcher.threadId) === null) return null;
  const rawEnvId = nonEmptyTrimmed(launcher.environmentId);
  const cardEnvId = cardEnvironmentId(card);
  if (rawEnvId === null) {
    const launcherCard = cards[threadKey(launcher.threadId, card.machine)] ?? cards[launcher.threadId];
    const sameEnvCard = launcherCard && cardEnvironmentId(launcherCard) === cardEnvId ? launcherCard : undefined;
    return { environmentId: null, threadTitle: sameEnvCard?.title };
  }
  // Match the launcher's shell key even when a third machine sees the launch via Pen.
  // Local cards use GOAT2_ENVIRONMENT_ID. Keep an unresolved remote id so it can
  // never bind to a local thread with the same id when localNodeId is known.
  const owner = resolveLauncherOwnerNode(card, launcher, cards, localNodeId);
  if (owner === undefined) return { environmentId: rawEnvId, threadTitle: undefined };
  if (owner === null) {
    const localCard = cards[launcher.threadId];
    return localCard && cardEnvironmentId(localCard) === GOAT2_ENVIRONMENT_ID
      ? { environmentId: GOAT2_ENVIRONMENT_ID, threadTitle: localCard.title }
      : { environmentId: rawEnvId, threadTitle: undefined };
  }
  // A map that holds the remote launcher under its raw id (no machine-scoped key) still names it.
  const rawCard = cards[launcher.threadId];
  const remoteCard =
    cards[threadKey(launcher.threadId, { nodeId: owner })] ??
    (rawCard && cardEnvironmentId(rawCard) === owner ? rawCard : undefined);
  return { environmentId: owner, threadTitle: remoteCard?.title };
}

function wireLaunchedBy(
  card: Goat2SidebarCard,
  cards: Readonly<Record<string, Goat2SidebarCard>>,
  localNodeId: string | null | undefined,
): Record<string, unknown> | undefined {
  const launcher = card.launchedBy;
  if (launcher == null) return undefined;
  const resolved = resolveLauncher(card, cards, localNodeId);
  if (resolved === null) return undefined;
  const runId = nonEmptyTrimmed(launcher.runId);
  return {
    kind: launcher.kind,
    threadId: launcher.threadId,
    environmentId: resolved.environmentId,
    environmentLabel: launcher.environmentLabel ?? null,
    threadTitle: resolved.threadTitle ?? launcher.threadTitle ?? null,
    ...(typeof launcher.via === "string" && LAUNCHER_VIAS.has(launcher.via) ? { via: launcher.via } : {}),
    ...(typeof launcher.workKind === "string" && LAUNCHER_WORK_KINDS.has(launcher.workKind) ? { workKind: launcher.workKind } : {}),
    ...(runId !== null ? { runId } : {}),
  };
}

function wireShellWith(
  card: Goat2SidebarCard,
  cards: Readonly<Record<string, Goat2SidebarCard>>,
  pendingBackgroundTasks: ReadonlyArray<Record<string, unknown>>,
  localNodeId: string | null | undefined,
): Record<string, unknown> {
  const fenced = card.fenced !== undefined && card.fenced !== null;
  const failedStart = !fenced && isFailedStartHold(card);
  // A failed workspace preparation (P5-W) is a failed run, never a live one, whatever the waiting input folds the card to.
  const status = fenced || failedStart || card.workspace?.preparation === "failed" ? "failed" : card.status;
  const runStatus = RUN_STATUS[status];
  // A thread that answered, or that the person has not read, has a completed latest run (v1 unseen completions need one).
  const silent = card.kind === "bot" && isSuppressedBotAssistantReply(card.latestAnswerExcerpt);
  const preview = silent ? "" : threadAnswerPreview(
    card.kind === "bot" ? sanitizeBotAssistantText(card.latestAnswerExcerpt) : card.latestAnswerExcerpt,
  );
  const answered = (!silent && card.latestAnswerExcerpt.length > 0) || card.unread === true;
  const latestRunId = runStatus !== undefined || answered ? `goat2-run:${card.id}` : null;
  const live = status === "queued" || status === "running" || status === "needs_you";
  const kind = fenced || failedStart ? undefined : card.needsYou?.kind;
  const request =
    kind === undefined
      ? null
      : { id: `goat2-request:${card.id}`, kind: kind === "approval" ? "command" : "user_input", createdAt: card.needsYouAt ?? card.updatedAt, blocking: true };
  const opens = readLocalThreadOpens(card.id);
  const isSubagent = card.parent !== null;
  const launchedBy = wireLaunchedBy(card, cards, localNodeId);
  const forkedFromThreadId = nonEmptyTrimmed(card.forkedFrom?.threadId);
  const forkedFrom =
    forkedFromThreadId !== null && card.forkedFrom != null
      ? {
          type: "run" as const,
          threadId: forkedFromThreadId,
          runId: nonEmptyTrimmed(card.forkedFrom.runId) ?? `fork-seq:${card.forkedFrom.seq}`,
        }
      : null;
  // Any non-local workspace with a worktreePath (managed or unmanaged, local or remote) is a worktree checkout.
  // Explicitly local checkouts (`mode: "local"`) ignore stale worktreePath values.
  const worktreePath =
    card.workspace?.mode !== "local"
      ? nonEmptyTrimmed(card.workspace?.worktreePath)
      : null;
  // Streaming changes updatedAt. Prefer prompt and creation times so the sort stays stable.
  const explicitCreatedAt = nonEmptyTrimmed(card.createdAt);
  const createdAt = explicitCreatedAt ?? nonEmptyTrimmed(card.lastActivityAt) ?? card.updatedAt;
  const explicitPromptAt = nonEmptyTrimmed(card.latestUserMessageAt);
  const latestUserMessageAt = explicitPromptAt ?? (explicitCreatedAt !== null ? null : card.updatedAt);
  const explicitCompleted = nonEmptyTrimmed(card.latestRunCompletedAt);
  const completedAt = explicitCompleted ?? card.updatedAt;
  const completedMs = Date.parse(completedAt);
  const updatedMs = Date.parse(card.updatedAt);
  const wakeHint = nonEmptyTrimmed(card.lastSnoozeWakeAt) ?? nonEmptyTrimmed(card.snoozedUntil);
  const wakeMs = wakeHint !== null ? Date.parse(wakeHint) : Number.NaN;
  const snoozedAtMs = card.snoozedAt ? Date.parse(card.snoozedAt) : Number.NaN;
  const explicitCompletedMs = explicitCompleted !== null ? Date.parse(explicitCompleted) : Number.NaN;
  const unacknowledgeWakePending =
    Number.isFinite(wakeMs) &&
    (!Number.isFinite(snoozedAtMs) || snoozedAtMs <= wakeMs) &&
    (!Number.isFinite(explicitCompletedMs) || explicitCompletedMs < wakeMs);
  const readMsBase =
    Number.isFinite(completedMs) && Number.isFinite(updatedMs) && completedMs > updatedMs
      ? completedMs
      : updatedMs;
  const cappedReadMs =
    unacknowledgeWakePending && Number.isFinite(readMsBase) && readMsBase >= wakeMs
      ? wakeMs - 1
      : readMsBase;
  const effectiveCompletedAt =
    unacknowledgeWakePending && explicitCompleted === null && Number.isFinite(cappedReadMs)
      ? new Date(cappedReadMs).toISOString()
      : completedAt;
  const readVisitedAt = Number.isFinite(cappedReadMs) ? new Date(cappedReadMs).toISOString() : card.updatedAt;
  const unreadVisitedMs = (Number.isFinite(completedMs) ? completedMs : updatedMs) - 1;
  const parsedGoal = extractThreadGoal(card as never);
  return {
    createdBy: isSubagent || launchedBy !== undefined ? "agent" : "user",
    creationSource: isSubagent || launchedBy !== undefined ? "mcp" : "web",
    id: card.id,
    projectId: projectFolderOf(card) || "goat2",
    title: card.title,
    providerInstanceId: card.engine.providerInstanceId,
    modelSelection: card.engine.modelSelection,
    runtimeMode: card.engine.runtimeMode,
    interactionMode: "default",
    // The worktree indicator and branch mismatch check both rely on this path.
    branch: card.workspace?.branch ?? null,
    worktreePath,
    // Subagents have no sidebar rows. Only top-level launches fold under a launcher.
    lineage: isSubagent
      ? {
          parentThreadId: card.parent.threadId,
          relationshipToParent: "subagent",
          rootThreadId: rootOf(card, cards),
        }
      : {
          parentThreadId: null,
          relationshipToParent: null,
          rootThreadId: card.id,
        },
    ...(launchedBy !== undefined ? { launchedBy } : {}),
    ...(preview ? { latestAnswerExcerpt: preview } : {}),
    sideChatOf: card.sideChatOf ?? null,
    forkedFrom,
    activeProviderThreadId: null,
    latestRunId,
    latestRunStartedAt: latestRunId === null ? null : (live ? card.activeRunStartedAt : undefined) ?? createdAt,
    // A finished or failed run has completed (v1 ranks an unseen completion, failed included, in Priority).
    ...(live || latestRunId === null ? {} : { latestRunCompletedAt: effectiveCompletedAt }),
    activeRunId: live ? latestRunId : null,
    // Leave the duration blank until the host reports a start. Using updatedAt resets it on every change.
    activityRunStartedAt: live ? (card.activeRunStartedAt ?? null) : null,
    activityRunStatus: status === "running" ? "running" : status === "needs_you" ? "waiting" : null,
    status: runStatus ?? (answered ? "completed" : "idle"),
    ...(pendingBackgroundTasks.length > 0 ? { pendingBackgroundTasks } : {}),
    pendingRuntimeRequest: request,
    latestVisibleMessage: null,
    latestUserMessageAt,
    hasActionableProposedPlan: false,
    itemCount: 0,
    visibleItemCount: 0,
    createdAt,
    updatedAt: card.updatedAt,
    archivedAt: card.archivedAt,
    settledOverride: card.settledOverride === "settled" || card.settledOverride === "active" ? card.settledOverride : null,
    settledAt: card.settledAt ?? null,
    ...(card.unsettledAt !== undefined ? { unsettledAt: card.unsettledAt } : {}),
    ...(card.snoozedUntil !== undefined ? { snoozedUntil: card.snoozedUntil } : {}),
    ...(card.snoozedAt !== undefined ? { snoozedAt: card.snoozedAt } : {}),
    ...(card.autoSettleDisabledAt !== undefined ? { autoSettleDisabledAt: card.autoSettleDisabledAt } : {}),
    ...(parsedGoal ? { goal: parsedGoal } : {}),
    ...(card.pullRequestLinks ? { pullRequests: card.pullRequestLinks.map((link) => ({ ...link, source: "agent", linkedAt: createdAt, snapshot: null, stack: null })) } : {}),
    pinnedAt: card.pinnedAt ?? null,
    pinOrderKey: card.pinOrderKey ?? null,
    // v1 shows a completion as unseen only against a visit before it (a never-visited thread is not unseen).
    lastVisitedAt: card.unread ? new Date(unreadVisitedMs).toISOString() : readVisitedAt,
    ...(opens ? { opens } : {}),
    deletedAt: null,
  };
}

// The same card can acquire a new launcher title, root, machine, open stats or background tasks.
const shellCache = new WeakMap<
  object,
  {
    readonly envId: EnvironmentId;
    readonly launcherEnvId: string | null | undefined;
    readonly launcherTitle: string | undefined;
    readonly root: string;
    readonly opens: OrchestrationV2ThreadOpens | null;
    readonly background: string;
    readonly shell: EnvironmentThreadShell | null;
  }
>();
// A full sync replaces every card object. Reuse decoded shells across those WeakMap
// misses when the environment, wire data, wake time and sidebar parent match.
// Decoding 10,000 cards took about 140 ms. Evict the oldest half when over capacity.
const byId = new Map<string, { readonly envId: EnvironmentId; readonly wire: string; readonly lastSnoozeWakeAt: string | null; readonly shell: Goat2EnvironmentThreadShell | null }>();
const BY_ID_LIMIT = 40_000;
const reported = new Set<string>();

/** Computes effective wake timestamp across GOAT 1's snooze timer (`threadWokeAt`) and GOAT 2's host `lastSnoozeWakeAt`. */
export function resolveCardWokeAt(
  shell: ThreadSnoozeShell & { readonly lastSnoozeWakeAt?: string | null | undefined },
  now: string,
): string | null {
  const baseWoke = threadWokeAt(shell, { now });
  if (baseWoke !== null) return baseWoke;
  if (effectiveSnoozed(shell, { now })) return null;
  const wakeAt = nonEmptyTrimmed(shell.lastSnoozeWakeAt);
  if (wakeAt === null) return null;
  const wakeMs = Date.parse(wakeAt);
  if (!Number.isFinite(wakeMs)) return null;
  if (shell.snoozedAt) {
    const snoozedAtMs = Date.parse(shell.snoozedAt);
    if (Number.isFinite(snoozedAtMs) && snoozedAtMs > wakeMs) return null;
  }
  return wakeAt;
}

/** Returns unacknowledged wake timestamp for a sidebar/timeline shell, null once acknowledged at or after wake. */
export function effectiveWokeAt(
  shell: Goat2EnvironmentThreadShell,
  now: string,
  threadLastVisitedAtById: Readonly<Record<string, string>>,
): string | null {
  const raw = resolveCardWokeAt(shell, now);
  if (raw === null) return null;
  const key = scopedThreadKey(scopeThreadRef(shell.environmentId, shell.id));
  const localVisited = threadLastVisitedAtById[key];
  if (localVisited && Number.isFinite(Date.parse(localVisited)) && Date.parse(localVisited) >= Date.parse(raw)) {
    return null;
  }
  return raw;
}

/** Decode failures return null and log once per thread. Pass localNodeId to disambiguate
 * remote launchers with colliding ids. Without it, resolveLauncherOwnerNode infers ownership. */
export function cardShell(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>, localNodeId?: string | null): Goat2EnvironmentThreadShell | null {
  const envId = cardEnvironmentId(card);
  const resolved = resolveLauncher(card, cards, localNodeId);
  const launcherEnvId = resolved?.environmentId;
  const launcherTitle = resolved?.threadTitle;
  const root = rootOf(card, cards);
  const opens = readLocalThreadOpens(card.id);
  const backgroundTasks = backgroundTasksOf(card, cards, localNodeId);
  const background = backgroundTasksSignature(backgroundTasks);
  const hit = shellCache.get(card);
  if (
    hit &&
    hit.envId === envId &&
    hit.launcherEnvId === launcherEnvId &&
    hit.launcherTitle === launcherTitle &&
    hit.root === root &&
    hit.opens === opens &&
    hit.background === background
  ) {
    return hit.shell;
  }
  const wireShell = wireShellWith(card, cards, backgroundTasks, localNodeId);
  const wire = JSON.stringify(wireShell);
  const lastSnoozeWakeAt = nonEmptyTrimmed(card.lastSnoozeWakeAt);
  const same = byId.get(card.id);
  if (same !== undefined && same.envId === envId && same.wire === wire && same.lastSnoozeWakeAt === lastSnoozeWakeAt &&
    same.shell?.organizedParentThreadId === card.organizedParentThreadId) {
    shellCache.set(card, { envId, launcherEnvId, launcherTitle, root, opens, background, shell: same.shell });
    return same.shell;
  }
  const exit = decode(wireShell);
  let shell: Goat2EnvironmentThreadShell | null = null;
  if (exit._tag === "Success") {
    const presented = presentThreadShell(envId, exit.value);
    shell = lastSnoozeWakeAt !== null ? { ...presented, lastSnoozeWakeAt } : presented;
    // Keep display organization out of the wire source, lineage and delegated work.
    if (card.organizedParentThreadId !== undefined) shell = { ...shell, organizedParentThreadId: card.organizedParentThreadId };
  } else if (!reported.has(card.id)) {
    reported.add(card.id);
    console.error("v1 sidebar: a thread card v1 cannot decode", { threadId: card.id, message: String(exit.cause) });
  }
  shellCache.set(card, { envId, launcherEnvId, launcherTitle, root, opens, background, shell });
  byId.delete(card.id);
  byId.set(card.id, { envId, wire, lastSnoozeWakeAt, shell });
  if (byId.size > BY_ID_LIMIT) {
    let drop = byId.size - BY_ID_LIMIT / 2;
    for (const id of byId.keys()) {
      if (drop-- <= 0) break;
      byId.delete(id);
    }
  }
  return shell;
}

/** Assigns collision-free Tailwind globe hue classes for all remote machines present in the card list. */
export function remoteEnvironmentHuesOf(cards: ReadonlyArray<Pick<Goat2SidebarCard, "machine">>): {
  readonly hueFor: (environmentId: EnvironmentId) => string;
  readonly key: string;
} {
  const remoteIds: string[] = [];
  const seen = new Set<string>();
  for (const card of cards) {
    const envId = cardEnvironmentId(card);
    if (envId !== GOAT2_ENVIRONMENT_ID && !seen.has(envId)) {
      seen.add(envId);
      remoteIds.push(envId);
    }
  }
  const byId = assignSidebarHostHues(remoteIds);
  const key = [...byId.entries()].map(([id, hue]) => `${id}=${hue}`).join("|");
  return {
    hueFor: (environmentId) =>
      environmentId === GOAT2_ENVIRONMENT_ID ? "" : (byId.get(environmentId) ?? sidebarHostHueClassName(environmentId)),
    key,
  };
}

/** Turns these cards into v1 shells ahead of the list's next draw (a hidden window, mesh-30); cached as cardShell. all:
 * every card, for launchers' titles and roots (the cards themselves by default); localNodeId as cardShell. */
export function prepareThreadShells(cards: Readonly<Record<string, Goat2SidebarCard>>, all: Readonly<Record<string, Goat2SidebarCard>> = cards, localNodeId?: string | null): void {
  for (const card of Object.values(cards)) cardShell(card, all, localNodeId);
}
