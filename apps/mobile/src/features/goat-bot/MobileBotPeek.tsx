import { taskAttemptLabel, type BotWorkTask } from "@goat2/client-runtime/goatBot";
import type { BotThreadRow, ChannelTaskId, EnvironmentId, ThreadId } from "@goat2/contracts";
import * as Option from "effect/Option";
import { useEffect, useRef, useState, type ComponentRef, type ReactNode } from "react";
import {
  Pressable,
  ScrollView,
  Text,
  View,
  type LayoutChangeEvent,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
} from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { Button } from "../../components/ui/Button";
import { useSafeGT } from "../../i18n/safeGT";
import { useThreadDetail, useThreadVisibleTurnItems } from "../../state/use-thread-detail";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { GoatBotMarkdown } from "./GoatBotMarkdown";
import {
  buildMobilePeekActivity,
  type MobilePeekStep,
  type MobilePeekWorkBlock,
} from "./mobileBotPeekPresentation";
import { MobileBotRemoteWork } from "./MobileBotRemoteWork";
import { MobileBotSvgIcon, type MobileBotSvgIconName } from "./MobileBotSvgChips";
import { localizedTaskAttempt } from "./mobileBotTaskCopy";
import { mobileBotTaskStatus, type MobileTaskChips } from "./mobileBotTaskStatus";

type ThreadSelection = { readonly environmentId: EnvironmentId; readonly id: ThreadId };
const PEEK_ACTIVITY_LIMIT = 20;
const BOTTOM_PIN_THRESHOLD_PX = 24;

/**
 * A task seen from the bot's home without leaving it: its state, the latest activity of its work
 * thread (bottom-anchored with default-collapsed humanized tool folds), every thread it started,
 * and the two ways out: the thread itself or the task's own conversation.
 */
export function MobileBotPeek(props: {
  readonly entry: BotWorkTask;
  readonly chips: MobileTaskChips;
  readonly rows: ReadonlyArray<BotThreadRow>;
  /** Whether this phone is connected to the bot's machine, where its work threads live. */
  readonly connected: boolean;
  readonly machineLabel: string;
  readonly onBack: () => void;
  readonly onOpenThread: (thread: ThreadSelection) => void;
  readonly onOpenTask: (id: ChannelTaskId) => void;
}) {
  const { entry } = props;
  const gt = useSafeGT();
  const label = useScaledTextRole("label");
  const { row } = entry;
  const first = entry.threads[0] ?? null;
  const attemptLabel = taskAttemptLabel(row.task.generation);
  const attempt = attemptLabel === null ? null : localizedTaskAttempt(attemptLabel, gt);
  const status = mobileBotTaskStatus(row, props.chips, gt);
  const titleOf = (thread: { environmentId: EnvironmentId; threadId: ThreadId }) => {
    const coding = props.rows.find(
      (candidate) =>
        candidate.kind === "coding" &&
        candidate.environmentId === thread.environmentId &&
        candidate.threadId === thread.threadId,
    );
    return coding?.kind === "coding" && coding.title ? coding.title : gt("Work thread");
  };
  const threadsSection =
    entry.threads.length + entry.remote.length + entry.subagents.length > 0 ? (
      <View className="gap-1">
        <Text className="text-xs font-medium text-foreground-muted">{gt("Threads")}</Text>
        {entry.threads.map((thread) => (
          <Pressable
            key={thread.environmentId + ":" + thread.threadId}
            accessibilityRole="button"
            accessibilityLabel={gt("Open {title}", { title: titleOf(thread) })}
            className="min-h-[44px] justify-center"
            onPress={() =>
              props.onOpenThread({ environmentId: thread.environmentId, id: thread.threadId })
            }
          >
            <Text numberOfLines={1} className="text-foreground">
              {titleOf(thread)}
            </Text>
          </Pressable>
        ))}
        {entry.remote.map((item) => (
          <MobileBotRemoteWork
            key={item.childWorkId}
            item={item}
            onOpenThread={props.onOpenThread}
          />
        ))}
        {entry.subagents.map((agent) => (
          <Text key={agent.childWorkId} className="text-foreground-muted">
            {agent.host ?? agent.destinationHint ?? gt("Subagent")} · {agent.label}
          </Text>
        ))}
      </View>
    ) : null;

  return (
    <View className="flex-1 py-2">
      {/* Keep Back and task status pinned above the bottom-anchored activity stream. */}
      <View className="gap-1.5 pb-2">
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Back to home. {title}", { title: row.task.title })}
          onPress={props.onBack}
          className="min-h-[44px] flex-row items-center gap-1 self-start rounded-full bg-goat-bot-message px-3"
        >
          <Text className="text-foreground">‹</Text>
          <Text numberOfLines={1} className="shrink font-semibold text-foreground">
            {row.task.title}
          </Text>
        </Pressable>
        <Text className="text-foreground-muted" style={label}>
          {[status, attempt, row.unread ? gt("Unread") : null, row.view.pinnedAt ? gt("Pinned") : null]
            .filter(Boolean)
            .join(" · ")}
        </Text>
      </View>
      {first !== null ? (
        <MobileBotPeekThreadBody
          key={first.environmentId + ":" + first.threadId}
          environmentId={first.environmentId}
          threadId={first.threadId}
          connected={props.connected}
          machineLabel={props.machineLabel}
          onOpenThread={props.onOpenThread}
          threadsSection={threadsSection}
        />
      ) : (
        <ScrollView className="flex-1" contentContainerClassName="gap-3 pb-3">
          {threadsSection}
        </ScrollView>
      )}
      <View className="gap-2 pb-4 pt-2">
        {first !== null ? (
          <Button
            label={gt("Go to thread")}
            tone="contrast"
            fullWidth
            onPress={() =>
              props.onOpenThread({ environmentId: first.environmentId, id: first.threadId })
            }
          />
        ) : null}
        <Button
          label={gt("Open task")}
          tone="secondary"
          fullWidth
          onPress={() => props.onOpenTask(row.task.taskId)}
        />
      </View>
    </View>
  );
}

