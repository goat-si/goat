import type { BotRosterEntry } from "@goat/client-runtime/goatBot";
import { isThreadWorking } from "@goat/client-runtime/state/thread-inbox";
import { useAtomValue } from "@effect/atom-react";
import { useNavigation } from "@react-navigation/native";
import { ScrollView, Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { decisionInbox, steadyNavigationThreadShellsAtom } from "../../state/threads";
import { useWorkspaceState } from "../../state/workspace";
import { GoatBotFace } from "../goat-bot/GoatBotFace";
import { useMobileBotRoster } from "../goat-bot/useMobileBotRoster";
import { useMobileGoatBotFace } from "../goat-bot/useMobileGoatBotFace";
import { openSettings } from "../settings/settings-navigation";
import {
  useMobilePreviewDemoState,
  type DemoBotItem,
  type DemoNowCard,
} from "../showcase/mobilePreviewDemo";
import { AccountAvatarButton } from "./AccountMenuPopover";
import { useSelectWorkspaceDetail } from "./useSelectWorkspaceDetail";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";
import { WorkspaceBotGlyph, type WorkspaceBotShape } from "./WorkspaceBotGlyph";
import { museDockBottomClearance } from "./WorkspaceMuseDock";

const MEMBER_SHAPES: readonly WorkspaceBotShape[] = [
  "bean",
  "hex",
  "squircle",
  "cloud",
  "shield",
];
const MEMBER_COLORS = ["#B4644A", "#1C4FD9", "#E9782F", "#5C9A57", "#5F6672"] as const;

function memberShapeFor(index: number): WorkspaceBotShape {
  return MEMBER_SHAPES[index % MEMBER_SHAPES.length] ?? "squircle";
}

function memberColorFor(index: number): string {
  return MEMBER_COLORS[index % MEMBER_COLORS.length] ?? "#5F6672";
}

function NowStripCard(props: {
  readonly card: DemoNowCard;
  readonly onPress: () => void;
}) {
  const { card } = props;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={`${card.botName}: ${card.title}`}
      onPress={props.onPress}
      className="w-[156px] justify-between rounded-[20px] border border-border bg-grouped-card p-3 active:opacity-80"
      style={{ minHeight: 112 }}
    >
      <View className="gap-1.5">
        <View className="flex-row items-center gap-1.5">
          {card.kind === "needs_you" ? (
            <View className="size-2 rounded-full bg-focus" />
          ) : null}
          <WorkspaceBotGlyph shape={card.botShape} color={card.botColor} size={18} />
          <Text numberOfLines={1} className="min-w-0 flex-1 text-xs font-medium text-foreground-muted">
            {card.botName}
          </Text>
        </View>
        <Text numberOfLines={1} className="font-goat-bold text-[14px] text-foreground">
          {card.title}
        </Text>
      </View>

      {card.kind === "needs_you" ? (
        <View className="mt-2 items-center justify-center rounded-full bg-primary py-1.5">
          <Text className="font-goat-bold text-xs text-primary-foreground">
            {card.actionLabel ?? "Answer"}
          </Text>
        </View>
      ) : (
        <Text numberOfLines={1} className="mt-2 text-xs text-foreground-muted">
          {card.subtitle}
        </Text>
      )}
    </Pressable>
  );
}

/**
 * GOAT 2 Bots Tab (Part 9 board A1 / 1HQE-2):
 * - Top bar: circular Account button (left), connection badge (center when offline/reconnecting), circular `+` (right)
 * - "Now" horizontal strip: up to 3 cards (needs-you first with blue dot & Answer CTA, then active working threads)
 * - Pinned bots row (large GOAT faces)
 * - "Needs you" & "Bots" sections
 * - Clean Pen 2 pairing CTA when no machines are connected yet
 */
