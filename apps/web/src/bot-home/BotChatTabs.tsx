// The bot chat tab bar wired to the host (#4246): bot_chat_tab opens, closes and reopens chats; rename_thread renames
// one (a person's title). The active chat is remembered per bot (botChatTabs.ts) and follows open and reopen.
import { useState } from "react";
import type { BotProfile, ExpectedPoolOwner, MachineRef } from "@goat2/contracts-rs";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { poolMainReaderFor } from "./poolMainBot.ts";
import { BotChatTabBar } from "./BotChatTabBar.tsx";
import { botChatTabRows, chatAfterClose, hasClosedBotChat, rememberBotChat } from "./botChatTabs.ts";

type Action =
  | { readonly op: "open" }
  | { readonly op: "close"; readonly threadId: string }
  | { readonly op: "reopen" };

export function BotChatTabs({ bot, activeThreadId, target }: {
  bot: BotProfile;
  activeThreadId: string;
  target?: { machine: MachineRef; expectedPoolOwner: ExpectedPoolOwner } | undefined;
}) {
  const client = useClient();
  const machine = target?.machine;
  const chatKey = threadKey(bot.botId, machine);
  const webT = useWebT();
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tabs = botChatTabRows(bot, cards, machine);
  const run = async (action: Action) => {
    setBusy(true);
    setError(null);
    // Promise.finally keeps the busy reset on any throw (sync ones too, via then); React Compiler cannot compile
    // try/finally without catch.
    const r = await Promise.resolve()
      .then(() => client.command({ type: "bot_chat_tab", botId: bot.botId, action, ...target }))
      .finally(() => setBusy(false));
    if (!r.ok) {
      setError(r.error?.message ?? webT("app.hostRefused"));
      return;
    }
    if (machine) poolMainReaderFor(client).refresh();
    if (action.op === "close") rememberBotChat(chatKey, chatAfterClose(bot, action.threadId, activeThreadId));
    else if (r.value?.threadId) rememberBotChat(chatKey, r.value.threadId);
  };
  const rename = async (threadId: string, title: string) => {
    const r = await client.command({ type: "rename_thread", threadId, title, ...(machine ? { machine } : {}) });
    if (!r.ok) setError(r.error?.message ?? webT("app.hostRefused"));
  };
  return (
    <>
      <BotChatTabBar
        tabs={tabs}
        activeThreadId={activeThreadId}
        canReopen={hasClosedBotChat(bot)}
        busy={busy}
        labels={{
          tabs: webT("app.botChatTabs.tabs"),
          newChat: webT("app.botChatTabs.newChat"),
          close: webT("app.botChatTabs.close"),
          reopen: webT("app.botChatTabs.reopen"),
          rename: webT("app.botChatTabs.rename"),
        }}
        onSelect={(threadId) => rememberBotChat(chatKey, threadId === bot.sessionThreadId ? null : threadId)}
        onNew={() => void run({ op: "open" })}
        onClose={(threadId) => void run({ op: "close", threadId })}
        onReopen={() => void run({ op: "reopen" })}
        onRename={(threadId, title) => void rename(threadId, title)}
      />
      {error ? <div role="alert" className="bct-error">{error}</div> : null}
    </>
  );
}
