import { TransitionRows } from "../../components/ui/TransitionRows";
import { useWorkspaceTabs } from "./workspace-tabs-context";
import { threadMachineKey } from "../fleet/threadMachine";
import { scopeProjectRef } from "@goat2/client-runtime/environment";
import {
  type DecisionItem,
  unlistedApprovalsNotice,
} from "@goat2/client-runtime/state/decision-inbox";
import type {
  EnvironmentId,
  ProviderApprovalDecision,
  ProviderApprovalOption,
  RuntimeRequestId,
} from "@goat2/contracts";
import { useIsFocused, useNavigation } from "@react-navigation/native";
import * as Haptics from "expo-haptics";
import { use, useDeferredValue, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Platform, Pressable, ScrollView, View } from "react-native";
import { KeyboardAvoidingView } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { NativeWorkspaceTabActivityContext } from "../../native/v5-workspace-context";
import { useProject, useThreadShell } from "../../state/entities";
import { decisionInbox, pendingDecisionFeedAtom } from "../../state/threads";
import { useAtomValueHeldWhileHidden } from "../../state/use-visible-atom-value";
import {
  useSavedRemoteConnection,
  useSavedRemoteConnections,
} from "../../state/use-remote-environment-registry";
import { useWorkspaceState } from "../../state/workspace";
import { DecisionDurableCard } from "../decisions/DecisionDurableCard";
import { RemoteInboxThreadRow } from "../decisions/RemoteInboxThreadRow";
import { useDecisionInboxSideChat } from "../decisions/decisionInboxSideChat";
import { inboxQueueWaitingCount, liveInboxBadgeCount } from "../decisions/inboxBadge";
import { useDecisionInbox, useDecisionInboxSessionState } from "../decisions/useDecisionInbox";
import {
  computeFleetCounts,
  mergeFleetEnvironmentInputs,
  selectFleetMachine,
  togglePinFleetMachine,
  useFleetUiState,
} from "../fleet/fleetModel";
import { FleetSwitcherSheet } from "../fleet/FleetSwitcherSheet";
import { MachinePill } from "../fleet/MachinePill";
import { useFleetMachines } from "../fleet/useFleetMachines";
import { openSettings } from "../settings/settings-navigation";
import {
  dismissMobileDemoInboxItem,
  useMobilePreviewDemoState,
  type DemoInboxItem,
} from "../showcase/mobilePreviewDemo";
import { HumanHandoffCard } from "../threads/HumanHandoffCard";
import { PendingApprovalCard } from "../threads/PendingApprovalCard";
import { PendingUserInputBody } from "../threads/PendingUserInputBody";
import { SecretRequestCard } from "../threads/SecretRequestCard";
import {
  WorkspaceTabHeader,
  WorkspaceTabHeaderButton,
  WorkspaceTabHeaderTitle,
} from "./WorkspaceTabHeader";
import { useWorkspaceFloatingDockClearance } from "./workspace-bottom-clearance-context";
import { useSelectWorkspaceDetail } from "./useSelectWorkspaceDetail";
import { MobileBotProfileAvatar, useMobileBotRoster } from "../goat-bot";
import { WorkspaceBotGlyph } from "./WorkspaceBotGlyph";
import { resolveWorkspaceTabBottomClearance } from "./workspace-tabs-state";

type InboxKindFilter = "all" | "approval" | "user_input" | "decision" | "handoff" | "secret";
type InboxViewMode = "grouped" | "focus";

export const INLINE_APPROVAL_UNDO_MS = 3_500;

interface PendingInlineApproval {
  readonly itemId: string;
  readonly item: DecisionItem;
  readonly requestId: RuntimeRequestId;
  readonly decision: ProviderApprovalDecision;
  readonly title: string;
  readonly nextItem: DecisionItem | null;
}

function localizedApprovalOptionLabel(
  option: ProviderApprovalOption,
  gt: ReturnType<typeof useSafeGT>,
): string {
  switch (option.decision) {
    case "accept":
      return option.label === "Allow once" ? gt("Allow once") : option.label;
    case "acceptForSession":
      return option.label === "Allow session" ? gt("Allow session") : option.label;
    case "decline":
      return option.label === "Decline" ? gt("Decline") : option.label;
    default:
      return option.label;
  }
}

function defaultApprovalOptions(
  gt: ReturnType<typeof useSafeGT>,
): ReadonlyArray<ProviderApprovalOption> {
  return [
    { decision: "accept", label: gt("Allow once") },
    { decision: "acceptForSession", label: gt("Allow session") },
    { decision: "decline", label: gt("Decline") },
  ];
}

function InboxThreadLabel({ item }: { readonly item: DecisionItem }) {
  const gt = useSafeGT();
  const shell = useThreadShell(item.ref);
  return <>{shell?.title ?? item.routing.threadTitle ?? gt("GOAT")}</>;
}

function InboxParentLabel({ item }: { readonly item: DecisionItem }) {
  const gt = useSafeGT();
  const parent = useThreadShell(item.routing.parentRef ?? null);
  const title = parent?.title ?? item.routing.parentTitle;
  return (
    <>
      {title ? (
        <Text className="text-xs text-foreground-muted">
          {gt("Asked by an agent in {title}", { title })}
        </Text>
      ) : null}
      {item.routing.routedTo === "parent" ? (
        <Text className="text-xs text-foreground-muted">
          {gt("{title} is handling this first. You can still answer.", { title: title ?? gt("Its parent agent") })}
        </Text>
      ) : null}
    </>
  );
}

function InboxBotFace({ item }: { readonly item: DecisionItem }) {
  const roster = useMobileBotRoster();
  const bot = roster.listedBots?.find((profile) =>
    profile.environmentId === item.ref.environmentId &&
    (profile.sessionThreadId === item.ref.threadId ||
      profile.chatTabs?.some((tab) => tab.threadId === item.ref.threadId)));
  return bot ? <MobileBotProfileAvatar profile={bot} size={18} /> : <WorkspaceBotGlyph shape="goat" size={18} />;
}

function InboxLoadingSkeleton() {
  const gt = useSafeGT();
  return (
    <View
      testID="inbox-loading-skeleton"
      accessibilityRole="progressbar"
      accessibilityLabel={gt("Loading requests…")}
      className="gap-3"
    >
      {[0, 1, 2].map((index) => (
        <View key={index} className="gap-3 rounded-[20px] border border-border bg-card p-4">
          <View className="flex-row items-center gap-2">
            <View className="size-4 rounded-full bg-subtle-strong" />
            <View className="h-3 w-36 rounded-full bg-subtle-strong" />
          </View>
          <View className="h-4 w-56 rounded-full bg-subtle" />
          <View className="flex-row gap-2 pt-1">
            <View className="h-9 w-24 rounded-full bg-subtle-strong" />
            <View className="h-9 w-20 rounded-full bg-subtle" />
          </View>
        </View>
      ))}
    </View>
  );
}

