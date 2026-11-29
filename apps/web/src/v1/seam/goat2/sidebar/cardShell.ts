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
// - launcher: card.parent -> launchedBy {kind: launch, via: thread_launch}, lineage parent / root (folds under it).
// - pin: card.pinnedAt / pinOrderKey (lane C step 3i).
// - settle / snooze (P5-U on lane C's C5-2c fields): settledOverride, settledAt, unsettledAt, snoozedUntil, snoozedAt and
//   autoSettleDisabledAt carry over by name (v1 orchestrationV2.ts:2055-2062), so v1's priority ranks, effectiveSnoozed,
//   canSnooze and the row's Settle / Un-settle / Wake actions read the host's own state.
// - side chat: card.sideChatOf -> sideChatOf (P3-T wp5b), so v1's isSideChatThread keeps side chats out of the list
//   (Sidebar.logic.ts:926, launchFold.ts:414) and the side chat tab reads v1's shell (sideChat.logic.ts).
// - Times (P5-U, on lane C's C5-2c card times, as the host reads them in thread_actions/rules.rs CardTimes): the open
//   request's createdAt is needsYouAt; unknown, or with more than one ask open (needsYouAt is the oldest), it is put after
//   the snooze so a snoozed question stays visible (rules.rs is_snoozed). The latest run completed at
//   latestRunCompletedAt; unknown, a failed run of a snoozed thread finished at the snooze (an unknown finish never wakes
//   a snooze; v1 otherwise reads the runtime's update time) and any other finished run falls back to updatedAt.
//   latestUserMessageAt is lastActivityAt (none when unknown), so unrelated card
//   updates never look like an unadopted message (v1 hasQueuedTurnStart).
// - lastVisitedAt: just before the completion for an unread card; for a read card the completion (else the last
//   activity) or the person's latest seen snooze wake (wokeAckAt), whichever is later, so a snooze that runs out reads as
//   v1's Woke until it is seen (isThreadWoke).
// - The card carries no run start or creation time: both are the card's updatedAt.
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadShell, ThreadId } from "@goat/contracts";
import { presentThreadShell, type EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { threadWokeAt } from "@goat/client-runtime/state/thread-settled";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

/** The card fields the shell is built from (GOAT 2 ThreadCard, structurally). */
export interface Goat2SidebarCard {
  readonly id: string;
  readonly kind: string;
  readonly title: string;
  readonly projectId: string | null;
  readonly parent: { readonly threadId: string } | null;
  readonly sideChatOf?: string | undefined;
  readonly engine: { readonly providerInstanceId: string; readonly modelSelection: { readonly instanceId: string; readonly model: string }; readonly runtimeMode: string; readonly cwd: string };
  readonly status: string;
  readonly needsYou: { readonly kind: string; readonly summary: string } | null;
  readonly latestAnswerExcerpt: string;
  readonly archivedAt: string | null;
  readonly updatedAt: string;
  readonly unread?: boolean | undefined;
  readonly pinnedAt?: string | undefined;
  readonly pinOrderKey?: string | undefined;
  /** Forward tolerant on the wire (contracts SettledOverride); the shell keeps v1's two values and reads others as none. */
  readonly settledOverride?: string | null | undefined;
  readonly settledAt?: string | null | undefined;
  readonly unsettledAt?: string | null | undefined;
  readonly snoozedUntil?: string | null | undefined;
  readonly snoozedAt?: string | null | undefined;
  readonly autoSettleDisabledAt?: string | null | undefined;
  readonly needsYouAt?: string | null | undefined;
  readonly openAsks?: number | undefined;
  readonly latestRunCompletedAt?: string | null | undefined;
  readonly lastActivityAt?: string | null | undefined;
  /** The host's last snooze wake (timer, Wake or pin; C5-2c); read by the list when the host retired the snooze. */
  readonly lastSnoozeWakeAt?: string | null | undefined;
  /** Client side (ThreadMode, ui-state wokeAcks): the latest snooze wake this person has seen. */
  readonly wokeAckAt?: string | undefined;
}

const decode = Schema.decodeUnknownExit(Schema.toCodecJson(OrchestrationV2ThreadShell));
const RUN_STATUS: Record<string, string> = { queued: "queued", running: "running", needs_you: "waiting", failed: "failed" };

const ms = (iso: string | null | undefined) => (iso ? Date.parse(iso) : NaN);
/** The later of two times (ISO); an unparsable one loses. */
function later(a: string, b: string | null | undefined): string {
  return Number.isFinite(ms(b)) && !(ms(a) >= ms(b)) ? b! : a;
}

export function projectFolderOf(card: Pick<Goat2SidebarCard, "projectId" | "engine">): string {
  return card.projectId ?? card.engine.cwd.split("/").filter(Boolean).at(-1) ?? "";
}

function rootOf(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>): string {
  let at = card;
  const seen = new Set<string>();
  while (at.parent && cards[at.parent.threadId] && !seen.has(at.id)) {
    seen.add(at.id);
    at = cards[at.parent.threadId]!;
  }
  return at.id;
}

/** The v1 wire shell for a card (exported for tests). */
export function cardWireShell(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>): Record<string, unknown> {
  const runStatus = RUN_STATUS[card.status];
  // A thread that answered, or that the person has not read, has a completed latest run (v1 unseen completions need one).
  const answered = card.latestAnswerExcerpt.length > 0 || card.unread === true;
  const latestRunId = runStatus !== undefined || answered ? `goat2-run:${card.id}` : null;
  const live = card.status === "queued" || card.status === "running" || card.status === "needs_you";
  const kind = card.needsYou?.kind;
  // An ask whose time is unknown, or one of several (needsYouAt is the oldest), counts as asked after the snooze.
  const askKnown = card.needsYouAt != null && Number.isFinite(ms(card.needsYouAt)) && (card.openAsks ?? 1) <= 1;
  const snoozedAtMs = ms(card.snoozedAt);
  const askAt = askKnown
    ? card.needsYouAt!
    : Number.isFinite(snoozedAtMs) && !(ms(card.updatedAt) > snoozedAtMs)
      ? new Date(snoozedAtMs + 1).toISOString()
      : card.updatedAt;
  const request =
    kind === undefined
      ? null
      : { id: `goat2-request:${card.id}`, kind: kind === "approval" ? "command" : "user_input", createdAt: askAt, blocking: true };
  const completedAt =
    live || latestRunId === null
      ? null
      : (card.latestRunCompletedAt ?? (card.status === "failed" && card.snoozedAt != null ? card.snoozedAt : card.updatedAt));
  const seenBase = completedAt ?? card.lastActivityAt ?? card.updatedAt;
  const parent = card.parent ? cards[card.parent.threadId] : undefined;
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
    branch: null,
    worktreePath: null,
    lineage: { parentThreadId: card.parent?.threadId ?? null, relationshipToParent: null, rootThreadId: rootOf(card, cards) },
    ...(card.parent
      ? { launchedBy: { kind: "launch", threadId: card.parent.threadId, environmentId: null, environmentLabel: null, threadTitle: parent?.title ?? null, via: "thread_launch" } }
      : {}),
    ...(card.latestAnswerExcerpt.length > 0 ? { latestAnswerExcerpt: card.latestAnswerExcerpt.slice(0, 160) } : {}),
    sideChatOf: card.sideChatOf ?? null,
    forkedFrom: null,
    activeProviderThreadId: null,
    latestRunId,
    latestRunStartedAt: latestRunId === null ? null : card.updatedAt,
    // A finished or failed run has completed (v1 ranks an unseen completion, failed included, in Priority).
    ...(completedAt === null ? {} : { latestRunCompletedAt: completedAt }),
    activeRunId: live ? latestRunId : null,
    activityRunStartedAt: live ? card.updatedAt : null,
    activityRunStatus: card.status === "running" ? "running" : card.status === "needs_you" ? "waiting" : null,
    status: runStatus ?? (answered ? "completed" : "idle"),
    pendingRuntimeRequest: request,
    latestVisibleMessage: null,
    latestUserMessageAt: card.lastActivityAt ?? null,
    hasActionableProposedPlan: false,
    itemCount: 0,
    visibleItemCount: 0,
    createdAt: card.updatedAt,
    updatedAt: card.updatedAt,
    archivedAt: card.archivedAt,
    settledOverride: card.settledOverride === "settled" || card.settledOverride === "active" ? card.settledOverride : null,
    settledAt: card.settledAt ?? null,
    unsettledAt: card.unsettledAt ?? null,
    snoozedUntil: card.snoozedUntil ?? null,
    snoozedAt: card.snoozedAt ?? null,
    autoSettleDisabledAt: card.autoSettleDisabledAt ?? null,
    pinnedAt: card.pinnedAt ?? null,
    pinOrderKey: card.pinOrderKey ?? null,
    // v1 shows a completion as unseen only against a visit before it (a never-visited thread is not unseen).
    lastVisitedAt: card.unread ? new Date(ms(seenBase) - 1).toISOString() : later(seenBase, card.wokeAckAt),
    deletedAt: null,
  };
}

