import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { goatBotPicture } from "./goatBotAvatarPicture";
import { mobileBotOpenChats } from "./mobileBotChatTabs";

/**
 * A member's picture: its emoji, else its name's first letter, so members are told apart from
 * each other and from the main bot's face, as on web.
 */
export function mobileGoatBotMemberPicture(
  bot: Pick<BotProfile, "avatar" | "name">,
): string | null {
  return (
    goatBotPicture(bot.avatar) ?? Array.from(bot.name.trim())[0]?.toLocaleUpperCase() ?? null
  );
}

// Conversation threads of active member bots, per environment. The send queue reads it at dispatch
// time; the roster and an open member screen write it. Kept apart so the roster needs no session code.
const active = new Map<EnvironmentId, ReadonlySet<string>>();

/**
 * The roster's active members become the only ones whose messages may send: each member's open
 * chats, and the main bot's open chat tabs (#4246; its session thread sends as before).
 */
export function syncMobileGoatBotMembers(
  environmentId: EnvironmentId,
  bots: ReadonlyArray<BotProfile>,
): void {
  active.set(
    environmentId,
    new Set(
      bots
        .filter((bot) => bot.state !== "deleted" && bot.environmentId === environmentId)
        .flatMap((bot) =>
          bot.role === "member" ? mobileBotOpenChats(bot) : mobileBotOpenChats(bot).slice(1),
        ),
    ),
  );
}

/** An open member screen's own view of whether its bot is active. */
export function markMobileGoatBotMember(
  environmentId: EnvironmentId,
  threadId: string,
  isActive: boolean,
): void {
  const next = new Set(active.get(environmentId));
  if (isActive) next.add(threadId);
  else next.delete(threadId);
  active.set(environmentId, next);
}

export function mobileGoatBotMemberActive(environmentId: EnvironmentId, threadId: string): boolean {
  return active.get(environmentId)?.has(threadId) === true;
}