function DemoInboxCard(props: {
  readonly item: DemoInboxItem;
  readonly onAction: (id: string) => void;
}) {
  const gt = useSafeGT();
  const { item } = props;
  const [selectedOption, setSelectedOption] = useState(
    item.options?.find((opt) => opt.recommended)?.label ?? item.options?.[0]?.label ?? "",
  );
  const [codeValue, setCodeValue] = useState("");

  const handleAction = () => {
    if (Platform.OS === "ios") {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success).catch(() => {});
    }
    props.onAction(item.id);
  };

  return (
    <View className="gap-3 rounded-[20px] border border-border bg-card p-4">
      <View className="flex-row items-center gap-2">
        <View className="size-2 rounded-full bg-attention" />
        <WorkspaceBotGlyph shape={item.botShape} size={20} />
        <Text numberOfLines={1} className="min-w-0 flex-1 text-[13px] text-foreground-muted">
          {item.botName} · {item.machineName}
        </Text>
        <Text tabular className="text-xs text-foreground-muted">
          {item.ageLabel}
        </Text>
      </View>

      <Text className="font-goat-semibold text-[18px] leading-[23px] text-foreground">
        {item.title}
      </Text>

      {item.kind === "approval" ? (
        <>
          <Text className="text-[13px] text-foreground-muted">{item.detail}</Text>
          <View className="flex-row flex-wrap gap-2 pt-1">
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Allow once")}
              onPress={handleAction}
              className="min-h-[44px] items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-semibold text-[14px] text-primary-foreground">
                {gt("Allow once")}
              </Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Allow session")}
              onPress={handleAction}
              className="min-h-[44px] items-center justify-center rounded-full bg-grouped-card px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-medium text-[14px] text-foreground">
                {gt("Allow session")}
              </Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Decline")}
              onPress={handleAction}
              className="min-h-[44px] items-center justify-center rounded-full bg-grouped-card px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-medium text-[14px] text-foreground">{gt("Decline")}</Text>
            </Pressable>
          </View>
        </>
      ) : item.kind === "question" ? (
        <>
          <View className="gap-2">
            {(item.options ?? []).map((option) => {
              const selected = selectedOption === option.label;
              return (
                <Pressable
                  key={option.label}
                  accessibilityRole="radio"
                  accessibilityState={{ selected }}
                  onPress={() => setSelectedOption(option.label)}
                  className={
                    selected
                      ? "min-h-[46px] flex-row items-center justify-between rounded-[14px] border border-primary bg-screen px-3.5 py-2.5"
                      : "min-h-[46px] flex-row items-center justify-between rounded-[14px] border border-border bg-screen px-3.5 py-2.5"
                  }
                >
                  <Text className="font-goat-medium text-[15px] text-foreground">
                    {option.label}
                  </Text>
                  {option.recommended ? (
                    <Text className="text-xs text-foreground-muted">{gt("Recommended")}</Text>
                  ) : null}
                </Pressable>
              );
            })}
          </View>
          <View className="flex-row items-center gap-2 pt-1">
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Submit answers")}
              onPress={handleAction}
              className="min-h-[44px] items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-semibold text-[14px] text-primary-foreground">
                {gt("Submit answers")}
              </Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Open thread")}
              onPress={handleAction}
              className="min-h-[44px] items-center justify-center rounded-full bg-grouped-card px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-medium text-[14px] text-foreground">
                {gt("Open thread")}
              </Text>
            </Pressable>
          </View>
        </>
      ) : (
        <>
          <Text className="text-[14px] leading-5 text-foreground-muted">{item.detail}</Text>
          <View className="flex-row items-center gap-2 pt-1">
            <TextInput
              accessibilityLabel={gt("6-digit sign-in code")}
              value={codeValue}
              onChangeText={setCodeValue}
              keyboardType="number-pad"
              maxLength={6}
              placeholder="000 000"
              secureTextEntry
              className="min-h-[44px] flex-1 rounded-2xl border border-input-border bg-input px-3.5 font-sans text-base text-foreground"
            />
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Send code securely")}
              onPress={handleAction}
              className="min-h-[44px] items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-semibold text-[14px] text-primary-foreground">
                {gt("Send")}
              </Text>
            </Pressable>
          </View>
        </>
      )}
    </View>
  );
}

/**
 * GOAT 2 Inbox Tab:
 * Scannable Grouped Inbox by default (machine + kind filter pills, single-open inline
 * accordion with staged Approve/Decline undo, optional Focus view toggle) with unreachable
 * machines collapsed into 1 compact banner.
 */
export function InboxTabScreen(props: { readonly onOpenAccountMenu: () => void }) {
  const gt = useSafeGT();
  const focused = useIsFocused();
  const tabActivity = use(NativeWorkspaceTabActivityContext);
  // Retain presentation choices only. Decision sessions and pending approval
  // cleanup still belong to the focused child.
  const [viewMode, setViewMode] = useState<InboxViewMode>("grouped");
  const [kindFilter, setKindFilter] = useState<InboxKindFilter>("all");
  const inboxVisible = focused && (tabActivity?.active ?? true);
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const session = useDecisionInboxSessionState();
  const summary = useAtomValueHeldWhileHidden(decisionInbox.summaryAtom);
  const demo = useMobilePreviewDemoState();

  const floatingDockClearance = useWorkspaceFloatingDockClearance();
  const workspaceTabs = useWorkspaceTabs();
  const bottomClearance = resolveWorkspaceTabBottomClearance({
    platform: Platform.OS,
    bottomInset: insets.bottom,
    showsComposer: false,
    usesFloatingDock: Platform.OS === "android" ? undefined : workspaceTabs?.usesFloatingDock,
    workspaceBottomClearance:
      Platform.OS === "android" ? floatingDockClearance : workspaceTabs?.bottomClearance,
  });

  const badgeCount = liveInboxBadgeCount({
    demoEnabled: demo.enabled,
    demoCount: demo.inbox.length,
    summaryCount: summary.count,
  });
  return (
    <View className="flex-1 bg-screen">
      <WorkspaceTabHeader
        onOpenAccountMenu={props.onOpenAccountMenu}
        title={
          <View className="flex-row items-center gap-2">
            <WorkspaceTabHeaderTitle>{gt("Inbox")}</WorkspaceTabHeaderTitle>
            {badgeCount > 0 ? (
              <View
                testID="inbox-header-badge"
                accessibilityLabel={gt("{count} pending", { count: badgeCount })}
                className="min-w-[22px] items-center justify-center rounded-full bg-primary px-1.5 py-0.5"
              >
                <Text
                  tabular
                  className="font-goat-semibold text-2xs leading-[16px] text-primary-foreground"
                >
                  {badgeCount}
                </Text>
              </View>
            ) : null}
          </View>
        }
        trailing={
          <WorkspaceTabHeaderButton
            accessibilityLabel={gt("Decision history")}
            icon="clock"
            onPress={() => navigation.navigate("SettingsDecisionInbox")}
          />
        }
      />

      {inboxVisible ? (
        <FocusedInboxContent
          viewMode={viewMode}
          setViewMode={setViewMode}
          kindFilter={kindFilter}
          setKindFilter={setKindFilter}
          session={session}
          isFocused={() => navigation.isFocused() && (tabActivity?.isActive() ?? true)}
          summaryCount={summary.count}
          bottomClearance={bottomClearance}
          demo={demo}
        />
      ) : null}
    </View>
  );
}

