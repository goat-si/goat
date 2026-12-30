// Thread cards lack the request ids used by v1 ThreadNotificationCoordinator.tsx:548-554 @916b5ccc1b2.
// Advance a per-thread generation on new or replaced asks so closing or replaying an ask stays quiet.
// Use the finish time to distinguish failures and usage limits.
import type { BotProfile, ThreadCard } from "../host/wire.ts";
import { cardSnoozed } from "../host/cardSnooze.ts";
import { isFailedStartHold } from "../host/cardSelectors.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import { webT, type WebTranslationKey } from "../i18n/index.ts";

export { cardSnoozed };

export type ThreadAlerts = "needs_you" | "needs_you_and_results";
/** v1 goatBotAlerts (packages/contracts/src/goatBotSessionRouting.ts:8-10); default needs_you (owner O-5). */
export type BotAlerts = "needs_you" | "needs_you_and_results" | "off";

export type CardAttentionStatus = "approval" | "input" | "limited" | "failed";

/** The v1 gate's observation (ThreadNotificationCoordinator.logic.ts:15-26). */
export interface CardObservation {
  readonly attention: string | null;
  readonly requestId: string | null;
  readonly settled: boolean;
  readonly completedAt: number | null;
  readonly backgroundWake: boolean;
}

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
  // A usage limit can obscure the newest ask's kind but never counts as an ask or resend.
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
  // needsYouAt dates the oldest ask, so it identifies a replacement only for a single ask.
  // Otherwise compare the newest ask if visible in both observations. A limit can hide it.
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

/** Unknown outcomes stay quiet. Older cached cards omit the field and retain the prior notification behavior. */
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
  // Bound cycles without allocating a visited set for every card on reconnect.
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

/** Results require opt-in. By default only approvals and input requests notify. */
export function allowsThreadAlert(alerts: ThreadAlerts, kind: "input" | "completion", status: CardAttentionStatus | null): boolean {
  if (alerts === "needs_you_and_results") return true;
  return kind === "input" && (status === "approval" || status === "input");
}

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

export function resultsNotificationBody(titles: readonly string[]): string {
  const shown = titles.slice(0, 3).join(", ");
  return titles.length > 3 ? webT("appError.titlesAndMore", { titles: shown, count: titles.length - 3 }) : shown;
}

/** v1 ChannelAttentionKind (packages/contracts/src/channelBotAttention.ts). */
export type BotAttentionKind = "question" | "approval" | "sign_in" | "failed" | "finished";

/** Usage limits never trigger bot alerts. The bot's own replies are chat, so only worker completions count. */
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
