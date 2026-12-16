import { BotsRosterPending, RosterWait, RosterFailureNotice, useRosterDeadline } from "./BotsRosterPending";
import { goatBotName, goatBotRefusedText, type GoatBotFaceState } from "@goat2/client-runtime/goatBot";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { DecisionItem } from "@goat2/client-runtime/state/decision-inbox";
import type { BotProfile, EnvironmentId, ScopedThreadRef } from "@goat2/contracts";
import { RegistryContext } from "@effect/atom-react";
import { useIsFocused, useNavigation } from "@react-navigation/native";
import {
  createElement,
  use,
  useContext,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentProps,
  type ComponentType,
  type ReactNode,
} from "react";
import { Alert, AppState, Platform, ScrollView, Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import {
  MAX_PINNED_BOTS,
  DEFAULT_PINNED_BOTS,
  COLLAPSED_UNPINNED_BOTS,
  goatBotRosterLinked,
  rosterSections,
  type RosterActionEvent,
} from "../../../modules/goat-bot-roster/index.ts";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { useVisibleNowMinuteMs } from "../../state/use-visible-minute-clock";
import {
  NativePrimaryColumnContext,
  NativeWorkspaceTabActivityContext,
} from "../../native/v5-workspace-context";
import { useBotRowShell } from "../../state/entities";
import { decisionInbox } from "../../state/threads";
import { useAtomValueWhileVisible } from "../../state/use-visible-atom-value";
import { useWorkspaceState } from "../../state/workspace";
import { selectFleetMachine, togglePinFleetMachine, useFleetUiState } from "../fleet/fleetModel";
import { MachinePill } from "../fleet/MachinePill";
import { useFleetMachines } from "../fleet/useFleetMachines";
import { MobileBotProfileAvatar, MobileBotRosterNative, useMobileBotRoster } from "../goat-bot";
import { goatBotPlainLine } from "../goat-bot/goatBotPlainLine";
import {
  MobileBotActionChip,
  MobileBotMetaChip,
  MobileBotSvgIcon,
} from "../goat-bot/MobileBotSvgChips";
import { useMobileBotManage } from "../goat-bot/useMobileBotManage";
import { setMobileBotPinnedIds, useMobileBotPinnedIds } from "../goat-bot/mobileBotPinned";
import { isComputerReadable } from "../goat-bot/useKeptPerComputer";
import { useMobileGoatBotFace } from "../goat-bot/useMobileGoatBotFace";
import { mainBotChat, routeStillLive } from "../goat-bot/mobilePoolOwner";
import { whereNow } from "../goat-bot/whereNow";
import { openSettings } from "../settings/settings-navigation";
import {
  isMobilePreviewDemoAllowed,
  useMobilePreviewDemoState,
  type DemoBotItem,
} from "../showcase/mobilePreviewDemo";
import { BotsTabNewBotSheet } from "./deferredBotHomeParts";
import { botStatusLine, rosterEpochToken, rosterSessionKey, useRosterShells } from "./BotsTabScreen.rosterStatus";
import { WorkspaceTabHeader, WorkspaceTabHeaderButton } from "./WorkspaceTabHeader";
import { useWorkspaceFloatingDockClearance } from "./workspace-bottom-clearance-context";
import { useSelectWorkspaceDetail } from "./useSelectWorkspaceDetail";
import { WorkspaceBotGlyph } from "./WorkspaceBotGlyph";
import { museDockBottomClearance } from "./WorkspaceMuseDock";
import { resolveWorkspaceTabBottomClearance } from "./workspace-tabs-state";

type FleetSwitcherSheetProps = {
  readonly open: boolean;
  readonly machines: ReadonlyArray<unknown>;
  readonly selectedEnvironmentId: EnvironmentId | null;
  readonly pinnedIds: ReadonlyArray<EnvironmentId>;
  readonly recentIds: ReadonlyArray<EnvironmentId>;
  readonly allowAllOption?: boolean;
  readonly onClose: () => void;
  readonly onSelectMachine: (id: EnvironmentId | null) => void;
  readonly onTogglePin: (id: EnvironmentId) => void;
  readonly onPairMachine: () => void;
};

// FleetSwitcherSheet pulls @legendapp/list; load it on first open rather than at cold start.
let fleetSwitcherSheetComponent: ComponentType<FleetSwitcherSheetProps> | undefined;
function loadFleetSwitcherSheet(): ComponentType<FleetSwitcherSheetProps> {
  fleetSwitcherSheetComponent ??= (
    require("../fleet/FleetSwitcherSheet") as {
      readonly FleetSwitcherSheet: ComponentType<FleetSwitcherSheetProps>;
    }
  ).FleetSwitcherSheet;
  return fleetSwitcherSheetComponent;
}

type BotRosterEntry = ReturnType<typeof useMobileBotRoster>["bots"][number];

const sessionKey = rosterSessionKey;
/** Keeps epoch tokens from one app session apart from another's. */
const rosterEpochSession = Math.random().toString(36).slice(2);

/** A roster entry's own conversation: its profile's, or the bot home's for a main bot without a profile. */
function rosterSessionRef(
  entry: BotRosterEntry,
  homeRef: ScopedThreadRef | null,
): ScopedThreadRef | null {
  const profile = entry.profile;
  if (profile && "environmentId" in profile && profile.environmentId && profile.sessionThreadId)
    return scopeThreadRef(profile.environmentId, profile.sessionThreadId);
  if (entry.kind === "main" && homeRef) return homeRef;
  return null;
}

/**
 * How many open asks each bot owns that wait on the person, keyed by its conversation: asked in
 * that conversation, or by work it launched (the server names the launching conversation as
 * `routing.parentRef`). An ask routed to its parent agent first does not need the person yet.
 * Asks from a person's own threads belong to no bot; they stay in Inbox.
 */
function countBotOwnedAsks(
  items: ReadonlyArray<Pick<DecisionItem, "ref" | "routing">>,
  sessionKeys: ReadonlySet<string>,
): ReadonlyMap<string, number> {
  const counts = new Map<string, number>();
  for (const item of items) {
    if (item.routing.routedTo !== "person") continue;
    const own = sessionKey(item.ref);
    const parent = item.routing.parentRef ? sessionKey(item.routing.parentRef) : null;
    const owner = sessionKeys.has(own)
      ? own
      : parent !== null && sessionKeys.has(parent)
        ? parent
        : null;
    if (owner !== null) counts.set(owner, (counts.get(owner) ?? 0) + 1);
  }
  return counts;
}

/**
 * What a bot's face and row say: from its own conversation and the asks it owns, never from a
 * person's coding threads.
 */
function useBotStatus(input: {
  readonly entry: BotRosterEntry;
  readonly sessionRef: ScopedThreadRef | null;
  readonly ownedAsks: number;
  readonly machineLabelFor: (thread: EnvironmentThreadShell) => string;
  readonly nowMs: number;
  readonly visible: boolean;
}): { readonly needsYou: boolean; readonly working: boolean; readonly subtitle: string } {
  const gt = useSafeGT();
  const shell = useBotRowShell(input.sessionRef, input.visible);
  return botStatusLine({ ...input, shell, ...statusIdentity(input.entry), gt, plainLine: goatBotPlainLine });
}

/** Main or member, and the member's purpose, for its default status line. */
function statusIdentity(entry: BotRosterEntry) {
  return {
    isMain: entry.kind === "main",
    purpose: entry.kind === "member" && "purpose" in entry.profile ? entry.profile.purpose : null,
  };
}

function botLabel(entry: BotRosterEntry): string {
  return entry.kind === "main" ? (entry.profile?.name ?? "GOAT") : entry.profile.name;
}

interface BotEntryProps {
  readonly entry: BotRosterEntry;
  readonly environmentId: EnvironmentId | null;
  readonly sessionRef: ScopedThreadRef | null;
  readonly ownedAsks: number;
  readonly machineLabelFor: (thread: EnvironmentThreadShell) => string;
  readonly nowMs: number;
  readonly visible: boolean;
  readonly onPress: () => void;
}

// Keep the live face subscription outside the list, including for a custom main avatar.
function MainBotFace(props: {
  readonly chat: ScopedThreadRef | null;
  readonly entry: BotRosterEntry;
  readonly environmentId: EnvironmentId | null;
  readonly needsYou: boolean;
}) {
  const face = useMobileGoatBotFace(null, props.chat);
  return <RosterFace entry={props.entry} environmentId={props.environmentId}
    size={66} needsYou={props.needsYou} state={face.state} />;
}

function RosterFace(props: {
  readonly entry: BotRosterEntry;
  readonly environmentId: EnvironmentId | null;
  readonly size: number;
  readonly needsYou: boolean;
  readonly state?: GoatBotFaceState;
}) {
  return (
    <View className="relative">
      <MobileBotProfileAvatar
        profile={props.entry.profile}
        hideWaitingDot
        environmentId={props.environmentId}
        size={props.size}
        state={props.state ?? "idle"}
      />
      {props.needsYou ? (
        <View
          testID="bots-needs-you-dot"
          className={cn("absolute -top-0.5 -right-0.5 rounded-full border-2 border-screen bg-attention",
            props.size === 66 ? "size-3" : "size-2.5")}
        />
      ) : null}
    </View>
  );
}

/** A pinned bot face; the only bot also shows its status line under its name. */
function PinnedBotFace(
  props: BotEntryProps & {
    readonly mainChat: ScopedThreadRef | null;
    readonly showStatus: boolean;
    readonly onUnpin?: (() => void) | undefined;
  },
) {
  const gt = useSafeGT();
  const { needsYou, subtitle } = useBotStatus(props);
  const label = botLabel(props.entry);
  const accessibilityLabel = props.showStatus
    ? gt("Open {name}. {subtitle}", { name: label, subtitle })
    : needsYou
      ? gt("Open {name}, needs you", { name: label })
      : gt("Open {name}", { name: label });
  return (
    <View
      className={cn(
        "items-center",
        props.showStatus ? "max-w-[280px] px-2" : "w-[31%] min-w-[96px] max-w-[112px]",
      )}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={accessibilityLabel}
        onPress={props.onPress}
        className="w-full items-center gap-2.5 active:opacity-80"
      >
        {props.entry.kind === "main" ? (
          <MainBotFace chat={props.mainChat} entry={props.entry}
            environmentId={props.environmentId} needsYou={needsYou} />
        ) : (
          <RosterFace entry={props.entry} environmentId={props.environmentId} size={66} needsYou={needsYou} />
        )}
        <View className="items-center gap-0.5">
          <Text numberOfLines={1} className="font-goat-medium text-[14px] text-foreground">
            {label}
          </Text>
          {props.showStatus ? (
            <Text tabular numberOfLines={1} className="text-[13px] text-foreground-muted">
              {subtitle}
            </Text>
          ) : null}
        </View>
      </Pressable>
      {props.onUnpin ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Unpin {name}", { name: label })}
          onPress={props.onUnpin}
          className="mt-1 min-h-12 min-w-12 items-center justify-center active:opacity-75"
        >
          <View className="min-h-9 flex-row items-center gap-1 rounded-full border border-border bg-grouped-card px-2.5 py-1">
            <MobileBotSvgIcon name="pin" size={14} colorClassName="accent-icon-muted" />
            <Text className="text-xs text-foreground-muted">{gt("Unpin")}</Text>
          </View>
        </Pressable>
      ) : null}
    </View>
  );
}

