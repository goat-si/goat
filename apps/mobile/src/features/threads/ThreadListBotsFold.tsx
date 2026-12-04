import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";
import { memo, useState } from "react";
import { Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { cn } from "../../lib/cn";
import { useAtomValueWhileVisible } from "../home/home-route-visibility";
import { runningBotCodingThreadsAtom } from "./threadListBotsFoldAtom";
import { botsFoldRowLabel, rowKey } from "./threadListBotsFoldRows";

type SelectThread = (thread: EnvironmentThreadShell) => void;

/**
 * One line at the top of Threads, `Bots · N running`, folded by default: the coding threads bots
 * are running now. The header only folds and unfolds; a row opens its thread. A thread leaves
 * when its run ends, which never touches a thread already open. No running coding work (or none
 * loaded yet) draws nothing, so the row never claims zero. While Threads is hidden it keeps its
 * last rows and stops reading thread shells.
 */
export const ThreadListBotsFold = memo(function ThreadListBotsFold(props: {
  readonly visible: boolean;
  readonly pane?: "screen" | "sidebar";
  readonly onSelectThread: SelectThread;
}) {
  const running = useAtomValueWhileVisible(runningBotCodingThreadsAtom, props.visible);
  if (running.length === 0) return null;
  // Mounted only while bots run, so the fold starts folded each time they start again.
  return <BotsFold running={running} pane={props.pane} onSelectThread={props.onSelectThread} />;
});

function BotsFold(props: {
  readonly running: ReadonlyArray<EnvironmentThreadShell>;
  readonly pane?: "screen" | "sidebar";
  readonly onSelectThread: SelectThread;
}) {
  const [expanded, setExpanded] = useState(false);
  const count = props.running.length;
  const sidebar = props.pane === "sidebar";
  return (
    <View
      className={cn(
        "mb-1 mt-2 overflow-hidden rounded-xl border",
        sidebar ? "mx-3 border-drawer-border" : "mx-4 border-border",
      )}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`Bots, ${count} running`}
        accessibilityHint={`${expanded ? "Collapses" : "Expands"} the coding threads bots are running.`}
        accessibilityState={{ expanded }}
        className="min-h-11 flex-row items-center gap-2 px-3.5 py-2.5 active:opacity-70"
        onPress={() => setExpanded((value) => !value)}
      >
        <Text
          className={cn(
            "min-w-0 flex-1 text-sm font-goat-medium",
            sidebar ? "text-drawer-foreground" : "text-foreground",
          )}
          numberOfLines={1}
        >
          {`Bots · ${count} running`}
        </Text>
        <SymbolView
          name="chevron.down"
          size={10}
          tintColorClassName={sidebar ? "accent-drawer-foreground-muted" : "accent-foreground-muted"}
          type="monochrome"
          style={{ transform: [{ rotate: expanded ? "180deg" : "0deg" }] }}
        />
      </Pressable>
      {expanded
        ? props.running.map((thread) => (
            <BotsFoldRow
              key={rowKey(thread)}
              thread={thread}
              sidebar={sidebar}
              onSelectThread={props.onSelectThread}
            />
          ))
        : null}
    </View>
  );
}

const BotsFoldRow = memo(function BotsFoldRow(props: {
  readonly thread: EnvironmentThreadShell;
  readonly sidebar: boolean;
  readonly onSelectThread: SelectThread;
}) {
  const { title, machine } = botsFoldRowLabel(props.thread);
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={machine ? `${title}, on ${machine}, running` : `${title}, running`}
      accessibilityHint="Opens the thread."
      className={cn(
        "min-h-11 flex-row items-center gap-2 border-t px-3.5 py-2.5 active:opacity-70",
        props.sidebar ? "border-drawer-border" : "border-border",
      )}
      onPress={() => props.onSelectThread(props.thread)}
    >
      <View className="min-w-0 flex-1">
        <Text
          className={cn("text-sm", props.sidebar ? "text-drawer-foreground" : "text-foreground")}
          numberOfLines={1}
        >
          {title}
        </Text>
        {machine ? (
          <Text
            className={cn(
              "text-xs",
              props.sidebar ? "text-drawer-foreground-muted" : "text-foreground-tertiary",
            )}
            numberOfLines={1}
          >
            {machine}
          </Text>
        ) : null}
      </View>
      <SymbolView
        name="chevron.right"
        size={12}
        tintColorClassName={props.sidebar ? "accent-drawer-foreground-muted" : "accent-icon-subtle"}
      />
    </Pressable>
  );
});
