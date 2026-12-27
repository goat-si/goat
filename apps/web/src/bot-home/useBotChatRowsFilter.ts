import { useState } from "react";
import type { HostClient } from "../host/client.ts";
import { useThreadFindStore } from "../components/chat/threadFindStore.ts";
import { botIdentityOfThread, remoteBotSignature } from "../host/botIdentity.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { HostState } from "../host/store.ts";
import { cacheLast } from "../lib/cacheLast.ts";
import type { LogLine } from "../host/wire.ts";
import { useChildCardsForThread } from "../timeline/childSubagentRows.ts";
import { botChatRows } from "./botChatRows.ts";
import { botWorkNotices, sameWorkNotices, type BotWorkNotice } from "./botWorkNotices.ts";

// `_bots` and `_remoteBots` are part of the key only: bots that arrive after the messages derive the rows again.
function rowsFilterFor(client: HostClient, _bots: HostState["bots"], _remoteBots: string, botId: string, nodeId: string | null, group: boolean, work: ReadonlyMap<string, BotWorkNotice>) {
  const isPeerBotThread = (threadId: string) => {
    const sender = botIdentityOfThread(client.getSnapshot().state, threadId, nodeId);
    return sender !== null && (sender.botId !== botId || (sender.machine?.nodeId ?? null) !== nodeId);
  };
  return <R extends { readonly kind: string; readonly id: string }>(rows: R[]): R[] => botChatRows(rows, isPeerBotThread, group, work);
}

const NO_LINES: readonly LogLine[] = [];
const sameWork = (a: ReadonlyMap<string, BotWorkNotice>, b: ReadonlyMap<string, BotWorkNotice>) => a.size === b.size && sameWorkNotices([...a.values()], [...b.values()]);

/** The chat's work results. The map changes only when a result does, so other lines never derive the rows again. */
function useBotWork(threadId: string, lines: readonly LogLine[]): ReadonlyMap<string, BotWorkNotice> {
  const titles = useChildCardsForThread(useClient(), threadId, null);
  const [state, setState] = useState(() => ({ lines, titles, work: botWorkNotices(lines, titles) }));
  if (state.lines === lines && state.titles === titles) return state.work;
  const found = botWorkNotices(lines, titles);
  const work = sameWork(state.work, found) ? state.work : found;
  setState({ lines, titles, work });
  return work;
}

/** botChatRows for one bot's chat, which also keeps other bots' messages. One function per bot and roster, so the
 * timeline derives its rows again only when one of them changes. `nodeId`: the machine the bot lives on, null for this one. */
export function useBotChatRowsFilter(botId: string, nodeId: string | null, threadId: string, lines: readonly LogLine[] = NO_LINES) {
  const work = useBotWork(threadId, lines);
  const client = useClient();
  const bots = useHostSelector((snapshot) => snapshot.state.bots, Object.is);
  const remoteBots = useHostSelector((snapshot) => remoteBotSignature(snapshot.state.cards), Object.is);
  const finding = useThreadFindStore((state) => state.threadKey !== null);
  const [filterFor] = useState(() => cacheLast(rowsFilterFor));
  return filterFor(client, bots, remoteBots, botId, nodeId, !finding, work);
}