function BotRow(
  props: BotEntryProps & {
    readonly canPin?: boolean;
    readonly onPin?: (() => void) | undefined;
  },
) {
  const gt = useSafeGT();
  const { needsYou, working, subtitle } = useBotStatus(props);
  const label = botLabel(props.entry);
  return (
    <View className="flex-row items-center pr-3">
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Open {name}. {subtitle}", { name: label, subtitle })}
        onPress={props.onPress}
        className="min-h-[64px] flex-1 flex-row items-center gap-3.5 pl-5 pr-2 py-3 active:bg-row-hover"
      >
        <RosterFace entry={props.entry} environmentId={props.environmentId} size={34} needsYou={needsYou} />
        <View className="min-w-0 flex-1 gap-1">
          <Text numberOfLines={1} className="font-goat-semibold text-[16px] text-foreground">
            {label}
          </Text>
          {needsYou || working ? (
            <MobileBotMetaChip
              dotClassName={needsYou ? "bg-attention" : "bg-status-online"}
              label={subtitle}
              textClassName={
                needsYou
                  ? "shrink text-xs font-goat-medium text-foreground"
                  : "shrink text-xs text-foreground-muted"
              }
              testID={needsYou ? "bot-row-status-needs-you" : "bot-row-status-working"}
            />
          ) : (
            <Text tabular numberOfLines={1} className="text-[13px] text-foreground-muted">
              {subtitle}
            </Text>
          )}
        </View>
        <SymbolView name="chevron.right" size={12} tintColorClassName="accent-icon-muted" />
      </Pressable>
      {props.onPin ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Pin {name}", { name: label })}
          accessibilityState={{ disabled: props.canPin === false }}
          disabled={props.canPin === false}
          onPress={props.onPin}
          className={cn(
            "min-h-12 min-w-12 items-center justify-center rounded-full active:opacity-70",
            props.canPin === false && "opacity-40",
          )}
        >
          <MobileBotSvgIcon name="pin" size={15} colorClassName="accent-icon-muted" />
        </Pressable>
      ) : null}
    </View>
  );
}

