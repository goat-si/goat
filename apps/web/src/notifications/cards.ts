// P5-N: what a GOAT 2 thread card says to notifications (PRD part6/health.md 알림, docs/structure/71 §6). v1 decided from its
// thread shell (apps/web/src/components/ThreadNotificationCoordinator.tsx:506-587 @ 916b5ccc1b2); GOAT 2 has the card
// only, so the observation the lifted v1 gate reads (ThreadNotificationCoordinator.logic.ts) is built here:
// - attention: an open ask (card.openAsks + openResends, cardNeedsYouCount) keyed by an ask generation that grows when the
//   count grows, or when at an unchanged count the sole ask's opening time (needsYouAt) changes, or, with several open or
//   a time unknown, the newest visible request (card.needsYou kind + summary) changes
//   (one ask replaced by another, also across a reconnect), so each newly opened ask notifies once and an ask closing
//   never does (v1 keys by request id, :548-554 and logic.ts:186-196; the card carries counts and its newest request, not
//   ids). A failed run or a usage limit keys by its finish time (v1 runId:status).
// - completion: idle with a newer latestRunCompletedAt (v1 settled: ready with a completed latest run, :555-568).
// - snooze: the host's rule on card fields (crates/goat2-host/src/thread_actions/rules.rs is_snoozed, P5-T, ported from
//   v1 threadSettled.ts:89-165), then v1's completion rule isSnoozedForNotification (logic.ts:31-40).
// Who hears about a card: bots' threads (the bot's own thread and work under it) use bot alerts (v1 usesBotAlerts,
// ThreadNotificationCoordinator.tsx:276-279, and GoatBotAttentionNotifier.tsx); side chats are quiet (v1 :526-533);
// everything else uses thread notifications.
import type { BotProfile, ThreadCard } from "../host/wire.ts";
import { cardSnoozed } from "../host/cardSnooze.ts";
import { isFailedStartHold } from "../host/cardSelectors.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import { webT, type WebTranslationKey } from "../i18n/index.ts";

export { cardSnoozed };

/** What thread notifications cover (GOAT 2, PRD health.md 알림: results only when turned on). */
export type ThreadAlerts = "needs_you" | "needs_you_and_results";
/** v1 goatBotAlerts (packages/contracts/src/goatBotSessionRouting.ts:8-10); default needs_you (owner O-5). */
export type BotAlerts = "needs_you" | "needs_you_and_results" | "off";

/** The v1 sidebar statuses the v1 coordinator notifies for (logic.ts:177-183), read from a card ("request" is v1's
 * guest request: GOAT 2 has no guests before Part 8). */
export type CardAttentionStatus = "approval" | "input" | "limited" | "failed";

/** The v1 gate's observation (ThreadNotificationCoordinator.logic.ts:15-26). */
export interface CardObservation {
  readonly attention: string | null;
  readonly requestId: string | null;
  readonly settled: boolean;
  readonly completedAt: number | null;
  readonly backgroundWake: boolean;
}

/** Per thread: open asks last seen, the sole open ask's opening time, the newest visible ask, and the ask generation
 * (grows by every newly opened ask). */
export interface CardAskMemory {
  readonly asks: number;
  /** needsYouAt while exactly one ask is open (that ask's opening time), else null; null too when the card has none. */
  readonly opened: string | null;
  /** The newest open ask as the card shows it (kind + summary), or null while a usage limit is the newest request. */
  readonly newest: string | null;
  readonly generation: number;
}

export function cardAttentionStatus(card: ThreadCard): CardAttentionStatus | null {
  const kind = card.needsYou?.kind;
  // A usage limit is no ask (docs/structure/71 §1): the host leaves it out of openAsks, so it only stands alone when no ask or
  // resend is open; with one open, the card's newest request may still be the limit (then the ask's kind is unknown).
  const asks = cardNeedsYouCount(card);
  if (asks > 0) return kind === "approval" ? "approval" : "input";
  if (kind === "usage_limit") return "limited";
  // A run whose engine could not start is a failed run (cardSelectors.ts isFailedStartHold), never an ask.
  if (card.status === "failed" || isFailedStartHold(card)) return "failed";
  return null;
}

const ms = (value: string | null | undefined): number | null => {
  if (value == null) return null;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : null;
};

