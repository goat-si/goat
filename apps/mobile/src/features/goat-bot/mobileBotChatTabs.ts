import type { ThreadId } from "@goat2/contracts";

/** What channel.botChatTab does (#4246). */
export type MobileBotChatTabAction =
  | { readonly op: "open" }
  | { readonly op: "close"; readonly threadId: ThreadId }
  | { readonly op: "reopen" };

/** The session is always first, even when an older profile omits it from chatTabs. */
export function mobileBotOpenChats<T extends string>(bot: {
  readonly sessionThreadId: T;
  readonly chatTabs?: ReadonlyArray<{ readonly threadId: T; readonly closedAt?: string }> | undefined;
}): T[] {
  return [bot.sessionThreadId, ...(bot.chatTabs ?? [])
    .filter((tab) => !tab.closedAt && tab.threadId !== bot.sessionThreadId)
    .map((tab) => tab.threadId)];
}

export function mobileBotSelectedChat<T extends string>(bot: {
  readonly sessionThreadId: T;
  readonly chatTabs?: ReadonlyArray<{ readonly threadId: T; readonly closedAt?: string }> | undefined;
}, remembered: string | null): T {
  return mobileBotOpenChats(bot).find((id) => id === remembered) ?? bot.sessionThreadId;
}
