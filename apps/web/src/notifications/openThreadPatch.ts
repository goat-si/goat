import { botRows, type HostState } from "../host/store.ts";
import { poolMainApplies, poolMainCard, poolMainThreadKey, type PoolMain } from "../bot-home/poolMainBot.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { notificationRoute } from "./cards.ts";

/** Where a notification or deep link opens a thread: a bot's own thread in bot home; work under a bot in that bot's
 * home with the worker in the right panel (v1 opens the bot with that task, GoatBotAttentionNotifier.tsx:108-125);
 * any other thread in thread mode (the inbox's rule, docs/structure/71: it lands where the dock answers it). With the
 * Pool's main bot on another desktop (host_status.poolMain, poolMain here), its session thread opens as this desktop's
 * main bot in bot home, as the workspace shows it. */
export function openThreadPatch(
  threadId: string,
  state: Pick<HostState, "cards" | "bots">,
  poolMain: PoolMain | null = null,
): Partial<UiState> {
  const card = state.cards[threadId];
  if (
    card?.machine &&
    poolMain &&
    threadId === poolMainThreadKey(poolMain) &&
    poolMainApplies(state.bots, poolMain, poolMainCard(state.cards, poolMain))
  ) {
    return { mode: "bots", botId: poolMain.profile.botId, panelThreadId: null };
  }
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
