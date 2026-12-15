import {
  presentPendingBackgroundWork,
  presentProviderGoal,
  type PendingBackgroundWorkPresentation,
  type ProviderGoalPresentation,
} from "@goat2/client-runtime/state/thread-execution";
import type {
  OrchestrationV2PendingBackgroundTask,
  OrchestrationV2ProviderGoal,
} from "@goat2/contracts";
import { formatDuration } from "@goat2/client/orchestration-timing";
import { useState } from "react";
import { Pressable, ScrollView, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import type { ComposerTasksSnapshot, ComposerTaskStep } from "./composerTasksPresentation";
import { isPullRequestWatchTaskId } from "./floating-working-status";

const STEP_STATUS_LABELS: Record<ComposerTaskStep["status"], string> = {
  completed: "Completed",
  running: "Running",
  pending: "Pending",
};

function ComposerTasksBanner(props: {
  readonly snapshot: ComposerTasksSnapshot;
  readonly hidden?: boolean | undefined;
}) {
  const { snapshot } = props;
  const [expanded, setExpanded] = useState(false);
  if (expanded && props.hidden) {
    setExpanded(false);
  }
  if (props.hidden) {
    return null;
  }
  const allComplete = snapshot.completedSteps >= snapshot.totalSteps;

  return (
    <View className="mx-4 mb-2 overflow-hidden rounded-[20px] border border-border bg-card-alt">
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded }}
        accessibilityLabel={`${expanded ? "Collapse tasks" : "Tasks"}: ${snapshot.completedSteps} of ${snapshot.totalSteps} complete. Current task: ${snapshot.currentStep}`}
        onPress={() => setExpanded((current) => !current)}
        className="min-h-[44px] flex-row items-center gap-2.5 px-3.5 py-2.5 active:opacity-70"
      >
        <SymbolView
          name="list.number"
          size={14}
          tintColorClassName="accent-icon-muted"
          type="monochrome"
        />
        <Text
          tabular
          className={`shrink-0 font-goat-semibold text-xs ${allComplete ? "text-status-online" : "text-foreground"}`}
          numberOfLines={1}
        >
          {snapshot.countLabel}
        </Text>
        {snapshot.currentStep.length > 0 ? (
          <Text numberOfLines={1} className="min-w-0 flex-1 text-xs text-foreground-secondary">
            {snapshot.currentStep}
          </Text>
        ) : (
          <View className="flex-1" />
        )}
        <SymbolView
          name={expanded ? "chevron.up" : "chevron.down"}
          size={12}
          tintColorClassName="accent-icon-muted"
          type="monochrome"
        />
      </Pressable>
      {expanded ? (
        <View className="border-t border-border-subtle px-3.5 py-2">
          <ScrollView nestedScrollEnabled style={{ maxHeight: 196 }}>
            {snapshot.steps.map((step) => {
              const durationLabel =
                step.durationMs !== undefined
                  ? formatDuration(step.durationMs)
                  : step.status === "running" && snapshot.live
                    ? "now"
                    : null;
              return (
                <View
                  key={step.id}
                  accessible
                  accessibilityLabel={`${STEP_STATUS_LABELS[step.status]}: ${step.text}${durationLabel ? `, ${durationLabel}` : ""}`}
                  className="flex-row items-start gap-2.5 py-1.5"
                >
                  <View className="pt-0.5">
                    <SymbolView
                      name={
                        step.status === "completed"
                          ? "checkmark.circle.fill"
                          : step.status === "running"
                            ? "circle.inset.filled"
                            : "circle"
                      }
                      size={14}
                      tintColorClassName={
                        step.status === "completed"
                          ? "accent-status-online"
                          : step.status === "running"
                            ? "accent-foreground"
                            : "accent-icon-muted"
                      }
                      type="monochrome"
                    />
                  </View>
                  <Text
                    className={
                      step.status === "completed"
                        ? "min-w-0 flex-1 text-xs text-foreground-muted line-through"
                        : step.status === "running"
                          ? "min-w-0 flex-1 font-goat-medium text-xs text-foreground"
                          : "min-w-0 flex-1 text-xs text-foreground-secondary"
                    }
                  >
                    {step.text}
                  </Text>
                  {durationLabel !== null ? (
                    <Text tabular className="shrink-0 text-xs text-foreground-muted">
                      {durationLabel}
                    </Text>
                  ) : null}
                </View>
              );
            })}
          </ScrollView>
        </View>
      ) : null}
    </View>
  );
}

