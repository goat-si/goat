// GOAT 2 seam (lane F, wp8 / thread sidebar, structure/72): a GOAT 2 thread card as the v1 thread shell the lifted sidebar
// reads. The card becomes v1's wire OrchestrationV2ThreadShell, decoded with v1's own schema, and v1's presentThreadShell
// derives every row field from it (pending approvals / input, runtime, latest run, lineage, launcher, pin), so the rows,
// priority ranks and launch folds run v1's logic unchanged. Mapping (recorded GOAT 2 deltas):
// - status: idle -> idle; queued -> queued run; running -> running run; needs_you -> waiting run with a pending request;
//   failed -> failed run. A thread that has answered at least once (latestAnswerExcerpt) has a completed latest run.
// - needsYou.kind: approval -> a pending "command" request (v1 Approval); question, decision, signin and resend -> a
//   pending "user_input" request (v1 Input; sign-in and resend wait on the person like a question, structure/71 O-2/O-3).
// - unread: card.unread -> lastVisitedAt just before updatedAt (v1 shows the unseen completion); read -> lastVisitedAt =
//   updatedAt.
// - child vs launched (matches GOAT 1 1:1 — Sidebar.logic.ts:686, launchFold.ts:74-95, threadLaunchState.ts:55-85):
//   * card.parent !== null (local task.create / thread.start / bot worker subagent): createdBy "agent",
//     creationSource "mcp", lineage { parentThreadId, relationshipToParent: "subagent", rootThreadId }, no launchedBy.
//     Subagents never appear as rows or launch-fold items in the left sidebar.
//   * card.parent === null && card.launchedBy != null (thread.launch, remote task.create, ssh.thread_launch, promotion):
//     createdBy "agent", creationSource "mcp", lineage { parentThreadId: null, relationshipToParent: null, rootThreadId: card.id },
//     launchedBy populated (with local launcher's live title when environmentId is null), so SidebarLaunchGroup folds it.
//   * card.parent === null && card.launchedBy == null: normal top-level user thread (createdBy "user", creationSource "web").
// - pin: card.pinnedAt / pinOrderKey (lane C step 3i).
// - side chat: card.sideChatOf -> sideChatOf (P3-T wp5b), so v1's isSideChatThread keeps side chats out of the list
//   (Sidebar.logic.ts:926, launchFold.ts:414) and the side chat tab reads v1's shell (sideChat.logic.ts).
// - The card carries no run start or creation time: both are the card's updatedAt.
// - fenced (lane C C5-3: the host stopped writing this thread after a failed log write): a failed run with no pending
//   request and nothing live, whatever the (possibly stale) status says; the host cannot take an answer for it.
// - a run whose engine could not start (host start_failed_hold, cardSelectors.ts isFailedStartHold): a failed run with no
//   pending request, as GOAT 1 shows it (docs/parity/failed-marks.md); an unconfirmed send's resend stays an input request.
// - background children: a card whose own run is not running/queued lists its running children as v1
//   pendingBackgroundTasks (kind subagent): its direct children (task.create / thread.start subagents on its machine) and
//   its delegate_task launches (remote task.create), found in the cards map, plus the host's children.running count for
//   children the map does not hold. v1's presentThreadShell then parks it at runtime idle and its row says "Waiting"
//   (GOAT 1 models.ts:253, threadListPriority.ts:56, SidebarThreadRow.tsx:610 @ origin/dev aff016ec4).
import * as Schema from "effect/Schema";
import { EnvironmentId, OrchestrationV2ThreadShell, ThreadId, type OrchestrationV2ThreadOpens } from "@goat/contracts";
import { presentThreadShell, type EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { effectiveSnoozed, threadWokeAt, type ThreadSnoozeShell } from "@goat/client-runtime/state/thread-settled";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import type { ThreadCardPullRequest } from "@goat2/contracts-rs";
import { readLocalThreadOpens } from "../../state/threadOpens.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { extractThreadGoal } from "../composer/threadComposerBanners.ts";
import { assignSidebarHostHues, sidebarHostHueClassName } from "../../../components/Sidebar.logic.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { isFailedStartHold } from "../../../../host/cardSelectors.ts";

export type Goat2EnvironmentThreadShell = EnvironmentThreadShell & {
  readonly lastSnoozeWakeAt?: string | null | undefined;
};

/** The card fields the shell is built from (GOAT 2 ThreadCard, structurally). */
export interface Goat2SidebarCard {
  readonly id: string;
  readonly kind: string;
  readonly title: string;
  readonly machine?: { readonly nodeId: string; readonly name: string } | null | undefined;
  readonly botId?: string | null | undefined;
  readonly fenced?: unknown;
  /** P5-W: a failed preparation shows the thread as a failed run. */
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
  readonly engine: { readonly providerInstanceId: string; readonly modelSelection: { readonly instanceId: string; readonly model: string }; readonly runtimeMode: string; readonly cwd: string };
  readonly status: string;
  readonly needsYou: { readonly kind: string; readonly summary: string } | null;
  readonly latestAnswerExcerpt: string;
  /** The run the host says is active (host ThreadCard.activeRunId). */
  readonly activeRunId?: string | null | undefined;
  /** The host's counts of this thread's local children (host ThreadCard.children, derived from its child cards). */
  readonly children?: { readonly running: number } | null | undefined;
  readonly archivedAt: string | null;
  /** When the thread was created (host ThreadCard.createdAt, C5-34). */
  readonly createdAt?: string | null | undefined;
  /** When the person/input side last changed (host ThreadCard.latestUserMessageAt, C5-34). */
  readonly latestUserMessageAt?: string | null | undefined;
  /** Maximum time of user input or run start/finish (host ThreadCard.lastActivityAt). */
  readonly lastActivityAt?: string | null | undefined;
  readonly updatedAt: string;
  /** When the active run started (lane C goat2 cfd4cba): v1's "Working 3m" counts from it; absent means unknown. */
  readonly activeRunStartedAt?: string | null | undefined;
  readonly unread?: boolean | undefined;
  readonly pinnedAt?: string | undefined;
  readonly pinOrderKey?: string | undefined;
  /** Thread action fields the row menu and settle/snooze controls read (host ThreadCard, P5-T). */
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
  /** A title regeneration in progress (host ThreadCard, lane C C5-7). */
  readonly titleRegeneration?: { readonly requestId: string } | null | undefined;
  /** Compact wire-only linked pull request & watch state projected by the host. */
  readonly pullRequests?: ReadonlyArray<ThreadCardPullRequest> | undefined;
  /** True when the latest run started solely from a non-terminal PR watch progress wake. */
  readonly backgroundWake?: boolean | undefined;
}

const PR_STATES: ReadonlySet<string> = new Set(["open", "closed", "merged"]);
const PR_REVIEW_DECISIONS: ReadonlySet<string> = new Set(["approved", "changes-requested", "review-required"]);
const PR_CHECKS_STATES: ReadonlySet<string> = new Set(["passing", "failing", "pending"]);
const PR_MERGEABILITIES: ReadonlySet<string> = new Set(["mergeable", "conflicting", "unknown"]);

function validIsoDateTime(value: string | null | undefined): string | null {
  const trimmed = nonEmptyTrimmed(value);
  return trimmed !== null && Number.isFinite(Date.parse(trimmed)) ? trimmed : null;
}

function wirePullRequestsOf(card: Goat2SidebarCard): ReadonlyArray<Record<string, unknown>> {
  const items = card.pullRequests;
  if (!items || items.length === 0) return [];
  const fallbackIso = validIsoDateTime(card.updatedAt) ?? "1970-01-01T00:00:00.000Z";
  const out: Array<Record<string, unknown>> = [];
  for (const pr of items) {
    const host = nonEmptyTrimmed(pr.host)?.trim() ?? null;
    const repository = nonEmptyTrimmed(pr.repository)?.trim() ?? null;
    const url = nonEmptyTrimmed(pr.url)?.trim() ?? null;
    if (host === null || repository === null || url === null) continue;
    if (!Number.isInteger(pr.number) || pr.number <= 0) continue;
    const linkedAt = validIsoDateTime(pr.linkedAt) ?? fallbackIso;
    const title = nonEmptyTrimmed(pr.title)?.trim() ?? null;
    const headBranch = nonEmptyTrimmed(pr.headBranch)?.trim() ?? null;
    const baseBranch = nonEmptyTrimmed(pr.baseBranch)?.trim() ?? null;
    // A state this client does not know is shown as unknown ("status pending"), never guessed as open
    // (lane goat2_pr_presentation_parity: render unknown honestly).
    const state = PR_STATES.has(pr.state) ? pr.state : null;
    const updatedAt = validIsoDateTime(pr.updatedAt);
    const mergedAt = validIsoDateTime(pr.mergedAt);
    const closedAt = validIsoDateTime(pr.closedAt);
    const snapshot =
      state !== null && title !== null && headBranch !== null && baseBranch !== null
        ? {
            state,
            title,
            headBranch,
            baseBranch,
            isDraft: pr.isDraft === true,
            updatedAt,
            syncedAt: updatedAt ?? linkedAt,
            ...(mergedAt !== null ? { mergedAt } : {}),
            ...(closedAt !== null ? { closedAt } : {}),
            ...(typeof pr.reviewDecision === "string" && PR_REVIEW_DECISIONS.has(pr.reviewDecision)
              ? { reviewDecision: pr.reviewDecision }
              : {}),
            ...(typeof pr.checksState === "string" && PR_CHECKS_STATES.has(pr.checksState)
              ? { checksState: pr.checksState }
              : {}),
            ...(typeof pr.mergeability === "string" && PR_MERGEABILITIES.has(pr.mergeability)
              ? { mergeability: pr.mergeability }
              : {}),
          }
        : null;
    const watchStartedAt = validIsoDateTime(pr.watchStartedAt) ?? linkedAt;
    const watch =
      pr.watching === true
        ? {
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
          }
        : undefined;
    out.push({
      host,
      repository,
      number: pr.number,
      url,
      source: "manual",
      linkedAt,
      snapshot,
      stack: null,
      ...(watch !== undefined ? { watch } : {}),
    });
  }
  return out;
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

export function projectFolderOf(card: Pick<Goat2SidebarCard, "projectId" | "engine">): string {
  return card.projectId ?? card.engine.cwd.split("/").filter(Boolean).at(-1) ?? "";
}

interface BackgroundChild {
  readonly id: string;
  readonly title: string;
  /** On the parent's machine, as a direct child (card.parent); else a delegate_task launch. */
  readonly direct: boolean;
  readonly sameEnvironment: boolean;
}

/** A child holds its parent while it has a live run (GOAT 2 threadComposerBanners isActiveBackgroundChildCard). */
function isActiveBackgroundChild(child: Goat2SidebarCard): boolean {
  if (child.archivedAt !== null || (child.fenced !== undefined && child.fenced !== null)) return false;
  return (
    (child.activeRunId !== undefined && child.activeRunId !== null) ||
    child.status === "running" ||
    child.status === "queued" ||
    child.status === "needs_you"
  );
}

const parentKeyOf = (environmentId: string, threadId: string) => `${environmentId}\u0000${threadId}`;

/** Per cards map: the active children of each parent (by its environment and thread id), built in one pass. */
const activeChildrenIndex = new WeakMap<object, Map<string, BackgroundChild[]>>();

function activeChildrenOf(cards: Readonly<Record<string, Goat2SidebarCard>>): Map<string, BackgroundChild[]> {
  const hit = activeChildrenIndex.get(cards);
  if (hit !== undefined) return hit;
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
      const launcher = resolveLauncher(child, cards);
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
  activeChildrenIndex.set(cards, index);
  return index;
}

/** v1 pendingBackgroundTasks for a card: none while its own run is running/queued (v1 hides them while the parent's run
 * executes, threadExecution derivePendingBackgroundWork) or the host fenced the card. */
function backgroundTasksOf(
  card: Goat2SidebarCard,
  cards: Readonly<Record<string, Goat2SidebarCard>>,
): ReadonlyArray<Record<string, unknown>> {
  if (card.fenced !== undefined && card.fenced !== null) return [];
  if (card.status === "running" || card.status === "queued") return [];
  const children = activeChildrenOf(cards).get(parentKeyOf(cardEnvironmentId(card), card.id)) ?? [];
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
  // Active explicit PR watches project as v1 monitor tasks (orchestrationV2PendingBackgroundWork.ts:328-350):
  // awaited iff checks have not finished (`watchHolding === true`), skipped once merged.
  for (const pr of card.pullRequests ?? []) {
    if (pr.watching !== true || pr.state === "merged") continue;
    const host = nonEmptyTrimmed(pr.host);
    const repository = nonEmptyTrimmed(pr.repository);
    if (host === null || repository === null || !Number.isInteger(pr.number) || pr.number <= 0) continue;
    const startedAt = validIsoDateTime(pr.watchStartedAt);
    tasks.push({
      taskId: `pull-request-watch:${host.toLowerCase()}/${repository.toLowerCase()}#${pr.number}`,
      kind: "monitor",
      description: `Watching pull request #${pr.number}`,
      ...(startedAt !== null ? { startedAt } : {}),
      ...(pr.watchHolding === true ? { awaited: true } : {}),
    });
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
): ResolvedLauncher | null {
  // Subagents (card.parent !== null) never emit launchedBy.
  if (card.parent !== null) return null;
  const launcher = card.launchedBy;
  if (launcher == null) return null;
  // Guard against unknown future launcher kinds or empty thread IDs so v1 schema decode never fails on a card.
  if (!LAUNCHER_KINDS.has(launcher.kind) || nonEmptyTrimmed(launcher.threadId) === null) return null;
  const rawEnvId = nonEmptyTrimmed(launcher.environmentId);
  const cardEnvId = cardEnvironmentId(card);
  const launcherCard = rawEnvId === null
    ? cards[threadKey(launcher.threadId, card.machine)] ?? cards[launcher.threadId]
    : cards[threadKey(launcher.threadId, { nodeId: rawEnvId })] ?? cards[launcher.threadId];
  if (rawEnvId === null) {
    const sameEnvCard = launcherCard && cardEnvironmentId(launcherCard) === cardEnvId ? launcherCard : undefined;
    return { environmentId: null, threadTitle: sameEnvCard?.title };
  }
  // Cross-environment launch: if the launcher card lives in this host's local cards (`machine == null`),
  // its shell uses GOAT2_ENVIRONMENT_ID rather than this machine's mesh nodeId, so map to GOAT2_ENVIRONMENT_ID
  // so v1's launch fold matches `scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, launcher.threadId))`.
  if (launcherCard && cardEnvironmentId(launcherCard) === GOAT2_ENVIRONMENT_ID) {
    return { environmentId: GOAT2_ENVIRONMENT_ID, threadTitle: launcherCard.title };
  }
  const matchingRemoteCard =
    launcherCard && cardEnvironmentId(launcherCard) === rawEnvId ? launcherCard : undefined;
  return { environmentId: rawEnvId, threadTitle: matchingRemoteCard?.title };
}

function wireLaunchedBy(
  card: Goat2SidebarCard,
  cards: Readonly<Record<string, Goat2SidebarCard>>,
): Record<string, unknown> | undefined {
  const resolved = resolveLauncher(card, cards);
  if (resolved === null) return undefined;
  const launcher = card.launchedBy!;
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

/** The v1 wire shell for a card (exported for tests). */
export function cardWireShell(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>): Record<string, unknown> {
  return wireShellWith(card, cards, backgroundTasksOf(card, cards));
}

function wireShellWith(
  card: Goat2SidebarCard,
  cards: Readonly<Record<string, Goat2SidebarCard>>,
  pendingBackgroundTasks: ReadonlyArray<Record<string, unknown>>,
): Record<string, unknown> {
  const fenced = card.fenced !== undefined && card.fenced !== null;
  const failedStart = !fenced && isFailedStartHold(card);
  // A failed workspace preparation (P5-W) is a failed run, never a live one, whatever the waiting input folds the card to.
  const status = fenced || failedStart || card.workspace?.preparation === "failed" ? "failed" : card.status;
  const runStatus = RUN_STATUS[status];
  // A thread that answered, or that the person has not read, has a completed latest run (v1 unseen completions need one).
  const answered = card.latestAnswerExcerpt.length > 0 || card.unread === true;
  const latestRunId = runStatus !== undefined || answered ? `goat2-run:${card.id}` : null;
  const live = status === "queued" || status === "running" || status === "needs_you";
  const kind = fenced || failedStart ? undefined : card.needsYou?.kind;
  const request =
    kind === undefined
      ? null
      : { id: `goat2-request:${card.id}`, kind: kind === "approval" ? "command" : "user_input", createdAt: card.needsYouAt ?? card.updatedAt, blocking: true };
  const opens = readLocalThreadOpens(card.id);
  const isSubagent = card.parent !== null;
  const launchedBy = wireLaunchedBy(card, cards);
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
  // Preserve real createdAt / latestUserMessageAt from ThreadCard so GOAT 1's threadLastPromptAt sort
  // holds stable positions while runs stream updatedAt (threadSort.ts:32-64). Older cards without either
  // field fall back to lastActivityAt / updatedAt.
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
  const pullRequests = wirePullRequestsOf(card);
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
    // The thread's branch and worktree path: worktree cards expose worktreePath so SidebarThreadRow renders
    // ThreadWorktreeIndicator and resolveLocalCheckoutBranchMismatch knows the row is a worktree checkout.
    branch: card.workspace?.branch ?? null,
    worktreePath,
    // Matches GOAT 1 1:1 (Sidebar.logic.ts:686, launchFold.ts:74-95, threadLaunchState.ts:55-85):
    // local parent children are task.create subagents (never rows/launch-fold items);
    // launched threads (parent === null, launchedBy != null) fold under their launcher via SidebarLaunchGroup.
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
    ...(card.latestAnswerExcerpt.length > 0 ? { latestAnswerExcerpt: card.latestAnswerExcerpt.slice(0, 160) } : {}),
    sideChatOf: card.sideChatOf ?? null,
    forkedFrom,
    activeProviderThreadId: null,
    latestRunId,
    latestRunStartedAt: latestRunId === null ? null : (live ? card.activeRunStartedAt : undefined) ?? createdAt,
    // A finished or failed run has completed (v1 ranks an unseen completion, failed included, in Priority).
    ...(live || latestRunId === null ? {} : { latestRunCompletedAt: effectiveCompletedAt }),
    activeRunId: live ? latestRunId : null,
    // v1's working duration counts from here (resolveThreadWorkingStartedAt): the run's own start, or none (plain
    // "Working") while the host has not said; never the card's last update, which restarted the count on every change.
    activityRunStartedAt: live ? (card.activeRunStartedAt ?? null) : null,
    activityRunStatus: status === "running" ? "running" : status === "needs_you" ? "waiting" : null,
    status: runStatus ?? (answered ? "completed" : "idle"),
    ...(card.backgroundWake === true ? { latestRunBackgroundWake: true } : {}),
    ...(pendingBackgroundTasks.length > 0 ? { pendingBackgroundTasks } : {}),
    ...(pullRequests.length > 0 ? { pullRequests } : {}),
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
    pinnedAt: card.pinnedAt ?? null,
    pinOrderKey: card.pinOrderKey ?? null,
    // v1 shows a completion as unseen only against a visit before it (a never-visited thread is not unseen).
    lastVisitedAt: card.unread ? new Date(unreadVisitedMs).toISOString() : readVisitedAt,
    ...(opens ? { opens } : {}),
    deletedAt: null,
  };
}

// Keyed also by the card's environmentId, resolved launcher environmentId & live title, lineage root, persisted open
// stats and its background child tasks (a grandparent or launcher card that arrives/leaves/renames, a machine change, or
// a child that starts or stops invalidates the cache).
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
/** Per thread: the last decoded shell, its environmentId, and the wire shell it came from (as JSON). A card object the
 * WeakMap has not seen (a cards_reset or a cold full sync sends every card again as a new object) reuses its thread's
 * shell when its environmentId and wire shell are unchanged, so only changed threads go through v1's schema decode
 * (about 13 µs each with presentThreadShell; 10,000 threads made a reset ~140 ms, mesh-30). Bounded: the oldest half
 * goes past BY_ID_LIMIT threads. */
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

/** The v1 shell for a card, or null (logged once) when v1 cannot decode it. Cached per card object, and per thread by
 * its environmentId and the exact wire shell v1's schema would decode. */
export function cardShell(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>): Goat2EnvironmentThreadShell | null {
  const envId = cardEnvironmentId(card);
  const resolved = resolveLauncher(card, cards);
  const launcherEnvId = resolved?.environmentId;
  const launcherTitle = resolved?.threadTitle;
  const root = rootOf(card, cards);
  const opens = readLocalThreadOpens(card.id);
  const backgroundTasks = backgroundTasksOf(card, cards);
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
  const wireShell = wireShellWith(card, cards, backgroundTasks);
  const wire = JSON.stringify(wireShell);
  const lastSnoozeWakeAt = nonEmptyTrimmed(card.lastSnoozeWakeAt);
  const same = byId.get(card.id);
  if (same !== undefined && same.envId === envId && same.wire === wire && same.lastSnoozeWakeAt === lastSnoozeWakeAt) {
    shellCache.set(card, { envId, launcherEnvId, launcherTitle, root, opens, background, shell: same.shell });
    return same.shell;
  }
  const exit = decode(wireShell);
  let shell: Goat2EnvironmentThreadShell | null = null;
  if (exit._tag === "Success") {
    const presented = presentThreadShell(envId, exit.value);
    shell = lastSnoozeWakeAt !== null ? { ...presented, lastSnoozeWakeAt } : presented;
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

export const goat2ThreadId = (id: string) => ThreadId.make(id);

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
 * every card, for launchers' titles and roots (the cards themselves by default). */
export function prepareThreadShells(cards: Readonly<Record<string, Goat2SidebarCard>>, all: Readonly<Record<string, Goat2SidebarCard>> = cards): void {
  for (const card of Object.values(cards)) cardShell(card, all);
}