export function observeCard(
  card: ThreadCard,
  before: CardAskMemory | undefined,
): { readonly status: CardAttentionStatus | null; readonly observation: CardObservation; readonly memory: CardAskMemory } {
  const status = cardAttentionStatus(card);
  const asks = status === "approval" || status === "input" ? cardNeedsYouCount(card) : 0;
  const needsYou = card.needsYou;
  const kind = needsYou?.kind;
  // With one ask open, needsYouAt (the oldest open ask's time) is that ask's opening time, whatever the card shows as its
  // newest request (a usage limit hides the ask's kind and summary): it alone decides whether that ask was replaced or
  // is the same one seen again. Otherwise (several open, or a time unknown) the newest visible ask decides, when both
  // sightings show one. A usage limit as the newest request is no ask.
  const opened = asks === 1 ? (card.needsYouAt ?? null) : null;
  const visible = asks > 0 && needsYou && kind && kind !== "usage_limit" ? kind + ":" + needsYou.summary : null;
  const priorAsks = before?.asks ?? 0;
  const grew = Math.max(0, asks - priorAsks);
  let replaced = false;
  if (grew === 0 && asks > 0 && asks === priorAsks) {
    if (opened !== null && before?.opened != null) replaced = opened !== before.opened;
    else replaced = visible !== null && before?.newest != null && visible !== before.newest;
  }
  // While a limit hides the ask, the last visible ask stands unless this one replaced it.
  const newest = asks === 0 ? null : (visible ?? (replaced ? null : (before?.newest ?? null)));
  const generation = (before?.generation ?? 0) + grew + (replaced ? 1 : 0);
  const finished = card.latestRunCompletedAt ?? card.updatedAt;
  const attention =
    status === "approval" || status === "input"
      ? "ask:" + generation
      : status === null
        ? null
        : status + ":" + finished;
  const completedAt = card.status === "idle" ? ms(card.latestRunCompletedAt) : null;
  return {
    status,
    memory: { asks, opened, newest, generation },
    observation: {
      attention,
      requestId: status === "approval" || status === "input" ? String(generation) : null,
      settled: completedAt !== null,
      completedAt,
      backgroundWake: false,
    },
  };
}

/** A run that ended without completing or failing stays quiet (v1 skips interrupted and cancelled runs,
 * apps/server/src/orchestration-v2/ProjectionRunNotification.ts:109-119; the gate's quiet option, logic.ts:78-85). GOAT 2's
 * card says so in latestRunOutcome (lane C): interrupted, stopped_by_person, unknown (settled after a restart) and any
 * newer value are quiet; an absent outcome (a card cached before the field, or no run finished yet) is not known to be
 * quiet, so it notifies as before. */
export function cardRunQuiet(card: ThreadCard): boolean {
  const outcome = card.latestRunOutcome;
  return outcome != null && outcome !== "completed" && outcome !== "failed";
}

/** v1 isSnoozedForNotification (logic.ts:31-40) over cardSnoozed: a run that completed while snoozed stays quiet. */
export function cardSnoozedForNotification(card: ThreadCard, completedAt: number | null, now: number): boolean {
  if (cardSnoozed(card, now)) return true;
  if (completedAt === null) return false;
  const snoozedAt = ms(card.snoozedAt);
  if (snoozedAt !== null && completedAt < snoozedAt) return false;
  return cardSnoozed(card, completedAt);
}

const THREAD_ROUTE: NotificationRoute = { kind: "thread" };

export type NotificationRoute =
  | { readonly kind: "thread" }
  /** own: the bot's own thread (its chat); otherwise work under it (a worker or a deeper child). */
  | { readonly kind: "bot"; readonly botId: string; readonly botName: string; readonly own: boolean };

/** Who hears about a card, or null for a quiet one (side chats). */
export function notificationRoute(
  card: ThreadCard,
  cards: Readonly<Record<string, ThreadCard>>,
  bots: Readonly<Record<string, BotProfile>>,
  /** Bot profiles by their own thread (the coordinator builds it once per bots map); scanned from bots when absent. */
  botsByThread?: ReadonlyMap<string, BotProfile>,
): NotificationRoute | null {
  if (card.sideChatOf) return null;
  // Walks up to the root (depth 1 today, Part 1 caps; a bound instead of a visited set keeps this allocation-free, since
  // the reconnect re-check runs it for every card, PRD perf.md #14). A cycle stops at the bound.
  let root = card;
  for (let hops = 0; hops < 64 && root.kind !== "bot" && root.parent; hops++) {
    const parent = cards[threadKey(root.parent.threadId, root.machine)];
    if (!parent || parent === card) break;
    root = parent;
  }
  if (root.kind !== "bot") return THREAD_ROUTE;
  // Only the owning machine can supply this bot profile. Its relayed card carries its title.
  if (root.machine) return { kind: "bot", botId: root.botId ?? root.id, botName: root.title, own: root === card };
  const botId = root.botId ?? (botsByThread ? botsByThread.get(root.id) : Object.values(bots).find((b) => b.sessionThreadId === root.id))?.botId ?? root.id;
  return { kind: "bot", botId, botName: bots[botId]?.name ?? root.title, own: root.id === card.id };
}

