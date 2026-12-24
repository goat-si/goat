import { botIdOfSessionThread, botThreadKey } from "../host/cardSelectors.ts";
import type { HostState } from "../host/store.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { poolMainRows, type PoolSnapshot } from "../bot-home/poolMainBot.ts";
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
  poolMain: PoolSnapshot = null,
): Partial<UiState> {
  const card = state.cards[threadId];
  if (poolMain) {
    const rows = poolMainRows(state.cards, poolMain);
    const session = rows.find((row) => botThreadKey(row) === threadId);
    if (session) return { mode: "bots", botId: session.botId, panelThreadId: null };
    const owner = card?.parent && rows.find((row) => row.threadId === card.parent?.threadId && row.card?.machine?.nodeId === card.machine?.nodeId);
    if (owner) return { mode: "bots", botId: owner.botId, panelThreadId: threadId, panelOpen: true };
    return { mode: "threads", threadId };
  }
  // Bot profiles are local. A relayed worker or bot opens in its owning thread view.
  if (card?.machine) return { mode: "threads", threadId };
  const route = card ? notificationRoute(card, state.cards, state.bots) : null;
  if (route?.kind === "bot") {
    return route.own
      ? { mode: "bots", botId: route.botId, panelThreadId: null }
      : { mode: "bots", botId: route.botId, panelThreadId: threadId, panelOpen: true };
  }
  const botId = botIdOfSessionThread(state, threadId);
  return botId ? { mode: "bots", botId, panelThreadId: null } : { mode: "threads", threadId };
}

/** Thread mode on the thread a surface names, on its own machine; none names New chat. */
export const sourceThreadPatch = (id: string | null, machine: { readonly nodeId: string } | null): Partial<UiState> =>
  ({ mode: "threads", threadId: id && machine ? threadKey(id, machine) : id });
