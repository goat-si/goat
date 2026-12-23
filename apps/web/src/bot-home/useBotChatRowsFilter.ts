import { useState } from "react";
import type { HostClient } from "../host/client.ts";
import { botIdentityOfThread } from "../host/botIdentity.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { HostState } from "../host/store.ts";
import { cacheLast } from "../lib/cacheLast.ts";
import { botChatRows } from "./botChatRows.ts";

// `_bots` is part of the key only: a roster that arrives after the messages derives the rows again.
function rowsFilterFor(client: HostClient, _bots: HostState["bots"], botId: string, nodeId: string | null) {
  const isPeerBotThread = (threadId: string) => {
    const sender = botIdentityOfThread(client.getSnapshot().state, threadId, nodeId);
    return sender !== null && (sender.botId !== botId || (sender.machine?.nodeId ?? null) !== nodeId);
  };
  return <R extends { readonly kind: string; readonly id: string }>(rows: R[]): R[] => botChatRows(rows, isPeerBotThread);
}

/** botChatRows for one bot's chat, which also keeps other bots' messages. One function per bot and roster, so the
 * timeline derives its rows again only when one of them changes. `nodeId`: the machine the bot lives on, null for this one. */
export function useBotChatRowsFilter(botId: string, nodeId: string | null) {
  const client = useClient();
  const bots = useHostSelector((snapshot) => snapshot.state.bots, Object.is);
  const [filterFor] = useState(() => cacheLast(rowsFilterFor));
  return filterFor(client, bots, botId, nodeId);
}
