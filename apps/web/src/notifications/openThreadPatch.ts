import { botRows, type HostState } from "../host/store.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { notificationRoute } from "./cards.ts";

/** Where a notification or deep link opens a thread: a bot's own thread in bot home; work under a bot in that bot's
 * home with the worker in the right panel (v1 opens the bot with that task, GoatBotAttentionNotifier.tsx:108-125);
 * any other thread in thread mode (the inbox's rule, docs/structure/71: it lands where the dock answers it). */
export function openThreadPatch(threadId: string, state: Pick<HostState, "cards" | "bots">): Partial<UiState> {
  const card = state.cards[threadId];
  // Bot profiles are local. A relayed worker or bot opens in its owning thread view.
  if (card?.machine) return { mode: "threads", threadId };
  const route = card ? notificationRoute(card, state.cards, state.bots) : null;
  if (route?.kind === "bot") {
    return route.own
      ? { mode: "bots", botId: route.botId, panelThreadId: null }
      : { mode: "bots", botId: route.botId, panelThreadId: threadId, panelOpen: true };
  }
  const bot = botRows(state as HostState).find((r) => r.threadId === threadId);
  return bot ? { mode: "bots", botId: bot.botId, panelThreadId: null } : { mode: "threads", threadId };
}