const shellCache = new WeakMap<object, { readonly parentTitle: string | undefined; readonly shell: EnvironmentThreadShell | null }>();
const reported = new Set<string>();

/** The v1 shell for a card, or null (logged once) when v1 cannot decode it. Cached per card object. */
export function cardShell(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>): EnvironmentThreadShell | null {
  const parentTitle = card.parent ? cards[card.parent.threadId]?.title : undefined;
  const hit = shellCache.get(card);
  if (hit && hit.parentTitle === parentTitle) return hit.shell;
  const exit = decode(cardWireShell(card, cards));
  let shell: EnvironmentThreadShell | null = null;
  if (exit._tag === "Success") shell = presentThreadShell(GOAT2_ENVIRONMENT_ID, exit.value);
  else if (!reported.has(card.id)) {
    reported.add(card.id);
    console.error("v1 sidebar: a thread card v1 cannot decode", { threadId: card.id, message: String(exit.cause) });
  }
  shellCache.set(card, { parentTitle, shell });
  return shell;
}

export const goat2ThreadId = (id: string) => ThreadId.make(id);

/**
 * When the thread woke from a snooze, for v1's Priority rank and Woke pill (before the person's seen wake is applied):
 * v1 threadWokeAt (a snooze that ran out, or a hand raised while snoozed); once GOAT 2's host has retired the snooze
 * (P5-T timer: snoozedUntil cleared, lastSnoozeWakeAt = the expired snoozedUntil) the card's lastSnoozeWakeAt.
 */
export function snoozeWakeOf(shell: EnvironmentThreadShell, card: Pick<Goat2SidebarCard, "lastSnoozeWakeAt"> | undefined, now: string): string | null {
  return threadWokeAt(shell, { now }) ?? (shell.snoozedUntil == null ? (card?.lastSnoozeWakeAt ?? null) : null);
}
