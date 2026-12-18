import { persistenceEnabled } from "@goat2/client/persistence";
import { useAtomValue } from "@effect/atom-react";
import { useQueuedMessageWaitReason } from "../../state/threadOutboxWaitReasons";
import {
  retryQueuedMessage,
  UPLOAD_RETRY_EXHAUSTED_REASON,
} from "../../state/threadOutboxRetryRequests";
import { resolveThreadListRowStatus } from "@goat2/client-runtime/state/thread-list-priority";
import { ThreadRowMenu } from "./thread-row-menu";
import { isRemoteMachineThread } from "../fleet/threadMachine";
import { usePendingDraftBranch } from "./use-pending-draft-branch";
import { copyThreadShell } from "../../lib/copyThreadReference";
import * as Dialog from "../../components/ui/Dialog";
import type { ThreadRowProviderInstance } from "./thread-provider-instance";
import {
  THREAD_LIST_V2_MONO_FONT as MONO_FONT,
  THREAD_LIST_V2_ROW_CONTENT_CLASS_NAME,
  THREAD_LIST_V2_ROW_DIVIDERS,
  selectedThreadRowColors,
  getThreadListV2NewBranchMenuTitle,
  getThreadListV2RowAppearance,
} from "./thread-list-v2-row-appearance";
import { RowPressable } from "../../components/ui/RowPressable";
import { CustomSnoozeSheet } from "./CustomSnoozeSheet";
import { appAtomRegistry } from "../../state/atom-registry";
import { threadArrangementOpenAtom } from "../../state/thread-order";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import type { ThreadMoveDestination } from "./threadOrder";
import type { EnvironmentProject, EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentThreadSearchMatch } from "@goat2/client-runtime/state/thread-search";
import {
  resolveThreadWorkingStartedAt,
  threadRuntimeIsActive,
} from "@goat2/client-runtime/state/models";
import { AuthOrchestrationOperateScope, type EnvironmentMachineKind } from "@goat2/contracts";
import { canSnooze, snoozeWakeLabel } from "@goat2/client-runtime/state/thread-settled";
import type { MenuAction } from "@react-native-menu/menu";
import { memo, useCallback, useMemo, useState, useSyncExternalStore, type ComponentProps } from "react";
import {
  remoteThreadCommandsCapability,
  subscribeRemoteThreadCommandsCapability,
} from "@goat2/client/remote-capabilities";
import { Pressable, useWindowDimensions, View } from "react-native";
import type { SwipeableMethods } from "react-native-gesture-handler/ReanimatedSwipeable";
import type { ThreadListProvider } from "../../state/thread-list-environments";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { Menu } from "../../components/ui/Menu";
import { EnvironmentMachineSymbol } from "../../components/EnvironmentMachineSymbol";
import { ProjectFavicon } from "../../components/ProjectFavicon";
import { ProviderIcon, ProviderInstanceIcon } from "../../components/ProviderIcon";
import { useNowAfter } from "../../lib/clock";
import { cn } from "../../lib/cn";
import { relativeTime } from "../../lib/time";
import { useSafeGT } from "../../i18n/safeGT";
import { copyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { useEnvironmentScope, useEnvironmentScopeDenied } from "../../state/session";
import { useVisibleNowMinuteMs } from "../../state/use-visible-minute-clock";
import type { PendingNewTask } from "../../state/use-pending-new-tasks";
import {
  resolveThreadPrBadgeAction,
  type ThreadPrPresentation,
} from "../../state/thread-pr-presentation";
import { useThreadPr } from "../../state/use-thread-pr";
import { useSwipeRowDormant } from "../home/swipe-row-activation";
import { ThreadSwipeable } from "../home/thread-swipe-actions";
import { buildThreadTitleRegenerationMenuItems } from "./thread-title-regeneration-menu";
import { canTurnThreadIntoProject, turnThreadIntoProject } from "./turnThreadIntoProject";
import { threadCanArchive } from "../home/threadArchive";
import {
  resolveThreadListV2SnoozeGateExpiryMs,
  resolveThreadListV2SnoozeMenuSelection,
  resolveThreadListV2SnoozePresets,
  threadHasUnseenCompletion,
  canMarkThreadUnread,
  resolveThreadListV2Status,
  resolveThreadListV2ProviderDrivers,
  resolveThreadListV2SwipeActions,
  type ThreadListV2SnoozePresetSettings,
} from "./threadListV2";
import {
  buildAutoSettleMenuActions,
  CARD_MENU_ACTIONS,
  LEGACY_MENU_ACTIONS,
  MARK_UNREAD_MENU_ACTION,
  SLIM_MENU_ACTIONS,
  SNOOZED_MENU_ACTIONS,
} from "./thread-list-v2-menu-actions";
import { useThreadRowFork } from "./useForkThread";
import { liftedThreadListV2Status, type LaunchLift } from "./threadListV2LaunchFold";
import { QueuedMessageIcon } from "./queued-message-icon";
import { shouldRecedeThreadRow } from "./thread-row-emphasis";
import { ThreadSearchMatchExcerpt } from "./thread-search-match";
import { ThreadListV2Duration } from "./thread-list-pane-clock";
import { useThreadListRowVisible } from "./thread-list-row-visibility";
import { resolveThreadListV2RelativeTimeTimestamp } from "./threadListV2ListItems";
import {
  STATUS_LABEL_BY_STATUS,
  ThreadListV2RowOrigin,
  ThreadListV2WorkingSpinner,
  ThreadListV2WorktreeGlyph,
} from "./thread-list-v2-row-meta";
import { threadListV2RowAccessibilityLabel } from "./thread-list-v2-label";
import { providerInstanceNameLabel } from "../../lib/modelOptions";
import { ThreadListV2SectionDivider } from "./thread-list-v2-section";
export { ThreadListV2Section, ThreadListV2SectionDivider } from "./thread-list-v2-section";
import { PullRequestGlyph } from "../pull-requests/pullRequestGlyphs";
import { pullRequestStatus } from "../pull-requests/pullRequestStatus";

export {
  ThreadListV2WorkingShelfHeader,
  ThreadListV2SnoozedShelfHeader,
  ThreadListV2SettledShelfHeader,
} from "./thread-list-v2-shelf-header";

const TRIAGE_MENU_ACTION_IDS = new Set(["settle", "snooze", "unsettle", "unsnooze"]);

const PENDING_TASK_MENU_ACTIONS: MenuAction[] = [
  { id: "delete", title: "Delete", image: "trash", attributes: { destructive: true } },
];

const DRAFT_TASK_MENU_ACTIONS: MenuAction[] = [
  { id: "delete", title: "Discard", image: "trash", attributes: { destructive: true } },
];

export const ThreadListV2PendingRow = memo(function ThreadListV2PendingRow(props: {
  readonly pendingTask: PendingNewTask;
  readonly selected?: boolean;
  readonly project: EnvironmentProject | null;
  readonly projectTitle?: string;
  readonly environmentLabel: string | null;
  readonly environmentHue?: string | undefined;
  readonly environmentMachine?: EnvironmentMachineKind;
  readonly pane?: "screen" | "sidebar";
  readonly showPendingDivider: boolean;
  readonly showTrailingDivider?: boolean;
  readonly onSelectPendingTask: (pendingTask: PendingNewTask) => void;
  readonly onDeletePendingTask: (pendingTask: PendingNewTask) => void;
  readonly fullSwipeWidth?: number;
  readonly onSwipeableWillOpen: (methods: SwipeableMethods) => void;
  readonly onSwipeableClose: (methods: SwipeableMethods) => void;
  readonly activationKey?: string;
  readonly simultaneousSwipeGesture?: ComponentProps<typeof ThreadSwipeable>["simultaneousWith"];
}) {
  const { pendingTask, onSelectPendingTask, onDeletePendingTask } = props;
  const { width: windowWidth } = useWindowDimensions();
  const dormant = useSwipeRowDormant(props.activationKey);
  const theme = useUniwindTheme();
  const gt = useSafeGT();
  const sidebarPane = props.pane === "sidebar";
  const rowAppearance = getThreadListV2RowAppearance(theme, sidebarPane, props.selected ?? false);
  const isDraft = pendingTask.kind === "draft";
  const waitReason = useQueuedMessageWaitReason(
    pendingTask.kind === "pending" ? pendingTask.message.messageId : undefined,
  );
  const uploadFailed = waitReason === UPLOAD_RETRY_EXHAUSTED_REASON;
  const deleteLabel = isDraft ? gt("Discard") : gt("Delete");
  const handleDelete = useCallback(
    () => onDeletePendingTask(pendingTask),
    [onDeletePendingTask, pendingTask],
  );
  const deleteAction = useMemo(
    () => ({
      accessibilityLabel: isDraft
        ? gt("Discard {title}", { title: pendingTask.title })
        : gt("Delete {title}", { title: pendingTask.title }),
      destructive: true,
      icon: "trash" as const,
      label: deleteLabel,
      onPress: handleDelete,
    }),
    [deleteLabel, gt, handleDelete, isDraft, pendingTask.title],
  );
  const projectTitle = props.projectTitle ?? props.project?.title ?? pendingTask.projectTitle ?? "";
  const branch = usePendingDraftBranch(pendingTask, props.project);
  const handleMenuAction = useCallback(
    ({ nativeEvent }: { readonly nativeEvent: { readonly event: string } }) => {
      if (nativeEvent.event === "delete") onDeletePendingTask(pendingTask);
    },
    [onDeletePendingTask, pendingTask],
  );

  const rowContent = (
    <>
      <View className="flex-row items-center gap-1.5">
        <Text
          className={cn(
            "min-w-0 flex-1 text-base font-goat-medium text-foreground",
            sidebarPane && "text-drawer-foreground",
          )}
          numberOfLines={1}
        >
          {pendingTask.title}
        </Text>
        {isDraft ? (
          <View className="flex-row items-center gap-1">
            <SymbolView
              name="square.and.pencil"
              size={10}
              tintColorClassName="accent-adaptive-amber-700-300"
              type="monochrome"
            />
            <Text className="text-xs text-adaptive-amber-700-300">{gt("Draft")}</Text>
          </View>
        ) : (
          <Text
            className={cn(
              "max-w-[45%] shrink text-xs text-foreground-tertiary",
              sidebarPane && "text-drawer-foreground-muted",
            )}
            numberOfLines={1}
          >
            {uploadFailed ? gt("Upload failed") : gt("Sends on reconnect")}
          </Text>
        )}
      </View>
      {projectTitle || branch || props.environmentLabel ? (
        <View className="mt-1 flex-row items-center gap-1">
          {props.project || projectTitle ? (
            <ProjectFavicon
              environmentId={pendingTask.environmentId}
              faviconPath={props.project?.faviconPath}
              projectIcon={props.project?.projectIcon}
              size={15}
              projectTitle={props.project?.title ?? projectTitle}
              workspaceRoot={props.project?.workspaceRoot}
            />
          ) : null}
          <Text
            className={cn(
              "min-w-0 flex-1 text-xs text-foreground-muted",
              sidebarPane && "text-drawer-foreground-muted",
            )}
            numberOfLines={1}
          >
            {projectTitle}
            {projectTitle && (branch || props.environmentLabel) ? " · " : null}
            {branch ? (
              <Text
                className={cn(
                  "text-xs text-foreground-muted",
                  sidebarPane && "text-drawer-foreground-muted",
                )}
                style={{ fontFamily: MONO_FONT }}
              >
                {branch}
              </Text>
            ) : null}
            {branch && props.environmentLabel ? " · " : null}
            {props.environmentLabel ? (
              <Text
                className={cn(
                  "text-xs text-foreground-tertiary",
                  sidebarPane && "text-drawer-foreground-muted",
                )}
              >
                {props.environmentLabel}
              </Text>
            ) : null}
          </Text>
          {props.environmentLabel && props.environmentMachine ? (
            <EnvironmentMachineSymbol
              kind={props.environmentMachine}
              size={11}
              tintColorClassName={
                props.environmentHue ??
                (sidebarPane ? "accent-drawer-foreground-muted" : "accent-foreground-tertiary")
              }
            />
          ) : null}
        </View>
      ) : null}
      {uploadFailed && pendingTask.kind === "pending" ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Retry upload")}
          className="min-h-[44px] android:min-h-[48px] min-w-[44px] android:min-w-[48px] items-center justify-center self-start px-2.5"
          onPress={(event) => {
            event.stopPropagation();
            retryQueuedMessage(pendingTask.message.messageId);
          }}
        >
          <Text className="text-xs text-primary-text">{gt("Retry")}</Text>
        </Pressable>
      ) : null}
    </>
  );

  return (
    <>
      {props.showPendingDivider ? (
        <ThreadListV2SectionDivider label="Unsent" pane={props.pane} />
      ) : null}
      <ThreadSwipeable
        dormant={dormant}
        threadKey={pendingTask.key}
        backgroundColor={rowAppearance.swipeBackgroundColor}
        containerStyle={rowAppearance.swipeContainerStyle}
        enableTrackpadSwipe
        fullSwipeAction="primary"
        fullSwipeWidth={props.fullSwipeWidth ?? windowWidth - 32}
        onDelete={handleDelete}
        onSwipeableClose={props.onSwipeableClose}
        onSwipeableWillOpen={props.onSwipeableWillOpen}
        primaryAction={deleteAction}
        secondaryAction={null}
        resetKey={pendingTask.key}
        simultaneousWith={props.simultaneousSwipeGesture}
        threadTitle={pendingTask.title}
      >
        {() => (
          <Menu
            actions={isDraft ? DRAFT_TASK_MENU_ACTIONS : PENDING_TASK_MENU_ACTIONS}
            onPressAction={handleMenuAction}
            shouldOpenOnLongPress
          >
            <RowPressable
              accessible
              accessibilityHint={
                isDraft
                  ? `Opens the draft in the new task composer. Swipe left to ${deleteLabel.toLowerCase()}.`
                  : `Sends when the environment reconnects. Opens the task for editing. Swipe left to ${deleteLabel.toLowerCase()}.`
              }
              accessibilityLabel={pendingTask.title}
              accessibilityRole="button"
              accessibilityState={{ selected: props.selected ?? false }}
              key={pendingTask.key}
              className={rowAppearance.className}
              interactionClassName={rowAppearance.interactionClassName}
              interactionOpacity={rowAppearance.interactionOpacity}
              onPress={() => onSelectPendingTask(pendingTask)}
              onAccessibilityTap={() => onSelectPendingTask(pendingTask)}
              onAccessibilityAction={(event) => {
                if (event.nativeEvent.actionName === "activate") onSelectPendingTask(pendingTask);
              }}
              style={rowAppearance.cardStyle}
            >
              {sidebarPane ? (
                rowContent
              ) : (
                <View>
                  <View className={THREAD_LIST_V2_ROW_CONTENT_CLASS_NAME}>{rowContent}</View>
                  {THREAD_LIST_V2_ROW_DIVIDERS && props.showTrailingDivider !== false ? (
                    <View className="ml-5 h-px bg-border-subtle" />
                  ) : null}
                </View>
              )}
            </RowPressable>
          </Menu>
        )}
      </ThreadSwipeable>
    </>
  );
});

