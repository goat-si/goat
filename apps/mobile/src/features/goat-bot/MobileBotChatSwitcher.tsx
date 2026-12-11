// Bot chat tabs on mobile (#4246): the bot's open chats as a compact row above the conversation. The session thread is
// always the first chat and never closes; New chat opens another chat of the same bot (same identity, memory and tools)
// on the bot's default model; long-press a later chat to close it (its thread stays) and Reopen brings the last closed
// one back. Monochrome ink only, 44 pt targets (DESIGN.md §10.2). Contract: BotProfile.chatTabs, channel.botChatTab.
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import type { BotProfile, EnvironmentId, ThreadId } from "@goat2/contracts";
import type { MobileBotChatTabAction } from "./mobileBotChatTabs";
import { useCallback, useState } from "react";
import { Alert, Pressable, ScrollView, View } from "react-native";
import { AppText } from "../../components/ui/AppText";
import { MOBILE_CHROME_MAX_FONT_SCALE } from "../../lib/typography";
import { useSafeGT } from "../../i18n/safeGT";
import { useThreadShell } from "../../state/entities";
import { triggerGoatBotSelectionHaptic } from "./goatBotHaptics";
import { mobileBotOpenChats, mobileBotSelectedChat } from "./mobileBotChatTabs";

type ChatTabsBot = Pick<BotProfile, "botId" | "environmentId" | "sessionThreadId" | "name" | "chatTabs">;

// The chat each bot shows, for this app run (a closed or unknown one falls back to the session thread).
const remembered = new Map<string, string>();
const keyOf = (bot: Pick<BotProfile, "environmentId" | "botId">) => `${bot.environmentId}:${bot.botId}`;

/** Test seam: forget every remembered chat. */
export function resetMobileBotChatsForTest(): void {
  remembered.clear();
}

export interface MobileBotChatTabs {
  /** The open chats in order, the session thread first. */
  readonly chats: ReadonlyArray<ThreadId>;
  /** The chat the screen shows. */
  readonly selected: ThreadId;
  /** The thread to give the session hook: null while the session thread shows. */
  readonly chatThreadId: ThreadId | null;
  /** The bot already has chat tabs (shown even before the host's capabilities arrive). */
  readonly supported: boolean;
  readonly canReopen: boolean;
  readonly busy: boolean;
  readonly select: (threadId: ThreadId) => void;
  readonly open: () => void;
  readonly close: (threadId: ThreadId) => void;
  readonly reopen: () => void;
}

/** Runs a chat tab action on the bot's computer (the session's onChatTab). */
export type MobileBotChatTabRun = (
  bot: Pick<BotProfile, "botId" | "environmentId">,
  action: MobileBotChatTabAction,
) => Promise<{ readonly threadId: ThreadId } | { readonly error: string }>;

export function useMobileBotChatTabs(
  bot: ChatTabsBot | null,
  runAction: () => MobileBotChatTabRun | null,
): MobileBotChatTabs | null {
  const gt = useSafeGT();
  const key = bot ? keyOf(bot) : "";
  const [choice, setChoice] = useState<string | null>(() => remembered.get(key) ?? null);
  const [busy, setBusy] = useState(false);
  const remember = useCallback(
    (threadId: string | null) => {
      if (threadId) remembered.set(key, threadId);
      else remembered.delete(key);
      setChoice(threadId);
    },
    [key],
  );
  const run = useCallback(
    async (action: MobileBotChatTabAction, after?: () => void) => {
      const execute = runAction();
      if (!bot || !execute) return;
      setBusy(true);
      const result = await execute(bot, action).finally(() => setBusy(false));
      if ("error" in result) {
        Alert.alert(gt("Chats"), result.error);
        return;
      }
      if (action.op === "close") after?.();
      else remember(result.threadId);
    },
    [bot, gt, remember, runAction],
  );
  if (!bot) return null;
  const chats = mobileBotOpenChats(bot);
  const selected = mobileBotSelectedChat(bot, remembered.get(key) ?? choice);
  const supported = (bot.chatTabs?.length ?? 0) > 0;
  return {
    chats,
    selected,
    chatThreadId: selected === bot.sessionThreadId ? null : selected,
    supported,
    canReopen: (bot.chatTabs ?? []).some((tab) => Boolean(tab.closedAt)),
    busy,
    select: (threadId) => {
      triggerGoatBotSelectionHaptic();
      remember(threadId === bot.sessionThreadId ? null : threadId);
    },
    open: () => {
      triggerGoatBotSelectionHaptic();
      void run({ op: "open" });
    },
    close: (threadId) =>
      void run({ op: "close", threadId }, () => {
        if (threadId !== selected) return;
        const at = chats.indexOf(threadId);
        remember(at > 1 ? (chats[at - 1] ?? null) : null);
      }),
    reopen: () => void run({ op: "reopen" }),
  };
}