// Construct the fallback row elements only when the JS list is actually mounted.
function RosterFallback({ render }: { render: () => ReactNode }) {
  return render();
}

type NativeRosterRow = ComponentProps<typeof MobileBotRosterNative>["rows"][number];

/**
 * The pinned grid and rows as one native view: the same rows, order, status lines and labels as the React
 * Native list, read in one commit (one atom over every conversation's shell) and handed over as a model.
 */
function NativeBotRoster(
  props: Omit<ComponentProps<typeof MobileBotRosterNative>, "rows"> & {
    readonly items: ReadonlyArray<{
      readonly entry: BotRosterEntry;
      readonly idx: number;
      readonly id: string;
      readonly section: "pinned" | "list";
    }>;
    readonly sessionRefs: ReadonlyArray<ScopedThreadRef | null>;
    readonly ownedAsksAt: (index: number) => number;
    readonly machineLabelFor: (thread: EnvironmentThreadShell) => string;
    readonly nowMs: number;
    readonly visible: boolean;
    readonly mainChat: ScopedThreadRef | null;
    readonly onlyBot: boolean;
    readonly canPinMore: boolean;
  },
) {
  const gt = useSafeGT();
  const { items, sessionRefs, ownedAsksAt, machineLabelFor, nowMs, visible, mainChat, onlyBot, canPinMore, ...rest } = props;
  const face = useMobileGoatBotFace(null, mainChat);
  const shells = useRosterShells(items.map((item) => sessionRefs[item.idx] ?? null), visible);
  const rows = items.map((item, position): NativeRosterRow => {
    const { needsYou, working, subtitle } = botStatusLine({
      shell: shells[position] ?? null,
      ownedAsks: ownedAsksAt(item.idx),
      ...statusIdentity(item.entry),
      machineLabelFor,
      nowMs,
      gt,
      plainLine: goatBotPlainLine,
    });
    const name = botLabel(item.entry);
    const pinned = item.section === "pinned";
    const member = item.entry.kind === "member";
    const showSubtitle = pinned && onlyBot;
    return {
      id: item.id,
      section: item.section,
      name,
      subtitle,
      showSubtitle,
      status: pinned ? "plain" : needsYou ? "needsYou" : working ? "working" : "plain",
      label: !pinned || showSubtitle
        ? gt("Open {name}. {subtitle}", { name, subtitle })
        : needsYou
          ? gt("Open {name}, needs you", { name })
          : gt("Open {name}", { name }),
      needsYouDot: needsYou,
      profile: item.entry.profile,
      faceState: pinned && !member ? face.state : "idle",
      pin: !pinned && member ? { label: gt("Pin {name}", { name }), enabled: canPinMore } : null,
      unpin: pinned && member ? { label: gt("Unpin {name}", { name }), text: gt("Unpin") } : null,
    };
  });
  return <MobileBotRosterNative {...rest} rows={rows} />;
}

