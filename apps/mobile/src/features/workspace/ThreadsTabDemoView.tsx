import { useState } from "react";
import { Pressable, ScrollView, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useMobilePreviewDemoState, type DemoThreadItem } from "../showcase/mobilePreviewDemo";
import { ThreadsTabTitle } from "./ThreadsTabHeader";
import { WorkspaceTabHeader, WorkspaceTabHeaderButton } from "./WorkspaceTabHeader";
import { museDockBottomClearance } from "./WorkspaceMuseDock";

function DemoThreadRow(props: {
  readonly item: DemoThreadItem;
  readonly onPress: () => void;
}) {
  const { item } = props;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={item.title}
      onPress={props.onPress}
      className="border-b border-border px-5 py-3 active:bg-row-hover"
    >
      <View className="flex-row items-center gap-2.5">
        <Text
          numberOfLines={1}
          className="min-w-0 flex-1 font-goat-medium text-[16px] leading-[22px] text-foreground"
        >
          {item.title}
        </Text>
        <View className="flex-row items-center gap-1.5">
          {item.statusKind === "input" ? (
            <>
              <Text className="font-goat-bold text-[13px] text-focus">Input</Text>
              <SymbolView name="text.bubble" size={14} tintColorClassName="accent-focus" />
            </>
          ) : item.statusKind === "approval" ? (
            <>
              <Text className="font-goat-bold text-[13px] text-focus">Approval</Text>
              <SymbolView
                name="exclamationmark.shield"
                size={14}
                tintColorClassName="accent-focus"
              />
            </>
          ) : item.statusKind === "working" ? (
            <AppActivityIndicator size="small" colorClassName="accent-icon-muted" />
          ) : (
            <SymbolView name="checkmark.circle" size={15} tintColorClassName="accent-icon-muted" />
          )}
        </View>
      </View>

      <View className="mt-1 flex-row items-center justify-between gap-2">
        <View className="min-w-0 flex-1 flex-row items-center gap-1.5">
          <View className="size-4 items-center justify-center rounded bg-primary">
            <Text allowFontScaling={false} className="font-goat-medium text-xs text-primary-foreground">
              {item.projectInitial}
            </Text>
          </View>
          <Text numberOfLines={1} className="shrink text-xs text-foreground-muted">
            {item.branch}
            {item.via ? ` · via ${item.via}` : ""}
          </Text>
          <SymbolView name="arrow.triangle.branch" size={12} tintColorClassName="accent-icon-muted" />
        </View>
        <View className="max-w-[45%] shrink flex-row items-center gap-2">
          {item.prNumber ? (
            <View className="flex-row items-center gap-0.5">
              <SymbolView
                name="arrow.triangle.pull"
                size={12}
                tintColorClassName="accent-icon-muted"
              />
              <Text className="text-[12px] text-foreground-muted">#{item.prNumber}</Text>
            </View>
          ) : null}
          <Text numberOfLines={1} className="shrink text-xs text-foreground-muted">{item.machineName}</Text>
        </View>
      </View>
    </Pressable>
  );
}

/**
 * Dev/Showcase Threads list matching GOAT 2 Part 9 board B1 (1HU1-2) and 2026-11-30 status rule
 * (Approval/Input blue text; Working spinner-only; Settled collapsed shelf).
 */
export function ThreadsTabDemoView(props: {
  readonly onOpenAccountMenu: () => void;
  readonly onNewTask: () => void;
}) {
  const insets = useSafeAreaInsets();
  const demo = useMobilePreviewDemoState();
  const [settledExpanded, setSettledExpanded] = useState(false);

  const priority = demo.threads.filter((thread) => thread.bucket === "priority");
  const working = demo.threads.filter((thread) => thread.bucket === "working");
  const bottomClearance = museDockBottomClearance({
    bottomInset: insets.bottom,
    showsComposer: true,
  });

  return (
    <View className="flex-1 bg-screen">
      {/* Same header as the live Threads tab; the Muse dock below carries New chat. */}
      <WorkspaceTabHeader
        onOpenAccountMenu={props.onOpenAccountMenu}
        title={<ThreadsTabTitle />}
        trailing={
          <WorkspaceTabHeaderButton
            accessibilityLabel="Search threads"
            icon="magnifyingglass"
            onPress={() => {}}
          />
        }
      />

      <ScrollView
        className="flex-1"
        contentContainerStyle={{ paddingBottom: bottomClearance }}
        showsVerticalScrollIndicator={false}
      >
        {priority.length > 0 ? (
          <View className="pt-2">
            <View className="flex-row items-center justify-between px-5 pb-1.5">
              <View className="flex-row items-center gap-1">
                <Text className="font-goat-medium text-[13px] text-foreground-muted">
                  Priority ({priority.length})
                </Text>
                <SymbolView name="chevron.down" size={10} tintColorClassName="accent-icon-muted" />
              </View>
              <SymbolView name="ellipsis" size={14} tintColorClassName="accent-icon-muted" />
            </View>
            {priority.map((item) => (
              <DemoThreadRow key={item.id} item={item} onPress={props.onNewTask} />
            ))}
          </View>
        ) : null}

        {working.length > 0 ? (
          <View className="pt-4">
            <View className="flex-row items-center gap-1 px-5 pb-1.5">
              <Text className="font-goat-medium text-[13px] text-foreground-muted">
                Working ({working.length})
              </Text>
              <SymbolView name="chevron.down" size={10} tintColorClassName="accent-icon-muted" />
            </View>
            {working.map((item) => (
              <DemoThreadRow key={item.id} item={item} onPress={props.onNewTask} />
            ))}
          </View>
        ) : null}

        <Pressable
          accessibilityRole="button"
          onPress={() => setSettledExpanded((value) => !value)}
          className="flex-row items-center gap-1 px-5 py-4"
        >
          <Text className="font-goat-medium text-[13px] text-foreground-muted">
            Settled (14)
          </Text>
          <SymbolView
            name={settledExpanded ? "chevron.down" : "chevron.right"}
            size={10}
            tintColorClassName="accent-icon-muted"
          />
        </Pressable>
      </ScrollView>
    </View>
  );
}