function stepIconName(kind: MobilePeekStep["kind"]): MobileBotSvgIconName {
  switch (kind) {
    case "read":
      return "book";
    case "edit":
      return "pencil";
    case "failed":
      return "alert-circle";
    case "run":
      return "code";
  }
}

function MobileBotPeekStepRow(props: {
  readonly step: MobilePeekStep;
  readonly live?: boolean;
}) {
  const { step, live = false } = props;
  return (
    <View testID="mobile-bot-peek-step" className="min-w-0 flex-row items-center gap-2 py-0.5">
      {live ? (
        <View
          accessibilityElementsHidden
          importantForAccessibility="no"
          className="h-2 w-2 shrink-0 rounded-full bg-attention"
        />
      ) : (
        <MobileBotSvgIcon
          name={stepIconName(step.kind)}
          size={13}
          colorClassName={step.kind === "failed" ? "accent-danger-foreground" : "accent-icon-muted"}
        />
      )}
      <Text
        numberOfLines={1}
        className={
          step.kind === "failed"
            ? "min-w-0 flex-1 text-xs text-danger-foreground"
            : "min-w-0 flex-1 text-xs text-foreground-muted"
        }
      >
        {step.label}
      </Text>
    </View>
  );
}

function MobileBotPeekWorkFold(props: {
  readonly block: MobilePeekWorkBlock;
  readonly onToggle: () => void;
}) {
  const { block, onToggle } = props;
  // Default-collapsed so opening Peek shows a scannable summary instead of raw tool rows (#4820).
  const [open, setOpen] = useState(false);
  const completedCount = block.completedSteps.length;
  const headingBase = block.isRunning
    ? block.durationLabel
      ? `Working for ${block.durationLabel}`
      : "Working"
    : block.interrupted
      ? block.durationLabel
        ? `Stopped after ${block.durationLabel}`
        : "Stopped"
      : block.durationLabel
        ? `Worked for ${block.durationLabel}`
        : "Worked";
  const countText =
    completedCount > 0 ? `${completedCount} ${completedCount === 1 ? "step" : "steps"}` : null;
  const latestLive = block.isRunning ? (block.runningSteps.at(-1) ?? null) : null;

  return (
    <View className="gap-1">
      {completedCount > 0 ? (
        <Pressable
          testID="mobile-bot-peek-fold"
          accessibilityRole="button"
          accessibilityState={{ expanded: open }}
          onPress={() => {
            onToggle();
            setOpen((value) => !value);
          }}
          className="min-h-[44px] flex-row items-center gap-1.5 self-start rounded-full border border-border bg-grouped-card px-3 py-1.5 active:opacity-75"
        >
          <SymbolView
            name={open ? "chevron.down" : "chevron.right"}
            size={12}
            tintColorClassName="accent-foreground-muted"
          />
          <Text numberOfLines={1} className="text-xs font-medium text-foreground-muted">
            {countText ? `${headingBase} · ${countText}` : headingBase}
          </Text>
        </Pressable>
      ) : (
        <Text className="text-xs text-foreground-muted">{headingBase}</Text>
      )}
      {open && completedCount > 0 ? (
        <View className="gap-1 pl-3">
          {block.completedSteps.map((step) => (
            <MobileBotPeekStepRow key={step.key} step={step} />
          ))}
        </View>
      ) : null}
      {latestLive ? <MobileBotPeekStepRow step={latestLive} live /> : null}
    </View>
  );
}

/**
 * Bottom-anchored activity ScrollView for the peek's primary work thread: anchors to latest work on
 * open and on incoming activity while pinned to bottom, respects manual scroll-up, and never yanks
 * scroll when toggling a collapsed fold open or closed.
 */
