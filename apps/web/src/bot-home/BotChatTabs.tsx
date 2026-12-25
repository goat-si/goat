// The bot chat tab bar wired to the host (#4246): bot_chat_tab opens, closes and reopens chats; rename_thread renames
// one (a person's title). The active chat is remembered per bot (botChatTabs.ts) and follows open and reopen.
import { useState } from "react";
import type { BotProfile, ExpectedPoolOwner, MachineRef } from "@goat2/contracts-rs";
import { botSessionCard, type BotRowData } from "../host/cardSelectors.ts";
import { useClient, useHostSelector, useThread, useThreadView } from "../host/HostProvider.tsx";
import { useHostStatusFlag } from "../host/hostStatusFlag.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { shortcutLabelForCommand } from "../keybindings.ts";
import { useResolvedKeybindings } from "../keybindingsStore.ts";
import { poolMainReaderFor } from "./poolMainBot.ts";
import { BotChatTabBar } from "./BotChatTabBar.tsx";
import { BOT_CHAT_TABS_OPEN_MAX, botChatTabRows, canOpenBotChat, chatAfterClose, closedBotChatRows, hasClosedBotChat, rememberBotChat, useActiveBotChat } from "./botChatTabs.ts";
import { setBotTabColor, useBotTabColors } from "./botChatTabColors.ts";
import type { BotChatExportTarget } from "./BotChatExportDialog.tsx";
import { BotChatExportDialog, BotClosedChatsPicker } from "./deferredBotChatTools.ts";

type Action =
  | { readonly op: "open" }
  | { readonly op: "close"; readonly threadId: string }
  | { readonly op: "reopen"; readonly threadId?: string };

export function BotChatTabs({ bot, activeThreadId, target, split }: {
  bot: BotProfile;
  activeThreadId: string;
  /** A thread is open beside the chat: the strip is this side's header, so it stays (splitThread.css). */
  split?: boolean | undefined;
  target?: { machine: MachineRef; expectedPoolOwner: ExpectedPoolOwner } | undefined;
}) {
  const client = useClient();
  const machine = target?.machine;
  const chatKey = threadKey(bot.botId, machine);
  const webT = useWebT();
  const keybindings = useResolvedKeybindings();
  const chordOf = (command: "botTab.new" | "botTab.reopen") => shortcutLabelForCommand(keybindings, command, { context: { botChatFocus: true } });
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tabs = botChatTabRows(bot, cards, machine);
  const colors = useBotTabColors();
  const colorOf = (threadId: string) => colors[threadKey(threadId, machine)] ?? null;
  const [closedAnchor, setClosedAnchor] = useState<HTMLElement | null>(null);
  const [exporting, setExporting] = useState<BotChatExportTarget | null>(null);
  // Reopen brings back the last closed chat by itself; the list is for the ones before it.
  const closedChats = (bot.chatTabs?.filter((tab) => tab.closedAt).length ?? 0) > 1;
  const run = async (action: Action) => {
    // Only open chats count (#6599): the closed ones are the history, however many there are.
    if (action.op !== "close" && !canOpenBotChat(bot)) {
      setError(webT("app.botChatTabs.openLimit", { count: BOT_CHAT_TABS_OPEN_MAX }));
      return;
    }
    setBusy(true);
    setError(null);
    // Promise.finally keeps the busy reset on any throw (sync ones too, via then); React Compiler cannot compile
    // try/finally without catch.
    const r = await Promise.resolve()
      .then(() => client.command({ type: "bot_chat_tab", botId: bot.botId, action, ...target }))
      .finally(() => setBusy(false));
    if (!r.ok) {
      setError(r.error?.message ? localizeHostError(r.error.message) : webT("app.hostRefused"));
      return;
    }
    if (machine) poolMainReaderFor(client).refresh();
    if (action.op === "close") rememberBotChat(chatKey, chatAfterClose(bot, action.threadId, activeThreadId));
    else if (r.value?.threadId) {
      const openedThreadId = r.value.threadId;
      rememberBotChat(chatKey, openedThreadId);
      if (action.op === "open" && typeof requestAnimationFrame === "function") {
        requestAnimationFrame(() => {
          const active = document.activeElement;
          // Never steal focus if the user moved focus outside the bot chat column (e.g. split pane, modal, another view).
          if (active && active !== document.body && !active.closest("[data-bot-chat-column]")) return;
          const find = (selector: string) => document.querySelector<HTMLElement>("[data-bot-chat-column] " + selector);
          // Only once the new chat is on screen: a Hub's roster can arrive later, and words typed now would go to the old one.
          if (find("[data-bot-chat-tabs]")?.dataset.botChatTabs === openedThreadId) find('[data-testid="composer-editor"]')?.focus();
        });
      }
    }
  };
  const rename = async (threadId: string, title: string) => {
    const r = await client.command({ type: "rename_thread", threadId, title, ...(machine ? { machine } : {}) });
    if (!r.ok) setError(r.error?.message ? localizeHostError(r.error.message) : webT("app.hostRefused"));
  };
  return (
    <>
      <BotChatTabBar
        tabs={tabs}
        activeThreadId={activeThreadId}
        canReopen={hasClosedBotChat(bot)}
        busy={busy}
        shownTitle={split ? undefined : bot.name}
        labels={{
          tabs: webT("app.botChatTabs.tabs"),
          newChat: webT("app.botChatTabs.newChat"),
          close: webT("app.botChatTabs.close"),
          reopen: webT("app.botChatTabs.reopen"),
          rename: webT("app.botChatTabs.rename"),
          closedChats: webT("app.botChatTabs.closedChats"),
        }}
        shortcuts={{ newChat: chordOf("botTab.new"), reopen: chordOf("botTab.reopen") }}
        onSelect={(threadId) => rememberBotChat(chatKey, threadId === bot.sessionThreadId ? null : threadId)}
        onNew={() => void run({ op: "open" })}
        onClose={(threadId) => void run({ op: "close", threadId })}
        onReopen={() => void run({ op: "reopen" })}
        onRename={(threadId, title) => void rename(threadId, title)}
        colorOf={(threadId) => {
          const color = colorOf(threadId);
          return color && { color, label: (title) => webT("app.botChatTabs.colored", { title, color: webT(`app.botChatTabs.color.${color}`) }) };
        }}
        onColor={(threadId, color) => setBotTabColor(threadKey(threadId, machine), color)}
        onExport={(threadId) => setExporting({ threadId, machine: machine ?? null, botId: bot.botId, botName: bot.name })}
        onClosedChats={closedChats ? setClosedAnchor : undefined}
        closedChatsOpen={closedAnchor !== null}
      />
      <BotClosedChatsPicker
        anchor={closedAnchor}
        chats={closedAnchor ? closedBotChatRows(bot, cards, machine) : []}
        colorOf={colorOf}
        onReopen={(threadId) => void run({ op: "reopen", threadId })}
        onDismiss={() => setClosedAnchor(null)}
      />
      <BotChatExportDialog target={exporting} onClose={() => setExporting(null)} />
      {error ? <div role="alert" className="bct-error">{error}</div> : null}
    </>
  );
}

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
    ? <BotChatTabs key={JSON.stringify([profile.botId, selected?.poolKey])} bot={profile} split={split} target={target} activeThreadId={pending ? active : bot?.threadId ?? profile.sessionThreadId} />
    : null;
  return { bot, tabs, pending };
}