export const ThreadListV2Row = memo(function ThreadListV2Row(props: {
  readonly thread: EnvironmentThreadShell;
  readonly variant: "card" | "slim";
  readonly depth?: number;
  readonly hasQueuedMessages?: boolean;
  readonly snoozed?: boolean;
  readonly pinned?: boolean;
  readonly wokeAt: string | null;
  /** The most urgent state folded under this row: a request reads as the row's own. */
  readonly lift?: LaunchLift | null;
  readonly snoozeWakeLabelText?: string;
  readonly timeLabel: string;
  readonly snoozePresetMinute: string;
  readonly project: EnvironmentProject | null;
  readonly providers: ReadonlyArray<ThreadListProvider> | undefined;
  readonly providerInstance: ThreadRowProviderInstance | null;
  readonly environmentLabel: string | null;
  readonly environmentHue?: string | undefined;
  readonly environmentMachine?: EnvironmentMachineKind;
  readonly pane?: "screen" | "sidebar";
  readonly showTrailingDivider?: boolean;
  readonly selected?: boolean;
  readonly fullSwipeWidth?: number;
  readonly onSelectThread: (thread: EnvironmentThreadShell) => void;
  readonly onOpenThreadPullRequests: (
    thread: EnvironmentThreadShell,
    pr: ThreadPrPresentation,
  ) => void;
  readonly onDeleteThread: (thread: EnvironmentThreadShell) => void;
  readonly onNewThreadOnBranch: (thread: EnvironmentThreadShell) => void;
  readonly onRenameThread: (thread: EnvironmentThreadShell) => void;
  readonly onRegenerateThreadTitle: (thread: EnvironmentThreadShell) => void;
  readonly onMarkThreadUnread: (thread: EnvironmentThreadShell) => void;
  readonly onSettleThread: (thread: EnvironmentThreadShell) => Promise<boolean>;
  readonly onSnoozeThread: (thread: EnvironmentThreadShell, snoozedUntil: string) => void;
  readonly onUnsnoozeThread: (thread: EnvironmentThreadShell) => void;
  readonly onUnsettleThread: (thread: EnvironmentThreadShell) => void;
  readonly onArchiveThread: (thread: EnvironmentThreadShell) => void;
  readonly onPinThread: (thread: EnvironmentThreadShell) => void;
  readonly onUnpinThread: (thread: EnvironmentThreadShell) => void;
  readonly onSetThreadAutoSettle: (thread: EnvironmentThreadShell, enabled: boolean) => void;
  readonly settlementSupported: boolean;
  readonly snoozeSupported: boolean;
  readonly snoozePresets: ThreadListV2SnoozePresetSettings;
  readonly pinningSupported: boolean;
  readonly autoSettleOptOutSupported: boolean;
  readonly titleRegenerationSupported: boolean;
  readonly forkWorkspaceSupported: boolean;
  readonly reorderSupported?: boolean;
  readonly onMoveThread?: (
    thread: EnvironmentThreadShell,
    direction: ThreadMoveDestination,
  ) => void;
  readonly canMoveUp?: boolean;
  readonly canMoveDown?: boolean;
  readonly onSwipeableWillOpen: (methods: SwipeableMethods) => void;
  readonly onSwipeableClose: (methods: SwipeableMethods) => void;
  readonly activationKey?: string;
  readonly searchMatch?: EnvironmentThreadSearchMatch;
  readonly searchQuery?: string;
  readonly simultaneousSwipeGesture?: ComponentProps<typeof ThreadSwipeable>["simultaneousWith"];
}) {
  const { width: windowWidth } = useWindowDimensions();
  const {
    thread,
    variant,
    onSelectThread,
    onOpenThreadPullRequests,
    onDeleteThread,
    onRenameThread,
    onRegenerateThreadTitle,
    onMarkThreadUnread,
    onNewThreadOnBranch,
    onSettleThread,
    onSnoozeThread,
    onUnsnoozeThread,
    onUnsettleThread,
    onArchiveThread,
    onPinThread,
    onUnpinThread,
    onSetThreadAutoSettle,
    onMoveThread,
  } = props;
  const gt = useSafeGT();
  const snoozedRow = props.snoozed === true;
  const pinnedRow = props.pinned === true;
  const dormant = useSwipeRowDormant(props.activationKey);

  const selectThread = () => onSelectThread(thread);
  const { providerDrivers, providerIconUrl } = useMemo(() => {
    const provider = props.providers?.find(
      (candidate) =>
        candidate.instanceId ===
        (thread.runtime?.providerInstanceId ?? thread.modelSelection.instanceId),
    );
    return {
      providerDrivers: resolveThreadListV2ProviderDrivers(thread, props.providers),
      providerIconUrl: provider?.iconUrl,
    };
  }, [thread, props.providers]);

  const providerInstance = props.providerInstance;
  const providerNameLabel = providerInstance
    ? providerInstanceNameLabel({
        provider: providerInstance.driverKind,
        iconUrl: providerIconUrl,
        displayName: providerInstance.displayName,
        showBadge: providerInstance.showBadge,
      })
    : null;
  const pr = useThreadPr(thread);
  const prBadgeLabel = pr ? resolveThreadPrBadgeAction(pr).accessibilityLabel : null;
  const handleOpenPullRequests = useCallback(() => {
    if (pr) onOpenThreadPullRequests(thread, pr);
  }, [onOpenThreadPullRequests, pr, thread]);

  const theme = useUniwindTheme();
  const sidebarPane = props.pane === "sidebar";
  const selected = props.selected === true;
  const rowAppearance = getThreadListV2RowAppearance(theme, sidebarPane, selected);

  const rawStatus = resolveThreadListV2Status(thread);
  const status = liftedThreadListV2Status(resolveThreadListRowStatus(thread), props.lift);
  const isUnread =
    status === "ready" && (threadHasUnseenCompletion(thread) || props.lift === "unseen");
  const markableUnread = canMarkThreadUnread(thread) && threadCanArchive(thread.runtime);
  const workingLabel = STATUS_LABEL_BY_STATUS[status];
  const remoteThread = isRemoteMachineThread(thread);
  const showsWoke = status === "ready" && props.wokeAt !== null;
  // A finished row carries no status word; unread shows only as the title's weight (INV-08).
  const statusLabel =
    status === "working" && workingLabel !== undefined && thread.goal?.status === "active"
      ? { ...workingLabel, label: "Goal" }
      : workingLabel;
  const recede = shouldRecedeThreadRow({ status, selected });
  const pendingSync = useAtomValue(
    threadEnvironment.pendingSyncAtom(thread.environmentId),
    (threads) => threads.has(thread.id),
  );
  const isExpandedChild = (props.depth ?? 0) > 0;
  const rowVisible = useThreadListRowVisible();
  const snoozedUntil = thread.snoozedUntil;
  const childShowsRelativeTime =
    isExpandedChild && !pendingSync && !snoozedRow && (variant === "slim" || (!showsWoke && !statusLabel));
  const childShowsSnoozeWakeLabel =
    isExpandedChild && !pendingSync && snoozedRow && snoozedUntil != null;
  // Subscribe to the shared minute clock ONLY when an expanded launch child row is in the viewport.
  const childNowMinuteMs = useVisibleNowMinuteMs(
    isExpandedChild &&
      rowVisible &&
      !pendingSync &&
      (childShowsRelativeTime || childShowsSnoozeWakeLabel || props.snoozeSupported),
  );
  const effectiveSnoozeWakeLabelText =
    childShowsSnoozeWakeLabel && snoozedUntil != null
      ? snoozeWakeLabel(snoozedUntil, { now: new Date(childNowMinuteMs).toISOString() })
      : props.snoozeWakeLabelText;
  const isRegeneratingTitle = thread.titleRegeneration != null;
  const timeLabel = pendingSync
    ? "Waiting to sync"
    : childShowsRelativeTime
      ? relativeTime(
          resolveThreadListV2RelativeTimeTimestamp({
            thread,
            variant,
            snoozed: snoozedRow,
          }),
          childNowMinuteMs,
        )
      : props.timeLabel;
  const persistent = persistenceEnabled(thread.modelSelection);
  const paused = persistent && !!thread.persistencePausedRunId && !thread.runtime?.activeRunId;
  const persistenceIcon = persistent ? (
    <SymbolView
      name={paused ? "pause" : "repeat"}
      size={14}
      tintColorClassName={rowAppearance.mutedIconTintClassName}
      type="monochrome"
    />
  ) : null;
  const baseLabel = threadListV2RowAccessibilityLabel({
    thread,
    hasQueuedMessages: props.hasQueuedMessages,
    isRegeneratingTitle,
    providerName: providerNameLabel,
    statusLabel: showsWoke
      ? "Woke"
      : (statusLabel?.label ??
        (status === "waiting"
          ? "Waiting"
          : status === "working"
            ? "Working"
            : isUnread
              ? "Unread"
              : undefined)),
    timeLabel: !pendingSync && snoozedRow ? (effectiveSnoozeWakeLabelText ?? timeLabel) : timeLabel,
  });

  const rowAccessibilityLabel = persistent
    ? [baseLabel, gt("Persistence mode"), paused ? gt("Paused") : gt("On")].join(", ")
    : baseLabel;
  const visitThread = useAtomCommand(threadEnvironment.visit, { reportFailure: false });
  const markRemoteRead = useAtomCommand(threadEnvironment.visit, "Mark thread as read");
  const stopRemoteThread = useAtomCommand(threadEnvironment.interruptTurn, "Stop thread");
  const handleAcknowledgeWoke = useCallback(() => {
    if (props.wokeAt === null) return;
    const visit = remoteThread ? markRemoteRead : visitThread;
    void visit({
      environmentId: thread.environmentId,
      input: { threadId: thread.id, visitedAt: props.wokeAt },
    });
  }, [markRemoteRead, props.wokeAt, remoteThread, thread.environmentId, thread.id, visitThread]);
  const handleMarkRemoteRead = useCallback(() => {
    const nowIso = new Date().toISOString();
    const visitedAt =
      props.wokeAt !== null && Date.parse(props.wokeAt) > Date.parse(nowIso)
        ? props.wokeAt
        : nowIso;
    void markRemoteRead({
      environmentId: thread.environmentId,
      input: { threadId: thread.id, visitedAt },
    });
  }, [markRemoteRead, props.wokeAt, thread.environmentId, thread.id]);
  const handleStopRemote = useCallback(() => {
    void stopRemoteThread({
      environmentId: thread.environmentId,
      input: { threadId: thread.id },
    });
  }, [stopRemoteThread, thread.environmentId, thread.id]);
  const handleNoopDelete = useCallback(() => undefined, []);
  // VoiceOver cannot focus buttons inside the accessible row.
  const rowAccessibilityActions = useMemo(
    () => [
      ...(prBadgeLabel ? [{ name: "openPullRequests", label: prBadgeLabel }] : []),
      ...(showsWoke ? [{ name: "dismissWoke", label: gt("Dismiss Woke notification") }] : []),
    ],
    [gt, prBadgeLabel, showsWoke],
  );

  const handleDelete = useCallback(() => onDeleteThread(thread), [onDeleteThread, thread]);
  const handleRename = useCallback(() => onRenameThread(thread), [onRenameThread, thread]);
  const canOperateThread = useEnvironmentScope(thread.environmentId, AuthOrchestrationOperateScope);
  const canStopRemote = remoteThread && canOperateThread && threadRuntimeIsActive(thread.runtime);
  const canMarkRemoteRead = remoteThread && canOperateThread && (isUnread || showsWoke);
  // A thread on another machine: the paired host forwards pin, settle and rename to that machine when its status says
  // so (host_status.remoteThreadCommands), over Pen 2 or a hub alike; until then they stay off the menu.
  const remoteThreadCommands = useSyncExternalStore(
    subscribeRemoteThreadCommandsCapability,
    () => remoteThreadCommandsCapability(thread.environmentId),
    () => false,
  );
  const canForwardRemote = remoteThread && canOperateThread && remoteThreadCommands;
  // Until the host answers, only settle, snooze and their undo are offered: they can queue.
  const triageOnly =
    !useEnvironmentScopeDenied(thread.environmentId, AuthOrchestrationOperateScope) &&
    !canOperateThread;
  const handleRegenerateTitle = useCallback(
    () => onRegenerateThreadTitle(thread),
    [onRegenerateThreadTitle, thread],
  );
  const handleSettle = useCallback(() => onSettleThread(thread), [onSettleThread, thread]);
  const [customSnoozeOpen, setCustomSnoozeOpen] = useState(false);
  // Recycling changes identity without remounting; clear local UI directly because equality may skip the render closure.
  const rowIdentity = `${thread.environmentId}:${thread.id}`;
  const [boundIdentity, setBoundIdentity] = useState(rowIdentity);
  if (boundIdentity !== rowIdentity) {
    setBoundIdentity(rowIdentity);
    setCustomSnoozeOpen(false);
  }
  const handleSnooze = useCallback(
    (snoozedUntil: string) => onSnoozeThread(thread, snoozedUntil),
    [onSnoozeThread, thread],
  );
  const handleUnsnooze = useCallback(() => onUnsnoozeThread(thread), [onUnsnoozeThread, thread]);
  const handleUnsettle = useCallback(() => onUnsettleThread(thread), [onUnsettleThread, thread]);
  const handlePin = useCallback(() => onPinThread(thread), [onPinThread, thread]);
  const handleUnpin = useCallback(() => onUnpinThread(thread), [onUnpinThread, thread]);
  const handleSetAutoSettle = useCallback(
    (enabled: boolean) => onSetThreadAutoSettle(thread, enabled),
    [onSetThreadAutoSettle, thread],
  );
  const handleMoveUp = useCallback(() => onMoveThread?.(thread, "up"), [onMoveThread, thread]);
  const handleMoveDown = useCallback(() => onMoveThread?.(thread, "down"), [onMoveThread, thread]);
  const handleArchive = useCallback(() => onArchiveThread(thread), [onArchiveThread, thread]);

  // A settled thread lifted into Priority shows as a card but still un-settles.
  const canUnsettle =
    variant === "slim" || (props.settlementSupported && thread.settledOverride === "settled");
  // The gate's only time-dependent edge is the queued-turn grace window, so its
  // expiry is known without a clock: evaluate at the message's own timestamp.
  // A gate held by runtime status has no expiry, and no clock tick opens it.
  const snoozeGateExpiryMs = props.snoozeSupported
    ? resolveThreadListV2SnoozeGateExpiryMs(thread, { now: thread.latestUserMessageAt ?? "" })
    : null;
  // The window is inclusive, so wake just past it.
  const snoozeGateNowMs = useNowAfter(snoozeGateExpiryMs === null ? null : snoozeGateExpiryMs + 1);
  const snoozeGateNow = new Date(snoozeGateNowMs).toISOString();
  const swipeActions = resolveThreadListV2SwipeActions({
    variant,
    settled: thread.settledOverride === "settled",
    settlementSupported: props.settlementSupported,
    snoozeSupported: props.snoozeSupported,
    snoozable: canSnooze(thread, { now: snoozeGateNow }),
    snoozed: snoozedRow,
  });
  const effectiveSnoozePresetMinute = isExpandedChild
    ? String(childNowMinuteMs)
    : props.snoozePresetMinute;
  const snoozePresets = useMemo(
    // oxlint-disable-next-line react/purity -- The memo recomputes on the snoozePresetMinute tick, so preset times refresh every minute.
    () => resolveThreadListV2SnoozePresets(swipeActions.secondary, new Date(), props.snoozePresets),
    // oxlint-disable-next-line react/memo-dependencies -- The minute tick refreshes relative snooze times while the row remains mounted.
    [effectiveSnoozePresetMinute, props.snoozePresets, swipeActions.secondary],
  );
  const snoozePresetActions = useMemo<MenuAction[]>(
    () => [
      ...snoozePresets.map((preset) => ({
        id: `snooze:${preset.id}`,
        title: preset.label,
        subtitle: preset.whenLabel,
      })),
      { id: "snooze:custom", title: gt("Custom…") },
    ],
    [gt, snoozePresets],
  );
  const arrangementMenuItems = useMemo<MenuAction[]>(
    () => [
      ...(props.reorderSupported === true
        ? [
            { id: "arrange", title: gt("Arrange threads…"), image: "line.3.horizontal" },
            {
              id: "move-up",
              title: gt("Move up"),
              image: "arrow.up",
              attributes: { disabled: props.canMoveUp !== true },
            } satisfies MenuAction,
            {
              id: "move-down",
              title: gt("Move down"),
              image: "arrow.down",
              attributes: { disabled: props.canMoveDown !== true },
            } satisfies MenuAction,
          ]
        : []),
      ...(props.pinningSupported
        ? [
            thread.pinnedAt != null
              ? { id: "unpin", title: gt("Unpin"), image: "pin.slash" }
              : { id: "pin", title: gt("Pin"), image: "pin" },
          ]
        : []),
    ],
    [
      gt,
      props.canMoveDown,
      props.canMoveUp,
      props.reorderSupported,
      props.pinningSupported,
      thread.pinnedAt,
    ],
  );
  const autoSettleMenuItems = useMemo<MenuAction[]>(
    () => buildAutoSettleMenuActions(props.autoSettleOptOutSupported, thread.autoSettleDisabledAt),
    [props.autoSettleOptOutSupported, thread.autoSettleDisabledAt],
  );
  const { menuActions: forkMenuActions, handleMenuEvent: handleForkMenuEvent } = useThreadRowFork({
    ...props,
    canOperateThread,
  });
  const canTurnIntoProject = canTurnThreadIntoProject(thread);
  const titleMenuItems = useMemo<MenuAction[]>(
    () => [
      { id: "rename", title: gt("Rename"), image: "square.and.pencil" },
      ...buildThreadTitleRegenerationMenuItems({
        supported: props.titleRegenerationSupported,
        isRegenerating: isRegeneratingTitle,
      }),
      ...(markableUnread ? [MARK_UNREAD_MENU_ACTION] : []),
      ...(canTurnIntoProject
        ? [
            {
              id: "turn-into-project",
              title: gt("Turn into project"),
              image: "folder.badge.plus",
              attributes: { disabled: !threadCanArchive(thread.runtime) },
            } satisfies MenuAction,
          ]
        : []),
    ],
    [
      canTurnIntoProject,
      gt,
      markableUnread,
      props.titleRegenerationSupported,
      thread.runtime,
      isRegeneratingTitle,
    ],
  );
  const snoozableCardMenuActions = useMemo<MenuAction[]>(
    () => [
      { id: "settle", title: gt("Settle"), image: "checkmark" },
      {
        id: "snooze",
        title: gt("Snooze"),
        image: "clock",
        subactions: snoozePresetActions,
      },
      ...arrangementMenuItems,
      ...titleMenuItems,
      ...autoSettleMenuItems,
      LEGACY_MENU_ACTIONS[0]!,
      { id: "delete", title: gt("Delete"), image: "trash", attributes: { destructive: true } },
    ],
    [arrangementMenuItems, autoSettleMenuItems, gt, snoozePresetActions, titleMenuItems],
  );
  const cardMenuActions = useMemo<MenuAction[]>(
    () => [
      CARD_MENU_ACTIONS[0]!,
      ...arrangementMenuItems,
      ...titleMenuItems,
      ...autoSettleMenuItems,
      LEGACY_MENU_ACTIONS[0]!,
      ...CARD_MENU_ACTIONS.slice(1),
    ],
    [arrangementMenuItems, autoSettleMenuItems, titleMenuItems],
  );
  const slimMenuActions = useMemo<MenuAction[]>(
    () => [
      SLIM_MENU_ACTIONS[0]!,
      ...arrangementMenuItems.filter(
        (action) => action.id !== "move-up" && action.id !== "move-down",
      ),
      ...titleMenuItems,
      ...autoSettleMenuItems,
      LEGACY_MENU_ACTIONS[0]!,
      SLIM_MENU_ACTIONS[1]!,
    ],
    [arrangementMenuItems, autoSettleMenuItems, titleMenuItems],
  );
  const snoozedMenuActions = useMemo<MenuAction[]>(
    () => [
      SNOOZED_MENU_ACTIONS[0]!,
      ...titleMenuItems,
      ...autoSettleMenuItems,
      LEGACY_MENU_ACTIONS[0]!,
      SNOOZED_MENU_ACTIONS[1]!,
    ],
    [autoSettleMenuItems, titleMenuItems],
  );
  const legacyMenuActions = useMemo<MenuAction[]>(
    () => [
      LEGACY_MENU_ACTIONS[0]!,
      ...arrangementMenuItems,
      ...titleMenuItems,
      LEGACY_MENU_ACTIONS[1]!,
    ],
    [arrangementMenuItems, titleMenuItems],
  );
  const handleMenuAction = useCallback(
    ({ nativeEvent }: { readonly nativeEvent: { readonly event: string } }) => {
      if (nativeEvent.event === "new-thread-on-branch") onNewThreadOnBranch(thread);
      if (nativeEvent.event === "settle") handleSettle();
      if (nativeEvent.event === "unsettle") handleUnsettle();
      if (nativeEvent.event === "unsnooze") handleUnsnooze();
      if (nativeEvent.event === "pin") handlePin();
      if (nativeEvent.event === "unpin") handleUnpin();
      if (nativeEvent.event === "auto-settle:enabled") handleSetAutoSettle(true);
      if (nativeEvent.event === "auto-settle:disabled") handleSetAutoSettle(false);
      if (nativeEvent.event === "arrange") appAtomRegistry.set(threadArrangementOpenAtom, true);
      if (nativeEvent.event === "move-up") handleMoveUp();
      if (nativeEvent.event === "move-down") handleMoveDown();
      if (nativeEvent.event === "archive") handleArchive();
      if (nativeEvent.event === "rename") handleRename();
      if (nativeEvent.event === "regenerate-title") handleRegenerateTitle();
      if (nativeEvent.event === "mark-unread") onMarkThreadUnread(thread);
      if (nativeEvent.event === "copy-thread") void copyThreadShell(thread);
      if (nativeEvent.event === "turn-into-project") void turnThreadIntoProject(thread);
      if (nativeEvent.event === "copy-thread-id") {
        copyTextWithHaptic(thread.id, { target: "thread-id" });
      }
      if (nativeEvent.event === "stop" && canStopRemote) handleStopRemote();
      if (nativeEvent.event === "mark-read" && canMarkRemoteRead) handleMarkRemoteRead();
      if (nativeEvent.event === "delete") handleDelete();
      if (handleForkMenuEvent(nativeEvent.event)) return;
      if (nativeEvent.event === "snooze:custom") {
        setCustomSnoozeOpen(true);
        return;
      }
      const snoozeSelection = resolveThreadListV2SnoozeMenuSelection({
        event: nativeEvent.event,
        displayedPresets: snoozePresets,
        now: new Date(),
        presets: props.snoozePresets,
      });
      if (snoozeSelection._tag === "selected") {
        handleSnooze(snoozeSelection.preset.snoozedUntil);
      } else if (snoozeSelection._tag === "expired") {
        Dialog.alert(
          "Could not snooze thread",
          "That snooze time has passed. Choose another time.",
        );
      }
    },
    [
      onNewThreadOnBranch,
      onMarkThreadUnread,
      thread,
      handleForkMenuEvent,
      handleArchive,
      handleDelete,
      handleMarkRemoteRead,
      handleRegenerateTitle,
      handleRename,
      handleStopRemote,
      handleMoveDown,
      handleMoveUp,
      handlePin,
      handleSettle,
      handleSnooze,
      handleSetAutoSettle,
      handleUnpin,
      handleUnsettle,
      handleUnsnooze,
      canMarkRemoteRead,
      canStopRemote,
      setCustomSnoozeOpen,
      snoozePresets,
      props.snoozePresets,
    ],
  );
  const primaryAction = useMemo(() => {
    if (remoteThread) {
      if (canStopRemote) {
        return {
          accessibilityLabel: gt("Stop {title}", { title: thread.title }),
          destructive: true,
          icon: "stop.fill" as const,
          label: gt("Stop"),
          onPress: handleStopRemote,
        };
      }
      return {
        accessibilityLabel: gt("Mark {title} as read", { title: thread.title }),
        icon: "checkmark" as const,
        label: gt("Read"),
        onPress: handleMarkRemoteRead,
      };
    }
    if (swipeActions.primary === "archive") {
      return {
        accessibilityLabel: gt("Archive {title}", { title: thread.title }),
        icon: "archivebox" as const,
        label: gt("Archive"),
        onPress: handleArchive,
      };
    }
    if (swipeActions.primary === "unsnooze") {
      return {
        accessibilityLabel: gt("Wake {title} now", { title: thread.title }),
        icon: "clock" as const,
        label: gt("Wake"),
        onPress: handleUnsnooze,
      };
    }
    return swipeActions.primary === "unsettle"
      ? {
          accessibilityLabel: gt("Un-settle {title}", { title: thread.title }),
          icon: "arrow.uturn.backward" as const,
          label: gt("Un-settle"),
          onPress: handleUnsettle,
        }
      : {
          accessibilityLabel: gt("Settle {title}", { title: thread.title }),
          icon: "checkmark" as const,
          label: gt("Settle"),
          onPress: handleSettle,
        };
  }, [
    canStopRemote,
    gt,
    handleArchive,
    handleMarkRemoteRead,
    handleSettle,
    handleStopRemote,
    handleUnsettle,
    handleUnsnooze,
    remoteThread,
    swipeActions.primary,
    thread.title,
  ]);
  const secondaryAction = useMemo(
    () =>
      !remoteThread && swipeActions.secondary === "snooze"
        ? {
            accessibilityLabel: gt("Choose when to snooze {title}", { title: thread.title }),
            icon: "clock" as const,
            label: gt("Snooze"),
            menu: {
              actions: snoozePresetActions,
              onPressAction: handleMenuAction,
              title: gt("Snooze until"),
            },
            onPress: () => undefined,
          }
        : null,
    [gt, handleMenuAction, remoteThread, snoozePresetActions, swipeActions.secondary, thread.title],
  );
  const canSwipe = remoteThread
    ? canStopRemote || canMarkRemoteRead
    : canOperateThread || (triageOnly && TRIAGE_MENU_ACTION_IDS.has(swipeActions.primary));
  const swipeAccessibilityHint = !canSwipe
    ? gt("Opens the thread")
    : secondaryAction === null
      ? gt("Opens the thread. Swipe left to {action}.", {
          action: primaryAction.label.toLowerCase(),
        })
      : gt("Opens the thread. Swipe left for {action} and snooze actions.", {
          action: primaryAction.label.toLowerCase(),
        });

  const mutedClassName = selected
    ? selectedThreadRowColors.mutedForegroundClassName
    : rowAppearance.tertiaryForegroundClassName;
  const lastError =
    variant === "card" && !props.searchMatch && (rawStatus === "failed" || rawStatus === "limited")
      ? thread.runtime?.lastError
      : null;
  const history = variant === "slim" ? thread.source.historyArchive : undefined;
  const hasDetail = Boolean(lastError || props.searchMatch || history !== undefined);
  const metadata = (
    <>
      {props.project ? (
        <ProjectFavicon
          environmentId={thread.environmentId}
          faviconPath={props.project.faviconPath}
          projectIcon={props.project.projectIcon}
          size={15}
          projectTitle={props.project.title}
          workspaceRoot={props.project.workspaceRoot}
        />
      ) : null}
      {props.project || !hasDetail ? (
        <ThreadListV2RowOrigin
          thread={thread}
          project={props.project}
          className={cn(hasDetail ? "max-w-[35%] shrink" : "flex-1", mutedClassName)}
        />
      ) : null}
      {lastError ? (
        <Text
          className={cn(
            "flex-1 text-xs",
            selected
              ? selectedThreadRowColors.mutedForegroundClassName
              : status === "limited"
                ? "text-warning-foreground"
                : "text-danger-foreground",
          )}
          numberOfLines={1}
        >
          {lastError}
        </Text>
      ) : props.searchMatch ? (
        <View className="min-w-0 flex-1">
          <ThreadSearchMatchExcerpt
            sidebar={sidebarPane}
            match={props.searchMatch}
            query={props.searchQuery ?? ""}
            selected={selected}
          />
        </View>
      ) : history !== undefined ? (
        <Text className={cn("min-w-0 flex-1 text-xs", mutedClassName)} numberOfLines={1}>
          {history === "archived" ? "Archived, restores on open" : "Tool history deleted"}
        </Text>
      ) : null}
      <ThreadListV2WorktreeGlyph
        thread={thread}
        tintClassName={
          selected
            ? selectedThreadRowColors.mutedIconTintClassName
            : rowAppearance.tertiaryIconTintClassName
        }
      />
    </>
  );

  const providerMark = providerInstance ? (
    <View className="max-w-[30%] flex-row items-center">
      {providerDrivers.slice(0, -1).map(
        (driver, index) => (
          /* oxlint-disable react/no-array-index-key -- Provider history can repeat a driver; these decorative icons have no local state. */ <View
            key={`${driver}:${index}`}
            className="-mr-1 opacity-30"
          >
            <ProviderIcon provider={driver} size={12} />
          </View>
        ) /* oxlint-enable react/no-array-index-key */,
      )}
      <ProviderInstanceIcon
        iconUrl={providerIconUrl}
        provider={providerInstance.driverKind}
        size={14}
        displayName={providerInstance.displayName}
        accentColor={providerInstance.accentColor}
        showBadge={providerInstance.showBadge}
        surfaceColor={rowAppearance.providerIconSurfaceColor}
      />
      {providerNameLabel ? (
        <Text
          className={cn("ml-1 shrink text-xs", mutedClassName)}
          ellipsizeMode="middle"
          numberOfLines={1}
        >
          {providerNameLabel}
        </Text>
      ) : null}
    </View>
  ) : null;

  const cardContent = (
    <>
      <View className="flex-row items-center gap-2">
        {providerMark}
        <Text
          className={cn(
            "flex-1 text-base",
            !recede && (isUnread ? "font-goat-semibold" : "font-goat-medium"),
            selected
              ? selectedThreadRowColors.foregroundClassName
              : rowAppearance.foregroundClassName,
            isRegeneratingTitle && "opacity-55",
          )}
          numberOfLines={1}
        >
          {thread.title}
        </Text>
        <View className="max-w-[50%] shrink flex-row items-center gap-1.5">
          {persistenceIcon}
          {props.hasQueuedMessages ? <QueuedMessageIcon selected={selected} /> : null}
          {pinnedRow ? (
            <SymbolView
              name="pin"
              size={11}
              tintColorClassName={rowAppearance.mutedIconTintClassName}
              type="monochrome"
            />
          ) : null}
          {showsWoke ? (
            <Pressable
              className="-m-2.5 shrink flex-row items-center gap-1 p-2.5"
              accessibilityRole="button"
              accessibilityLabel="Dismiss Woke notification"
              onPress={handleAcknowledgeWoke}
              onLongPress={() => undefined}
              style={({ pressed }) => ({ opacity: pressed ? 0.6 : 1 })}
            >
              <SymbolView
                name="bell.badge"
                size={13}
                tintColorClassName={
                  selected ? selectedThreadRowColors.iconTintClassName : "accent-warning-foreground"
                }
                type="monochrome"
                weight="semibold"
              />
              <Text
                numberOfLines={1}
                className={cn(
                  "shrink text-xs font-goat-bold",
                  selected
                    ? selectedThreadRowColors.foregroundClassName
                    : "text-warning-foreground",
                )}
              >
                Woke
              </Text>
            </Pressable>
          ) : statusLabel ? (
            <View className="shrink flex-row items-center gap-1">
              <Text
                numberOfLines={1}
                className={cn(
                  "shrink text-xs font-goat-bold",
                  (status === "working" || status === "waiting") && "tabular-nums",
                  selected ? selectedThreadRowColors.foregroundClassName : statusLabel.className,
                )}
              >
                {statusLabel.label}
                {status === "working" || status === "waiting" ? (
                  <ThreadListV2Duration
                    environmentId={thread.environmentId}
                    startedAt={
                      status === "working"
                        ? resolveThreadWorkingStartedAt(thread)
                        : (thread.latestRun?.completedAt ?? null)
                    }
                  />
                ) : null}
              </Text>
              {status === "working" ? (
                <ThreadListV2WorkingSpinner
                  tintClassName={
                    selected
                      ? selectedThreadRowColors.iconTintClassName
                      : statusLabel.iconTintClassName
                  }
                />
              ) : (
                <SymbolView
                  name={statusLabel.icon}
                  size={13}
                  tintColorClassName={
                    selected
                      ? selectedThreadRowColors.iconTintClassName
                      : statusLabel.iconTintClassName
                  }
                  type="monochrome"
                  weight="semibold"
                />
              )}
            </View>
          ) : (
            <Text
              numberOfLines={1}
              className={cn(
                "shrink text-xs tabular-nums",
                selected
                  ? selectedThreadRowColors.foregroundClassName
                  : rowAppearance.tertiaryForegroundClassName,
              )}
            >
              {timeLabel}
            </Text>
          )}
        </View>
      </View>
      <View className="mt-1 flex-row items-center gap-1">
        {hasDetail ? (
          <View className="min-w-0 flex-1 flex-row items-center gap-1">{metadata}</View>
        ) : metadata}
        {pr ? (
          <Pressable
            // Padding cancelled by negative margin grows the touch target into
            // the row padding without moving the badge.
            className="-m-2.5 max-w-[35%] shrink flex-row items-center gap-1 p-2.5"
            accessibilityRole="button"
            accessibilityLabel={prBadgeLabel ?? undefined}
            onPress={handleOpenPullRequests}
            // Handle long-press so opening the iOS row menu cannot also open the PR on release.
            onLongPress={() => undefined}
            style={({ pressed }) => ({ opacity: pressed ? 0.6 : 1 })}
          >
            <SymbolView
              name={
                pr.kind === "stack"
                  ? PullRequestGlyph.stack
                  : pr.state === null
                    ? PullRequestGlyph.pullRequest
                    : pullRequestStatus({ state: pr.state, isDraft: pr.isDraft }).icon
              }
              size={12}
              tintColorClassName={
                pr.state === null || pr.isDraft
                  ? rowAppearance.mutedIconTintClassName
                  : pr.state === "open"
                    ? "accent-pr-open"
                    : pr.state === "closed"
                      ? "accent-pr-closed"
                      : "accent-pr-merged"
              }
            />
            <Text
              accessibilityLabel={pr.accessibilityLabel}
              className={cn("shrink text-xs", pr.textClassName)}
              numberOfLines={1}
              style={{ fontFamily: MONO_FONT }}
            >
              {pr.label}
            </Text>
          </Pressable>
        ) : null}
        {props.environmentLabel ? (
          <View
            className={cn(
              "min-w-0 shrink flex-row items-center gap-1",
              hasDetail || pr ? "max-w-[25%]" : "max-w-[40%]",
            )}
          >
            {props.environmentMachine ? (
              <EnvironmentMachineSymbol
                kind={props.environmentMachine}
                size={11}
                tintColorClassName={
                  props.environmentHue ??
                  (selected
                    ? selectedThreadRowColors.mutedIconTintClassName
                    : rowAppearance.tertiaryIconTintClassName)
                }
              />
            ) : null}
            <Text className={cn("shrink text-xs", mutedClassName)} numberOfLines={1}>
              {props.environmentLabel}
            </Text>
          </View>
        ) : null}
      </View>
    </>
  );

  const fadedCardContent = recede ? (
    <View style={{ opacity: 0.55 }}>{cardContent}</View>
  ) : (
    cardContent
  );

  const rowContent = (close: () => void) => {
    const activateThread = () => {
      close();
      selectThread();
    };
    return variant === "card" ? (
      <RowPressable
        key={`${thread.environmentId}:${thread.id}`}
        accessible
        interactionClassName={rowAppearance.interactionClassName}
        interactionOpacity={rowAppearance.interactionOpacity}
        className={rowAppearance.className}
        accessibilityHint={swipeAccessibilityHint}
        accessibilityLabel={rowAccessibilityLabel}
        accessibilityRole="button"
        accessibilityState={{ selected }}
        accessibilityActions={rowAccessibilityActions}
        onAccessibilityTap={activateThread}
        onAccessibilityAction={(event) => {
          if (event.nativeEvent.actionName === "activate") activateThread();
          if (event.nativeEvent.actionName === "openPullRequests") handleOpenPullRequests();
          if (event.nativeEvent.actionName === "dismissWoke") handleAcknowledgeWoke();
        }}
        onPress={activateThread}
        style={rowAppearance.cardStyle}
      >
        {sidebarPane ? (
          fadedCardContent
        ) : (
          <View>
            <View className={THREAD_LIST_V2_ROW_CONTENT_CLASS_NAME}>{fadedCardContent}</View>
            {THREAD_LIST_V2_ROW_DIVIDERS && props.showTrailingDivider !== false ? (
              <View className="ml-5 h-px bg-border-subtle" />
            ) : null}
          </View>
        )}
      </RowPressable>
    ) : (
      <RowPressable
        key={`${thread.environmentId}:${thread.id}`}
        accessible
        interactionClassName={rowAppearance.interactionClassName}
        interactionOpacity={rowAppearance.interactionOpacity}
        accessibilityHint={swipeAccessibilityHint}
        accessibilityLabel={rowAccessibilityLabel}
        accessibilityRole="button"
        accessibilityState={{ selected }}
        onAccessibilityTap={activateThread}
        onAccessibilityAction={(event) => {
          if (event.nativeEvent.actionName === "activate") activateThread();
        }}
        className={rowAppearance.className}
        onPress={activateThread}
        style={rowAppearance.style}
      >
        <View
          className={cn("min-h-11 justify-center py-2", sidebarPane ? "px-3" : "px-5")}
        >
          <View className="flex-row items-center gap-2">
            {providerMark}
            {persistenceIcon}
            <Text
              className={cn(
                "min-w-0 flex-1 text-base",
                selected
                  ? selectedThreadRowColors.foregroundClassName
                  : rowAppearance.mutedForegroundClassName,
                isRegeneratingTitle && "opacity-55",
              )}
              numberOfLines={1}
            >
              {thread.title}
            </Text>
            {props.hasQueuedMessages ? <QueuedMessageIcon selected={selected} /> : null}
            <Text
              className={cn(
                "max-w-[40%] shrink text-sm tabular-nums",
                selected
                  ? selectedThreadRowColors.mutedForegroundClassName
                  : snoozedRow
                    ? rowAppearance.mutedForegroundClassName
                    : rowAppearance.tertiaryForegroundClassName,
              )}
              numberOfLines={1}
              style={{ fontFamily: MONO_FONT }}
            >
              {!pendingSync && snoozedRow && effectiveSnoozeWakeLabelText !== undefined
                ? effectiveSnoozeWakeLabelText
                : timeLabel}
            </Text>
          </View>
          <View className="flex-row items-center gap-1">{metadata}</View>
        </View>
      </RowPressable>
    );
  };

  const rowMenuActions: MenuAction[] = remoteThread
    ? [
        // Copy thread is first-class on every row (owner 2026-12-10); pasting it makes a thread chip.
        { id: "copy-thread", title: gt("Copy thread"), image: "doc.on.doc" },
        ...(canStopRemote
          ? [
              {
                id: "stop",
                title: "Stop",
                image: "stop.fill",
                attributes: { destructive: true },
              } satisfies MenuAction,
            ]
          : []),
        ...(canMarkRemoteRead
          ? [{ id: "mark-read", title: "Mark as read", image: "envelope.open" }]
          : []),
        ...(canForwardRemote
          ? [
              thread.pinnedAt != null
                ? { id: "unpin", title: gt("Unpin"), image: "pin.slash" }
                : { id: "pin", title: gt("Pin"), image: "pin" },
              canUnsettle
                ? { id: "unsettle", title: gt("Un-settle"), image: "arrow.uturn.backward" }
                : { id: "settle", title: gt("Settle"), image: "checkmark" },
              // Snooze only where the host accepts it (canSnooze: no open request or queued run), as on local rows.
              ...(snoozedRow
                ? [{ id: "unsnooze", title: gt("Wake thread"), image: "clock" }]
                : swipeActions.secondary === "snooze"
                  ? [{ id: "snooze", title: gt("Snooze"), image: "clock", subactions: snoozePresetActions }]
                  : []),
              { id: "rename", title: gt("Rename"), image: "square.and.pencil" },
              ...autoSettleMenuItems,
            ]
          : []),
        { id: "copy-thread-id", title: gt("Copy thread ID"), image: "doc.on.doc" },
      ]
    : [
        { id: "copy-thread", title: gt("Copy thread"), image: "doc.on.doc" },
        ...(thread.branch
          ? [
              {
                id: "new-thread-on-branch",
                title: getThreadListV2NewBranchMenuTitle(thread.branch),
                image: "square.and.pencil",
              },
            ]
          : []),
        ...forkMenuActions,
        { id: "copy-thread-id", title: gt("Copy thread ID"), image: "doc.on.doc" },
        ...(snoozedRow
          ? snoozedMenuActions
          : !props.settlementSupported
            ? legacyMenuActions
            : canUnsettle
              ? slimMenuActions
              : swipeActions.secondary === "snooze"
                ? snoozableCardMenuActions
                : cardMenuActions),
      ];

  if (!canSwipe)
    return (
      <View style={rowAppearance.swipeContainerStyle}>
        {remoteThread ? (
          <ThreadRowMenu
            accessibilityLabel={rowAccessibilityLabel}
            actions={rowMenuActions}
            onPressAction={handleMenuAction}
            shouldOpenOnLongPress
          >
            {rowContent(() => {})}
          </ThreadRowMenu>
        ) : (
          rowContent(() => {})
        )}
      </View>
    );

  return (
    <View collapsable={false}>
      {customSnoozeOpen && (
        <CustomSnoozeSheet onClose={() => setCustomSnoozeOpen(false)} onSnooze={handleSnooze} />
      )}
      <ThreadSwipeable
        dormant={dormant}
        threadKey={`${thread.environmentId}:${thread.id}`}
        backgroundColor={rowAppearance.swipeBackgroundColor}
        compactActions={variant === "slim"}
        containerStyle={rowAppearance.swipeContainerStyle}
        enableTrackpadSwipe
        fullSwipeAction="primary"
        fullSwipeWidth={props.fullSwipeWidth ?? windowWidth - 32}
        onDelete={remoteThread ? handleNoopDelete : handleDelete}
        onSwipeableClose={props.onSwipeableClose}
        onSwipeableWillOpen={props.onSwipeableWillOpen}
        primaryAction={primaryAction}
        secondaryAction={secondaryAction}
        resetKey={`${thread.environmentId}:${thread.id}:${variant}:${snoozedRow}:${thread.settledAt}:${thread.unsettledAt}:${thread.snoozedUntil}:${thread.pinnedAt}:${canStopRemote}:${canMarkRemoteRead}`}
        simultaneousWith={props.simultaneousSwipeGesture}
        threadTitle={thread.title}
      >
        {(close) => (
          <ThreadRowMenu
            accessibilityLabel={rowAccessibilityLabel}
            actions={
              triageOnly
                ? rowMenuActions.filter((action) => TRIAGE_MENU_ACTION_IDS.has(action.id ?? ""))
                : rowMenuActions
            }
            onPressAction={handleMenuAction}
            shouldOpenOnLongPress
          >
            {rowContent(close)}
          </ThreadRowMenu>
        )}
      </ThreadSwipeable>
    </View>
  );
});
