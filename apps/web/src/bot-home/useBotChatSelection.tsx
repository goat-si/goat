// The bot chat a person has on screen and its tab bar. The hook runs in the entry; the bar itself (BotChatTabs.tsx) is drawn
// from the bot chat's own chunk, so a page that starts in a thread does not load it.
import type { BotProfile, MachineRef } from "@goat2/contracts-rs";
import { deferredSurface } from "../deferredSurface.ts";
import { botSessionCard, type BotRowData } from "../host/cardSelectors.ts";
import { useClient, useHostSelector, useThread, useThreadView } from "../host/HostProvider.tsx";
import { useHostStatusFlag } from "../host/hostStatusFlag.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import type { BotChatTabsProps } from "./BotChatTabs.tsx";
import { useActiveBotChat } from "./botChatTabs.ts";

/** Holds the bar's row until the chunk is there. A chunk that does not load is the bot chat's to report (BotChatRoute). */
export const BotChatTabsRoute = deferredSurface<BotChatTabsProps>(
  () => import("../app/BotChat.tsx").then((m) => m.BotChatTabs),
  { pending: () => <div style={{ flexShrink: 0, height: "var(--chrome-tabbar-h)" }} />, failed: () => null },
);

// Subscribing by scoped key pins a cold remote card for replay. Never mount
// the session composer while the requested conversation is still unverified.
function PendingHubChat({ id, machine }: { id: string; machine: MachineRef }) {
  const webT = useWebT();
  useThread(id, machine);
  const view = useThreadView(id);
  return <div role="status">{view?.subscriptionError ?? webT("app.loading")}</div>;
}

export function useBotChatSelection(selected: BotRowData | null, localBots: Readonly<Record<string, BotProfile>>, split?: boolean) {
  const client = useClient();
  const servesTabs = useHostStatusFlag(client, (c) => c.botChatTabs()) === true;
  const machine = selected?.card?.machine;
  const profile = selected?.poolProfile ?? (selected && !machine ? localBots[selected.botId] : undefined);
  const active = useActiveBotChat(profile, machine);
  const extra = profile && active !== profile.sessionThreadId ? active : null;
  const card = useHostSelector(
    (s) => extra && profile ? botSessionCard(s.state.cards, { ...profile, sessionThreadId: extra }, machine) : null,
    Object.is,
  );
  const target = machine && selected?.expectedPoolOwner ? { machine, expectedPoolOwner: selected.expectedPoolOwner } : undefined;
  const pending = target && extra && !card ? <PendingHubChat id={threadKey(extra, machine)} machine={target.machine} /> : null;
  const bot = pending || (selected?.poolProfile && !selected.card) ? null
    : selected && card ? { ...selected, threadId: card.id, card, tabThreadId: card.id } : selected;
  const show = profile && (!machine || target) && !profile.archivedAt && (servesTabs || (profile.chatTabs?.length ?? 0) > 0);
  const tabs = show && profile && active
    ? <BotChatTabsRoute key={JSON.stringify([profile.botId, selected?.poolKey])} bot={profile} split={split} target={target} activeThreadId={pending ? active : bot?.threadId ?? profile.sessionThreadId} />
    : null;
  return { bot, tabs, pending };
}
