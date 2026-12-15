import type { ThreadId } from "@goat2/contracts";

/** What channel.botChatTab does (#4246). */
export type MobileBotChatTabAction =
  | { readonly op: "open" }
  | { readonly op: "close"; readonly threadId: ThreadId }
  | { readonly op: "reopen" };

type ChatTab<T extends string> = { readonly threadId: T; readonly closedAt?: string };
interface ChatProfile<T extends string> {
  readonly sessionThreadId: T;
  readonly chatTabs?: ReadonlyArray<ChatTab<T>> | undefined;
}

const additionalChat = (tab: ChatTab<string>, session: string) => !tab.closedAt && tab.threadId !== session;

/** A remembered tab is local to the chat screen. Only the single session is unambiguous on entry. */
export function mobileBotHasOneOpenChat(bot: ChatProfile<string>): boolean {
  return !bot.chatTabs?.some((tab) => additionalChat(tab, bot.sessionThreadId));
}

/** The session is always first, even when an older profile omits it from chatTabs. */
export function mobileBotOpenChats<T extends string>(bot: ChatProfile<T>): T[] {
  const chats = [bot.sessionThreadId];
  for (const tab of bot.chatTabs ?? []) {
    if (additionalChat(tab, bot.sessionThreadId)) chats.push(tab.threadId);
  }
  return chats;
}

export function mobileBotSelectedChat<T extends string>(bot: ChatProfile<T>, remembered: string | null): T {
  if (remembered === null || remembered === bot.sessionThreadId) return bot.sessionThreadId;
  return bot.chatTabs?.find((tab) => !tab.closedAt && tab.threadId === remembered)?.threadId ?? bot.sessionThreadId;
}
