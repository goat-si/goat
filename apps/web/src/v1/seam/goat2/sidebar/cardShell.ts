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
// - The card carries no run start or creation time: both are the card's updatedAt.
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadShell, ThreadId } from "@goat/contracts";
import { presentThreadShell, type EnvironmentThreadShell } from "@goat/client-runtime/state/models";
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
}

const decode = Schema.decodeUnknownExit(Schema.toCodecJson(OrchestrationV2ThreadShell));
const RUN_STATUS: Record<string, string> = { queued: "queued", running: "running", needs_you: "waiting", failed: "failed" };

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
  const request =
    kind === undefined
      ? null
      : { id: `goat2-request:${card.id}`, kind: kind === "approval" ? "command" : "user_input", createdAt: card.updatedAt, blocking: true };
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
    ...(live || latestRunId === null ? {} : { latestRunCompletedAt: card.updatedAt }),
    activeRunId: live ? latestRunId : null,
    activityRunStartedAt: live ? card.updatedAt : null,
    activityRunStatus: card.status === "running" ? "running" : card.status === "needs_you" ? "waiting" : null,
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
    unsettledAt: card.unsettledAt ?? null,
    snoozedUntil: card.snoozedUntil ?? null,
    snoozedAt: card.snoozedAt ?? null,
    autoSettleDisabledAt: card.autoSettleDisabledAt ?? null,
    pinnedAt: card.pinnedAt ?? null,
    pinOrderKey: card.pinOrderKey ?? null,
    // v1 shows a completion as unseen only against a visit before it (a never-visited thread is not unseen).
    lastVisitedAt: card.unread ? new Date(Date.parse(card.updatedAt) - 1).toISOString() : card.updatedAt,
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
