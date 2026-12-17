// What Live > switch to the bot names. The open bot's chat key keeps its machine (a Hub bot's chat on a secondary), so the
// call is recognized as remote and never names a same-id bot of this host. Loaded with the Live panel (lazy).
import type { LiveVoiceShellContext, StartLiveVoiceInput } from "./liveVoiceStore.ts";

export function liveBotSwitchTarget(
  shell: Pick<LiveVoiceShellContext, "activeBotId" | "activeBotName" | "activeBotChatKey"> | null,
  fallback: { readonly botId: string | null; readonly botName: string | null },
): Pick<StartLiveVoiceInput, "scopeKey" | "mode" | "threadId" | "botId" | "botName" | "targetMode"> | null {
  const botId = shell?.activeBotId ?? fallback.botId;
  if (!botId) return null;
  const chatKey = shell?.activeBotId ? (shell.activeBotChatKey ?? null) : null;
  const botName = shell?.activeBotName ?? fallback.botName;
  return {
    scopeKey: chatKey ?? "bot:" + botId,
    mode: "bot_live",
    botId,
    ...(chatKey ? { threadId: chatKey } : {}),
    ...(botName ? { botName } : {}),
    targetMode: "pinned",
  };
}