/**
 * GOAT 2 Bots tab: bots only.
 * - Top bar: Account (left), Machine Pill (center), `+` New bot (right)
 * - Pinned bot faces (main GOAT first), then the remaining bots as rows
 * - A bot that owns something waiting on the person wears the blue dot; the asks themselves are in
 *   Inbox, and the work a bot started is in that bot's home, so no thread rows appear here
 * - QR pairing card when no machines are paired yet
 */
export function BotsTabScreen(props: { readonly onOpenAccountMenu: () => void; readonly rosterWidth?: number }) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const navigation = useNavigation();
  const isFocused = useIsFocused();
  const primaryColumn = use(NativePrimaryColumnContext);
  const tabActive = use(NativeWorkspaceTabActivityContext)?.active ?? true;
  const onScreen = primaryColumn !== null ? tabActive && primaryColumn.presented : isFocused && tabActive;
  const workspace = useWorkspaceState(onScreen);
  const fleetUi = useFleetUiState();
  const roster = useMobileBotRoster({ includeSlack: false, retainForDisplay: true });
  const mainName = goatBotName(roster.groups.main);
  const manage = useMobileBotManage(roster.environmentId, mainName);
  const botRef = mainBotChat(roster.poolRoute, roster.homeBotRef, roster.groups.main);
  const inboxState = useAtomValueWhileVisible(decisionInbox.itemsAtom, onScreen);
  const fleetMachines = useFleetMachines();
  const demo = useMobilePreviewDemoState();
  const demoEnabled = demo.enabled && isMobilePreviewDemoAllowed();
  const populated = roster.bots.some((entry) => entry.profile !== null);
  const hasAnyMachine = demoEnabled ? demo.machineCount > 0 : workspace.environments.length > 0;
  const loadingCatalog = !demoEnabled && !hasAnyMachine && workspace.state?.isLoadingConnections === true;
  const totalMachines = demoEnabled ? demo.machineCount : fleetMachines.length;
  const onlineMachines = demoEnabled
    ? demo.onlineMachineCount
    : fleetMachines.filter((machine) => machine.status === "online").length;
  const homeOffline = roster.environmentId !== null && roster.connected === false;
  const timedOut = useRosterDeadline(onScreen && !demoEnabled && hasAnyMachine && !populated && (roster.waitingForRoster || roster.restoring || roster.membersUnknown));
  const failure = roster.refusedBy ? goatBotRefusedText(roster.refusedBy) : roster.error ?? (timedOut ? gt("Bots did not answer in time.") : null);
  const listFailed = !!failure;
  const retryList = !roster.refusedBy && roster.connected && (listFailed || roster.waitingForRoster) && roster.canRetryBots;
  const loadingHome = (roster.connected && roster.membersUnknown) || roster.waitingForRoster;
  const syncing = homeOffline ? roster.connecting : workspace.state?.hasConnectingEnvironment;
  const checking = !demoEnabled && hasAnyMachine && !listFailed &&
    workspace.state?.networkStatus !== "offline" && Boolean(loadingHome || syncing || roster.restoring);
  const pending = !populated && (loadingCatalog || checking);
  const awaitingFirstRoster = onScreen && pending && workspace.state?.networkStatus !== "offline" &&
    (loadingCatalog || roster.restoring || !!syncing || roster.connected);
  const offerRecovery = retryList || (roster.environmentId === null && !roster.restoring);
  const showStatus = listFailed || (!checking && (onlineMachines === 0 || homeOffline));
  const recoveryLabel = retryList ? gt("Try again") : gt("Manage machines");
  const recoverHome = retryList ? roster.retryBots : () => openSettings(navigation, "SettingsEnvironments");
  const selectDetail = useSelectWorkspaceDetail("GoatBot", awaitingFirstRoster);
  const nowMs = useVisibleNowMinuteMs(onScreen);
  const [fleetSheetOpen, setFleetSheetOpen] = useState(false);
  const [showAllBots, setShowAllBots] = useState(false);
  // The New bot sheet belongs to the computer it was opened on; it closes when the roster leaves it.
  const [newBotOn, setNewBotOn] = useState<EnvironmentId | null>(null);
  if (newBotOn !== null && newBotOn !== roster.environmentId) setNewBotOn(null);
  const registry = useContext(RegistryContext);
  // Pins are the person's choice per computer and outlive this screen: iOS unmounts it on every tab switch, and a
  // pin kept in component state came back after the next visit or restart.
  const pinComputer = roster.environmentId === null ? "" : String(roster.environmentId);
  const customPinnedIds = useMobileBotPinnedIds(pinComputer);
  const floatingDockClearance = useWorkspaceFloatingDockClearance();
  const bottomClearance =
    Platform.OS === "android"
      ? resolveWorkspaceTabBottomClearance({
          platform: Platform.OS,
          bottomInset: insets.bottom,
          showsComposer: true,
          workspaceBottomClearance: floatingDockClearance,
        })
      : museDockBottomClearance({
          bottomInset: insets.bottom,
          showsComposer: true,
        });

  const environmentLabelById = new Map<string, string>();
  for (const env of workspace.environments) {
    environmentLabelById.set(String(env.environmentId), env.environmentLabel);
  }
  const machineLabelFor = (thread: EnvironmentThreadShell): string =>
    thread.source?.remoteMachine?.name ??
    environmentLabelById.get(String(thread.environmentId)) ??
    gt("Paired machine");

  const selectedEnvId = fleetUi.selectedEnvironmentId;
  const homeRef = botRef && botRef.environmentId === roster.environmentId && roster.readable !== false
    ? scopeThreadRef(botRef.environmentId, botRef.threadId)
    : null;
  const sessionRefs = roster.bots.map((entry) => rosterSessionRef(entry, homeRef));
  const sessionKeys = new Set(
    sessionRefs.filter((ref): ref is ScopedThreadRef => ref !== null).map(sessionKey),
  );
  const ownedAsks = demoEnabled
    ? new Map<string, number>()
    : countBotOwnedAsks(inboxState.items, sessionKeys);
  const ownedAsksAt = (index: number): number => {
    const ref = sessionRefs[index];
    if (ref) return ownedAsks.get(sessionKey(ref)) ?? 0;
    const botId = roster.bots[index]?.profile?.botId;
    return roster.summary?.asks?.data.asks.filter((ask) => ask.botId === botId).length ?? 0;
  };

  const openBotEntry = (entry: BotRosterEntry) => {
    if (entry.kind === "member" && !("sessionThreadId" in entry.profile) && roster.error) {
      Alert.alert(entry.profile.name, roster.error);
      return;
    }
    selectDetail({
      name: "GoatBot",
      params: entry.kind === "member"
        ? {
            botId: entry.profile.botId,
            ...(!("sessionThreadId" in entry.profile) && roster.environmentId !== null
              ? { rosterEnvironmentId: roster.environmentId }
              : {}),
          }
        : {},
    });
  };

  const onlyBot = roster.bots.length === 1;
  const rosterEntries = roster.bots.map((entry, idx) => ({
    entry,
    idx,
    kind: entry.kind,
    id: entry.kind === "main" ? "main" : String(entry.profile.botId),
  }));
  // Main bot always leads the bounded 2-row pinned grid (max 6 total).
  const sections = rosterSections(rosterEntries, customPinnedIds, showAllBots);
  const { defaultPinnedIds, unpinned: unpinnedEntries, canPinMore } = sections;
  const pinnedEntries = sections.pinned;
  const liveRosterIds = new Set(rosterEntries.map((item) => item.id));
  const pinMember = (botId: string) => {
    const base = (customPinnedIds ?? defaultPinnedIds).filter((id) => liveRosterIds.has(id));
    if (base.includes(botId)) return;
    setMobileBotPinnedIds(pinComputer, [...base, botId].slice(0, MAX_PINNED_BOTS));
  };
  const unpinMember = (botId: string) => {
    // An empty list is a choice too: unpinning the last member never brings the default pins back.
    const base = (customPinnedIds ?? defaultPinnedIds).filter((id) => liveRosterIds.has(id));
    setMobileBotPinnedIds(
      pinComputer,
      base.filter((id) => id !== botId),
    );
  };
  const visibleUnpinned = sections.visibleUnpinned;
  const hiddenUnpinnedCount = sections.hiddenCount;
  const moreLabel = showAllBots ? gt("Show less") : gt("Show more ({count})", { count: hiddenUnpinnedCount });
  // Native list unless this binary lacks it; the demo keeps its React Native showcase.
  const nativeRoster = !demoEnabled && goatBotRosterLinked();
  // What a native tap may act on: a generation that advances on every change of the roster's structure (never
  // with a status line or face), so a delayed tap from an earlier structure is dropped even if the structure
  // returns to it. Native gets only the opaque token.
  const structureKey = JSON.stringify([
    roster.environmentId,
    roster.poolRoute?.owner?.nodeId ?? null,
    roster.poolRoute?.owner?.clusterId ?? null,
    roster.poolRoute?.owner?.generation ?? null,
    roster.poolRoute?.owner?.rosterRevision ?? null,
    sessionRefs.map((ref) => ref ? sessionKey(ref) : null),
    pinnedEntries.map((item) => item.id),
    visibleUnpinned.map((item) => item.id),
    showAllBots,
    canPinMore,
    roster.error ?? null,
    roster.displayOnlyRefresh,
    roster.rosterPending,
    !!roster.summary,
  ]);
  const [structure, setStructure] = useState({
    key: structureKey, session: roster.rosterSession, generation: 0,
    pinned: DEFAULT_PINNED_BOTS, rows: 0, more: false,
  });
  const changed = structure.key !== structureKey || structure.session !== roster.rosterSession;
  const generation = structure.generation + Number(changed);
  const pinned = populated ? pinnedEntries.length : structure.pinned;
  const rows = populated ? Math.min(visibleUnpinned.length, COLLAPSED_UNPINNED_BOTS) : structure.rows;
  const more = populated ? sections.collapsible : structure.more;
  if (changed || structure.pinned !== pinned || structure.rows !== rows || structure.more !== more)
    setStructure({ key: structureKey, session: roster.rosterSession, generation, pinned, rows, more });
  const rosterEpoch = rosterEpochToken(`${rosterEpochSession}:${generation}`);
  // Native events can be queued across commits. A captured handler must check
  // the currently displayed conversation and the live read gate at dispatch.
  const mount = useRef({ mounted: false, environmentId: roster.environmentId, rosterEpoch, onScreen });
  // oxlint-disable-next-line goat/react-effect-budget -- Late create responses and native actions target the committed screen only.
  useLayoutEffect(() => {
    const committed = { mounted: true, environmentId: roster.environmentId, rosterEpoch, onScreen };
    mount.current = committed;
    return () => { committed.mounted = false; };
  }, [roster.environmentId, rosterEpoch, onScreen]);
  const onRosterAction = (action: RosterActionEvent) => {
    const drop = (reason: string) => console.warn(`[bot-roster] dropped ${action.kind}: ${reason}`);
    const current = mount.current;
    if (!current.mounted || !current.onScreen || AppState.currentState !== "active") return;
    if (action.epoch !== rosterEpoch || current.rosterEpoch !== rosterEpoch) return drop("the roster changed");
    if (roster.displayOnlyRefresh || roster.rosterPending || roster.refusedBy) return;
    const id = current.environmentId;
    if (!id && (roster.poolRoute === null || action.kind !== "open" || action.botId !== "main")) return;
    if (id && (!roster.isRosterCurrent() || !isComputerReadable(registry, id, false, roster.poolRoute?.owner) ||
      roster.poolRoute === null || !routeStillLive(roster.poolRoute, id))) return drop("access changed");
    const pinned = pinnedEntries.find((item) => item.id === action.botId);
    const listed = visibleUnpinned.find((item) => item.id === action.botId);
    if (action.kind === "open") {
      const item = pinned ?? listed;
      return item ? openBotEntry(item.entry) : drop("not listed");
    }
    if (action.kind === "pin") {
      return listed?.kind === "member" && canPinMore ? pinMember(listed.id) : drop("cannot pin");
    }
    if (action.kind === "unpin") {
      return pinned?.kind === "member" ? unpinMember(pinned.id) : drop("not pinned");
    }
    return sections.collapsible ? setShowAllBots((current) => !current) : drop("nothing to show");
  };
  const demoPinned = demoEnabled ? demo.bots.filter((bot) => bot.pinned) : [];
  // Bots that need you first; the dot says why, the rows stay bots.
  const demoRows = demoEnabled
    ? [
        ...demo.bots.filter((bot) => !bot.pinned && bot.needsYou),
        ...demo.bots.filter((bot) => !bot.pinned && !bot.needsYou),
      ]
    : [];

  const fleetNeedsYouCount = fleetMachines.reduce((sum, machine) => sum + machine.waitingCount, 0);
  const activeMachineLabel =
    selectedEnvId !== null
      ? (fleetMachines.find((machine) => machine.environmentId === selectedEnvId)?.label ??
        environmentLabelById.get(String(selectedEnvId)) ??
        null)
      : null;

  // Why `+` cannot add a bot right now, in the roster's words; null when it can.
  const newBotUnavailable = (): string | null => {
    if (pending || roster.displayOnlyRefresh) return gt("Syncing your bots and recent activity.");
    const computer = roster.computerLabel ?? gt("its computer");
    if (roster.environmentId === null)
      return gt("Unavailable until a computer with GOAT Bot connects");
    if (!manage.connected) return gt("Unavailable while {computer} is offline", { computer });
    if (!roster.supportsMembers && !roster.membersUnknown)
      return gt("Update GOAT on {computer} to add bots", { computer });
    if (!manage.canCreate)
      return gt("You don't have permission to add bots on {computer}", { computer });
    return null;
  };
  const openNewBot = () => {
    if (loadingCatalog) return;
    if (!hasAnyMachine) {
      openSettings(navigation, "SettingsEnvironmentNew");
      return;
    }
    const unavailable = newBotUnavailable();
    if (unavailable !== null || roster.environmentId === null) {
      Alert.alert(gt("New bot"), unavailable ?? undefined);
      return;
    }
    setNewBotOn(roster.environmentId);
  };
  // The new bot's chat opens only if, when the create answers, the app is in front, this screen is
  // still mounted on the computer the create went to, that computer may be read, and the focused
  // route reads as at the tap. The server's create refreshes that computer's bot list either way.
  const openIfStillHere = (sentTo: EnvironmentId) => {
    const tapped = whereNow(navigation);
    return (bot: BotProfile) => {
      const now = mount.current;
      if (
        AppState.currentState === "active" &&
        now.mounted &&
        now.environmentId === sentTo &&
        isComputerReadable(registry, sentTo) &&
        whereNow(navigation) === tapped
      )
        selectDetail({ name: "GoatBot", params: { botId: bot.botId } });
    };
  };

  const renderDemoBotRow = (bot: DemoBotItem) => (
    <Pressable
      key={bot.id}
      accessibilityRole="button"
      accessibilityLabel={`${bot.name}. ${bot.subtitle}`}
      onPress={() => navigation.navigate("GoatBot", {})}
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

  const renderFallback = () => (
    <>
      <View
        testID="bots-pinned-grid"
        className="mb-5 flex-row flex-wrap items-start justify-around gap-y-4 px-4 pt-3"
      >
        {pinnedEntries.map(({ entry, idx, id }) => (
          <PinnedBotFace
            key={id}
            entry={entry}
            environmentId={roster.environmentId}
            sessionRef={sessionRefs[idx] ?? null}
            ownedAsks={ownedAsksAt(idx)}
            machineLabelFor={machineLabelFor}
            nowMs={nowMs}
            visible={onScreen}
            mainChat={homeRef}
            showStatus={onlyBot}
            onPress={() => onRosterAction({ kind: "open", botId: id, epoch: rosterEpoch })}
            onUnpin={entry.kind === "member" ? () => onRosterAction({ kind: "unpin", botId: id, epoch: rosterEpoch }) : undefined}
          />
        ))}
      </View>
      {unpinnedEntries.length > 0 ? (
        <View className="mb-4">
          <Text className="px-5 pb-1 font-goat-medium text-[13px] text-foreground-muted">
            {gt("Bots")}
          </Text>
          {visibleUnpinned.map(({ entry, idx, id }) => (
            <BotRow
              key={entry.kind === "main" ? "main-row" : id}
              entry={entry}
              environmentId={roster.environmentId}
              sessionRef={sessionRefs[idx] ?? null}
              ownedAsks={ownedAsksAt(idx)}
              machineLabelFor={machineLabelFor}
              nowMs={nowMs}
              visible={onScreen}
              onPress={() => onRosterAction({ kind: "open", botId: id, epoch: rosterEpoch })}
              canPin={canPinMore}
              onPin={entry.kind === "member" ? () => onRosterAction({ kind: "pin", botId: id, epoch: rosterEpoch }) : undefined}
            />
          ))}
          {sections.collapsible ? (
            <View className="px-5 pt-2">
              <MobileBotActionChip
                testID="bots-show-more"
                label={moreLabel}
                onPress={() => onRosterAction({ kind: "toggleMore", botId: null, epoch: rosterEpoch })}
              />
            </View>
          ) : null}
        </View>
      ) : null}
    </>
  );

  const rnRoster = <RosterFallback render={renderFallback} />;

  return (
    <View className="flex-1 bg-screen">
      <WorkspaceTabHeader
        onOpenAccountMenu={props.onOpenAccountMenu}
        title={
          <MachinePill
            testID="bots-machine-pill"
            machineName={activeMachineLabel}
            onlineCount={onlineMachines}
            totalCount={totalMachines}
            needsYouCount={demoEnabled ? 0 : fleetNeedsYouCount}
            active={selectedEnvId !== null}
            onPress={() =>
              hasAnyMachine
                ? setFleetSheetOpen(true)
                : openSettings(navigation, "SettingsEnvironmentNew")
            }
          />
        }
        trailing={
          <WorkspaceTabHeaderButton
            accessibilityLabel={gt("New bot")}
            icon="plus"
            onPress={openNewBot}
          />
        }
      />

      <ScrollView
        className="flex-1"
        contentContainerStyle={{ paddingBottom: bottomClearance }}
        showsVerticalScrollIndicator={false}
      >
        {/* Pinned Bots Faces Row */}
        {demoEnabled ? (
          <>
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
          {demoRows.length > 0 ? (
            <View className="mb-4">
              <Text className="px-5 pb-1 font-goat-medium text-[13px] text-foreground-muted">
                {gt("Bots")}
              </Text>
              {demoRows.map(renderDemoBotRow)}
            </View>
          ) : null}
          </>
        ) : pending ? (
          <BotsRosterPending pinned={pinned} rows={rows} more={more} />
        ) : (
          <View
            pointerEvents={roster.displayOnlyRefresh ? "none" : "auto"}
            accessibilityState={{ busy: roster.displayOnlyRefresh }}
            accessibilityElementsHidden={roster.displayOnlyRefresh}
            importantForAccessibility={roster.displayOnlyRefresh ? "no-hide-descendants" : "auto"}
          >
            {nativeRoster ? (
              <NativeBotRoster
                items={[
                  ...pinnedEntries.map((item) => ({ ...item, section: "pinned" as const })),
                  ...visibleUnpinned.map((item) => ({ ...item, section: "list" as const })),
                ]}
                sessionRefs={sessionRefs}
                ownedAsksAt={ownedAsksAt}
                machineLabelFor={machineLabelFor}
                nowMs={nowMs}
                visible={onScreen}
                mainChat={homeRef}
                onlyBot={onlyBot}
                canPinMore={canPinMore}
                environmentId={roster.environmentId}
                rosterSession={roster.rosterSession}
                rosterWidth={props.rosterWidth}
                epoch={rosterEpoch}
                populated={populated && !roster.displayOnlyRefresh}
                source={roster.summary || roster.displayOnlyRefresh ? "kept" : populated ? "live" : "none"}
                listHeader={unpinnedEntries.length > 0 ? gt("Bots") : null}
                more={sections.collapsible ? { label: moreLabel } : null}
                onAction={onRosterAction}
                fallback={rnRoster}
              />
            ) : rnRoster}
          </View>
        )}

        {/* The fleet can be online while the selected Bot Home is unreachable. */}
        {roster.displayOnlyRefresh && !demoEnabled && onScreen ? (
          failure ? <RosterFailureNotice message={failure} retry={retryList ? roster.retryBots : null} /> : <RosterWait delay={200}><RosterFailureNotice message={gt("Syncing your bots and recent activity.")} retry={roster.connected ? roster.retryBots : null} /></RosterWait>
        ) : null}
        {pending && hasAnyMachine && onScreen ? (
          <RosterWait delay={offerRecovery ? 0 : 8_000}>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={recoveryLabel}
              onPress={recoverHome}
              className="min-h-12 items-center justify-center self-center rounded-full px-4 active:bg-row-hover"
            >
              <Text className="font-goat-medium text-[13px] text-foreground">{recoveryLabel}</Text>
            </Pressable>
          </RosterWait>
        ) : !demoEnabled && hasAnyMachine && showStatus && !roster.displayOnlyRefresh ? (
          <View
            testID="bots-connection-status-strip"
            accessibilityLiveRegion="polite"
            className="mx-4 mt-4 gap-3 rounded-[20px] border border-border bg-card p-4"
          >
            <View className="flex-row items-start gap-2.5">
              <SymbolView
                name={workspace.state?.networkStatus === "offline" ? "wifi.slash" : "bolt.horizontal.circle"}
                size={18}
                tintColorClassName="accent-icon-muted"
                type="monochrome"
              />
              <View className="min-w-0 flex-1 gap-0.5">
                <Text className="font-goat-semibold text-[15px] text-foreground">
                  {listFailed ? roster.computerLabel ?? gt("GOAT Bot")
                    : workspace.state?.networkStatus === "offline"
                      ? gt("You are offline")
                      : homeOffline && roster.computerLabel
                        ? gt("Unavailable while {computer} is offline", { computer: roster.computerLabel })
                        : gt("Paired machine is offline")}
                </Text>
                <Text className="text-[13px] leading-5 text-foreground-muted">
                  {listFailed ? failure : gt("Check that GOAT Desktop is awake and reachable, or open Machines to inspect connection status.")}
                </Text>
              </View>
            </View>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={recoveryLabel}
              onPress={recoverHome}
              className="min-h-12 self-start items-center justify-center rounded-full bg-subtle-strong px-4 py-2 active:opacity-70"
            >
              <Text className="text-sm font-goat-medium text-foreground">
                {recoveryLabel}
              </Text>
            </Pressable>
          </View>
        ) : null}

        {/* Clean QR Pairing Card when no machines are connected yet */}
        {!demoEnabled && !loadingCatalog && !hasAnyMachine ? (
          <View className="mx-4 mt-4 rounded-[20px] border border-border bg-card p-5">
            <View className="mb-3 flex-row items-center gap-2.5">
              <View className="size-9 items-center justify-center rounded-full bg-grouped-card">
                <SymbolView name="qrcode.viewfinder" size={18} tintColorClassName="accent-icon" />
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
                "In GOAT Desktop, open Settings › Machines › Devices that can connect › Pair a device, then scan the QR code to manage bots, threads, and approvals from your phone.",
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
      </ScrollView>

      {fleetSheetOpen
        ? createElement(loadFleetSwitcherSheet(), {
            open: fleetSheetOpen,
            machines: fleetMachines,
            selectedEnvironmentId: selectedEnvId,
            pinnedIds: fleetUi.pinnedIds,
            recentIds: fleetUi.recentIds,
            allowAllOption: true,
            onClose: () => setFleetSheetOpen(false),
            onSelectMachine: selectFleetMachine,
            onTogglePin: togglePinFleetMachine,
            onPairMachine: () => openSettings(navigation, "SettingsEnvironmentNew"),
          })
        : null}

      {newBotOn !== null ? (
        <BotsTabNewBotSheet
          key={newBotOn}
          environmentId={newBotOn}
          manage={manage}
          mainName={mainName}
          takenNames={roster.displayOnlyRefresh ? [] : roster.listedBots ?? roster.bots.flatMap((entry) => entry.profile ? [{ name: entry.profile.name }] : [])}
          // A sheet closes only itself: an older sheet's late answer leaves a newer one open.
          onClose={() => setNewBotOn((current) => (current === newBotOn ? null : current))}
          openIfStillHere={() => openIfStillHere(newBotOn)}
        />
      ) : null}
    </View>
  );
}