function FocusedInboxContent(props: {
  readonly viewMode: InboxViewMode;
  readonly setViewMode: (mode: InboxViewMode) => void;
  readonly kindFilter: InboxKindFilter;
  readonly setKindFilter: (filter: InboxKindFilter) => void;
  readonly session: ReturnType<typeof useDecisionInboxSessionState>;
  readonly isFocused: () => boolean;
  readonly summaryCount: number;
  readonly bottomClearance: number;
  readonly demo: ReturnType<typeof useMobilePreviewDemoState>;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const selectDetail = useSelectWorkspaceDetail();
  const fleetUi = useFleetUiState();
  const workspace = useWorkspaceState();
  const { savedConnectionsById } = useSavedRemoteConnections();

  const { viewMode, setViewMode, kindFilter, setKindFilter } = props;
  const tabs = useWorkspaceTabs();
  const [contentOffset] = useState(() => ({ x: 0, y: tabs?.getScrollOffset("inbox") ?? 0 }));
  const machineFilterId = fleetUi.selectedEnvironmentId;
  const [fleetSheetOpen, setFleetSheetOpen] = useState(false);
  const [unreachableExpanded, setUnreachableExpanded] = useState(false);
  const [expandedItemId, setExpandedItemId] = useState<string | null>(null);
  const [pendingInlineApprovals, setPendingInlineApprovals] = useState<
    Record<string, PendingInlineApproval>
  >({});

  const {
    state,
    queue,
    current,
    position,
    paused,
    responding,
    drafts,
    answers,
    canOperateThread,
    canOperateItem,
    isItemPaused,
    error,
    skip,
    retry,
    onRespond,
    onSubmit,
    onAnswerDecision,
    onChangeDecisionDraft,
    decisionDraft,
    onSelectOption,
    onChangeCustomAnswer,
  } = useDecisionInbox(props.session, props.isFocused, useDecisionInboxSideChat());

  const pendingTimersRef = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  const pendingByIdRef = useRef(new Map<string, PendingInlineApproval>());
  const expandedItemIdRef = useRef<string | null>(expandedItemId);
  const onRespondRef = useRef(onRespond);
  const setSelectedRef = useRef(props.session?.setSelected);

  // oxlint-disable-next-line goat/react-effect-budget -- keeps latest callbacks and expanded row id current for async timers and unmount flush
  useLayoutEffect(() => {
    expandedItemIdRef.current = expandedItemId;
    onRespondRef.current = onRespond;
    setSelectedRef.current = props.session?.setSelected;
  }, [expandedItemId, onRespond, props.session?.setSelected]);

  const commitPendingInlineApproval = (
    itemId: string,
    options?: { readonly skipSelectNext?: boolean },
  ) => {
    const timer = pendingTimersRef.current.get(itemId);
    if (timer !== undefined) {
      clearTimeout(timer);
      pendingTimersRef.current.delete(itemId);
    }
    const pending = pendingByIdRef.current.get(itemId);
    if (pending === undefined) return;
    pendingByIdRef.current.delete(itemId);
    setPendingInlineApprovals((previous) => {
      if (!(itemId in previous)) return previous;
      const next = { ...previous };
      delete next[itemId];
      return next;
    });
    void onRespondRef.current(pending.requestId, pending.decision, {
      itemId: pending.itemId,
      allowUnfocused: true,
    });
    if (
      !options?.skipSelectNext &&
      pending.nextItem !== null &&
      !pendingByIdRef.current.has(pending.nextItem.id) &&
      expandedItemIdRef.current === pending.nextItem.id
    ) {
      setSelectedRef.current?.(pending.nextItem);
    }
  };

  // Flush all staged approvals if the user switches tabs, blurs, or unmounts before undo windows expire.
  // oxlint-disable-next-line goat/react-effect-budget -- flushes staged inline approvals on unmount
  useEffect(
    () => () => {
      for (const timer of pendingTimersRef.current.values()) {
        clearTimeout(timer);
      }
      pendingTimersRef.current.clear();
      const pendingEntries = [...pendingByIdRef.current.values()];
      pendingByIdRef.current.clear();
      for (const pending of pendingEntries) {
        void onRespondRef.current(pending.requestId, pending.decision, {
          itemId: pending.itemId,
          allowUnfocused: true,
        });
      }
    },
    [],
  );

  const stageInlineApproval = (
    item: Extract<DecisionItem, { readonly kind: "approval" }>,
    decision: ProviderApprovalDecision,
    title: string,
    nextItem: DecisionItem | null,
  ) => {
    if (Platform.OS === "ios") {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success).catch(() => {});
    }
    const existingTimer = pendingTimersRef.current.get(item.id);
    if (existingTimer !== undefined) {
      clearTimeout(existingTimer);
      pendingTimersRef.current.delete(item.id);
    }
    setSelectedRef.current?.(item);

    const staged: PendingInlineApproval = {
      itemId: item.id,
      item,
      requestId: item.request.requestId,
      decision,
      title,
      nextItem,
    };
    pendingByIdRef.current.set(item.id, staged);
    setPendingInlineApprovals((previous) => ({ ...previous, [item.id]: staged }));
    // Collapse acted-on row and auto-expand the next unstaged item in the group.
    const nextExpandableId =
      nextItem !== null && !pendingByIdRef.current.has(nextItem.id) ? nextItem.id : null;
    setExpandedItemId(nextExpandableId);
    const timer = setTimeout(() => {
      if (pendingByIdRef.current.get(item.id) === staged) {
        commitPendingInlineApproval(item.id);
      }
    }, INLINE_APPROVAL_UNDO_MS);
    pendingTimersRef.current.set(item.id, timer);
  };

  const undoPendingInlineApproval = (itemId: string) => {
    const pending = pendingByIdRef.current.get(itemId);
    if (pending === undefined) return;
    const timer = pendingTimersRef.current.get(itemId);
    if (timer !== undefined) {
      clearTimeout(timer);
      pendingTimersRef.current.delete(itemId);
    }
    pendingByIdRef.current.delete(itemId);
    setPendingInlineApprovals((previous) => {
      if (!(itemId in previous)) return previous;
      const next = { ...previous };
      delete next[itemId];
      return next;
    });
    setSelectedRef.current?.(pending.item);
    setExpandedItemId(pending.itemId);
  };

  const toggleGroupedRow = (item: DecisionItem) => {
    if (expandedItemId === item.id) {
      setExpandedItemId(null);
      return;
    }
    setSelectedRef.current?.(item);
    setExpandedItemId(item.id);
  };

  const thread = useThreadShell(current?.ref ?? null);
  const project = useProject(
    thread ? scopeProjectRef(thread.environmentId, thread.projectId) : null,
  );
  const parentThread = useThreadShell(current?.routing.parentRef ?? null);
  const parentTitle = parentThread?.title ?? current?.routing.parentTitle;
  const connection = useSavedRemoteConnection(current?.ref.environmentId ?? null);

  const resolveMachineLabel = (environmentId: EnvironmentId): string => {
    const saved = savedConnectionsById[environmentId];
    if (saved && typeof saved === "object" && "environmentLabel" in saved) {
      const label = (saved as { readonly environmentLabel?: string }).environmentLabel;
      if (label) return label;
    }
    return String(environmentId);
  };

  // Build machine list for the Inbox MachinePill + FleetSwitcherSheet with real waiting/running counts
  const unreachableErrors = state.errors.filter((entry) => entry.code !== "remote_outdated");
  const offlineEnvironmentIds = new Set(unreachableErrors.map(({ ref }) =>
    threadMachineKey({ environmentId: ref.environmentId, id: ref.threadId }),
  ));
  const fleetMachines = useFleetMachines({
    environments: mergeFleetEnvironmentInputs([
      workspace.environments.map((env) => ({
        environmentId: env.environmentId,
        label: env.environmentLabel,
        connectionState: env.connectionState,
        isEnabled: env.isEnabled,
        displayUrl: env.displayUrl,
      })),
      Object.entries(savedConnectionsById).flatMap(([key, entry]) =>
        entry && typeof entry === "object"
          ? [
              {
                environmentId: key as EnvironmentId,
                label:
                  "environmentLabel" in entry && typeof entry.environmentLabel === "string"
                    ? entry.environmentLabel
                    : key,
                connectionState: "connected",
              },
            ]
          : [],
      ),
      queue.map((item) => ({
        environmentId: item.ref.environmentId,
        label: resolveMachineLabel(item.ref.environmentId),
        connectionState: "connected",
      })),
      unreachableErrors.filter(({ ref }) => threadMachineKey({ environmentId: ref.environmentId, id: ref.threadId }) === ref.environmentId).map((err) => ({
        environmentId: err.ref.environmentId,
        label: resolveMachineLabel(err.ref.environmentId),
        connectionState: "offline",
      })),
    ]),
    extraInboxRefs: queue.map((item) => ({
      environmentId: item.ref.environmentId,
      threadId: String(item.ref.threadId),
    })),
    offlineEnvironmentIds,
  });

  const settledMachine = useDeferredValue(machineFilterId);
  const settledKind = useDeferredValue(kindFilter);
  const settledMode = useDeferredValue(viewMode);
  const switching = settledMachine !== machineFilterId || settledKind !== kindFilter || settledMode !== viewMode;
  const filteredQueue = switching ? [] : queue.filter((item) => {
    if (
      machineFilterId !== null &&
      threadMachineKey({ environmentId: item.ref.environmentId, id: item.ref.threadId }) !==
        machineFilterId
    )
      return false;
    if (kindFilter !== "all" && item.kind !== kindFilter) return false;
    return true;
  });

  // Group items by machine for scannable Grouped Inbox
  const groupedMachineMap = new Map<
    string,
    {
      readonly environmentId: EnvironmentId;
      readonly label: string;
      readonly items: Array<(typeof queue)[number]>;
    }
  >();
  for (const item of filteredQueue) {
    const key = String(
      threadMachineKey({ environmentId: item.ref.environmentId, id: item.ref.threadId }),
    );
    const existing = groupedMachineMap.get(key);
    if (existing) {
      existing.items.push(item);
    } else {
      groupedMachineMap.set(key, {
        environmentId: key as EnvironmentId,
        label:
          fleetMachines.find((machine) => machine.environmentId === key)?.label ??
          resolveMachineLabel(item.ref.environmentId),
        items: [item],
      });
    }
  }
  const groupedByMachine = [...groupedMachineMap.values()];

  const userInput = current?.kind === "user_input" ? current.request : null;
  // A transport change precedes the first decision feed. Keep unresolved coverage distinct from zero.
  const pendingFeed = useAtomValueHeldWhileHidden(pendingDecisionFeedAtom);
  const reading = pendingFeed || state.loadingRefs.length > 0 || workspace.state?.isLoadingConnections ||
    workspace.environments.some((env) => env.isEnabled && (
      env.connectionState === "connecting" || env.connectionState === "reconnecting"
    ));
  const partial = reading || state.errors.length > 0 || Boolean(state.overflowRefs?.length);
  const unlistedApprovals = state.unlistedApprovals ?? 0;
  const liveCount = liveInboxBadgeCount({
    demoEnabled: props.demo.enabled,
    demoCount: props.demo.inbox.length,
    summaryCount: props.summaryCount,
  });
  const waitingInQueue = inboxQueueWaitingCount({ items: queue, unlistedApprovals });
  const displayCount = props.demo.enabled
    ? props.demo.inbox.length
    : partial
      ? liveCount
      : Math.max(liveCount, waitingInQueue);
  const isEmpty = props.demo.enabled
    ? props.demo.inbox.length === 0
    : current === null && !partial && unlistedApprovals === 0;
  const countLabel = props.demo.enabled
    ? props.demo.inbox.length > 0
      ? gt("{count} need you", { count: props.demo.inbox.length })
      : null
    : partial && queue.length > 0
      ? gt("{count} loaded", { count: queue.length })
      : displayCount > 0
        ? gt("{count} need you", { count: displayCount })
        : queue.length > 0
          ? gt("{count} with agents", { count: queue.length })
          : null;

  const uniqueErrorEnvCount = offlineEnvironmentIds.size;
  // Collapse unreachable machines into 1 banner when multiple machines fail or items are waiting;
  // expand automatically only when a single error is the sole item on screen.
  const showUnreachableDetails =
    unreachableExpanded || (queue.length === 0 && unreachableErrors.length === 1);

  const kindChips: ReadonlyArray<{
    readonly id: InboxKindFilter;
    readonly label: string;
    readonly count: number;
  }> = [
    { id: "all", label: gt("All"), count: queue.length },
    {
      id: "approval",
      label: gt("Approvals"),
      count: queue.filter((item) => item.kind === "approval").length,
    },
    {
      id: "user_input",
      label: gt("Questions"),
      count: queue.filter((item) => item.kind === "user_input").length,
    },
    {
      id: "decision",
      label: gt("Decisions"),
      count: queue.filter((item) => item.kind === "decision").length,
    },
    {
      id: "handoff",
      label: gt("Handoffs"),
      count: queue.filter((item) => item.kind === "handoff").length,
    },
    {
      id: "secret",
      label: gt("Secrets"),
      count: queue.filter((item) => item.kind === "secret").length,
    },
  ];

  const currentMatchesFilters =
    current !== null &&
    (machineFilterId === null ||
      threadMachineKey({ environmentId: current.ref.environmentId, id: current.ref.threadId }) ===
        machineFilterId) &&
    (kindFilter === "all" || current.kind === kindFilter);

  const onlineMachineCount = computeFleetCounts(fleetMachines).online;
  const activeMachineLabel =
    machineFilterId !== null
      ? (fleetMachines.find((machine) => machine.environmentId === machineFilterId)?.label ??
        resolveMachineLabel(machineFilterId))
      : null;

  const itemTitleOf = (item: DecisionItem): string =>
    item.kind === "approval"
      ? (item.request.appName ?? item.request.detail ?? gt("Approval needed"))
      : item.kind === "user_input"
        ? (item.request.questions[0]?.question ?? gt("Question waiting"))
        : item.kind === "decision"
          ? item.decision.title
          : item.kind === "secret"
            ? item.item.label
            : item.handoff.title;

  const itemKindLabelOf = (item: DecisionItem): string =>
    item.kind === "approval"
      ? gt("Approval")
      : item.kind === "user_input"
        ? gt("Question")
        : item.kind === "decision"
          ? gt("Decision")
          : item.kind === "secret"
            ? gt("Secret")
            : item.handoff.computerUseForeground?.target === "desktop"
              ? gt("Desktop handoff")
              : gt("Handoff");

  return (
    <KeyboardAvoidingView automaticOffset behavior="padding" className="flex-1">
      {isEmpty ? (
        <View
          className="flex-1 items-center justify-center px-10"
          style={{ paddingBottom: props.bottomClearance }}
        >
          <View className="mb-3 items-center justify-center">
            <SymbolView name="tray" size={36} tintColorClassName="accent-icon-muted" />
          </View>
          <Text className="text-center font-goat-semibold text-[17px] text-foreground">
            {gt("Nothing needs you")}
          </Text>
          <Text className="mt-1.5 text-center text-[14px] leading-5 text-foreground-muted">
            {gt("Approvals, questions and sign-in codes from every machine land here.")}
          </Text>
        </View>
      ) : (
        <ScrollView
          className="flex-1"
          contentOffset={contentOffset}
          onScroll={(event) => tabs?.recordScrollOffset("inbox", Math.max(0, event.nativeEvent.contentOffset.y))}
          contentContainerStyle={{
            paddingHorizontal: 16,
            paddingTop: 6,
            paddingBottom: props.bottomClearance,
            gap: 14,
          }}
          keyboardShouldPersistTaps="handled"
          keyboardDismissMode="on-drag"
        >
          {/* Count + Grouped / Focus View Toggle */}
          <View className="flex-row items-center justify-between gap-2 px-1">
            {countLabel !== null ? (
              <Text
                tabular
                testID="inbox-pending-count"
                className="font-goat-medium text-[13px] text-foreground-muted"
              >
                {countLabel}
              </Text>
            ) : (
              <View />
            )}

            {!props.demo.enabled && queue.length > 0 ? (
              <View
                testID="inbox-view-mode-toggle"
                accessibilityRole="tablist"
                className="flex-row rounded-full border border-border bg-grouped-card p-0.5"
              >
                {(
                  [
                    ["grouped", gt("Grouped")],
                    ["focus", gt("Focus")],
                  ] as const
                ).map(([mode, label]) => {
                  const active = viewMode === mode;
                  return (
                    <Pressable
                      key={mode}
                      testID={`inbox-mode-${mode}`}
                      accessibilityRole="tab"
                      accessibilityState={{ selected: active }}
                      onPress={() => setViewMode(mode)}
                      className={cn(
                        "min-h-[44px] items-center justify-center rounded-full px-3 py-1",
                        active ? "bg-card" : undefined,
                      )}
                    >
                      <Text
                        className={cn(
                          "text-2xs",
                          active
                            ? "font-goat-semibold text-foreground"
                            : "font-goat-medium text-foreground-muted",
                        )}
                      >
                        {label}
                      </Text>
                    </Pressable>
                  );
                })}
              </View>
            ) : null}
          </View>

          {/* Machine Pill + Kind Filter Pills */}
          {!props.demo.enabled && (queue.length > 1 || fleetMachines.length > 1) ? (
            <ScrollView
              horizontal
              showsHorizontalScrollIndicator={false}
              contentContainerStyle={{ gap: 8, alignItems: "center" }}
              style={{ flexGrow: 0 }}
            >
              <MachinePill
                compact
                testID="inbox-machine-pill"
                machineName={activeMachineLabel}
                onlineCount={onlineMachineCount}
                totalCount={fleetMachines.length}
                needsYouCount={queue.length}
                active={machineFilterId !== null}
                onPress={() =>
                  fleetMachines.length > 0
                    ? setFleetSheetOpen(true)
                    : openSettings(navigation, "SettingsEnvironmentNew")
                }
              />
              {kindChips
                .filter((chip) => chip.id === "all" || chip.count > 0)
                .map((chip) => {
                  const active = kindFilter === chip.id;
                  return (
                    <Pressable
                      key={chip.id}
                      testID={`inbox-filter-${chip.id}`}
                      accessibilityRole="button"
                      accessibilityState={{ selected: active }}
                      onPress={() => setKindFilter(chip.id)}
                      className={cn(
                        "min-h-[44px] flex-row items-center gap-1.5 rounded-full border px-3 py-1 active:opacity-80",
                        active ? "border-primary bg-primary" : "border-border bg-grouped-card",
                      )}
                    >
                      <Text
                        className={cn(
                          "font-goat-medium text-xs",
                          active ? "text-primary-foreground" : "text-foreground",
                        )}
                      >
                        {chip.label}
                      </Text>
                      <Text
                        tabular
                        className={cn(
                          "text-xs",
                          active ? "text-primary-foreground" : "text-foreground-muted",
                        )}
                      >
                        {chip.count}
                      </Text>
                    </Pressable>
                  );
                })}
            </ScrollView>
          ) : null}

          {switching ? <TransitionRows /> : props.demo.enabled ? (
            props.demo.inbox.map((item) => (
              <DemoInboxCard key={item.id} item={item} onAction={dismissMobileDemoInboxItem} />
            ))
          ) : (
            <>
              {/* Non-blocking loading skeleton (first load) or inline syncing strip */}
              {reading ? (
                current === null ? (
                  <View className="gap-3">
                    <Text className="px-1 text-sm text-foreground-muted">
                      {gt("Loading requests…")}
                    </Text>
                    <InboxLoadingSkeleton />
                  </View>
                ) : (
                  <View className="flex-row items-center gap-2 rounded-full border border-border bg-grouped-card px-3 py-1.5 self-start">
                    <Text className="text-xs text-foreground-muted">
                      {gt("Checking more requests…")}
                    </Text>
                  </View>
                )
              ) : null}

              {paused ? (
                <Text className="text-sm text-foreground-muted">
                  {gt("Checking this decision before you answer.")}
                </Text>
              ) : null}

              {unlistedApprovals > 0 ? (
                <Text className="text-sm text-foreground-muted">
                  {unlistedApprovalsNotice(unlistedApprovals)}
                </Text>
              ) : null}

              {state.overflowRefs?.filter((ref) => machineFilterId === null || threadMachineKey({ environmentId: ref.environmentId, id: ref.threadId }) === machineFilterId).map((ref) => (
                <RemoteInboxThreadRow key={JSON.stringify([ref.environmentId, ref.threadId])} threadRef={ref}
                  onOpen={() => selectDetail({ name: "Thread", params: ref })} />
              ))}
              {state.errors.filter(({ code, ref }) => code === "remote_outdated" && (machineFilterId === null || threadMachineKey({ environmentId: ref.environmentId, id: ref.threadId }) === machineFilterId)).map(({ ref }) => (
                <RemoteInboxThreadRow key={JSON.stringify([ref.environmentId, ref.threadId])} threadRef={ref} />
              ))}
              {/* Collapsed 1-banner summary for unreachable machines */}
              {unreachableErrors.length > 0 ? (
                <View
                  testID="inbox-unreachable-banner"
                  className="gap-3 rounded-[20px] border border-border bg-card p-3.5"
                >
                  <Pressable
                    testID="inbox-unreachable-toggle"
                    accessibilityRole="button"
                    accessibilityState={{ expanded: showUnreachableDetails }}
                    onPress={() => setUnreachableExpanded((expanded) => !expanded)}
                    className="min-h-[44px] flex-row items-center justify-between gap-2 active:opacity-80"
                  >
                    <View className="min-w-0 flex-1 flex-row items-center gap-2">
                      <View className="size-2 rounded-full bg-danger-foreground" />
                      <Text
                        tabular
                        numberOfLines={1}
                        className="min-w-0 flex-1 font-goat-medium text-sm text-foreground"
                      >
                        {uniqueErrorEnvCount === 1
                          ? gt("1 machine unreachable · View")
                          : gt("{count} machines unreachable · View", {
                              count: uniqueErrorEnvCount,
                            })}
                      </Text>
                    </View>
                    <SymbolView
                      name={showUnreachableDetails ? "chevron.up" : "chevron.down"}
                      size={12}
                      tintColorClassName="accent-icon-muted"
                    />
                  </Pressable>

                  {showUnreachableDetails ? (
                    <View className="gap-3 border-t border-border pt-3">
                      <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
                        {gt("Some machines could not be reached.")}
                      </Text>
                      {unreachableErrors.map(({ ref, message }) => (
                        <View
                          key={JSON.stringify([ref.environmentId, ref.threadId])}
                          className="gap-2"
                        >
                          <Text className="text-xs text-foreground-muted">{message}</Text>
                          <Button
                            label={gt("Open thread")}
                            tone="secondary"
                            onPress={() => selectDetail({ name: "Thread", params: ref })}
                          />
                        </View>
                      ))}
                      <Button label={gt("Retry")} tone="secondary" onPress={retry} />
                    </View>
                  ) : null}
                </View>
              ) : null}

              {/* Empty filter state */}
              {filteredQueue.length === 0 && queue.length > 0 ? (
                <View className="rounded-[20px] border border-border bg-card p-5">
                  <Text className="font-goat-semibold text-[15px] text-foreground">
                    {gt("No matching requests")}
                  </Text>
                  <Text className="mt-1 text-sm text-foreground-muted">
                    {gt("Clear the machine or type filter to see all pending requests.")}
                  </Text>
                </View>
              ) : null}

              {/* Focus View (single active item card) */}
              {viewMode === "focus" && current && currentMatchesFilters ? (
                <View key={current.id} className="gap-3">
                  <View className="flex-row items-center gap-2 px-1">
                    <View className="size-2 rounded-full bg-attention" />
                    {thread?.source?.botId ? <InboxBotFace item={current} /> : <WorkspaceBotGlyph shape="goat" size={18} />}
                    <Text
                      numberOfLines={1}
                      className="min-w-0 flex-1 text-xs font-medium text-foreground-muted"
                    >
                      {thread?.title ?? current.routing.threadTitle ?? gt("GOAT")} ·{" "}
                      {connection?.environmentLabel ?? String(current.ref.environmentId)}
                    </Text>
                    <Text tabular className="text-xs text-foreground-muted">
                      {position > 0
                        ? gt("{position} of {total}", { position, total: queue.length })
                        : gt("Checking…")}
                    </Text>
                  </View>

                  {parentTitle ? (
                    <Text className="px-1 text-xs text-foreground-muted">
                      {gt("Asked by an agent in {title}", { title: parentTitle })}
                    </Text>
                  ) : null}

                  {current.routing.routedTo === "parent" ? (
                    <Text className="px-1 text-sm text-foreground-muted">
                      {gt("{title} is handling this first. You can still answer.", {
                        title: parentTitle ?? gt("Its parent agent"),
                      })}
                    </Text>
                  ) : null}

                  {current.routing.escalation ? (
                    <Text className="px-1 text-sm text-foreground-muted">
                      {gt("Handed to you by {by}: {reason}", {
                        by: current.routing.escalation.by,
                        reason: current.routing.escalation.reason,
                      })}
                    </Text>
                  ) : null}

                  {current.kind === "handoff" ? (
                    <HumanHandoffCard
                      environmentId={current.ref.environmentId}
                      handoff={current.handoff}
                      inherited={false}
                      offline={paused}
                    />
                  ) : current.kind === "secret" ? (
                    <SecretRequestCard
                      environmentId={current.ref.environmentId}
                      projectedItem={{ item: current.item, visibility: "local" }}
                    />
                  ) : current.kind === "decision" ? (
                    <View className="gap-2">
                      <DecisionDurableCard
                        item={current}
                        draft={decisionDraft}
                        disabled={!canOperateThread || paused}
                        responding={responding}
                        onChange={onChangeDecisionDraft}
                        onSubmit={(answer) => void onAnswerDecision(answer)}
                      />
                      {!canOperateThread && !paused ? (
                        <Text className="px-1 text-xs text-foreground-muted">
                          {gt("This connection cannot answer decisions.")}
                        </Text>
                      ) : null}
                    </View>
                  ) : current.kind === "approval" ? (
                    <PendingApprovalCard
                      approval={current.request}
                      canOperateThread={canOperateThread}
                      respondingApprovalId={responding ? current.request.requestId : null}
                      onRespond={onRespond}
                    />
                  ) : userInput ? (
                    <View className="gap-3 rounded-[20px] border border-border bg-card p-4">
                      <Text className="font-goat-semibold text-lg text-foreground">
                        {gt("Answer to continue")}
                      </Text>
                      <PendingUserInputBody
                        environmentId={current.ref.environmentId}
                        threadId={current.ref.threadId}
                        workspaceRoot={thread?.worktreePath ?? project?.workspaceRoot ?? null}
                        pendingUserInput={userInput}
                        drafts={drafts}
                        disabled={!canOperateThread || paused}
                        respondingUserInputId={responding ? userInput.requestId : null}
                        onSelectOption={onSelectOption}
                        renderCustomAnswer={(question, draft, disabled) => (
                          <TextInput
                            accessibilityLabel={question.question}
                            value={draft?.customAnswer ?? ""}
                            editable={!disabled}
                            multiline={question.initialAnswer !== undefined}
                            submitBehavior={
                              question.initialAnswer !== undefined ? "newline" : undefined
                            }
                            placeholder={gt("Or type a custom answer")}
                            onChangeText={(value) =>
                              onChangeCustomAnswer(userInput.requestId, question.id, value)
                            }
                            className="min-h-[54px] rounded-2xl border border-input-border bg-input px-3.5 py-3 font-sans text-base text-foreground"
                          />
                        )}
                      />
                      <Button
                        label={responding ? gt("Waiting for thread update…") : gt("Submit answers")}
                        fullWidth
                        tone={answers ? "primary" : "secondary"}
                        disabled={
                          !canOperateThread ||
                          paused ||
                          responding ||
                          answers === null ||
                          userInput.responseCapability === "not_resumable"
                        }
                        onPress={() => void onSubmit()}
                      />
                      {!canOperateThread && !paused ? (
                        <Text className="text-xs text-foreground-muted">
                          {gt("This connection cannot submit answers.")}
                        </Text>
                      ) : null}
                    </View>
                  ) : null}

                  {error ? (
                    <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
                      {error}
                    </Text>
                  ) : null}

                  <View className="flex-row items-center gap-2">
                    {queue.length > 1 || (position === 0 && queue.length > 0) ? (
                      <Button
                        label={gt("Next")}
                        tone="secondary"
                        disabled={responding}
                        onPress={skip}
                      />
                    ) : null}
                    <Button
                      label={gt("Open thread")}
                      tone="secondary"
                      onPress={() => selectDetail({ name: "Thread", params: current.ref })}
                    />
                  </View>

                  <Text className="px-1 text-xs text-foreground-muted">
                    {gt("To answer with attachments, open the thread.")}
                  </Text>
                </View>
              ) : null}

              {/* Grouped Inbox with Single-Open Inline Accordion */}
              {viewMode === "grouped" && groupedByMachine.length > 0 ? (
                <View testID="inbox-grouped-list" className="gap-3 pt-1">
                  {groupedByMachine.map((group) => (
                    <View
                      key={String(group.environmentId)}
                      testID={`inbox-group-${String(group.environmentId)}`}
                      className="overflow-hidden rounded-[20px] border border-border bg-card"
                    >
                      <View className="flex-row items-center justify-between border-b border-border bg-grouped-card px-4 py-2.5">
                        <Text
                          numberOfLines={1}
                          className="min-w-0 flex-1 font-goat-medium text-xs text-foreground"
                        >
                          {group.label}
                        </Text>
                        <Text tabular className="text-xs text-attention">
                          {group.items.length}
                        </Text>
                      </View>
                      {group.items.map((item, index) => {
                        const title = itemTitleOf(item);
                        const kindLabel = itemKindLabelOf(item);
                        const pendingForItem = pendingInlineApprovals[item.id] ?? null;
                        const isStagedUndo = pendingForItem !== null;
                        const isExpanded = !isStagedUndo && expandedItemId === item.id;
                        const nextItemInGroup =
                          group.items
                            .slice(index + 1)
                            .find((candidate) => !(candidate.id in pendingInlineApprovals)) ?? null;

                        if (isStagedUndo && pendingForItem !== null) {
                          const undoLabel =
                            pendingForItem.decision === "decline"
                              ? gt("Declined · Undo")
                              : gt("Approved · Undo");
                          return (
                            <View
                              key={item.id}
                              testID={`inbox-inline-undo-${item.id}`}
                              accessibilityLiveRegion="polite"
                              className={cn(
                                "bg-grouped-card px-4 py-3",
                                index > 0 ? "border-t border-border-subtle" : undefined,
                              )}
                            >
                              <Pressable
                                testID={`inbox-inline-undo-button-${item.id}`}
                                accessibilityRole="button"
                                accessibilityLabel={gt("Undo {title}", { title })}
                                onPress={() => undoPendingInlineApproval(item.id)}
                                className="min-h-[44px] flex-row items-center justify-between gap-3 active:opacity-75"
                              >
                                <Text
                                  numberOfLines={1}
                                  className="min-w-0 flex-1 text-xs text-foreground-muted"
                                >
                                  {title}
                                </Text>
                                <Text className="font-goat-semibold text-xs text-foreground">
                                  {undoLabel}
                                </Text>
                              </Pressable>
                            </View>
                          );
                        }

                        const itemApprovalOptions =
                          item.kind === "approval"
                            ? (item.request.options ?? defaultApprovalOptions(gt))
                            : [];
                        const approvalLive =
                          item.kind === "approval" &&
                          (item.request.responseCapability === undefined ||
                            item.request.responseCapability === "live");
                        const awaitingSelection = current?.id !== item.id;
                        const itemPaused = isItemPaused ? isItemPaused(item) : paused;
                        const itemCanOperate = canOperateItem
                          ? canOperateItem(item)
                          : canOperateThread;
                        const itemResponding =
                          props.session?.busyById?.[item.id] === true ||
                          (responding && current?.id === item.id);
                        const itemError =
                          props.session?.errorsById?.[item.id] ??
                          (current?.id === item.id ? error : null);

                        return (
                          <View
                            key={item.id}
                            className={cn(index > 0 ? "border-t border-border-subtle" : undefined)}
                          >
                            <Pressable
                              testID={`inbox-group-row-${item.id}`}
                              accessibilityRole="button"
                              accessibilityState={{ expanded: isExpanded }}
                              accessibilityLabel={`${title}, ${kindLabel}`}
                              onPress={() => toggleGroupedRow(item)}
                              className="min-h-[56px] flex-row items-center justify-between gap-3 px-4 py-3 active:opacity-80"
                            >
                              <View className="size-2 rounded-full bg-attention" />
                              <View className="min-w-0 flex-1 gap-0.5">
                                <Text
                                  numberOfLines={1}
                                  className="font-goat-medium text-sm text-foreground"
                                >
                                  {title}
                                </Text>
                                <Text numberOfLines={1} className="text-xs text-foreground-muted">
                                  {kindLabel} · <InboxThreadLabel item={item} />
                                </Text>
                              </View>
                              <SymbolView
                                name={isExpanded ? "chevron.up" : "chevron.down"}
                                size={12}
                                tintColorClassName="accent-icon-muted"
                              />
                            </Pressable>

                            {!isExpanded && itemError ? (
                              <Text
                                testID={`inbox-inline-error-${item.id}`}
                                accessibilityRole="alert"
                                className="px-4 pb-3 text-xs text-danger-foreground"
                              >
                                {itemError}
                              </Text>
                            ) : null}

                            {isExpanded ? (
                              <View
                                testID={`inbox-group-expanded-${item.id}`}
                                className="gap-3 border-t border-border-subtle bg-card-alt px-4 py-3.5"
                              >
                                <InboxParentLabel item={item} />

                                {item.routing.escalation ? (
                                  <Text className="text-xs text-foreground-muted">
                                    {gt("Handed to you by {by}: {reason}", {
                                      by: item.routing.escalation.by,
                                      reason: item.routing.escalation.reason,
                                    })}
                                  </Text>
                                ) : null}

                                {item.kind === "approval" ? (
                                  <View className="gap-3">
                                    {item.request.detail || item.request.reason ? (
                                      <View
                                        testID={`inbox-approval-detail-${item.id}`}
                                        className="gap-1.5 rounded-xl bg-screen px-3 py-2.5"
                                      >
                                        {item.request.detail ? (
                                          <Text
                                            selectable
                                            className="font-mono text-xs leading-5 text-foreground"
                                          >
                                            {item.request.detail}
                                          </Text>
                                        ) : null}
                                        {item.request.reason ? (
                                          <Text className="text-xs text-foreground-muted">
                                            {item.request.reason}
                                          </Text>
                                        ) : null}
                                      </View>
                                    ) : null}

                                    <View className="flex-row flex-wrap gap-2">
                                      {itemApprovalOptions.map((option) => {
                                        const isPrimary = option.decision === "accept";
                                        const buttonTestId =
                                          option.decision === "accept"
                                            ? `inbox-inline-approve-${item.id}`
                                            : option.decision === "decline"
                                              ? `inbox-inline-decline-${item.id}`
                                              : `inbox-inline-option-${option.decision}-${item.id}`;
                                        const optionDisabled =
                                          !approvalLive ||
                                          !itemCanOperate ||
                                          itemPaused ||
                                          itemResponding;
                                        const label = localizedApprovalOptionLabel(option, gt);
                                        return (
                                          <Pressable
                                            key={option.decision}
                                            testID={buttonTestId}
                                            accessibilityRole="button"
                                            accessibilityLabel={label}
                                            accessibilityState={{ disabled: optionDisabled }}
                                            disabled={optionDisabled}
                                            onPress={() =>
                                              stageInlineApproval(
                                                item,
                                                option.decision,
                                                title,
                                                nextItemInGroup,
                                              )
                                            }
                                            className={cn(
                                              "min-h-[44px] items-center justify-center rounded-full px-4 py-2 active:opacity-80",
                                              isPrimary
                                                ? "bg-primary"
                                                : "border border-border bg-grouped-card",
                                              optionDisabled ? "opacity-50" : undefined,
                                            )}
                                          >
                                            <Text
                                              className={cn(
                                                "text-xs",
                                                isPrimary
                                                  ? "font-goat-semibold text-primary-foreground"
                                                  : "font-goat-medium text-foreground",
                                              )}
                                            >
                                              {label}
                                            </Text>
                                          </Pressable>
                                        );
                                      })}
                                    </View>

                                    {!itemCanOperate && !itemPaused ? (
                                      <Text className="text-xs text-foreground-muted">
                                        {gt("This connection cannot respond to approvals.")}
                                      </Text>
                                    ) : null}
                                  </View>
                                ) : item.kind === "decision" ? (
                                  <View className="gap-2">
                                    <DecisionDurableCard
                                      item={item}
                                      draft={current?.id === item.id ? decisionDraft : undefined}
                                      disabled={!itemCanOperate || itemPaused || awaitingSelection}
                                      responding={itemResponding}
                                      onChange={(draft) => {
                                        if (!awaitingSelection) onChangeDecisionDraft(draft);
                                      }}
                                      onSubmit={(answer) => {
                                        if (!awaitingSelection) void onAnswerDecision(answer);
                                      }}
                                    />
                                    {!itemCanOperate && !itemPaused ? (
                                      <Text className="text-xs text-foreground-muted">
                                        {gt("This connection cannot answer decisions.")}
                                      </Text>
                                    ) : null}
                                  </View>
                                ) : item.kind === "user_input" ? (
                                  <View className="gap-3">
                                    <PendingUserInputBody
                                      environmentId={item.ref.environmentId}
                                      threadId={item.ref.threadId}
                                      workspaceRoot={
                                        current?.id === item.id
                                          ? (thread?.worktreePath ?? project?.workspaceRoot ?? null)
                                          : null
                                      }
                                      pendingUserInput={item.request}
                                      drafts={current?.id === item.id ? drafts : {}}
                                      disabled={!itemCanOperate || itemPaused || awaitingSelection}
                                      respondingUserInputId={
                                        itemResponding ? item.request.requestId : null
                                      }
                                      onSelectOption={(requestId, questionId, value) => {
                                        if (!awaitingSelection) {
                                          onSelectOption(requestId, questionId, value);
                                        }
                                      }}
                                      renderCustomAnswer={(question, draft, disabled) => (
                                        <TextInput
                                          accessibilityLabel={question.question}
                                          value={draft?.customAnswer ?? ""}
                                          editable={!disabled}
                                          multiline={question.initialAnswer !== undefined}
                                          submitBehavior={
                                            question.initialAnswer !== undefined
                                              ? "newline"
                                              : undefined
                                          }
                                          placeholder={gt("Or type a custom answer")}
                                          onChangeText={(value) => {
                                            if (!awaitingSelection) {
                                              onChangeCustomAnswer(
                                                item.request.requestId,
                                                question.id,
                                                value,
                                              );
                                            }
                                          }}
                                          className="min-h-[48px] rounded-2xl border border-input-border bg-input px-3.5 py-2.5 font-sans text-sm text-foreground"
                                        />
                                      )}
                                    />
                                    <Button
                                      label={
                                        itemResponding
                                          ? gt("Waiting for thread update…")
                                          : gt("Submit answers")
                                      }
                                      fullWidth
                                      tone={!awaitingSelection && answers ? "primary" : "secondary"}
                                      disabled={
                                        !itemCanOperate ||
                                        itemPaused ||
                                        itemResponding ||
                                        awaitingSelection ||
                                        answers === null ||
                                        item.request.responseCapability === "not_resumable"
                                      }
                                      onPress={() => {
                                        if (!awaitingSelection) void onSubmit();
                                      }}
                                    />
                                    {!itemCanOperate && !itemPaused ? (
                                      <Text className="text-xs text-foreground-muted">
                                        {gt("This connection cannot submit answers.")}
                                      </Text>
                                    ) : null}
                                  </View>
                                ) : item.kind === "secret" ? (
                                  <SecretRequestCard
                                    environmentId={item.ref.environmentId}
                                    projectedItem={{ item: item.item, visibility: "local" }}
                                  />
                                ) : (
                                  <HumanHandoffCard
                                    environmentId={item.ref.environmentId}
                                    handoff={item.handoff}
                                    inherited={false}
                                    offline={itemPaused}
                                  />
                                )}

                                {itemError ? (
                                  <Text
                                    accessibilityRole="alert"
                                    className="text-xs text-danger-foreground"
                                  >
                                    {itemError}
                                  </Text>
                                ) : null}

                                {/* Secondary text link to open the full thread */}
                                <Pressable
                                  testID={`inbox-inline-open-thread-${item.id}`}
                                  accessibilityRole="link"
                                  accessibilityLabel={gt("Open thread")}
                                  onPress={() => selectDetail({ name: "Thread", params: item.ref })}
                                  className="min-h-[44px] justify-center self-start py-1 active:opacity-70"
                                >
                                  <Text className="font-goat-medium text-xs text-foreground-muted underline">
                                    {gt("Open thread")}
                                  </Text>
                                </Pressable>
                              </View>
                            ) : null}
                          </View>
                        );
                      })}
                    </View>
                  ))}
                </View>
              ) : null}
            </>
          )}
        </ScrollView>
      )}

      <FleetSwitcherSheet
        open={fleetSheetOpen}
        machines={fleetMachines}
        selectedEnvironmentId={machineFilterId}
        pinnedIds={fleetUi.pinnedIds}
        recentIds={fleetUi.recentIds}
        allowAllOption
        onClose={() => setFleetSheetOpen(false)}
        onSelectMachine={selectFleetMachine}
        onTogglePin={togglePinFleetMachine}
        onPairMachine={() => openSettings(navigation, "SettingsEnvironmentNew")}
      />
    </KeyboardAvoidingView>
  );
}