function ComposerGoalBanner(props: {
  readonly presentation: ProviderGoalPresentation;
  readonly goalStatus: OrchestrationV2ProviderGoal["status"];
  readonly activeThreadBusy: boolean;
  readonly canOperateThread: boolean;
  readonly onGoalControl?:
    | ((action: "resume" | "pause" | "clear", failureMessage: string) => void)
    | undefined;
  readonly onSendCommand?: ((text: string, failureMessage: string) => void) | undefined;
}) {
  const { presentation } = props;
  const heading =
    presentation.usage === null
      ? presentation.title
      : `${presentation.title} · ${presentation.usage}`;
  const triggerGoal = (action: "resume" | "pause" | "clear", failureMessage: string) => {
    if (props.onGoalControl !== undefined) {
      props.onGoalControl(action, failureMessage);
    } else {
      props.onSendCommand?.(`/goal ${action}`, failureMessage);
    }
  };
  const showActions =
    props.canOperateThread &&
    (props.onGoalControl !== undefined || props.onSendCommand !== undefined);
  const canPause = props.goalStatus === "active";

  return (
    <View className="mx-4 mb-2 gap-1.5 rounded-[20px] border border-border bg-card-alt px-3.5 py-2.5">
      <View className="flex-row items-center gap-2">
        <SymbolView
          name="target"
          size={14}
          tintColorClassName="accent-foreground"
          type="monochrome"
        />
        <Text numberOfLines={1} className="min-w-0 flex-1 font-goat-semibold text-xs text-foreground">
          {heading}
        </Text>
        {showActions ? (
          <View className="shrink-0 flex-row items-center gap-3">
            {canPause ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Pause goal"
                hitSlop={8}
                onPress={() => triggerGoal("pause", "Failed to pause goal.")}
                className="active:opacity-70"
              >
                <Text className="font-goat-medium text-xs text-foreground">Pause</Text>
              </Pressable>
            ) : null}
            {presentation.canResume && !props.activeThreadBusy ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Resume goal"
                hitSlop={8}
                onPress={() => triggerGoal("resume", "Failed to resume goal.")}
                className="active:opacity-70"
              >
                <Text className="font-goat-medium text-xs text-foreground">Resume</Text>
              </Pressable>
            ) : null}
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Clear goal"
              hitSlop={8}
              onPress={() => triggerGoal("clear", "Failed to clear goal.")}
              className="active:opacity-70"
            >
              <Text className="font-goat-medium text-xs text-foreground-muted">Clear</Text>
            </Pressable>
          </View>
        ) : null}
      </View>
      {presentation.objective.trim().length > 0 ? (
        <Text numberOfLines={2} className="text-xs text-foreground-secondary">
          {presentation.objective}
        </Text>
      ) : null}
    </View>
  );
}

function ComposerBackgroundWorkBanner(props: {
  readonly presentation: PendingBackgroundWorkPresentation;
  readonly canOperateThread: boolean;
  readonly stopping: boolean;
  readonly onOpen: () => void;
  readonly onStop: () => void;
}) {
  const { presentation } = props;
  const detailSummary =
    presentation.items.length > 1
      ? presentation.items.map((item) => item.label).join(", ")
      : null;
  const openAccessibilityLabel = `${presentation.title}: ${presentation.items.map((item) => item.label).join(", ")}`;
  const stopDisabled = !props.canOperateThread || props.stopping;

  const firstItem = presentation.items[0];
  const iconName =
    firstItem !== undefined && isPullRequestWatchTaskId(firstItem.taskId)
      ? "eye"
      : presentation.waiting
        ? "person.2"
        : "terminal";

  return (
    <View className="mx-4 mb-2 flex-row items-center gap-2.5 rounded-[20px] border border-border bg-card-alt px-3.5 py-2.5">
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={openAccessibilityLabel}
        onPress={props.onOpen}
        className="min-h-[32px] min-w-0 flex-1 flex-row items-center gap-2 active:opacity-70"
      >
        <SymbolView
          name={iconName}
          size={14}
          tintColorClassName="accent-icon-muted"
          type="monochrome"
        />
        <View className="min-w-0 flex-1">
          <Text numberOfLines={1} className="font-goat-semibold text-xs text-foreground">
            {presentation.title}
          </Text>
          {detailSummary !== null ? (
            <Text numberOfLines={1} className="text-xs text-foreground-secondary">
              {detailSummary}
            </Text>
          ) : null}
        </View>
      </Pressable>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Stop background work"
        accessibilityState={{ disabled: stopDisabled }}
        disabled={stopDisabled}
        onPress={props.onStop}
        hitSlop={8}
        className={`shrink-0 px-1 py-1 active:opacity-70 ${stopDisabled ? "opacity-50" : ""}`}
      >
        <Text className="font-goat-medium text-xs text-foreground">
          {props.stopping ? "Stopping..." : "Stop"}
        </Text>
      </Pressable>
    </View>
  );
}

export interface ComposerPersistenceBannerModel {
  readonly title: string;
  readonly state: string;
  readonly paused: boolean;
  readonly actions: ReadonlyArray<{
    readonly key: "pause" | "resume" | "stop";
    readonly label: string;
    /** A pending Pause or Resume keeps its place, disabled, so the row does not shift while it waits. */
    readonly disabled?: boolean;
    readonly onPress: () => void;
  }>;
}

