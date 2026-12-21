import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { memo, useState } from "react";
import { Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { cn } from "../../lib/cn";
import { environmentThreadShells } from "../../state/threads";
import { GoatBotFace } from "../goat-bot/GoatBotFace";
import { MobileBotProfileAvatar } from "../goat-bot/MobileBotProfileAvatar";
import { useMobileBotRoster } from "../goat-bot/useMobileBotRoster";
import { useAtomValueWhileVisible } from "../home/home-route-visibility";
import { runningBotCodingThreadsAtom } from "./threadListBotsFoldAtom";
import { botsFoldRowLabel, dispatchingBot, rowKey } from "./threadListBotsFoldRows";

type SelectThread = (thread: EnvironmentThreadShell) => void;

export const ThreadListBotsFold = memo(function ThreadListBotsFold(props: {
  readonly visible: boolean;
  readonly pane?: "screen" | "sidebar";
  readonly onSelectThread: SelectThread;
}) {
  const running = useAtomValueWhileVisible(runningBotCodingThreadsAtom, props.visible);
  if (running.length === 0) return null;
  return <BotsFold running={running} visible={props.visible} pane={props.pane} onSelectThread={props.onSelectThread} />;
});

function BotsFold(props: {
  readonly running: ReadonlyArray<EnvironmentThreadShell>;
  readonly visible: boolean;
  readonly pane?: "screen" | "sidebar";
  readonly onSelectThread: SelectThread;
}) {
  const [expanded, setExpanded] = useState(false);
  // Every row counts, a held one too (threadListBotsFoldAtom keeps a thread BOT_CODING_HOLD_MS after its run ends), so
  // the count and dots do not blink between two turns.
  const count = props.running.length;
  const sidebar = props.pane === "sidebar";
  return (
    <View>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`Bots, ${count} running`}
        accessibilityHint={`${expanded ? "Collapses" : "Expands"} the coding threads bots are running.`}
        accessibilityState={{ expanded }}
        className={cn("mb-1.5 mt-4 min-h-[44px] android:min-h-[48px] flex-row items-center gap-2.5 active:opacity-70", sidebar ? "px-3" : "px-5")}
        onPress={() => setExpanded((value) => !value)}
      >
        <SymbolView name="chevron.right" size={10}
          tintColorClassName={sidebar ? "accent-drawer-foreground-muted" : "accent-foreground-muted"}
          type="monochrome" style={{ transform: [{ rotate: expanded ? "90deg" : "0deg" }] }} />
        <Text className={cn("min-w-0 flex-1 text-xs font-goat-medium", sidebar ? "text-drawer-foreground-muted" : "text-foreground-tertiary")} numberOfLines={1}>
          {`Bots · ${count} running`}
        </Text>
        {props.running.slice(0, 8).map((thread) => <View key={rowKey(thread)} className="size-[6px] rounded-full bg-status-online" />)}
      </Pressable>
      {expanded ? <BotsFoldRows running={props.running} visible={props.visible} sidebar={sidebar} onSelectThread={props.onSelectThread} /> : null}
    </View>
  );
}

/** The open fold's rows, each with the bot that dispatched it. Mounted only while the fold is open, so a closed fold
 * reads no thread shells or roster. */
function BotsFoldRows(props: {
  readonly running: ReadonlyArray<EnvironmentThreadShell>;
  readonly visible: boolean;
  readonly sidebar: boolean;
  readonly onSelectThread: SelectThread;
}) {
  const threads = useAtomValueWhileVisible(environmentThreadShells.quietThreadShellsAtom, props.visible);
  const threadsByKey = new Map(threads.map((entry) => [rowKey(entry), entry]));
  const roster = useMobileBotRoster();
  const bots = roster.listedBots ?? [];
  const main = bots.find((bot) => bot.role === "main" || bot.botId === "main");
  return <>{props.running.map((thread) => {
        const bot = dispatchingBot(thread, threads, bots, "none", threadsByKey);
        const label = bot?.name ?? main?.name ?? "GOAT";
        const { title, machine } = botsFoldRowLabel(thread);
        return (
          <Pressable key={rowKey(thread)} accessibilityRole="button"
            accessibilityLabel={`${title}, ${label}${machine ? `, on ${machine}` : ""}, running`}
            accessibilityHint="Opens the thread."
            className={cn("min-h-[44px] android:min-h-[48px] flex-row items-center gap-2.5 py-2 active:opacity-70", props.sidebar ? "px-3" : "px-5")}
            onPress={() => props.onSelectThread(thread)}>
            {bot && (bot.role === "member" || bot.avatar || bot.avatarImageUrl)
              ? <MobileBotProfileAvatar profile={bot} state="working" size={20} />
              : <GoatBotFace state="working" size={20} />}
            <View className="min-w-0 flex-1">
              <Text className={cn("text-sm", props.sidebar ? "text-drawer-foreground" : "text-foreground")} numberOfLines={1}>{title}</Text>
              <Text className={cn("text-xs", props.sidebar ? "text-drawer-foreground-muted" : "text-foreground-tertiary")} numberOfLines={1}>{label}{machine ? ` · ${machine}` : ""}</Text>
            </View>
          </Pressable>
        );
  })}</>;
}