function MobileBotPeekThreadBody(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly connected: boolean;
  readonly machineLabel: string;
  readonly onOpenThread: (thread: ThreadSelection) => void;
  readonly threadsSection: ReactNode;
}) {
  const target = { environmentId: props.environmentId, threadId: props.threadId };
  const detail = useThreadDetail(target);
  const items = useThreadVisibleTurnItems(target);
  const label = useScaledTextRole("label");
  const activity = buildMobilePeekActivity(items, PEEK_ACTIVITY_LIMIT);
  const hasData = Option.isSome(detail.data);

  const scrollRef = useRef<ComponentRef<typeof ScrollView> | null>(null);
  const pinnedToBottomRef = useRef(true);
  const pendingAnchorRef = useRef(true);
  const layoutHeightRef = useRef(0);
  const contentHeightRef = useRef(0);

  const lastEntry = activity.at(-1);
  const activitySignature = `${hasData ? 1 : 0}:${detail.status}:${activity.length}:${lastEntry?.key ?? ""}:${
    lastEntry?.kind === "message"
      ? lastEntry.text.length
      : lastEntry?.kind === "work"
        ? `${lastEntry.completedSteps.length}:${lastEntry.runningSteps.at(-1)?.key ?? ""}`
        : 0
  }`;
  const lastSignatureRef = useRef(activitySignature);

  const flushAnchorIfReady = () => {
    if (!pendingAnchorRef.current || !pinnedToBottomRef.current) return;
    if (contentHeightRef.current <= 0) return;
    scrollRef.current?.scrollToEnd({ animated: false });
    if (layoutHeightRef.current > 0) {
      pendingAnchorRef.current = false;
    }
  };

  useEffect(() => {
    if (lastSignatureRef.current === activitySignature) return;
    lastSignatureRef.current = activitySignature;
    if (pinnedToBottomRef.current) {
      // Arm anchor for the upcoming native measurement (onContentSizeChange / onLayout) instead of
      // flushing against stale contentHeight before Yoga lays out the updated children.
      pendingAnchorRef.current = true;
    }
  }, [activitySignature]);

  const updatePinFromScroll = (event: NativeSyntheticEvent<NativeScrollEvent>) => {
    const { contentOffset, contentSize, layoutMeasurement } = event.nativeEvent;
    contentHeightRef.current = contentSize.height;
    layoutHeightRef.current = layoutMeasurement.height;
    const distanceFromBottom = contentSize.height - (contentOffset.y + layoutMeasurement.height);
    pinnedToBottomRef.current =
      contentSize.height <= layoutMeasurement.height ||
      distanceFromBottom <= BOTTOM_PIN_THRESHOLD_PX;
  };

  const handleLayout = (event: LayoutChangeEvent) => {
    layoutHeightRef.current = event.nativeEvent.layout.height;
    flushAnchorIfReady();
  };

  const handleContentSizeChange = (_width: number, height: number) => {
    contentHeightRef.current = height;
    flushAnchorIfReady();
  };

  const handleScrollBeginDrag = () => {
    pendingAnchorRef.current = false;
  };

  const line = (text: string, danger = false) => (
    <Text className={danger ? "text-danger-foreground" : "text-foreground-muted"} style={label}>
      {text}
    </Text>
  );

  let body: ReactNode;
  if (detail.status === "deleted") {
    body = line("This thread was deleted.");
  } else if (Option.isSome(detail.error) && !hasData) {
    body = line("Couldn't load this thread's messages.", true);
  } else if (!hasData) {
    body = props.connected
      ? line("Loading messages…")
      : line(`Not connected. Messages show when ${props.machineLabel} reconnects.`);
  } else {
    body = (
      <View className="gap-2">
        {!props.connected ? line("Offline · showing saved messages") : null}
        {activity.length === 0
          ? line("No messages yet.")
          : activity.map((entry) =>
              entry.kind === "work" ? (
                <MobileBotPeekWorkFold
                  key={entry.key}
                  block={entry}
                  onToggle={() => {
                    pendingAnchorRef.current = false;
                  }}
                />
              ) : (
                <View
                  key={entry.key}
                  className="self-start rounded-2xl bg-goat-bot-message px-3 py-2"
                  style={{ maxWidth: "88%" }}
                >
                  <GoatBotMarkdown
                    text={entry.text}
                    environmentId={props.environmentId}
                    onSelectThread={(thread) =>
                      props.onOpenThread({ environmentId: thread.environmentId, id: thread.id })
                    }
                  />
                </View>
              ),
            )}
      </View>
    );
  }

  return (
    <ScrollView
      ref={scrollRef}
      testID="mobile-bot-peek-scroll"
      className="flex-1"
      contentContainerClassName="gap-3 pb-3"
      scrollEventThrottle={16}
      onLayout={handleLayout}
      onContentSizeChange={handleContentSizeChange}
      onScrollBeginDrag={handleScrollBeginDrag}
      onScroll={updatePinFromScroll}
      onScrollEndDrag={updatePinFromScroll}
      onMomentumScrollEnd={updatePinFromScroll}
    >
      {body}
      {props.threadsSection}
    </ScrollView>
  );
}