/** v1 thread notification titles (ThreadNotificationCoordinator.tsx:418-431). */
export function threadNotificationTitle(kind: "input" | "completion", status: CardAttentionStatus | null): string {
  if (kind === "completion") return webT("appError.notifyCompleted");
  return status === "approval"
    ? webT("authGate.meshJoinStatusPending")
    : status === "limited"
      ? webT("composer.usageLimitTitle")
      : status === "failed"
        ? webT("appError.notifyFailed")
        : webT("appError.notifyInput");
}

/** Thread notifications by default cover only what needs the person; results with needs_you_and_results (PRD
 * health.md 알림 GOAT 2, docs/structure/71 O-5). v1 notified every kind (logic.ts:177-183). */
export function allowsThreadAlert(alerts: ThreadAlerts, kind: "input" | "completion", status: CardAttentionStatus | null): boolean {
  if (alerts === "needs_you_and_results") return true;
  return kind === "input" && (status === "approval" || status === "input");
}

/** One title for several results, each kind counted on its own: "3 threads finished, 1 failed, 2 hit a usage limit". */
export function resultsNotificationTitle(finished: number, failed: number, limited: number): string {
  const parts: string[] = [];
  if (finished > 0) parts.push(webT(finished === 1 ? "appError.resultsFinishedOne" : "appError.resultsFinishedOther", { count: finished }));
  if (failed > 0) {
    parts.push(webT(parts.length > 0 ? "appError.resultsAlsoFailed" : failed === 1 ? "appError.resultsFailedOne" : "appError.resultsFailedOther", { count: failed }));
  }
  if (limited > 0) {
    parts.push(webT(parts.length > 0 ? "appError.resultsAlsoLimited" : limited === 1 ? "appError.resultsLimitedOne" : "appError.resultsLimitedOther", { count: limited }));
  }
  return parts.join(", ");
}

/** The threads a results notification names: the first three, then how many more. */
export function resultsNotificationBody(titles: readonly string[]): string {
  const shown = titles.slice(0, 3).join(", ");
  return titles.length > 3 ? webT("appError.titlesAndMore", { titles: shown, count: titles.length - 3 }) : shown;
}

/** v1 ChannelAttentionKind (packages/contracts/src/channelBotAttention.ts). */
export type BotAttentionKind = "question" | "approval" | "sign_in" | "failed" | "finished";

/** The bot attention event a card change stands for (v1 channelBotAttention.ts:102-138 writes them for newly opened
 * asks and terminal results of a bot's work); null for none. A usage limit never alerts (docs/structure/71 §1); the bot's own
 * thread finishing a reply is its chat, not a result. */
export function botAttentionKind(
  route: Extract<NotificationRoute, { kind: "bot" }>,
  card: ThreadCard,
  kind: "input" | "completion",
  status: CardAttentionStatus | null,
): BotAttentionKind | null {
  if (kind === "completion") return route.own ? null : "finished";
  if (status === "failed") return "failed";
  if (status === "approval") return "approval";
  if (status === "input") return card.needsYou?.kind === "signin" || card.needsYou?.kind === "secret" ? "sign_in" : "question";
  return null;
}

/** v1 allowsGoatBotAlert (packages/client-runtime/src/goatBot/attention.ts:43-45). */
export const allowsBotAlert = (mode: BotAlerts, kind: BotAttentionKind) =>
  mode === "needs_you_and_results" || (mode === "needs_you" && kind !== "failed" && kind !== "finished");

const BOT_MESSAGES: Record<BotAttentionKind, WebTranslationKey> = {
  question: "appError.botQuestion",
  approval: "appError.botApproval",
  sign_in: "appError.botSignIn",
  failed: "appError.botFailed",
  finished: "appError.botFinished",
};
/** v1 goatBotAttentionTitle (attention.ts:32-41). */
export const botAttentionTitle = (botName: string, kind: BotAttentionKind) => webT(BOT_MESSAGES[kind], { name: botName });
