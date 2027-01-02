// The bot chat tab bar wired to the host (#4246): bot_chat_tab opens, closes and reopens chats; rename_thread renames
// one (a person's title). The active chat is remembered per bot (botChatTabs.ts) and follows open and reopen.
import "../i18n/groups/botChatTools.ts";
import { useRef, useState } from "react";
import type { BotProfile, ExpectedPoolOwner, MachineRef } from "@goat2/contracts-rs";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { shortcutLabelForCommand } from "../keybindings.ts";
import { useResolvedKeybindings } from "../keybindingsStore.ts";
import { poolMainReaderFor } from "./poolMainBot.ts";
import { BotChatTabBar } from "./BotChatTabBar.tsx";
import { botChatTabRows, chatAfterClose, hasClosedBotChat, rememberBotChat } from "./botChatTabs.ts";
import { BOT_CHAT_TABS_OPEN_MAX, canOpenBotChat, closedBotChatRows } from "./closedBotChats.ts";
import { setBotTabColor, useBotTabColors } from "./botChatTabColors.ts";
import type { BotChatExportTarget } from "./BotChatExportDialog.tsx";
import { BotChatExportDialog, BotClosedChatsPicker } from "./deferredBotChatTools.ts";

type Action =
  | { readonly op: "open" }
  | { readonly op: "close"; readonly threadId: string }
  | { readonly op: "reopen"; readonly threadId?: string };

export interface BotChatTabsProps {
  bot: BotProfile;
  activeThreadId: string;
  /** A thread is open beside the chat: the strip is this side's header, so it stays (splitThread.css). */
  split?: boolean | undefined;
  target?: { machine: MachineRef; expectedPoolOwner: ExpectedPoolOwner } | undefined;
}

// A Hub can publish the tab and its card in separate commits. The session shows until the roster catches up.
function waitForComposer(bar: HTMLElement, session: string, request: AbortController) {
  const column = bar.closest("[data-bot-chat-column]");
  const initial = document.activeElement;
  if (!column || (initial && initial !== document.body && !column.contains(initial))) return;
  const previous = bar.dataset.botChatTabs;
  const timeout = window.setTimeout(() => request.abort(), 10_000);
  request.signal.addEventListener("abort", () => window.clearTimeout(timeout), { once: true });
  document.addEventListener("focusin", (event) => {
    if (event.target !== initial && event.target !== document.body) request.abort();
  }, { capture: true, signal: request.signal });
  return (target: string) => {
    if (request.signal.aborted) return;
    let active = false;
    const observer = new MutationObserver(() => {
      const current = bar.dataset.botChatTabs;
      if (current !== target) {
        if (active || (current !== previous && current !== session)) request.abort();
        return;
      }
      active = true;
      const editor = column.querySelector<HTMLElement>('[data-goat2-composer-editor="true"]');
      if (!editor) return;
      request.abort();
      editor.focus({ preventScroll: true });
    });
    request.signal.addEventListener("abort", () => observer.disconnect(), { once: true });
    observer.observe(column, { subtree: true, childList: true, attributeFilter: ["data-bot-chat-tabs"] });
  };
}

const OPEN_LIMIT_HOST_ERROR = /^a bot keeps at most (\d+) open chats; close an old chat first$/;

function formatTabError(message: string | undefined, webT: ReturnType<typeof useWebT>): string {
  if (!message) return webT("app.hostRefused");
  const openLimit = OPEN_LIMIT_HOST_ERROR.exec(message);
  if (openLimit?.[1]) return webT("botChatTools.openLimit", { count: Number(openLimit[1]) });
  return localizeHostError(message);
}

