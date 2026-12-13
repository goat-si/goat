// The cards map as the bot chat needs it (Bot-Perf-UX-2). BotChat hands the full map to derivations that find the bot's
// background work (pendingBackgroundWorkHoldsTurn, the composer banner stack), so it used to select s.state.cards and
// re-render on every card change anywhere: one busy thread re-rendered the open bot chat on each of its log lines.
// botChatCardsEqual keeps the previous map while every changed card is one those derivations can never read, so another
// thread's activity commits nothing here, and a change that matters still arrives with the fresh map.
//
// What the derivations read (@goat2/client threadIdentity.ts matchesThreadParent / resolveParentScope /
// resolveLauncherOwnerNode / resolveThreadOpenKey, threadComposerBanners.ts):
// - cards whose parent or launcher is the bot's thread id (children, delegated and launched work, any machine);
// - the bot's own card and any same-id card on another machine (parent scope, launcher placement);
// - the cards of the bot's agents, by raw child id or by view key;
// - which ids each machine holds (launcher placement), so a card added or removed anywhere counts as a change.
import type { BotProfile, ThreadCard } from "../host/wire.ts";
import type { MentionBotCandidate } from "../composer/composerUnifiedMentions.ts";

type Cards = Readonly<Record<string, ThreadCard>>;

export function botChatCardsEqual(botRawThreadId: string | null, agentIds: ReadonlySet<string>): (prev: Cards, next: Cards) => boolean {
  const matters = (key: string, card: ThreadCard | undefined): boolean =>
    card !== undefined && (
      (botRawThreadId !== null && (card.id === botRawThreadId || card.parent?.threadId === botRawThreadId || card.launchedBy?.threadId === botRawThreadId)) ||
      agentIds.has(card.id) || agentIds.has(key));
  return (prev, next) => {
    if (prev === next) return true;
    let count = 0;
    for (const key in next) {
      count++;
      const before = prev[key];
      if (before === undefined) return false;
      const after = next[key];
      if (before !== after && (matters(key, before) || matters(key, after))) return false;
    }
    let prevCount = 0;
    for (const _key in prev) prevCount++;
    return prevCount === count;
  };
}

const EMPTY_MENTION_BOTS: ReadonlyArray<MentionBotCandidate> = [];

export function selectBotMentionCandidates(
  bots: Readonly<Record<string, BotProfile>>,
  currentBotId: string,
  isRemote: boolean,
): ReadonlyArray<MentionBotCandidate> {
  if (isRemote) return EMPTY_MENTION_BOTS;
  const out: MentionBotCandidate[] = [];
  for (const candidate of Object.values(bots)) {
    if (candidate.botId === currentBotId || candidate.archivedAt) continue;
    out.push({
      botId: candidate.botId,
      threadId: candidate.sessionThreadId,
      name: candidate.name.trim() || candidate.botId,
      purpose: candidate.purpose,
    });
  }
  return out.length === 0 ? EMPTY_MENTION_BOTS : out;
}