export function BotsTabScreen(props: {
  readonly onOpenAccountMenu: () => void;
  readonly onNewTask: () => void;
}) {
  const insets = useSafeAreaInsets();
  const navigation = useNavigation();
  const selectTab = useSelectWorkspaceTab();
  const selectDetail = useSelectWorkspaceDetail();
  const workspace = useWorkspaceState();
  const roster = useMobileBotRoster();
  const mainFace = useMobileGoatBotFace(null);
  const inboxState = useAtomValue(decisionInbox.itemsAtom);
  const threads = useAtomValue(steadyNavigationThreadShellsAtom);
  const demo = useMobilePreviewDemoState();

  const bottomClearance = museDockBottomClearance({
    bottomInset: insets.bottom,
    showsComposer: true,
  });

  // Build "Now" cards (max 3: needs-you first, then actively running threads)
  const liveNowCards: Array<DemoNowCard & { readonly onPress: () => void }> = [];
  if (demo.enabled) {
    for (const card of demo.nowCards.slice(0, 3)) {
      liveNowCards.push({
        ...card,
        onPress: () => {
          if (card.kind === "needs_you") {
            selectTab("inbox");
          } else {
            selectTab("threads");
          }
        },
      });
    }
  } else {
    for (const item of inboxState.items.slice(0, 2)) {
      const title =
        item.kind === "approval"
          ? item.request.appName ?? item.request.detail ?? "Approval needed"
          : item.kind === "user_input"
            ? item.request.questions[0]?.question ?? "Question waiting"
            : item.kind === "decision"
              ? item.decision.title
              : item.handoff.title;
      liveNowCards.push({
        id: `inbox:${item.id}`,
        kind: "needs_you",
        botName: item.routing.threadTitle ?? "GOAT",
        botShape: "goat",
        botColor: "#2E2E30",
        title,
        subtitle: String(item.ref.environmentId),
        actionLabel: "Answer",
        onPress: () => selectTab("inbox"),
      });
    }
    const remaining = 3 - liveNowCards.length;
    if (remaining > 0) {
      const runningThreads = threads
        .filter((thread) => isThreadWorking(thread))
        .slice(0, remaining);
      for (const thread of runningThreads) {
        liveNowCards.push({
          id: `thread:${thread.environmentId}:${thread.id}`,
          kind: "working",
          botName: "GOAT",
          botShape: "goat",
          botColor: "#2E2E30",
          title: thread.title,
          subtitle: "Working",
          onPress: () =>
            selectDetail({
              name: "Thread",
              params: {
                environmentId: String(thread.environmentId),
                threadId: String(thread.id),
              },
            }),
        });
      }
    }
  }

  // Build bot lists
  const demoPinned = demo.enabled ? demo.bots.filter((bot) => bot.pinned) : [];
  const demoNeedsYou = demo.enabled ? demo.bots.filter((bot) => !bot.pinned && bot.needsYou) : [];
  const demoOtherBots = demo.enabled ? demo.bots.filter((bot) => !bot.pinned && !bot.needsYou) : [];

  const openBotEntry = (entry: BotRosterEntry) => {
    selectDetail({
      name: "GoatBot",
      params: entry.kind === "member" ? { botId: entry.profile.botId } : {},
    });
  };

  const livePinnedEntries = roster.bots.slice(0, 3);
  const liveRestEntries = roster.bots.slice(3);
  const hasAnyMachine = demo.enabled ? demo.machineCount > 0 : workspace.environments.length > 0;
  const onlineMachines = demo.enabled
    ? demo.onlineMachineCount
    : workspace.environments.filter((env) => env.connectionState === "connected").length;
  const accountInitial = demo.enabled ? demo.accountName : "G";

  const renderDemoBotRow = (bot: DemoBotItem) => (
    <Pressable
      key={bot.id}
      accessibilityRole="button"
      accessibilityLabel={`${bot.name}. ${bot.subtitle}`}
      onPress={() => {
        if (bot.needsYou) {
          selectTab("inbox");
        } else {
          navigation.navigate("GoatBot", {});
        }
      }}
      className="min-h-[60px] flex-row items-center gap-3.5 px-5 py-2.5 active:bg-row-hover"
    >
      <WorkspaceBotGlyph
        shape={bot.shape}
        color={bot.color}
        size={34}
        needsYou={bot.needsYou}
      />
      <View className="min-w-0 flex-1">
        <Text numberOfLines={1} className="font-goat-bold text-[16px] text-foreground">
          {bot.name}
        </Text>
        <Text numberOfLines={1} className="text-[13px] text-foreground-muted">
          {bot.subtitle}
        </Text>
      </View>
      {bot.timeLabel ? (
        <Text className="text-xs text-foreground-muted">{bot.timeLabel}</Text>
      ) : null}
    </Pressable>
  );

  return (
    <View className="flex-1 bg-screen" style={{ paddingTop: insets.top }}>
      {/* Top Bar (Board A1: left circular Account, right circular +) */}
      <View className="flex-row items-center justify-between px-4 pt-2 pb-3">
        <AccountAvatarButton label={accountInitial} onPress={props.onOpenAccountMenu} />

        {hasAnyMachine && onlineMachines === 0 ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Machines offline. Tap to inspect connections."
            onPress={() => openSettings(navigation, "SettingsEnvironments")}
            className="flex-row items-center gap-1.5 rounded-full border border-border bg-grouped-card px-3 py-1.5 active:opacity-80"
          >
            <SymbolView name="wifi.slash" size={13} tintColorClassName="accent-icon-muted" />
            <Text className="font-goat-medium text-xs text-foreground-muted">
              Offline · showing saved
            </Text>
          </Pressable>
        ) : (
          <View />
        )}

        <GlassSurface style={{ width: 38, height: 38, borderRadius: 19 }}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="New chat or bot"
            onPress={props.onNewTask}
            className="flex-1 items-center justify-center active:opacity-75"
          >
            <SymbolView name="plus" size={19} tintColorClassName="accent-icon" />
          </Pressable>
        </GlassSurface>
      </View>

      <ScrollView
        className="flex-1"
        contentContainerStyle={{ paddingBottom: bottomClearance }}
        showsVerticalScrollIndicator={false}
      >
        {/* "Now" Strip — hidden when nothing needs you and nothing is running */}
        {liveNowCards.length > 0 ? (
          <View className="mb-5">
            <Text className="px-5 pb-2 font-goat-medium text-[13px] text-foreground-muted">
              Now
            </Text>
            <ScrollView
              horizontal
              showsHorizontalScrollIndicator={false}
              contentContainerStyle={{ paddingHorizontal: 16, gap: 10 }}
            >
              {liveNowCards.map((card) => (
                <NowStripCard key={card.id} card={card} onPress={card.onPress} />
              ))}
            </ScrollView>
          </View>
        ) : null}

        {/* Pinned Bots Faces Row */}
        {demo.enabled ? (
          <View className="mb-6 flex-row items-start justify-around px-4 pt-2">
            {demoPinned.map((bot) => (
              <Pressable
                key={bot.id}
                accessibilityRole="button"
                accessibilityLabel={`Open ${bot.name}`}
                onPress={() => navigation.navigate("GoatBot", {})}
                className="w-[104px] items-center gap-2.5 active:opacity-80"
              >
                <WorkspaceBotGlyph
                  shape={bot.shape}
                  color={bot.color}
                  size={66}
                  needsYou={bot.needsYou}
                  favorite={bot.favorite}
                />
                <Text numberOfLines={1} className="font-goat-medium text-[14px] text-foreground">
                  {bot.name}
                </Text>
              </Pressable>
            ))}
          </View>
        ) : (
          <View className="mb-5 flex-row items-start justify-around px-4 pt-3">
            {livePinnedEntries.length > 0 ? (
              livePinnedEntries.map((entry, idx) => {
                const isMain = entry.kind === "main";
                const label = isMain ? (entry.profile?.name ?? "GOAT") : entry.profile.name;
                return (
                  <Pressable
                    key={isMain ? "main" : entry.profile.botId}
                    accessibilityRole="button"
                    accessibilityLabel={`Open ${label}`}
                    onPress={() => openBotEntry(entry)}
                    className="w-[104px] items-center gap-2.5 active:opacity-80"
                  >
                    {isMain ? (
                      <View className="relative">
                        <GoatBotFace state={mainFace.state} size={66} />
                        {inboxState.items.length > 0 ? (
                          <View className="absolute -top-0.5 -right-0.5 size-3 rounded-full border-2 border-screen bg-focus" />
                        ) : null}
                      </View>
                    ) : (
                      <WorkspaceBotGlyph
                        shape={memberShapeFor(idx - 1)}
                        color={memberColorFor(idx - 1)}
                        size={66}
                      />
                    )}
                    <Text
                      numberOfLines={1}
                      className="font-goat-medium text-[14px] text-foreground"
                    >
                      {label}
                    </Text>
                  </Pressable>
                );
              })
            ) : (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Open GOAT Bot"
                onPress={() => navigation.navigate("GoatBot", {})}
                className="items-center gap-2.5 active:opacity-80"
              >
                <GoatBotFace state={mainFace.state} size={72} />
                <Text className="font-goat-medium text-[15px] text-foreground">GOAT</Text>
              </Pressable>
            )}
          </View>
        )}

        {/* Demo Needs You + Bots Sections */}
        {demo.enabled ? (
          <>
            {demoNeedsYou.length > 0 ? (
              <View className="mb-4">
                <Text className="px-5 pb-1 font-goat-medium text-[13px] text-foreground-muted">
                  Needs you
                </Text>
                {demoNeedsYou.map(renderDemoBotRow)}
              </View>
            ) : null}

            {demoOtherBots.length > 0 ? (
              <View className="mb-4">
                <Text className="px-5 pb-1 font-goat-medium text-[13px] text-foreground-muted">
                  Bots
                </Text>
                {demoOtherBots.map(renderDemoBotRow)}
              </View>
            ) : null}
          </>
        ) : (
          <>
            {liveRestEntries.length > 0 ? (
              <View className="mb-4">
                <Text className="px-5 pb-1 font-goat-medium text-[13px] text-foreground-muted">
                  Bots
                </Text>
                {liveRestEntries.map((entry, idx) => {
                  const isMain = entry.kind === "main";
                  const label = isMain ? (entry.profile?.name ?? "GOAT") : entry.profile.name;
                  return (
                    <Pressable
                      key={isMain ? "main-row" : entry.profile.botId}
                      accessibilityRole="button"
                      accessibilityLabel={`Open ${label}`}
                      onPress={() => openBotEntry(entry)}
                      className="min-h-[60px] flex-row items-center gap-3.5 px-5 py-2.5 active:bg-row-hover"
                    >
                      <WorkspaceBotGlyph
                        shape={isMain ? "goat" : memberShapeFor(idx + 2)}
                        color={isMain ? undefined : memberColorFor(idx + 2)}
                        size={34}
                      />
                      <View className="min-w-0 flex-1">
                        <Text
                          numberOfLines={1}
                          className="font-goat-bold text-[16px] text-foreground"
                        >
                          {label}
                        </Text>
                        <Text numberOfLines={1} className="text-[13px] text-foreground-muted">
                          {isMain ? "Main assistant" : "Member bot"}
                        </Text>
                      </View>
                      <SymbolView
                        name="chevron.right"
                        size={12}
                        tintColorClassName="accent-icon-muted"
                      />
                    </Pressable>
                  );
                })}
              </View>
            ) : null}

            {/* Clean Pen 2 Pairing Card when no machines are connected yet */}
            {!hasAnyMachine ? (
              <View className="mx-4 mt-4 rounded-[20px] border border-border bg-card p-5">
                <View className="mb-3 flex-row items-center gap-2.5">
                  <View className="size-9 items-center justify-center rounded-full bg-grouped-card">
                    <SymbolView
                      name="qrcode.viewfinder"
                      size={18}
                      tintColorClassName="accent-icon"
                    />
                  </View>
                  <View className="min-w-0 flex-1">
                    <Text className="font-goat-bold text-[16px] text-foreground">
                      Pair your GOAT machine
                    </Text>
                    <Text className="text-xs text-foreground-muted">
                      Connect over Pen 2 with QR + 6-digit code
                    </Text>
                  </View>
                </View>
                <Text className="mb-4 text-[14px] leading-5 text-foreground-muted">
                  Open GOAT Desktop → Settings → Machines → Add phone, then scan the QR code to
                  control bots, threads, and approvals from your phone.
                </Text>
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Scan pairing QR code"
                  onPress={() => openSettings(navigation, "SettingsEnvironmentNew")}
                  className="min-h-[44px] flex-row items-center justify-center gap-2 rounded-full bg-primary px-4 py-2.5 active:opacity-80"
                >
                  <SymbolView
                    name="qrcode.viewfinder"
                    size={16}
                    tintColorClassName="accent-primary-foreground"
                  />
                  <Text className="font-goat-bold text-[15px] text-primary-foreground">
                    Scan QR code
                  </Text>
                </Pressable>
              </View>
            ) : null}
          </>
        )}
      </ScrollView>
    </View>
  );
}