export function BotChatTabs({ bot, activeThreadId, target, split }: BotChatTabsProps) {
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
  const hasClosed = hasClosedBotChat(bot);
  // Show the searchable open + closed chats picker whenever the bot has more than its single session chat (#6599).
  const hasPastChats = tabs.length > 1 || hasClosed;
  const atOpenLimit = !canOpenBotChat(bot, cards, machine);
  const bar = useRef<HTMLDivElement | null>(null);
  const pending = useRef<AbortController | null>(null);
  const selectTab = (threadId: string) => {
    pending.current?.abort();
    setError(null);
    rememberBotChat(chatKey, threadId === bot.sessionThreadId ? null : threadId);
  };
  const run = async (action: Action) => {
    pending.current?.abort();
    // Only open chats count (#6599): the closed ones are the history, however many there are.
    if (action.op !== "close" && !canOpenBotChat(bot, client.getSnapshot().state.cards, machine)) {
      setError(webT("botChatTools.openLimit", { count: BOT_CHAT_TABS_OPEN_MAX }));
      return;
    }
    const request = action.op === "open" ? new AbortController() : null;
    pending.current = request;
    const focusWhenActive = request && bar.current && waitForComposer(bar.current, bot.sessionThreadId, request);
    setBusy(true);
    setError(null);
    // Promise.finally keeps the busy reset on any throw (sync ones too, via then); React Compiler cannot compile
    // try/finally without catch.
    const r = await Promise.resolve()
      .then(() => client.command({ type: "bot_chat_tab", botId: bot.botId, action, ...target }))
      .finally(() => setBusy(false));
    if (!r.ok) {
      request?.abort();
      setError(formatTabError(r.error?.message, webT));
      return;
    }
    if (machine) poolMainReaderFor(client).refresh();
    if (action.op === "close") rememberBotChat(chatKey, chatAfterClose(bot, action.threadId, activeThreadId));
    else if (r.value?.threadId) {
      focusWhenActive?.(r.value.threadId);
      rememberBotChat(chatKey, r.value.threadId);
    }
  };
  const rename = async (threadId: string, title: string) => {
    const r = await client.command({ type: "rename_thread", threadId, title, ...(machine ? { machine } : {}) });
    if (!r.ok) setError(formatTabError(r.error?.message, webT));
  };
  return (
    <>
      <BotChatTabBar
        tabs={tabs}
        activeThreadId={activeThreadId}
        canReopen={hasClosed}
        busy={busy}
        shownTitle={split ? undefined : bot.name}
        labels={{
          tabs: webT("app.botChatTabs.tabs"),
          newChat: webT("app.botChatTabs.newChat"),
          close: webT("app.botChatTabs.close"),
          reopen: webT("app.botChatTabs.reopen"),
          rename: webT("app.botChatTabs.rename"),
          closedChats: webT("botChatTools.allChats"),
        }}
        shortcuts={{ newChat: chordOf("botTab.new"), reopen: chordOf("botTab.reopen") }}
        onMount={(node) => {
          bar.current = node;
          return () => {
            pending.current?.abort();
            bar.current = null;
          };
        }}
        onSelect={selectTab}
        onNew={() => void run({ op: "open" })}
        onClose={(threadId) => void run({ op: "close", threadId })}
        onReopen={() => void run({ op: "reopen" })}
        onRename={(threadId, title) => void rename(threadId, title)}
        colorOf={(threadId) => {
          const color = colorOf(threadId);
          return color && { color, label: (title) => webT("botChatTools.colored", { title, color: webT(`botChatTools.color.${color}`) }) };
        }}
        onColor={(threadId, color) => setBotTabColor(threadKey(threadId, machine), color)}
        onExport={(threadId) => setExporting({ threadId, machine: machine ?? null, botId: bot.botId, botName: bot.name })}
        onClosedChats={hasPastChats ? setClosedAnchor : undefined}
        closedChatsOpen={closedAnchor !== null}
      />
      <BotClosedChatsPicker
        anchor={closedAnchor}
        openChats={closedAnchor ? tabs : []}
        closedChats={closedAnchor ? closedBotChatRows(bot, cards, machine) : []}
        activeThreadId={activeThreadId}
        atOpenLimit={atOpenLimit}
        colorOf={colorOf}
        onSelect={selectTab}
        onReopen={(threadId) => void run({ op: "reopen", threadId })}
        onDismiss={() => setClosedAnchor(null)}
      />
      <BotChatExportDialog target={exporting} onClose={() => setExporting(null)} />
      {error ? <div role="alert" className="bct-error">{error}</div> : null}
    </>
  );
}
