import { threadMachineKey } from "../fleet/threadMachine";
import type { BotRosterEntry } from "@goat/client-runtime/goatBot";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";
import { isThreadWorking } from "@goat/client-runtime/state/thread-inbox";
import type { EnvironmentId } from "@goat/contracts";
import { useAtomValue } from "@effect/atom-react";
import { useNavigation } from "@react-navigation/native";
import { use, useState } from "react";
import { ScrollView, Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { useSafeGT } from "../../i18n/safeGT";
import { useNowMinuteMs } from "../../lib/clock";
import { NativeWorkspaceTabActivityContext } from "../../native/v5-workspace-context";
import { decisionInbox, steadyNavigationThreadShellsAtom } from "../../state/threads";
import { useWorkspaceState } from "../../state/workspace";
import { useAtomValueWhileVisible } from "../home/home-route-visibility";
import { selectFleetMachine, togglePinFleetMachine, useFleetUiState } from "../fleet/fleetModel";
import { FleetSwitcherSheet } from "../fleet/FleetSwitcherSheet";
import { MachinePill } from "../fleet/MachinePill";
import { useFleetMachines } from "../fleet/useFleetMachines";
import { GoatBotFace } from "../goat-bot/GoatBotFace";
import { useMobileBotRoster } from "../goat-bot/useMobileBotRoster";
import { useMobileGoatBotFace } from "../goat-bot/useMobileGoatBotFace";
import { openSettings } from "../settings/settings-navigation";
import {
  isMobilePreviewDemoAllowed,
  useMobilePreviewDemoState,
  type DemoBotItem,
} from "../showcase/mobilePreviewDemo";
import { AccountAvatarButton } from "./AccountMenuPopover";
import { useSelectWorkspaceDetail } from "./useSelectWorkspaceDetail";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";
import { WorkspaceBotGlyph, type WorkspaceBotShape } from "./WorkspaceBotGlyph";
import { museDockBottomClearance } from "./WorkspaceMuseDock";

const MEMBER_SHAPES: readonly WorkspaceBotShape[] = ["bean", "hex", "squircle", "cloud", "shield"];

function memberShapeFor(index: number): WorkspaceBotShape {
  return MEMBER_SHAPES[index % MEMBER_SHAPES.length] ?? "squircle";
}

function threadScopedKey(environmentId: string, threadId: string): string {
  return `${environmentId}:${threadId}`;
}

function isThreadWaitingForUser(thread: EnvironmentThreadShell): boolean {
  if (thread.archivedAt !== null || thread.deletedAt !== null) return false;
  return (
    thread.hasPendingApprovals ||
    thread.hasPendingUserInput ||
    thread.runtime?.status === "waiting" ||
    thread.source?.status === "waiting" ||
    (thread.source?.pendingRuntimeRequest ?? null) !== null
  );
}

function isBotKindThread(thread: EnvironmentThreadShell): boolean {
  return (
    thread.source?.createdBy === "agent" ||
    thread.lineage?.relationshipToParent === "subagent" ||
    thread.source?.creationSource === "server" ||
    thread.source?.creationSource === "provider"
  );
}

function resolveWorkingStartedAtMs(thread: EnvironmentThreadShell): number | null {
  const fromRuntime = thread.runtime?.activityStartedAt;
  if (typeof fromRuntime === "string") {
    const parsed = Date.parse(fromRuntime);
    if (Number.isFinite(parsed)) return parsed;
  }
  const fromSource = thread.source?.activityRunStartedAt;
  if (fromSource != null) {
    if (typeof fromSource === "string") {
      const parsed = Date.parse(fromSource);
      if (Number.isFinite(parsed)) return parsed;
    } else if (typeof fromSource === "object" && "epochMillis" in fromSource) {
      const ms = Number((fromSource as { readonly epochMillis: number }).epochMillis);
      if (Number.isFinite(ms)) return ms;
    }
  }
  if (thread.latestRun && thread.latestRun.completedAt === null) {
    const fromRun = thread.latestRun.startedAt ?? thread.latestRun.requestedAt;
    if (typeof fromRun === "string") {
      const parsed = Date.parse(fromRun);
      if (Number.isFinite(parsed)) return parsed;
    }
  }
  return null;
}

function formatWorkingSubtitle(
  thread: EnvironmentThreadShell,
  machineLabel: string,
  nowMs: number,
): string {
  const startedMs = resolveWorkingStartedAtMs(thread);
  if (startedMs !== null) {
    const elapsedMinutes = Math.floor((nowMs - startedMs) / 60_000);
    if (elapsedMinutes >= 60) {
      const hours = Math.floor(elapsedMinutes / 60);
      const mins = elapsedMinutes % 60;
      const duration = mins > 0 ? `${hours}h ${mins}m` : `${hours}h`;
      return `Working ${duration} · ${machineLabel}`;
    }
    if (elapsedMinutes >= 1) {
      return `Working ${elapsedMinutes}m · ${machineLabel}`;
    }
  }
  return `Working · ${machineLabel}`;
}

function formatActivitySubtitle(
  thread: EnvironmentThreadShell,
  machineLabel: string,
  nowMs: number,
): string {
  if (isThreadWaitingForUser(thread)) {
    return `Needs you · ${machineLabel}`;
  }
  if (isThreadWorking(thread)) {
    return formatWorkingSubtitle(thread, machineLabel, nowMs);
  }
  if (thread.runtime?.status === "failed" || thread.source?.status === "failed") {
    return `Failed · ${machineLabel}`;
  }
  if (thread.latestRun?.status === "completed") {
    return `Done · ${machineLabel}`;
  }
  return `Ready · ${machineLabel}`;
}

interface NowCardModel {
  readonly id: string;
  readonly kind: "needs_you" | "working";
  readonly botName: string;
  readonly botShape: WorkspaceBotShape;
  readonly title: string;
  readonly subtitle: string;
  readonly actionLabel?: string;
}

function NowStripCard(props: { readonly card: NowCardModel; readonly onPress: () => void }) {
  const { card } = props;
  return (
    <Pressable
      testID="bots-now-card"
      accessibilityRole="button"
      accessibilityLabel={`${card.botName}: ${card.title}`}
      onPress={props.onPress}
      className="w-[156px] justify-between rounded-[20px] border border-border bg-grouped-card p-3 active:opacity-80"
      style={{ minHeight: 112 }}
    >
      <View className="gap-1.5">
        <View className="flex-row items-center gap-1.5">
          {card.kind === "needs_you" ? <View className="size-2 rounded-full bg-attention" /> : null}
          <WorkspaceBotGlyph shape={card.botShape} size={18} />
          <Text
            numberOfLines={1}
            className="min-w-0 flex-1 text-xs font-medium text-foreground-muted"
          >
            {card.botName}
          </Text>
        </View>
        <Text numberOfLines={1} className="font-goat-semibold text-[14px] text-foreground">
          {card.title}
        </Text>
        {card.kind === "needs_you" && card.subtitle ? (
          <Text numberOfLines={1} className="text-2xs text-foreground-muted">
            {card.subtitle}
          </Text>
        ) : null}
      </View>

      {card.kind === "needs_you" ? (
        <View className="mt-2 items-center justify-center rounded-full bg-primary py-1.5">
          <Text className="font-goat-semibold text-xs text-primary-foreground">
            {card.actionLabel ?? "Answer"}
          </Text>
        </View>
      ) : (
        <Text tabular numberOfLines={1} className="mt-2 text-xs text-foreground-muted">
          {card.subtitle}
        </Text>
      )}
    </Pressable>
  );
}

interface LiveNeedsYouEntry {
  readonly id: string;
  readonly environmentId: string;
  readonly threadId: string;
  readonly botName: string;
  readonly title: string;
  readonly machineLabel: string;
  readonly onPress: () => void;
}

/**
 * GOAT 2 Bots Tab:
 * - Top bar: circular Account button (left), thumb-accessible Machine Pill (center), circular `+` (right)
 * - "Now" horizontal strip: up to 3 cards (needs-you first with attention dot & Answer CTA, then active working threads)
 * - Pinned bots row (GOAT faces)
 * - "Needs you", "Bots", and "Bot activity" sections scoped to the active machine or full fleet
 * - QR pairing card when no machines are paired yet
 */
export function BotsTabScreen(props: {
  readonly onOpenAccountMenu: () => void;
  readonly onNewTask: () => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const navigation = useNavigation();
  const selectTab = useSelectWorkspaceTab();
  const selectDetail = useSelectWorkspaceDetail();
  const workspace = useWorkspaceState();
  const fleetUi = useFleetUiState();
  const roster = useMobileBotRoster();
  const mainFace = useMobileGoatBotFace(null);
  const tabActive = use(NativeWorkspaceTabActivityContext)?.active ?? true;
  const inboxState = useAtomValue(decisionInbox.itemsAtom);
  const threads = useAtomValueWhileVisible(steadyNavigationThreadShellsAtom, tabActive);
  const demo = useMobilePreviewDemoState();
  const demoEnabled = demo.enabled && isMobilePreviewDemoAllowed();
  const nowMs = useNowMinuteMs();
  const [fleetSheetOpen, setFleetSheetOpen] = useState(false);

  const bottomClearance = museDockBottomClearance({
    bottomInset: insets.bottom,
    showsComposer: true,
  });

  const machineLabelById = new Map<string, string>();
  for (const env of workspace.environments) {
    machineLabelById.set(String(env.environmentId), env.environmentLabel);
  }
  for (const thread of threads) {
    if (thread.source.remoteMachine)
      machineLabelById.set(threadMachineKey(thread), thread.source.remoteMachine.name);
  }
  const resolveMachineLabel = (environmentId: string): string =>
    machineLabelById.get(environmentId) ?? gt("Paired machine");

  const selectedEnvId = fleetUi.selectedEnvironmentId;

  const allLiveThreads = threads.filter(
    (thread) => thread.archivedAt === null && thread.deletedAt === null,
  );
  const liveThreads =
    selectedEnvId === null
      ? allLiveThreads
      : allLiveThreads.filter((thread) => threadMachineKey(thread) === selectedEnvId);

  const liveThreadByKey = new Map<string, EnvironmentThreadShell>();
  for (const thread of allLiveThreads) {
    liveThreadByKey.set(threadScopedKey(String(thread.environmentId), String(thread.id)), thread);
  }

  const botNameByThreadKey = new Map<string, string>();
  for (const entry of roster.bots) {
    if (entry.profile?.sessionThreadId && entry.profile?.environmentId) {
      botNameByThreadKey.set(
        threadScopedKey(String(entry.profile.environmentId), String(entry.profile.sessionThreadId)),
        entry.profile.name,
      );
    }
  }

  // Collect live needs-you items from BOTH decisionInbox and waiting shell threads, deduplicated by environmentId:threadId
  const seenNeedsYouKeys = new Set<string>();
  const allLiveNeedsYouItems: LiveNeedsYouEntry[] = [];
  if (!demoEnabled) {
    for (const item of inboxState.items) {
      const envId = String(item.ref.environmentId);
      const threadId = String(item.ref.threadId);
      const key = threadScopedKey(envId, threadId);
      seenNeedsYouKeys.add(key);
      const title =
        item.kind === "approval"
          ? (item.request.appName ?? item.request.detail ?? gt("Approval needed"))
          : item.kind === "user_input"
            ? (item.request.questions[0]?.question ?? gt("Question waiting"))
            : item.kind === "decision"
              ? item.decision.title
              : item.handoff.title;
      allLiveNeedsYouItems.push({
        id: `inbox:${item.id}`,
        environmentId: envId,
        threadId,
        botName: item.routing.threadTitle ?? botNameByThreadKey.get(key) ?? "GOAT",
        title,
        machineLabel: resolveMachineLabel(
          threadMachineKey({ environmentId: item.ref.environmentId, id: threadId }),
        ),
        onPress: () => selectTab("inbox"),
      });
    }

    for (const thread of allLiveThreads) {
      if (!isThreadWaitingForUser(thread)) continue;
      const envId = String(thread.environmentId);
      const threadId = String(thread.id);
      const key = threadScopedKey(envId, threadId);
      if (seenNeedsYouKeys.has(key)) continue;
      seenNeedsYouKeys.add(key);
      allLiveNeedsYouItems.push({
        id: `waiting:${key}`,
        environmentId: envId,
        threadId,
        botName: botNameByThreadKey.get(key) ?? "GOAT",
        title: thread.source?.pendingRuntimeRequest?.handoff?.title ?? thread.title,
        machineLabel: resolveMachineLabel(threadMachineKey(thread)),
        onPress: () =>
          selectDetail({
            name: "Thread",
            params: {
              environmentId: envId,
              threadId,
            },
          }),
      });
    }
  }

  const liveNeedsYouItems =
    selectedEnvId === null
      ? allLiveNeedsYouItems
      : allLiveNeedsYouItems.filter(
          (item) =>
            threadMachineKey({
              environmentId: item.environmentId as EnvironmentId,
              id: item.threadId,
            }) === selectedEnvId,
        );

  const liveWorkingThreads = demoEnabled
    ? []
    : liveThreads.filter((thread) => {
        const key = threadScopedKey(String(thread.environmentId), String(thread.id));
        return !seenNeedsYouKeys.has(key) && isThreadWorking(thread);
      });

  // Build per-machine fleet summaries for MachinePill + FleetSwitcherSheet across the full fleet
  const fleetMachines = useFleetMachines({
    extraInboxRefs: allLiveNeedsYouItems.map((item) => ({
      environmentId: item.environmentId as EnvironmentId,
      threadId: item.threadId,
    })),
    extraThreads: allLiveThreads,
  });

  // Build "Now" cards (max 3: needs-you first, then actively working threads)
  const liveNowCards: Array<NowCardModel & { readonly onPress: () => void }> = [];
  if (demoEnabled) {
    for (const card of demo.nowCards.slice(0, 3)) {
      liveNowCards.push({
        id: card.id,
        kind: card.kind,
        botName: card.botName,
        botShape: card.botShape,
        title: card.title,
        subtitle: card.subtitle,
        actionLabel: card.actionLabel,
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
    for (const item of liveNeedsYouItems.slice(0, 3)) {
      liveNowCards.push({
        id: item.id,
        kind: "needs_you",
        botName: item.botName,
        botShape: "goat",
        title: item.title,
        subtitle: item.machineLabel,
        actionLabel: gt("Answer"),
        onPress: item.onPress,
      });
    }
    const remaining = 3 - liveNowCards.length;
    if (remaining > 0) {
      for (const thread of liveWorkingThreads.slice(0, remaining)) {
        const envId = String(thread.environmentId);
        const threadId = String(thread.id);
        const key = threadScopedKey(envId, threadId);
        const machineLabel = resolveMachineLabel(threadMachineKey(thread));
        liveNowCards.push({
          id: `thread:${key}`,
          kind: "working",
          botName: botNameByThreadKey.get(key) ?? "GOAT",
          botShape: "goat",
          title: thread.title,
          subtitle: formatWorkingSubtitle(thread, machineLabel, nowMs),
          onPress: () =>
            selectDetail({
              name: "Thread",
              params: {
                environmentId: envId,
                threadId,
              },
            }),
        });
      }
    }
  }

  // Build bot lists
  const demoPinned = demoEnabled ? demo.bots.filter((bot) => bot.pinned) : [];
  const demoNeedsYou = demoEnabled ? demo.bots.filter((bot) => !bot.pinned && bot.needsYou) : [];
  const demoOtherBots = demoEnabled ? demo.bots.filter((bot) => !bot.pinned && !bot.needsYou) : [];

  const openBotEntry = (entry: BotRosterEntry) => {
    selectDetail({
      name: "GoatBot",
      params: entry.kind === "member" ? { botId: entry.profile.botId } : {},
    });
  };

  const sortedLiveThreads = [...liveThreads].sort((a, b) => {
    const rank = (thread: EnvironmentThreadShell) =>
      isThreadWaitingForUser(thread) ? 0 : isThreadWorking(thread) ? 1 : 2;
    const rankDiff = rank(a) - rank(b);
    if (rankDiff !== 0) return rankDiff;
    return b.updatedAt.localeCompare(a.updatedAt);
  });

  const deriveRosterBotSubtitle = (entry: BotRosterEntry): string => {
    const profile = entry.profile;
    if (profile?.environmentId && profile.sessionThreadId) {
      const sessionThread = liveThreadByKey.get(
        threadScopedKey(String(profile.environmentId), String(profile.sessionThreadId)),
      );
      if (sessionThread) {
        const machineLabel = resolveMachineLabel(threadMachineKey(sessionThread));
        if (isThreadWaitingForUser(sessionThread)) {
          return `Needs you · ${machineLabel}`;
        }
        if (isThreadWorking(sessionThread)) {
          return formatWorkingSubtitle(sessionThread, machineLabel, nowMs);
        }
        const excerpt = sessionThread.source?.latestAnswerExcerpt?.trim();
        if (excerpt) return excerpt;
        return `${sessionThread.title} · ${machineLabel}`;
      }
    }
    if (entry.kind === "main") {
      const waitingCount = liveNeedsYouItems.length;
      const workingCount = liveWorkingThreads.length;
      if (waitingCount > 0 && workingCount > 0) {
        return `${waitingCount} need you · ${workingCount} working`;
      }
      if (waitingCount > 0) {
        return `${waitingCount} ${waitingCount === 1 ? "item needs" : "items need"} you`;
      }
      if (workingCount > 0) {
        return `Working on ${workingCount} ${workingCount === 1 ? "thread" : "threads"}`;
      }
      const latest = sortedLiveThreads[0];
      if (latest) {
        return latest.source?.latestAnswerExcerpt?.trim() || latest.title;
      }
      return gt("Main assistant");
    }
    return entry.profile.purpose.trim() || gt("Member bot");
  };

  const rosterEntryNeedsYou = (entry: BotRosterEntry): boolean => {
    if (entry.kind === "main") return liveNeedsYouItems.length > 0;
    if (!entry.profile.environmentId || !entry.profile.sessionThreadId) return false;
    const key = threadScopedKey(
      String(entry.profile.environmentId),
      String(entry.profile.sessionThreadId),
    );
    if (seenNeedsYouKeys.has(key)) return true;
    const sessionThread = liveThreadByKey.get(key);
    return sessionThread ? isThreadWaitingForUser(sessionThread) : false;
  };

  const livePinnedEntries = roster.bots.slice(0, 3);
  const liveRestEntries = roster.bots.slice(3);
  const hasMemberBots = roster.bots.some((entry) => entry.kind === "member");
  const botKindThreads = sortedLiveThreads.filter(isBotKindThread);
  const liveActivityThreads =
    botKindThreads.length > 0
      ? botKindThreads.slice(0, 8)
      : !hasMemberBots
        ? sortedLiveThreads.slice(0, 6)
        : [];

  const hasAnyMachine = demoEnabled ? demo.machineCount > 0 : workspace.environments.length > 0;
  const totalMachines = demoEnabled ? demo.machineCount : fleetMachines.length;
  const onlineMachines = demoEnabled
    ? demo.onlineMachineCount
    : fleetMachines.filter((machine) => machine.status === "online").length;
  const activeMachineLabel =
    selectedEnvId !== null
      ? (fleetMachines.find((machine) => machine.environmentId === selectedEnvId)?.label ??
        machineLabelById.get(String(selectedEnvId)) ?? null)
      : null;
  const accountInitial = demoEnabled ? demo.accountName : "G";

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
      <WorkspaceBotGlyph shape={bot.shape} size={34} needsYou={bot.needsYou} />
      <View className="min-w-0 flex-1">
        <Text numberOfLines={1} className="font-goat-semibold text-[16px] text-foreground">
          {bot.name}
        </Text>
        <Text numberOfLines={1} className="text-[13px] text-foreground-muted">
          {bot.subtitle}
        </Text>
      </View>
      {bot.timeLabel ? (
        <Text tabular className="text-xs text-foreground-muted">
          {bot.timeLabel}
        </Text>
      ) : null}
    </Pressable>
  );

  return (
    <View className="flex-1 bg-screen" style={{ paddingTop: insets.top }}>
      {/* Top Bar: circular Account (left), Machine Pill (center), circular + (right) */}
      <View className="flex-row items-center justify-between gap-2 px-4 pt-2 pb-3">
        <AccountAvatarButton label={accountInitial} onPress={props.onOpenAccountMenu} />

        <MachinePill
          testID="bots-machine-pill"
          machineName={activeMachineLabel}
          onlineCount={onlineMachines}
          totalCount={totalMachines}
          needsYouCount={allLiveNeedsYouItems.length}
          active={selectedEnvId !== null}
          onPress={() =>
            hasAnyMachine
              ? setFleetSheetOpen(true)
              : openSettings(navigation, "SettingsEnvironmentNew")
          }
        />

        <GlassSurface style={{ width: 38, height: 38, borderRadius: 19 }}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("New chat or bot")}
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
        {/* "Now" Strip: hidden when nothing needs you and nothing is running */}
        {liveNowCards.length > 0 ? (
          <View className="mb-5">
            <Text className="px-5 pb-2 font-goat-medium text-[13px] text-foreground-muted">
              {gt("Now")}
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
        {demoEnabled ? (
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
                const needsYou = rosterEntryNeedsYou(entry);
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
                        {needsYou ? (
                          <View className="absolute -top-0.5 -right-0.5 size-3 rounded-full border-2 border-screen bg-attention" />
                        ) : null}
                      </View>
                    ) : (
                      <WorkspaceBotGlyph
                        shape={memberShapeFor(idx - 1)}
                        size={66}
                        needsYou={needsYou}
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
        {demoEnabled ? (
          <>
            {demoNeedsYou.length > 0 ? (
              <View className="mb-4">
                <Text className="px-5 pb-1 font-goat-medium text-[13px] text-foreground-muted">
                  {gt("Needs you")}
                </Text>
                {demoNeedsYou.map(renderDemoBotRow)}
              </View>
            ) : null}

            {demoOtherBots.length > 0 ? (
              <View className="mb-4">
                <Text className="px-5 pb-1 font-goat-medium text-[13px] text-foreground-muted">
                  {gt("Bots")}
                </Text>
                {demoOtherBots.map(renderDemoBotRow)}
              </View>
            ) : null}
          </>
        ) : (
          <>
            {liveNeedsYouItems.length > 0 ? (
              <View className="mb-4">
                <View className="flex-row items-center justify-between px-5 pb-1">
                  <Text className="font-goat-medium text-[13px] text-foreground-muted">
                    {gt("Needs you")}
                  </Text>
                  <Text tabular className="text-xs text-attention">
                    {liveNeedsYouItems.length}
                  </Text>
                </View>
                {liveNeedsYouItems.map((item) => (
                  <Pressable
                    key={`needs:${item.id}`}
                    accessibilityRole="button"
                    accessibilityLabel={`${item.title}. ${item.botName} on ${item.machineLabel}`}
                    onPress={item.onPress}
                    className="min-h-[60px] flex-row items-center gap-3.5 px-5 py-2.5 active:bg-row-hover"
                  >
                    <WorkspaceBotGlyph shape="goat" size={34} needsYou />
                    <View className="min-w-0 flex-1">
                      <Text
                        numberOfLines={1}
                        className="font-goat-semibold text-[16px] text-foreground"
                      >
                        {item.title}
                      </Text>
                      <Text numberOfLines={1} className="text-[13px] text-foreground-muted">
                        {item.botName} · {item.machineLabel}
                      </Text>
                    </View>
                    <SymbolView
                      name="chevron.right"
                      size={12}
                      tintColorClassName="accent-icon-muted"
                    />
                  </Pressable>
                ))}
              </View>
            ) : null}

            {liveRestEntries.length > 0 ? (
              <View className="mb-4">
                <Text className="px-5 pb-1 font-goat-medium text-[13px] text-foreground-muted">
                  {gt("Bots")}
                </Text>
                {liveRestEntries.map((entry, idx) => {
                  const isMain = entry.kind === "main";
                  const label = isMain ? (entry.profile?.name ?? "GOAT") : entry.profile.name;
                  const subtitle = deriveRosterBotSubtitle(entry);
                  const needsYou = rosterEntryNeedsYou(entry);
                  return (
                    <Pressable
                      key={isMain ? "main-row" : entry.profile.botId}
                      accessibilityRole="button"
                      accessibilityLabel={`Open ${label}. ${subtitle}`}
                      onPress={() => openBotEntry(entry)}
                      className="min-h-[60px] flex-row items-center gap-3.5 px-5 py-2.5 active:bg-row-hover"
                    >
                      <WorkspaceBotGlyph
                        shape={isMain ? "goat" : memberShapeFor(idx + 2)}
                        size={34}
                        needsYou={needsYou}
                      />
                      <View className="min-w-0 flex-1">
                        <Text
                          numberOfLines={1}
                          className="font-goat-semibold text-[16px] text-foreground"
                        >
                          {label}
                        </Text>
                        <Text
                          tabular
                          numberOfLines={1}
                          className="text-[13px] text-foreground-muted"
                        >
                          {subtitle}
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

            {liveActivityThreads.length > 0 ? (
              <View className="mb-4">
                <Text className="px-5 pb-1 font-goat-medium text-[13px] text-foreground-muted">
                  {gt("Bot activity")}
                </Text>
                {liveActivityThreads.map((thread, idx) => {
                  const envId = String(thread.environmentId);
                  const threadId = String(thread.id);
                  const machineLabel = resolveMachineLabel(threadMachineKey(thread));
                  const statusLabel = formatActivitySubtitle(thread, machineLabel, nowMs);
                  const needsYou = isThreadWaitingForUser(thread);
                  return (
                    <Pressable
                      key={`activity:${threadScopedKey(envId, threadId)}`}
                      accessibilityRole="button"
                      accessibilityLabel={`${thread.title}. ${statusLabel}`}
                      onPress={() =>
                        selectDetail({
                          name: "Thread",
                          params: {
                            environmentId: envId,
                            threadId,
                          },
                        })
                      }
                      className="min-h-[60px] flex-row items-center gap-3.5 px-5 py-2.5 active:bg-row-hover"
                    >
                      <WorkspaceBotGlyph
                        shape={memberShapeFor(idx)}
                        size={34}
                        needsYou={needsYou}
                      />
                      <View className="min-w-0 flex-1">
                        <Text
                          numberOfLines={1}
                          className="font-goat-semibold text-[16px] text-foreground"
                        >
                          {thread.title}
                        </Text>
                        <Text
                          tabular
                          numberOfLines={1}
                          className="text-[13px] text-foreground-muted"
                        >
                          {statusLabel}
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

            {/* Clean QR Pairing Card when no machines are connected yet */}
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
                    <Text className="font-goat-semibold text-[16px] text-foreground">
                      {gt("Pair your GOAT machine")}
                    </Text>
                    <Text className="text-xs text-foreground-muted">
                      {gt("Connect with a QR code and 6-digit verification")}
                    </Text>
                  </View>
                </View>
                <Text className="mb-4 text-[14px] leading-5 text-foreground-muted">
                  {gt(
                    "In GOAT Desktop, open Settings → Machines → Devices, select Pair a device, then scan the QR code to manage bots, threads, and approvals from your phone.",
                  )}
                </Text>
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={gt("Scan pairing QR code")}
                  onPress={() => openSettings(navigation, "SettingsEnvironmentNew")}
                  className="min-h-[44px] flex-row items-center justify-center gap-2 rounded-full bg-primary px-4 py-2.5 active:opacity-80"
                >
                  <SymbolView
                    name="qrcode.viewfinder"
                    size={16}
                    tintColorClassName="accent-primary-foreground"
                  />
                  <Text className="font-goat-semibold text-[15px] text-primary-foreground">
                    {gt("Scan QR code")}
                  </Text>
                </Pressable>
              </View>
            ) : null}
          </>
        )}
      </ScrollView>

      <FleetSwitcherSheet
        open={fleetSheetOpen}
        machines={fleetMachines}
        selectedEnvironmentId={selectedEnvId}
        pinnedIds={fleetUi.pinnedIds}
        recentIds={fleetUi.recentIds}
        allowAllOption
        onClose={() => setFleetSheetOpen(false)}
        onSelectMachine={selectFleetMachine}
        onTogglePin={togglePinFleetMachine}
        onPairMachine={() => openSettings(navigation, "SettingsEnvironmentNew")}
      />
    </View>
  );
}