/** Persistence mode status in the Goal banner's card: monochrome symbol, semibold title, text actions.
 * The title and state wrap instead of truncating (large type, 320pt phones, long translations), and the
 * actions move to their own line once the text would get narrower than 160pt. */
function ComposerPersistenceBanner(props: { readonly model: ComposerPersistenceBannerModel }) {
  const { model } = props;
  return (
    <View
      testID="composer-persistence-banner"
      className="mx-4 mb-2 flex-row flex-wrap items-center gap-x-2 gap-y-1 rounded-[20px] border border-border bg-card-alt px-3.5 py-2.5"
    >
      <SymbolView
        name={model.paused ? "pause" : "infinity"}
        size={14}
        tintColorClassName="accent-foreground"
        type="monochrome"
      />
      <View
        accessible
        accessibilityLiveRegion="polite"
        accessibilityLabel={`${model.title} · ${model.state}`}
        className="min-w-0 flex-1 basis-40"
      >
        <Text className="text-xs text-foreground-secondary">
          <Text className="font-goat-semibold text-xs text-foreground">{model.title}</Text>
          {` · ${model.state}`}
        </Text>
      </View>
      {model.actions.length > 0 ? (
        <View className="ms-auto shrink-0 flex-row items-center gap-1">
          {model.actions.map((action) => (
            <Pressable
              key={action.key}
              accessibilityRole="button"
              accessibilityLabel={action.label}
              accessibilityState={{ disabled: action.disabled === true }}
              disabled={action.disabled === true}
              onPress={action.onPress}
              // A 44pt target that does not grow the card past the Goal banner's height.
              className={`-my-3.5 min-h-11 min-w-11 items-center justify-center px-1 active:opacity-70 ${action.disabled === true ? "opacity-50" : ""}`}
            >
              <Text className="font-goat-medium text-xs text-foreground">{action.label}</Text>
            </Pressable>
          ))}
        </View>
      ) : null}
    </View>
  );
}

/**
 * Stacked status banners docked directly above the mobile composer:
 * plan/todo task progress, provider goal progress, persistence mode status, and overflow pending
 * background work (normally folded into `FloatingWorkingControl` unless the phone width cannot fit it).
 * Shares presentation wording with desktop via `@goat2/client-runtime/state/thread-execution`.
 */
export function ComposerStatusBanners(props: {
  readonly tasks: ComposerTasksSnapshot | null;
  readonly goal: OrchestrationV2ProviderGoal | null;
  readonly activeThreadBusy: boolean;
  readonly canOperateThread: boolean;
  readonly hasBlockingTopDrawer?: boolean | undefined;
  readonly pendingBackgroundTasks: ReadonlyArray<OrchestrationV2PendingBackgroundTask>;
  readonly backgroundStopPending: boolean;
  readonly onOpenBackgroundWork: () => void;
  readonly onStopBackgroundWork: () => void;
  readonly onGoalControl?:
    | ((action: "resume" | "pause" | "clear", failureMessage: string) => void)
    | undefined;
  readonly onSendGoalCommand?: ((text: string, failureMessage: string) => void) | undefined;
  readonly persistence?: ComposerPersistenceBannerModel | null | undefined;
}) {
  const goalPresentation =
    props.goal !== null ? presentProviderGoal(props.goal, props.activeThreadBusy) : null;
  const backgroundPresentation = presentPendingBackgroundWork(props.pendingBackgroundTasks);
  // Match Web ThreadComposerBannerStack.tsx:85-90,215,235: hide and collapse tasks while an approval or question drawer is open.
  const showTasks = props.tasks !== null && !props.hasBlockingTopDrawer;

  const persistence = props.persistence ?? null;
  if (!showTasks && goalPresentation === null && backgroundPresentation === null && persistence === null) {
    return null;
  }

  return (
    <View className="shrink-0">
      {backgroundPresentation !== null ? (
        <ComposerBackgroundWorkBanner
          presentation={backgroundPresentation}
          canOperateThread={props.canOperateThread}
          stopping={props.backgroundStopPending}
          onOpen={props.onOpenBackgroundWork}
          onStop={props.onStopBackgroundWork}
        />
      ) : null}
      {goalPresentation !== null && props.goal !== null ? (
        <ComposerGoalBanner
          presentation={goalPresentation}
          goalStatus={props.goal.status}
          activeThreadBusy={props.activeThreadBusy}
          canOperateThread={props.canOperateThread}
          onGoalControl={props.onGoalControl}
          onSendCommand={props.onSendGoalCommand}
        />
      ) : null}
      {persistence !== null ? <ComposerPersistenceBanner model={persistence} /> : null}
      {props.tasks !== null ? (
        <ComposerTasksBanner snapshot={props.tasks} hidden={props.hasBlockingTopDrawer} />
      ) : null}
    </View>
  );
}
