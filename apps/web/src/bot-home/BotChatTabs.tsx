// The bot chat tab bar wired to the host (#4246): bot_chat_tab opens, closes and reopens chats; rename_thread renames
// one (a person's title). The active chat is remembered per bot (botChatTabs.ts) and follows open and reopen.
import { useState } from "react";
import type { BotProfile } from "@goat2/contracts-rs";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { BotChatTabBar } from "./BotChatTabBar.tsx";
import { botChatTabRows, chatAfterClose, hasClosedBotChat, rememberBotChat } from "./botChatTabs.ts";

type Action =
  | { readonly op: "open" }
  | { readonly op: "close"; readonly threadId: string }
  | { readonly op: "reopen" };

export function BotChatTabs({ bot, activeThreadId }: { bot: BotProfile; activeThreadId: string }) {
  const client = useClient();
  const webT = useWebT();
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tabs = botChatTabRows(bot, cards);
  const run = async (action: Action) => {
    setBusy(true);
    setError(null);
    // Promise.finally keeps the busy reset on any throw (sync ones too, via then); React Compiler cannot compile
    // try/finally without catch.
    const r = await Promise.resolve()
      .then(() => client.command({ type: "bot_chat_tab", botId: bot.botId, action }))
      .finally(() => setBusy(false));
    if (!r.ok) {
      setError(r.error?.message ?? webT("app.hostRefused"));
      return;
    }
    if (action.op === "close") rememberBotChat(bot.botId, chatAfterClose(bot, action.threadId, activeThreadId));
    else if (r.value?.threadId) rememberBotChat(bot.botId, r.value.threadId);
  };
  const rename = async (threadId: string, title: string) => {
    const r = await client.command({ type: "rename_thread", threadId, title });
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
        onSelect={(threadId) => rememberBotChat(bot.botId, threadId === bot.sessionThreadId ? null : threadId)}
        onNew={() => void run({ op: "open" })}
        onClose={(threadId) => void run({ op: "close", threadId })}
        onReopen={() => void run({ op: "reopen" })}
        onRename={(threadId, title) => void rename(threadId, title)}
      />
      {error ? <div role="alert" className="bct-error">{error}</div> : null}
    </>
  );
}