function ChatChip(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly fallbackTitle: string;
  readonly selected: boolean;
  readonly first: boolean;
  readonly onSelect: () => void;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const shell = useThreadShell(scopeThreadRef(props.environmentId, props.threadId));
  const title = shell?.title?.trim() || props.fallbackTitle;
  return (
    <Pressable
      testID={`goat-bot-chat-${props.threadId}`}
      accessibilityRole="tab"
      accessibilityState={{ selected: props.selected }}
      accessibilityLabel={title}
      accessibilityHint={props.first ? undefined : gt("Long press to close this chat")}
      onPress={props.onSelect}
      onLongPress={props.first ? undefined : props.onClose}
      className={props.selected ? "rounded-full bg-secondary" : "rounded-full"}
      style={{ minHeight: 44, justifyContent: "center", paddingHorizontal: 14, maxWidth: 200 }}
    >
      <AppText numberOfLines={1} maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE} className={props.selected ? "text-sm font-semibold text-foreground" : "text-sm text-foreground-muted"}>
        {title}
      </AppText>
    </Pressable>
  );
}

function IconAction(props: { readonly testID: string; readonly label: string; readonly glyph: string; readonly disabled: boolean; readonly onPress: () => void }) {
  return (
    <Pressable
      testID={props.testID}
      accessibilityRole="button"
      accessibilityLabel={props.label}
      disabled={props.disabled}
      onPress={props.onPress}
      className="rounded-full"
      style={{ minHeight: 44, minWidth: 44, alignItems: "center", justifyContent: "center", opacity: props.disabled ? 0.5 : 1 }}
    >
      <AppText maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE} className="text-base text-foreground-muted">{props.glyph}</AppText>
    </Pressable>
  );
}

/** The chat row; shown when the host runs chat tabs. A bot with one chat shows only its New chat action. */
export function MobileBotChatSwitcher(props: {
  readonly bot: ChatTabsBot;
  readonly tabs: MobileBotChatTabs;
  /** host capability goatBotChatTabs (the phone hello's bot_chat_tabs). */
  readonly hostSupports: boolean;
}) {
  const gt = useSafeGT();
  const { bot, tabs } = props;
  if (!props.hostSupports && !tabs.supported) return null;
  const confirmClose = (threadId: ThreadId) =>
    Alert.alert(gt("Close this chat?"), gt("You can reopen it later."), [
      { text: gt("Cancel"), style: "cancel" },
      { text: gt("Close chat"), style: "destructive", onPress: () => tabs.close(threadId) },
    ]);
  return (
    <View testID="goat-bot-chats" accessibilityRole="tablist" accessibilityLabel={gt("Chats")}>
      <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ paddingHorizontal: 12, gap: 4, alignItems: "center" }}>
        {tabs.chats.length > 1
          ? tabs.chats.map((threadId, i) => (
              <ChatChip
                key={threadId}
                environmentId={bot.environmentId as EnvironmentId}
                threadId={threadId}
                fallbackTitle={bot.name}
                selected={threadId === tabs.selected}
                first={i === 0}
                onSelect={() => tabs.select(threadId)}
                onClose={() => confirmClose(threadId)}
              />
            ))
          : null}
        <IconAction testID="goat-bot-chat-new" label={gt("New chat")} glyph="+" disabled={tabs.busy} onPress={tabs.open} />
        {tabs.canReopen ? (
          <IconAction testID="goat-bot-chat-reopen" label={gt("Reopen closed chat")} glyph={"\u21BA"} disabled={tabs.busy} onPress={tabs.reopen} />
        ) : null}
      </ScrollView>
    </View>
  );
}
