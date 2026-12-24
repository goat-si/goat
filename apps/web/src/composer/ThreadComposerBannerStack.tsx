import type { UsageLimitRecovery } from "@goat2/client";
import { localizeHostError } from "../i18n/hostErrors";
import { useWebLocale, useWebT } from "../i18n/index.ts";
// GOAT 2 desktop adapter mounting GOAT 1's verbatim ComposerBannerStack, ThreadActivityBanners,
// and ComposerTasksBadge/Content/Drawer above the unified two-row composer.
import { useState, type ReactNode } from "react";
import { RunId, ThreadId, type OrchestrationV2ProviderGoal } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { RunStartHoldPresentation } from "@goat2/client/runtime/state/threadExecution";
import type { GoalControlAction, LogLine, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import type { AgentEntry } from "../agents/model.ts";
import { useLocalNodeId } from "../state/fleetSnapshot.ts";
import { TriangleAlertIcon } from "~/components/solar";
import { ComposerBanner } from "../components/chat/ComposerBanner";
import {
  ComposerBannerStack,
  type ComposerBannerStackContent,
  type ComposerBannerStackItem,
} from "../components/chat/ComposerBannerStack";
import {
  ComposerTasksBadge,
  ComposerTasksContent,
  ComposerTasksDrawer,
} from "../components/chat/ComposerTasksBadge";
import {
  backgroundWorkBannerItem,
  branchMismatchBannerItem,
  childInputBannerItem,
  startHoldBannerItem,
} from "../components/chat/ThreadActivityBanners";
import { Button } from "../components/ui/button";
import { goalBannerItem } from "./goalBannerItem.tsx";
import { codexHooksRefreshSignal, useCodexHooksBanner } from "../codexHooks/useCodexHooksBanner.tsx";
import { latestActivityAt, presentProviderWait } from "./providerWait.ts";
import { runStopBannerItem } from "./runStopBannerItem.ts";
import { formatUsageResetTime } from "./usageThreshold.ts";
import {
  branchMismatchKey,
  deriveChildInputShells,
  deriveComposerTasksPresentation,
  derivePendingBackgroundWorkTasks,
  dismissBranchMismatchForSession,
  extractThreadGoal,
  extractThreadStartHold,
  isBranchMismatchDismissedForSession,
  shouldShowBranchMismatchBanner,
} from "./threadComposerBanners.ts";

export interface ComposerRunStopBannerInput {
  readonly state: "stopping" | "unresponsive";
  readonly runId: string;
  readonly requestedAt: string;
  readonly background: boolean;
  readonly cloud: boolean;
  readonly forceStopSupported: boolean;
}

export interface ThreadComposerBannerStackProps {
  readonly threadId: string;
  readonly card: ThreadCard;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly lines: ReadonlyArray<LogLine>;
  readonly runningItems: Readonly<Record<string, TurnItem>>;
  readonly agents: ReadonlyArray<AgentEntry>;
  readonly isRunning: boolean;
  readonly fenced: boolean;
  readonly parentAwaitingUser: boolean;
  readonly hasBlockingTopDrawer: boolean;
  readonly composerHasContent: boolean;
  readonly runStop?: ComposerRunStopBannerInput | null;
  readonly providerDriver?: string | { readonly acpRegistry: { readonly agentId: string } } | null | undefined;
  readonly activeRunId?: string | null | undefined;
  readonly providers?: ReadonlyArray<Pick<import("@goat2/contracts-rs").ServerProviderEntry, "instanceId" | "driver">> | null | undefined;
  readonly forceStopping?: boolean;
  readonly onForceStop?: () => void;
  readonly goal?: OrchestrationV2ProviderGoal | null;
  readonly startHold?: RunStartHoldPresentation | null;
  readonly stoppingHeldTurn?: boolean;
  readonly onStopHeldTurn?: () => void;
  readonly stoppingBackgroundWork: boolean;
  readonly currentCheckoutBranch: string | null;
  readonly restoringBranch: boolean;
  readonly onOpenThread: (threadId: string) => void;
  readonly onStopBackgroundWork: () => Promise<void>;
  readonly goalControlPending?: boolean;
  readonly onGoalControl?: (action: GoalControlAction, failureMessage: string) => Promise<void>;
  readonly onSendGoalCommand?: (text: string, failureMessage: string) => Promise<void>;
  readonly onRestoreBranch: (branch: string) => void;
  /** The host gave up on the model (card.providerWait exhausted): send the run's messages again. */
  readonly onRetryProviderWait?: (runId: string) => void;
  readonly usageLimit?: UsageLimitRecovery | null;
  readonly onRetryUsageLimit?: (runId: string | null) => Promise<string | null>;
  readonly onDismissUsageLimit?: (requestId: string | null) => Promise<string | null>;
  /** Opens the composer's model picker. */
  readonly onChangeModel?: () => void;
  readonly attachedAbove?: ReactNode;
  /** Suppresses the background-work banner when an adjacent right sidebar already displays active workers. */
  readonly hideBackgroundWorkBanner?: boolean | undefined;
  /** Suppresses the Codex hooks approval banner (e.g. strict-MCP / tool-narrowed bot runs). */
  readonly hideCodexHooksBanner?: boolean | undefined;
}

const dismissedUsageForSession = new Set<string>();

export function ThreadComposerBannerStack(props: ThreadComposerBannerStackProps) {
  const t = useWebT();
  const locale = useWebLocale();
  // This machine's node id: a child another machine launched or delegated is never one of a same-id thread here.
  const localNodeId = useLocalNodeId();
  const [usagePending, setUsagePending] = useState(false);
  const [usageError, setUsageError] = useState<string | null>(null);
  const [dismissedUsageTick, setDismissedUsageTick] = useState(0);
  // A refused dismissal brings the banner back: the stack has already played the exit of the old item id, so the
  // banner returns under a new id (the lifted ComposerBannerStack keeps no failure path of its own).
  const [usageAttempt, setUsageAttempt] = useState(0);
  const usage = props.usageLimit;
  const usageKey = `${props.threadId}:${usage?.runId ?? ""}`;
  void dismissedUsageTick;
  const shownUsage = usage && (!usage.requestId && dismissedUsageForSession.has(usageKey) ? null : usage);
  const usageAction = async (action: () => Promise<string | null>, dismissLocal = false) => {
    if (usagePending) return;
    setUsagePending(true);
    setUsageError(null);
    try {
      const error = await action();
      if (error) { setUsageError(localizeHostError(error)); setUsageAttempt((n) => n + 1); }
      else if (dismissLocal) { dismissedUsageForSession.add(usageKey); setDismissedUsageTick((tick) => tick + 1); }
    } catch (error) {
      setUsageError(localizeHostError(error instanceof Error ? error.message : String(error)));
      setUsageAttempt((n) => n + 1);
    }
    setUsagePending(false);
  };
  const [tasksOpen, setTasksOpen] = useState(false);
  const [tasksThreadId, setTasksThreadId] = useState(props.threadId);
  const [branchMismatchDismissTick, setBranchMismatchDismissTick] = useState(0);
  const [shownBranchMismatchKey, setShownBranchMismatchKey] = useState<string | null>(null);

  const resolvedProviderDriver =
    props.providerDriver ??
    props.card.engineRef?.driver ??
    props.providers?.find((p) => p.instanceId === props.card.engine.providerInstanceId)?.driver ??
    (props.card.engine.providerInstanceId === "claudeAgent" || props.card.engine.providerInstanceId === "claude"
      ? "claudeAgent"
      : props.card.engine.providerInstanceId);
  const tasks = deriveComposerTasksPresentation(props.lines, props.runningItems, props.isRunning, {
    activeRunId: props.activeRunId ?? props.card.activeRunId ?? null,
    providerDriver: resolvedProviderDriver,
    currentProviderInstanceId: props.card.engine.providerInstanceId,
    currentProviderThreadId: props.card.engineRef?.id ?? null,
    providers: props.providers,
  });
  if (
    tasksOpen &&
    (tasks === null || props.hasBlockingTopDrawer || tasksThreadId !== props.threadId)
  ) {
    setTasksOpen(false);
  }
  if (tasksThreadId !== props.threadId) {
    setTasksThreadId(props.threadId);
  }

  const toggleTasks = () => setTasksOpen((open) => !open);

  const v1ThreadId = ThreadId.make(props.threadId);
  const codexHooks = useCodexHooksBanner({
    threadId: props.threadId,
    refreshSignal: codexHooksRefreshSignal(props.lines),
    card: props.card,
    resolvedProviderDriver,
    fenced: props.fenced,
    hideCodexHooksBanner: props.hideCodexHooksBanner,
  });
  const items: ComposerBannerStackItem[] = [];
  if (codexHooks.bannerItem) items.push(codexHooks.bannerItem);

  if (shownUsage && !props.fenced) {
    const dismiss = props.onDismissUsageLimit;
    const retry = props.onRetryUsageLimit;
    const parsed = shownUsage.resetAt ? Date.parse(shownUsage.resetAt) : NaN;
    const reset = Number.isFinite(parsed) ? t(shownUsage.resetUnknown ? "composer.usageLimitCheck" : "composer.usageLimitReset", { time: formatUsageResetTime(parsed, locale) }) : null;
    const onDismiss = dismiss ? () => usageAction(() => dismiss(shownUsage.requestId), shownUsage.requestId === null) : undefined;
    items.push({
      id: `usage-limit:${props.threadId}:${usageAttempt}`,
      variant: "warning", priority: "urgent", icon: <TriangleAlertIcon />,
      title: t("composer.usageLimitTitle"),
      description: <>{shownUsage.summary}{reset ? <><br />{reset}</> : null}{usageError ? <><br /><span role="alert">{usageError}</span></> : null}</>,
      actions: <>
        {retry ? <Button size="xs" variant="default" disabled={usagePending || props.isRunning} onClick={() => void usageAction(() => retry(shownUsage.runId))}>{t("composer.usageLimitRetry")}</Button> : null}
        {props.onChangeModel ? <Button size="xs" variant="ghost" disabled={usagePending} onClick={props.onChangeModel}>{t("composer.changeModel")}</Button> : null}
        {onDismiss ? <Button size="xs" variant="ghost" disabled={usagePending} onClick={() => void onDismiss()}>{t("composer.usageLimitNotNow")}</Button> : null}
      </>,
      ...(onDismiss && !usagePending ? { onDismiss, dismissLabel: t("composer.usageLimitDismiss") } : {}),
    });
  }

  // The run waits on its model (P0 "A turn waits forever when the model never answers"): the
  // cause, attempt and next try; Stop stays on the composer. Retry and Change model once the
  // host gave up.
  // Hidden when this view already shows the thread working after the host's "since" (a running
  // tool item, a newer line): the host ends silence with any event.
  const wait = props.fenced
    ? null
    : presentProviderWait(props.card.providerWait, undefined, {
        itemRunning: Object.values(props.runningItems).some((item) => item.type !== "error"),
        lastActivityAt: latestActivityAt(props.lines),
      }, locale);
  const waitRunId = props.card.providerWait?.runId;
  if (wait && !shownUsage) {
    const { onRetryProviderWait, onChangeModel } = props;
    items.push({
      id: `provider-wait:${props.threadId}`,
      variant: wait.tone,
      priority: "urgent",
      icon: <TriangleAlertIcon />,
      title: wait.title,
      description: wait.detail || undefined,
      actions: wait.offerRecovery ? (
        <>
          {onRetryProviderWait && waitRunId ? (
            <Button size="xs" variant="ghost" onClick={() => onRetryProviderWait(waitRunId)}>
              {t("status.action.retry")}
            </Button>
          ) : null}
          {onChangeModel ? (
            <Button size="xs" variant="ghost" onClick={onChangeModel}>
              {t("composer.changeModel")}
            </Button>
          ) : null}
        </>
      ) : undefined,
    });
  }

  if (!props.fenced && props.runStop) {
    items.push(
      runStopBannerItem({
        threadId: v1ThreadId,
        stop: {
          ...props.runStop,
          runId: RunId.make(props.runStop.runId),
        },
        canForceStop: Boolean(props.onForceStop),
        forceStopping: props.forceStopping === true,
        onForceStop: props.onForceStop ?? (() => {}),
        providerDriver: resolvedProviderDriver,
      }),
    );
  }

  const startHold = props.fenced
    ? null
    : props.startHold !== undefined
      ? props.startHold
      : extractThreadStartHold(props.card);
  if (startHold) {
    items.push(
      startHoldBannerItem({
        threadId: v1ThreadId,
        hold: startHold,
        canStop: Boolean(props.onStopHeldTurn),
        stopping: props.stoppingHeldTurn === true,
        onStop: props.onStopHeldTurn ?? (() => {}),
      }),
    );
  }

  const childInputs = deriveChildInputShells({
    parentThreadId: props.threadId,
    cards: props.cards,
    parentCard: props.card,
    agents: props.agents,
    localNodeId,
  });
  const childInputBanner = childInputBannerItem({
    childThreadInputs: childInputs as ReadonlyArray<EnvironmentThreadShell>,
    parentAwaitingUser: props.parentAwaitingUser,
    onOpenThread: (targetId) => props.onOpenThread(String(targetId)),
  });
  if (childInputBanner) items.push(childInputBanner);

  const goal = props.goal !== undefined ? props.goal : extractThreadGoal(props.card);
  if (goal) {
    const onSendGoalCommand = props.onSendGoalCommand;
    const handleGoalAction =
      props.onGoalControl ??
      (onSendGoalCommand
        ? (action: GoalControlAction, failureMessage: string) =>
            onSendGoalCommand(`/goal ${action}`, failureMessage)
        : async () => {});
    items.push(
      goalBannerItem({
        threadId: v1ThreadId,
        goal,
        isWorking: props.isRunning,
        disabled: props.fenced || props.goalControlPending === true,
        onGoalControl: handleGoalAction,
      }),
    );
  }

  const backgroundTasks = props.hideBackgroundWorkBanner
    ? []
    : derivePendingBackgroundWorkTasks({
        parentThreadId: props.threadId,
        cards: props.cards,
        parentCard: props.card,
        agents: props.agents,
        runningItems: props.runningItems,
        isParentRunning: props.isRunning,
        fenced: props.fenced,
        localNodeId,
      });
  const backgroundBanner =
    backgroundTasks.length > 0
      ? backgroundWorkBannerItem({
          threadId: v1ThreadId,
          tasks: backgroundTasks,
          stopDisabled: props.isRunning || props.fenced || props.stoppingBackgroundWork,
          stopping: props.stoppingBackgroundWork,
          onStop: props.onStopBackgroundWork,
          onOpenThread: (targetId) => props.onOpenThread(String(targetId)),
        })
      : null;
  if (backgroundBanner) items.push(backgroundBanner);

  // Branch mismatch applies only to local non-worktree threads whose checkout moved off threadBranch.
  const threadBranch =
    !props.card.machine && !props.card.workspace?.worktreePath
      ? props.card.workspace?.branch?.trim() || null
      : null;
  const currentBranch = props.currentCheckoutBranch?.trim() || null;
  const branchMismatch =
    threadBranch && currentBranch && threadBranch !== currentBranch
      ? { threadBranch, currentBranch }
      : null;
  const mismatchKey = branchMismatchKey(props.threadId, branchMismatch);
  void branchMismatchDismissTick;
  const showBranchMismatch = shouldShowBranchMismatchBanner({
    hasMismatch: branchMismatch !== null,
    isDismissed: isBranchMismatchDismissedForSession(mismatchKey),
    composerHasContent: props.composerHasContent,
    wasShownForCurrentMismatch: mismatchKey !== null && shownBranchMismatchKey === mismatchKey,
  });
  if (showBranchMismatch && mismatchKey !== null && shownBranchMismatchKey !== mismatchKey) {
    setShownBranchMismatchKey(mismatchKey);
  }
  if (!branchMismatch && shownBranchMismatchKey !== null) {
    setShownBranchMismatchKey(null);
  }
  if (branchMismatch && mismatchKey && showBranchMismatch) {
    items.push(
      branchMismatchBannerItem({
        mismatchKey,
        mismatch: branchMismatch,
        restoreDisabled: props.isRunning || props.fenced || props.restoringBranch,
        restoring: props.restoringBranch,
        onRestore: () => props.onRestoreBranch(branchMismatch.threadBranch),
        onDismiss: () => {
          dismissBranchMismatchForSession(mismatchKey);
          setBranchMismatchDismissTick((tick) => tick + 1);
        },
      }),
    );
  }

  const hasBannerItems = items.length > 0;
  const activityStackItem: ComposerBannerStackContent | null =
    hasBannerItems && !props.hasBlockingTopDrawer && tasks !== null
      ? {
          id: "composer-activity",
          variant: "default",
          priority: "activity",
          content: (
            <ComposerTasksContent
              expanded={tasksOpen}
              onToggle={toggleTasks}
              progress={tasks.progress}
              steps={tasks.steps}
            />
          ),
        }
      : null;

  const stackEntries: ReadonlyArray<ComposerBannerStackItem | ComposerBannerStackContent> =
    activityStackItem ? [activityStackItem, ...items] : items;

  const showStandaloneTasksDrawer =
    !activityStackItem && tasksOpen && !props.hasBlockingTopDrawer && tasks !== null;
  const showStandaloneTasksTab =
    !hasBannerItems && !props.hasBlockingTopDrawer && !tasksOpen && tasks !== null;

  if (
    stackEntries.length === 0 &&
    !props.attachedAbove &&
    !showStandaloneTasksDrawer &&
    !showStandaloneTasksTab &&
    !codexHooks.modal
  ) {
    return null;
  }

  return (
    <>
      {codexHooks.modal}
      <ComposerBannerStack
        key={props.threadId}
        className="relative z-0"
        items={stackEntries}
        attachedAbove={props.attachedAbove}
      />
      {showStandaloneTasksDrawer && tasks ? (
        <ComposerTasksDrawer
          onCollapse={toggleTasks}
          progress={tasks.progress}
          steps={tasks.steps}
        />
      ) : null}
      {showStandaloneTasksTab && tasks ? (
        <ComposerBanner.Attachment>
          <ComposerTasksBadge
            expanded={false}
            onToggle={toggleTasks}
            progress={tasks.progress}
            steps={tasks.steps}
          />
        </ComposerBanner.Attachment>
      ) : null}
    </>
  );
}
