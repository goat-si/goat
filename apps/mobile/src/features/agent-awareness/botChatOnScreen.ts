import { useEffect } from "react";

import { threadRoute } from "./doorbell";

/**
 * The GOAT Bot conversation in front, as the `/threads/:env/:thread` deep link a coding thread on screen has. The
 * bot chat is not a thread route, so without this the computer never learned the person was reading that bot
 * (mobilePresence.ts activeThreadIds) and kept pushing its replies. Set by the bot screen while it is focused;
 * cleared when it blurs, unmounts or shows another conversation.
 */
let current: string | null = null;
const listeners = new Set<() => void>();

function publish(next: string | null): void {
  if (next === current) return;
  current = next;
  for (const listener of listeners) listener();
}

export function botChatOnScreen(): string | null {
  return current;
}

export function subscribeBotChatOnScreen(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Marks a bot conversation as in front; the returned release clears it unless another one replaced it since. */
export function markBotChatOnScreen(environmentId: string, threadId: string): () => void {
  const route = threadRoute(environmentId, threadId);
  publish(route);
  return () => {
    if (current === route) publish(null);
  };
}

/** The thread in front: a coding thread route, else the bot conversation in front. */
export function threadOnScreenWith(routeThread: string | null): string | null {
  return routeThread ?? current;
}

/** Keeps the bot conversation a focused bot screen shows marked as in front. */
export function useBotChatOnScreen(input: {
  readonly visible: boolean;
  readonly environmentId: string | null;
  readonly threadId: string | null;
}): void {
  const { visible, environmentId, threadId } = input;
  // oxlint-disable-next-line goat/react-effect-budget -- Notification suppression and host presence read this outside React.
  useEffect(() => {
    if (!visible || environmentId === null || threadId === null) return;
    return markBotChatOnScreen(environmentId, threadId);
  }, [visible, environmentId, threadId]);
}

/** Tests start with no bot conversation in front. */
export function resetBotChatOnScreenForTests(): void {
  current = null;
  listeners.clear();
}
