import { useAtomValue } from "@effect/atom-react";
import { scopeProjectRef } from "@goat/client-runtime/environment";
import { unlistedApprovalsNotice } from "@goat/client-runtime/state/decision-inbox";
import type { EnvironmentId } from "@goat/contracts";
import { useIsFocused, useNavigation } from "@react-navigation/native";
import * as Haptics from "expo-haptics";
import { use, useState } from "react";
import { Platform, Pressable, ScrollView, View } from "react-native";
import { KeyboardAvoidingView } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { NativeWorkspaceTabActivityContext } from "../../native/v5-workspace-context";
import { useProject, useThreadShell } from "../../state/entities";
import { decisionInbox } from "../../state/threads";
import {
  useSavedRemoteConnection,
  useSavedRemoteConnections,
} from "../../state/use-remote-environment-registry";
import { useWorkspaceState } from "../../state/workspace";
import { DecisionDurableCard } from "../decisions/DecisionDurableCard";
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
import { AccountAvatarButton } from "./AccountMenuPopover";
import { useSelectWorkspaceDetail } from "./useSelectWorkspaceDetail";
import { WorkspaceBotGlyph } from "./WorkspaceBotGlyph";
import { museDockBottomClearance } from "./WorkspaceMuseDock";

type InboxKindFilter = "all" | "approval" | "user_input" | "decision" | "handoff";
type InboxViewMode = "grouped" | "focus";

function InboxLoadingSkeleton() {
  return (
    <View testID="inbox-loading-skeleton" className="gap-3">
      {[0, 1, 2].map((index) => (
        <View
          key={index}
          className="gap-3 rounded-[20px] border border-border bg-card p-4"
        >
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
              accessibilityLabel="Allow once"
              onPress={handleAction}
              className="min-h-[40px] items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-semibold text-[14px] text-primary-foreground">
                Allow once
              </Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Allow session"
              onPress={handleAction}
              className="min-h-[40px] items-center justify-center rounded-full bg-grouped-card px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-medium text-[14px] text-foreground">Allow session</Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Decline"
              onPress={handleAction}
              className="min-h-[40px] items-center justify-center rounded-full bg-grouped-card px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-medium text-[14px] text-foreground">Decline</Text>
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
                    <Text className="text-xs text-foreground-muted">Recommended</Text>
                  ) : null}
                </Pressable>
              );
            })}
          </View>
          <View className="flex-row items-center gap-2 pt-1">
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Submit answers"
              onPress={handleAction}
              className="min-h-[42px] items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-semibold text-[14px] text-primary-foreground">
                Submit answers
              </Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Open thread"
              onPress={handleAction}
              className="min-h-[42px] items-center justify-center rounded-full bg-grouped-card px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-medium text-[14px] text-foreground">Open thread</Text>
            </Pressable>
          </View>
        </>
      ) : (
        <>
          <Text className="text-[14px] leading-5 text-foreground-muted">{item.detail}</Text>
          <View className="flex-row items-center gap-2 pt-1">
            <TextInput
              accessibilityLabel="6-digit sign-in code"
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
              accessibilityLabel="Send code securely"
              onPress={handleAction}
              className="min-h-[44px] items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-semibold text-[14px] text-primary-foreground">Send</Text>
            </Pressable>
          </View>
        </>
      )}
    </View>
  );
}

/**
 * GOAT 2 Inbox Tab:
 * Scannable Grouped Inbox by default (machine + kind filter pills, 1-tap inline actions,
 * optional Focus view toggle) with unreachable machines collapsed into 1 compact banner.
 */
