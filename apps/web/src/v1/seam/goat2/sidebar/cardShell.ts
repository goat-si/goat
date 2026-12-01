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
// - child: card.parent with kind "worker" -> a v1 launched thread (launchedBy via thread_launch, no subagent lineage)
//   that folds under its parent in SidebarLaunchGroup (v1 foldLaunchedThreads); other children stay v1 task.create
//   subagents (lineage subagent, creationSource mcp, no launchedBy) carried by their owner row (v1 buildSidebarSubagentIndex).
// - pin: card.pinnedAt / pinOrderKey (lane C step 3i).
// - side chat: card.sideChatOf -> sideChatOf (P3-T wp5b), so v1's isSideChatThread keeps side chats out of the list
//   (Sidebar.logic.ts:926, launchFold.ts:414) and the side chat tab reads v1's shell (sideChat.logic.ts).
// - The card carries no run start or creation time: both are the card's updatedAt.
// - fenced (lane C C5-3: the host stopped writing this thread after a failed log write): a failed run with no pending
//   request and nothing live, whatever the (possibly stale) status says; the host cannot take an answer for it.
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadShell, ThreadId, type OrchestrationV2ThreadOpens } from "@goat/contracts";
import { presentThreadShell, type EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { readLocalThreadOpens } from "../../state/threadOpens.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

/** The card fields the shell is built from (GOAT 2 ThreadCard, structurally). */
export interface Goat2SidebarCard {
  readonly id: string;
  readonly kind: string;
  readonly title: string;
  readonly botId?: string | null | undefined;
  readonly fenced?: unknown;
  /** P5-W: a failed preparation shows the thread as a failed run. */
  readonly workspace?: { readonly preparation: string | null; readonly branch?: string | null } | null;
  readonly projectId: string | null;
  readonly parent: { readonly threadId: string } | null;
  readonly sideChatOf?: string | undefined;
  readonly engine: { readonly providerInstanceId: string; readonly modelSelection: { readonly instanceId: string; readonly model: string }; readonly runtimeMode: string; readonly cwd: string };
  readonly status: string;
  readonly needsYou: { readonly kind: string; readonly summary: string } | null;
  readonly latestAnswerExcerpt: string;
  readonly archivedAt: string | null;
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
  /** What can wake a snooze early (host ThreadCard; the snooze rule in host/cardSnooze.ts reads them). */
  readonly needsYouAt?: string | null | undefined;
  readonly openAsks?: number | null | undefined;
  readonly latestRunCompletedAt?: string | null | undefined;
  readonly autoSettleDisabledAt?: string | null | undefined;
  /** A title regeneration in progress (host ThreadCard, lane C C5-7). */
  readonly titleRegeneration?: { readonly requestId: string } | null | undefined;
}

const decode = Schema.decodeUnknownExit(Schema.toCodecJson(OrchestrationV2ThreadShell));
const RUN_STATUS: Record<string, string> = { queued: "queued", running: "running", needs_you: "waiting", failed: "failed" };

export function projectFolderOf(card: Pick<Goat2SidebarCard, "projectId" | "engine">): string {
  return card.projectId ?? card.engine.cwd.split("/").filter(Boolean).at(-1) ?? "";
}

function rootOf(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>): string {
  let at = card;
  const seen = new Set<string>();
  while (at.parent && !seen.has(at.id)) {
    const next = cards[at.parent.threadId];
    if (!next) break;
    seen.add(at.id);
    at = next;
  }
  return at.id;
}

/**
 * Whether a child card folds under its parent in the Threads sidebar (`SidebarLaunchGroup`).
 * Only non-bot worker children fold in the Threads sidebar; bot-owned children (`botId != null`
 * or parent `kind === "bot"`, since bot threads are omitted from Threads) and non-worker children
 * remain on the subagent path so they never leak as orphan top-level thread rows.
 */
export function isSidebarLaunchedWorker(
  card: Pick<Goat2SidebarCard, "kind" | "parent" | "botId">,
  cards: Readonly<Record<string, Pick<Goat2SidebarCard, "kind">>>,
): boolean {
  if (card.parent === null || card.kind !== "worker") return false;
  if (card.botId !== undefined && card.botId !== null) return false;
  if (cards[card.parent.threadId]?.kind === "bot") return false;
  return true;
}

/** The v1 wire shell for a card (exported for tests). */
export function cardWireShell(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>): Record<string, unknown> {
  const fenced = card.fenced !== undefined && card.fenced !== null;
  // A failed workspace preparation (P5-W) is a failed run, never a live one, whatever the waiting input folds the card to.
  const status = fenced || card.workspace?.preparation === "failed" ? "failed" : card.status;
  const runStatus = RUN_STATUS[status];
  // A thread that answered, or that the person has not read, has a completed latest run (v1 unseen completions need one).
  const answered = card.latestAnswerExcerpt.length > 0 || card.unread === true;
  const latestRunId = runStatus !== undefined || answered ? `goat2-run:${card.id}` : null;
  const live = status === "queued" || status === "running" || status === "needs_you";
  const kind = fenced ? undefined : card.needsYou?.kind;
  const request =
    kind === undefined
      ? null
      : { id: `goat2-request:${card.id}`, kind: kind === "approval" ? "command" : "user_input", createdAt: card.updatedAt, blocking: true };
  const opens = readLocalThreadOpens(card.id);
  const isWorkerChild = isSidebarLaunchedWorker(card, cards);
  return {
    createdBy: card.parent ? "agent" : "user",
    creationSource: card.parent ? "mcp" : "web",
    id: card.id,
    projectId: projectFolderOf(card) || "goat2",
    title: card.title,
    providerInstanceId: card.engine.providerInstanceId,
    modelSelection: card.engine.modelSelection,
    runtimeMode: card.engine.runtimeMode,
    interactionMode: "default",
    // The thread's branch (v1 shows it in the row's details tooltip); the worktree path stays unset, so v1 runs no git
    // lookups for it. Whoever wires live git status into the row (useSidebarBranch) must also set worktreePath
    // for worktree cards, or v1 compares a worktree's branch with the project checkout and warns of a mismatch
    // (SidebarThreadRow resolveLocalCheckoutBranchMismatch; cc-03 P3 on 91f31085).
    branch: card.workspace?.branch ?? null,
    worktreePath: null,
    // Worker children fold under their parent as v1 launched threads (SidebarLaunchGroup); other children stay v1
    // task.create subagents (Sidebar.logic.ts:686) carried by their owner row.
    lineage: {
      parentThreadId: card.parent?.threadId ?? null,
      relationshipToParent: card.parent ? (isWorkerChild ? null : "subagent") : null,
      rootThreadId: rootOf(card, cards),
    },
    ...(isWorkerChild && card.parent
      ? {
          launchedBy: {
            kind: "launch",
            threadId: card.parent.threadId,
            environmentId: null,
            environmentLabel: null,
            threadTitle: cards[card.parent.threadId]?.title ?? null,
            via: "thread_launch",
          },
        }
      : {}),
    ...(card.latestAnswerExcerpt.length > 0 ? { latestAnswerExcerpt: card.latestAnswerExcerpt.slice(0, 160) } : {}),
    sideChatOf: card.sideChatOf ?? null,
    forkedFrom: null,
    activeProviderThreadId: null,
    latestRunId,
    latestRunStartedAt: latestRunId === null ? null : (live ? card.activeRunStartedAt : undefined) ?? card.updatedAt,
    // A finished or failed run has completed (v1 ranks an unseen completion, failed included, in Priority).
    ...(live || latestRunId === null ? {} : { latestRunCompletedAt: card.updatedAt }),
    activeRunId: live ? latestRunId : null,
    // v1's working duration counts from here (resolveThreadWorkingStartedAt): the run's own start, or none (plain
    // "Working") while the host has not said; never the card's last update, which restarted the count on every change.
    activityRunStartedAt: live ? (card.activeRunStartedAt ?? null) : null,
    activityRunStatus: status === "running" ? "running" : status === "needs_you" ? "waiting" : null,
    status: runStatus ?? (answered ? "completed" : "idle"),
    pendingRuntimeRequest: request,
    latestVisibleMessage: null,
    latestUserMessageAt: card.updatedAt,
    hasActionableProposedPlan: false,
    itemCount: 0,
    visibleItemCount: 0,
    createdAt: card.updatedAt,
    updatedAt: card.updatedAt,
    archivedAt: card.archivedAt,
    settledOverride: card.settledOverride === "settled" || card.settledOverride === "active" ? card.settledOverride : null,
    settledAt: card.settledAt ?? null,
    ...(card.unsettledAt !== undefined ? { unsettledAt: card.unsettledAt } : {}),
    ...(card.snoozedUntil !== undefined ? { snoozedUntil: card.snoozedUntil } : {}),
    ...(card.snoozedAt !== undefined ? { snoozedAt: card.snoozedAt } : {}),
    ...(card.autoSettleDisabledAt !== undefined ? { autoSettleDisabledAt: card.autoSettleDisabledAt } : {}),
    pinnedAt: card.pinnedAt ?? null,
    pinOrderKey: card.pinOrderKey ?? null,
    // v1 shows a completion as unseen only against a visit before it (a never-visited thread is not unseen).
    lastVisitedAt: card.unread ? new Date(Date.parse(card.updatedAt) - 1).toISOString() : card.updatedAt,
    ...(opens ? { opens } : {}),
    deletedAt: null,
  };
}

// Keyed also by the launcher's title and kind, lineage root, and persisted open stats (a grandparent that arrives,
// leaves or is archived changes the root; a palette pick updates opens without changing the host card object).
const shellCache = new WeakMap<object, { readonly parentTitle: string | undefined; readonly parentKind: string | undefined; readonly root: string; readonly opens: OrchestrationV2ThreadOpens | null; readonly shell: EnvironmentThreadShell | null }>();
/** Per thread: the last decoded shell and the wire shell it came from (as JSON). A card object the WeakMap has not seen
 * (a cards_reset or a cold full sync sends every card again as a new object) reuses its thread's shell when its wire
 * shell is unchanged, so only changed threads go through v1's schema decode (about 13 µs each with presentThreadShell;
 * 10,000 threads made a reset ~140 ms, mesh-30). Bounded: the oldest half goes past BY_ID_LIMIT threads. */
const byId = new Map<string, { readonly wire: string; readonly shell: EnvironmentThreadShell | null }>();
const BY_ID_LIMIT = 40_000;
const reported = new Set<string>();

/** The v1 shell for a card, or null (logged once) when v1 cannot decode it. Cached per card object, and per thread by
 * the exact wire shell v1's schema would decode. */
export function cardShell(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>): EnvironmentThreadShell | null {
  const parentCard = card.parent ? cards[card.parent.threadId] : undefined;
  const parentTitle = parentCard?.title;
  const parentKind = parentCard?.kind;
  const root = rootOf(card, cards);
  const opens = readLocalThreadOpens(card.id);
  const hit = shellCache.get(card);
  if (hit && hit.parentTitle === parentTitle && hit.parentKind === parentKind && hit.root === root && hit.opens === opens) return hit.shell;
  const wireShell = cardWireShell(card, cards);
  const wire = JSON.stringify(wireShell);
  const same = byId.get(card.id);
  if (same !== undefined && same.wire === wire) {
    shellCache.set(card, { parentTitle, parentKind, root, opens, shell: same.shell });
    return same.shell;
  }
  const exit = decode(wireShell);
  let shell: EnvironmentThreadShell | null = null;
  if (exit._tag === "Success") shell = presentThreadShell(GOAT2_ENVIRONMENT_ID, exit.value);
  else if (!reported.has(card.id)) {
    reported.add(card.id);
    console.error("v1 sidebar: a thread card v1 cannot decode", { threadId: card.id, message: String(exit.cause) });
  }
  shellCache.set(card, { parentTitle, parentKind, root, opens, shell });
  byId.delete(card.id);
  byId.set(card.id, { wire, shell });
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

/** Turns these cards into v1 shells ahead of the list's next draw (a hidden window, mesh-30); cached as cardShell. all:
 * every card, for launchers' titles and roots (the cards themselves by default). */
export function prepareThreadShells(cards: Readonly<Record<string, Goat2SidebarCard>>, all: Readonly<Record<string, Goat2SidebarCard>> = cards): void {
  for (const card of Object.values(cards)) cardShell(card, all);
}