export function InboxTabScreen(props: { readonly onOpenAccountMenu: () => void }) {
  const gt = useSafeGT();
  const focused = useIsFocused();
  const tabActivity = use(NativeWorkspaceTabActivityContext);
  const inboxVisible = focused && (tabActivity?.active ?? true);
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const session = useDecisionInboxSessionState();
  const summary = useAtomValue(decisionInbox.summaryAtom);
  const demo = useMobilePreviewDemoState();

  const bottomClearance = museDockBottomClearance({
    bottomInset: insets.bottom,
    showsComposer: false,
  });

  const badgeCount = liveInboxBadgeCount({
    demoEnabled: demo.enabled,
    demoCount: demo.inbox.length,
    summaryCount: summary.count,
  });
  const accountInitial = demo.enabled ? demo.accountName : "G";

  return (
    <View className="flex-1 bg-screen" style={{ paddingTop: insets.top }}>
      {/* Top Bar: left Account button, centered Inbox title + tabular badge, right history button */}
      <View className="flex-row items-center justify-between px-4 pt-2 pb-2">
        <AccountAvatarButton label={accountInitial} onPress={props.onOpenAccountMenu} />
        <View className="flex-row items-center gap-2">
          <Text className="font-goat-semibold text-[17px] text-foreground">{gt("Inbox")}</Text>
          {badgeCount > 0 ? (
            <View
              testID="inbox-header-badge"
              accessibilityLabel={`${badgeCount} pending`}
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
        <GlassSurface style={{ width: 38, height: 38, borderRadius: 19 }}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Decision history")}
            onPress={() => navigation.navigate("SettingsDecisionInbox")}
            className="flex-1 items-center justify-center active:opacity-75"
          >
            <SymbolView name="clock" size={18} tintColorClassName="accent-icon" />
          </Pressable>
        </GlassSurface>
      </View>

      {inboxVisible ? (
        <FocusedInboxContent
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

  const [viewMode, setViewMode] = useState<InboxViewMode>("grouped");
  const [kindFilter, setKindFilter] = useState<InboxKindFilter>("all");
  const [machineFilterId, setMachineFilterId] = useState<EnvironmentId | null>(null);
  const [fleetSheetOpen, setFleetSheetOpen] = useState(false);
  const [unreachableExpanded, setUnreachableExpanded] = useState(false);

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
  const offlineEnvironmentIds = new Set(state.errors.map((err) => String(err.ref.environmentId)));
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
      state.errors.map((err) => ({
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

  const filteredQueue = queue.filter((item) => {
    if (machineFilterId !== null && item.ref.environmentId !== machineFilterId) return false;
    if (kindFilter !== "all" && item.kind !== kindFilter) return false;
    return true;
  });

  // Group secondary items by machine for scannable Grouped Inbox
  const groupedMachineMap = new Map<
    string,
    {
      readonly environmentId: EnvironmentId;
      readonly label: string;
      readonly items: Array<(typeof queue)[number]>;
    }
  >();
  for (const item of filteredQueue) {
    const key = String(item.ref.environmentId);
    const existing = groupedMachineMap.get(key);
    if (existing) {
      existing.items.push(item);
    } else {
      groupedMachineMap.set(key, {
        environmentId: item.ref.environmentId,
        label: resolveMachineLabel(item.ref.environmentId),
        items: [item],
      });
    }
  }
  const groupedByMachine = [...groupedMachineMap.values()];

  const userInput = current?.kind === "user_input" ? current.request : null;
  const partial = state.loadingRefs.length > 0 || state.errors.length > 0;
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
      ? `${props.demo.inbox.length} need you`
      : null
    : partial && queue.length > 0
      ? `${queue.length} loaded`
      : displayCount > 0
        ? `${displayCount} need you`
        : queue.length > 0
          ? `${queue.length} with agents`
          : null;

  const uniqueErrorEnvCount = new Set(
    state.errors.map((entry) => String(entry.ref.environmentId)),
  ).size;
  // Collapse unreachable machines into 1 banner when multiple machines fail or items are waiting;
  // expand automatically only when a single error is the sole item on screen.
  const showUnreachableDetails =
    unreachableExpanded || (queue.length === 0 && state.errors.length === 1);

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
  ];

  const currentMatchesFilters =
    current !== null &&
    (machineFilterId === null || current.ref.environmentId === machineFilterId) &&
    (kindFilter === "all" || current.kind === kindFilter);

  const onlineMachineCount = computeFleetCounts(fleetMachines).online;
  const activeMachineLabel =
    machineFilterId !== null ? resolveMachineLabel(machineFilterId) : null;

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
                        "min-h-[28px] items-center justify-center rounded-full px-3 py-1",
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
              contentContainerStyle={{ gap: 8 }}
              style={{ flexGrow: 0 }}
            >
              {fleetMachines.length > 0 ? (
                <MachinePill
                  compact
                  testID="inbox-machine-pill"
                  machineName={activeMachineLabel}
                  onlineCount={onlineMachineCount}
                  totalCount={fleetMachines.length}
                  needsYouCount={queue.length}
                  active={machineFilterId !== null}
                  onPress={() => setFleetSheetOpen(true)}
                />
              ) : null}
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
                        "min-h-[34px] flex-row items-center gap-1.5 rounded-full border px-3 py-1 active:opacity-80",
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

          {props.demo.enabled ? (
            props.demo.inbox.map((item) => (
              <DemoInboxCard
                key={item.id}
                item={item}
                onAction={dismissMobileDemoInboxItem}
              />
            ))
          ) : (
            <>
              {/* Non-blocking loading skeleton (first load) or inline syncing strip */}
              {state.loadingRefs.length > 0 ? (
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
                  Checking this decision before you answer.
                </Text>
              ) : null}

              {unlistedApprovals > 0 ? (
                <Text className="text-sm text-foreground-muted">
                  {unlistedApprovalsNotice(unlistedApprovals)}
                </Text>
              ) : null}

              {/* Collapsed 1-banner summary for unreachable machines */}
              {state.errors.length > 0 ? (
                <View
                  testID="inbox-unreachable-banner"
                  className="gap-3 rounded-[20px] border border-border bg-card p-3.5"
                >
                  <Pressable
                    testID="inbox-unreachable-toggle"
                    accessibilityRole="button"
                    accessibilityState={{ expanded: showUnreachableDetails }}
                    onPress={() => setUnreachableExpanded((expanded) => !expanded)}
                    className="flex-row items-center justify-between gap-2 active:opacity-80"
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
                        Some machines could not be reached.
                      </Text>
                      {state.errors.map(({ ref, message }) => (
                        <View
                          key={JSON.stringify([ref.environmentId, ref.threadId])}
                          className="gap-2"
                        >
                          <Text className="text-xs text-foreground-muted">{message}</Text>
                          <Button
                            label="Open thread"
                            tone="secondary"
                            onPress={() => selectDetail({ name: "Thread", params: ref })}
                          />
                        </View>
                      ))}
                      <Button label="Retry" tone="secondary" onPress={retry} />
                    </View>
                  ) : null}
                </View>
              ) : null}

              {/* Active item card (1-tap inline actions) */}
              {current && currentMatchesFilters ? (
                <View key={current.id} className="gap-3">
                  <View className="flex-row items-center gap-2 px-1">
                    <View className="size-2 rounded-full bg-attention" />
                    <WorkspaceBotGlyph shape="goat" size={18} />
                    <Text
                      numberOfLines={1}
                      className="min-w-0 flex-1 text-xs font-medium text-foreground-muted"
                    >
                      {thread?.title ?? current.routing.threadTitle ?? "GOAT"} ·{" "}
                      {connection?.environmentLabel ?? String(current.ref.environmentId)}
                    </Text>
                    <Text tabular className="text-xs text-foreground-muted">
                      {position > 0 ? `${position} of ${queue.length}` : "Checking…"}
                    </Text>
                  </View>

                  {parentTitle ? (
                    <Text className="px-1 text-xs text-foreground-muted">
                      Asked by an agent in {parentTitle}
                    </Text>
                  ) : null}

                  {current.routing.routedTo === "parent" ? (
                    <Text className="px-1 text-sm text-foreground-muted">
                      {parentTitle ?? "Its parent agent"} is handling this first. You can still
                      answer.
                    </Text>
                  ) : null}

                  {current.routing.escalation ? (
                    <Text className="px-1 text-sm text-foreground-muted">
                      Handed to you by {current.routing.escalation.by}:{" "}
                      {current.routing.escalation.reason}
                    </Text>
                  ) : null}

                  {current.kind === "handoff" ? (
                    <HumanHandoffCard
                      environmentId={current.ref.environmentId}
                      handoff={current.handoff}
                      inherited={false}
                      offline={paused}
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
                          This connection cannot answer decisions.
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
                        Answer to continue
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
                            placeholder="Or type a custom answer"
                            onChangeText={(value) =>
                              onChangeCustomAnswer(userInput.requestId, question.id, value)
                            }
                            className="min-h-[54px] rounded-2xl border border-input-border bg-input px-3.5 py-3 font-sans text-base text-foreground"
                          />
                        )}
                      />
                      <Button
                        label={responding ? "Waiting for thread update…" : "Submit answers"}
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
                          This connection cannot submit answers.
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
                      <Button label="Next" tone="secondary" disabled={responding} onPress={skip} />
                    ) : null}
                    <Button
                      label="Open thread"
                      tone="secondary"
                      onPress={() => selectDetail({ name: "Thread", params: current.ref })}
                    />
                  </View>

                  <Text className="px-1 text-xs text-foreground-muted">
                    To answer with attachments, open the thread.
                  </Text>
                </View>
              ) : filteredQueue.length === 0 && queue.length > 0 ? (
                <View className="rounded-[20px] border border-border bg-card p-5">
                  <Text className="font-goat-semibold text-[15px] text-foreground">
                    {gt("No matching requests")}
                  </Text>
                  <Text className="mt-1 text-sm text-foreground-muted">
                    {gt("Clear the machine or type filter to see all pending requests.")}
                  </Text>
                </View>
              ) : null}

              {/* Grouped Queue overview (default Grouped Inbox view when > 1 item) */}
              {viewMode === "grouped" && groupedByMachine.length > 0 && filteredQueue.length > 1 ? (
                <View testID="inbox-grouped-list" className="gap-3 pt-1">
                  <Text className="px-1 font-goat-medium text-xs text-foreground-muted">
                    {gt("Up next by machine")}
                  </Text>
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
                        const title =
                          item.kind === "approval"
                            ? item.request.appName ?? item.request.detail ?? gt("Approval needed")
                            : item.kind === "user_input"
                              ? item.request.questions[0]?.question ?? gt("Question waiting")
                              : item.kind === "decision"
                                ? item.decision.title
                                : item.handoff.title;
                        const kindLabel =
                          item.kind === "approval"
                            ? gt("Approval")
                            : item.kind === "user_input"
                              ? gt("Question")
                              : item.kind === "decision"
                                ? gt("Decision")
                                : gt("Handoff");
                        return (
                          <View
                            key={item.id}
                            className={cn(
                              "flex-row items-center justify-between gap-3 px-4 py-3",
                              index > 0 ? "border-t border-border-subtle" : undefined,
                            )}
                          >
                            <View className="min-w-0 flex-1 gap-0.5">
                              <Text
                                numberOfLines={1}
                                className="font-goat-medium text-sm text-foreground"
                              >
                                {title}
                              </Text>
                              <Text numberOfLines={1} className="text-xs text-foreground-muted">
                                {kindLabel} · {item.routing.threadTitle ?? "GOAT"}
                              </Text>
                            </View>
                            <Pressable
                              accessibilityRole="button"
                              accessibilityLabel={gt("Open {title}", { title })}
                              onPress={() => selectDetail({ name: "Thread", params: item.ref })}
                              className="min-h-[34px] items-center justify-center rounded-full border border-border bg-grouped-card px-3 py-1 active:opacity-80"
                            >
                              <Text className="font-goat-medium text-xs text-foreground">
                                {gt("Open")}
                              </Text>
                            </Pressable>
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
        onSelectMachine={(environmentId) => {
          setMachineFilterId(environmentId);
          selectFleetMachine(environmentId);
        }}
        onTogglePin={togglePinFleetMachine}
        onPairMachine={() => openSettings(navigation, "SettingsEnvironmentNew")}
      />
    </KeyboardAvoidingView>
  );
}
