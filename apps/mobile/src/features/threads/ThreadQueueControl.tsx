import { useSafeGT } from "../../i18n/safeGT";
import { type StaticScreenProps, useNavigation } from "@react-navigation/native";
import { queuedRunEditBlockedReason } from "@goat2/client/queued-run-edit";
import { makeQueuedRunsAtom } from "@goat2/client-runtime/queued-run-edit";
import { useAtomValue } from "@effect/atom-react";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import { resolveUserMessagePresentation } from "@goat2/client-runtime/user-message";
import type { ChatAttachment, EnvironmentId, RunId, ThreadId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { Image } from "expo-image";
import { FilePreviewModal, type FilePreviewSource } from "../../components/FilePreviewModal";
import * as Haptics from "expo-haptics";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { Animated, Platform, Pressable, ScrollView, View } from "react-native";
import { Gesture, GestureDetector, GestureHandlerRootView } from "react-native-gesture-handler";
import ReanimatedSwipeable, {
  type SwipeableMethods,
} from "react-native-gesture-handler/ReanimatedSwipeable";
import { Screen, ScreenStack, ScreenStackHeaderConfig } from "react-native-screens";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Reanimated, { ReduceMotion, useAnimatedStyle, withTiming } from "react-native-reanimated";

import { Button } from "../../components/ui/Button";
import { AndroidSheetHeader } from "../../components/ui/AndroidScreenHeader";
import * as Dialog from "../../components/ui/Dialog";
import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { Menu } from "../../components/ui/Menu";
import { ScreenContent } from "../../components/ui/ScreenContent";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { NATIVE_LIQUID_GLASS_SUPPORTED } from "../../native/native-glass";
import { NativeStackScreenOptions, nativeHeaderScrollEdgeEffects } from "../../native/StackHeader";
import { useAssetUrl } from "../../state/assets";
import { useQuietThreadShell } from "../../state/entities";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { assetImageSource } from "../../lib/assetImageSource";
import { beginQueuedRunEdit, useQueuedRunEdit } from "../../state/queued-run-edit";
import { useComposerDraftSettings } from "../../state/use-composer-drafts";
import { environmentThreadDetails, threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import {
  REMOVE_QUEUED_MESSAGE_ACCESSIBILITY_LABEL,
  buildCancelQueuedRunCommand,
  resolveQueueDragBeforeRunId,
  resolveQueueDropBeforeRunId,
  resolveThreadQueueRowControls,
} from "./threadQueueControlPresentation";
import { threadDragGapOffset } from "./threadDragGap";
import { resumeHeldQueue } from "./resume-thread";

const HEADER_SCROLL_EDGE_EFFECTS = nativeHeaderScrollEdgeEffects(Platform.OS, Platform.Version);
const REMOVE_ACTION_WIDTH = 76;
const THUMBNAIL_LIMIT = 3;
const EMPTY_QUEUED_COUNT_ATOM = Atom.make(0).pipe(
  Atom.withLabel("mobile-thread-queue-count:empty"),
);

type QueueTarget = { readonly environmentId: EnvironmentId; readonly threadId: ThreadId };
type QueueAction = "steer" | "edit" | "up" | "down" | "remove";
type QueueRowLayout = { readonly id: RunId; readonly y?: number; readonly height?: number };

type QueueMessage = NonNullable<
  NonNullable<ReturnType<typeof useThreadQueueWorkflow>>["queuedRuns"][number]["message"]
>;

function QueuedSender({
  environmentId,
  message,
}: {
  environmentId: EnvironmentId;
  message: QueueMessage;
}) {
  const presentation = resolveUserMessagePresentation(message);
  const sender = useQuietThreadShell(
    message.senderThreadId && presentation.attribution === "agent"
      ? scopeThreadRef(environmentId, message.senderThreadId)
      : null,
  );
  const tasks = useEnvironmentQuery(
    presentation.scheduledTaskId
      ? serverEnvironment.scheduledTasksLive({ environmentId, input: {} })
      : null,
  );
  const label =
    presentation.attribution === "automation"
      ? (tasks.data?.tasks.find((task) => task.id === presentation.scheduledTaskId)?.title ??
        "Automation")
      : presentation.attribution === "agent"
        ? message.senderThreadId
          ? sender?.title.trim() || "Agent"
          : (message.context?.remoteSender?.title ?? "Agent")
        : presentation.attribution !== "guest" &&
            message.createdBy === "agent" &&
            message.creationSource === "server"
          ? "Sent by GOAT"
          : null;
  return label ? (
    <Text className="font-goat-medium text-foreground-muted">{`${label}  `}</Text>
  ) : null;
}

export function useThreadQueueWorkflow(target: QueueTarget) {
  return useAtomValue(environmentThreadDetails.queueWorkflowAtom(target));
}

export function useThreadQueuedCount(target: QueueTarget | null) {
  return useAtomValue(
    target === null ? EMPTY_QUEUED_COUNT_ATOM : environmentThreadDetails.queuedCountAtom(target),
  );
}

export function ThreadQueueSheet({ route }: StaticScreenProps<QueueTarget>) {
  const gt = useSafeGT();
  const { layout } = useAdaptiveWorkspaceLayout();
  const target = route.params;
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const theme = useUniwindTheme();
  const workflow = useThreadQueueWorkflow(target);
  const threadKey = scopedThreadKey(target.environmentId, target.threadId);
  const editing = useQueuedRunEdit(threadKey);
  const pendingRequests = useAtomValue(environmentThreadDetails.pendingRequestsAtom(target));
  const editBlockedReason = queuedRunEditBlockedReason({
    openQuestionCount: pendingRequests?.userInputs.length ?? 0,
  });
  const reorder = useAtomCommand(threadEnvironment.reorderQueuedRun, "reorder queued message");
  const reorderForSend = useAtomCommand(threadEnvironment.reorderQueuedRun, { reportFailure: false });
  const promote = useAtomCommand(threadEnvironment.promoteQueuedRun, { reportFailure: false });
  const cancel = useAtomCommand(threadEnvironment.cancelQueuedRun, "remove queued message");
  const resume = useAtomCommand(threadEnvironment.resumeThreadQueue, { reportFailure: false });
  const resumeQueueCommand = useAtomCommand(threadEnvironment.resumeThreadQueue, {
    label: "resume queue",
    reportFailure: false,
  });
  const setRuntimeModeCommand = useAtomCommand(threadEnvironment.setRuntimeMode, {
    label: "set thread runtime mode",
    reportFailure: false,
  });
  const setInteractionModeCommand = useAtomCommand(threadEnvironment.setInteractionMode, {
    label: "set thread interaction mode",
    reportFailure: false,
  });
  const threadShell = useQuietThreadShell(scopeThreadRef(target.environmentId, target.threadId));
  const composerSettings = useComposerDraftSettings(threadKey);
  const serverConfig = useAtomValue(serverEnvironment.configValueAtom(target.environmentId));
  const composerInstanceId = (composerSettings.modelSelection ?? threadShell?.modelSelection)
    ?.instanceId;
  const [resuming, setResuming] = useState(false);
  const [busyRunId, setBusyRunId] = useState<RunId | null>(null);
  const [previewFile, setPreviewFile] = useState<FilePreviewSource | null>(null);
  const busyRef = useRef(false);
  const [draggedRunId, setDraggedRunId] = useState<RunId | null>(null);
  const [previewBeforeRunId, setPreviewBeforeRunId] = useState<RunId | null | undefined>();
  const [dragRows, setDragRows] = useState<ReadonlyArray<QueueRowLayout> | null>(null);
  const rowLayouts = useRef(new Map<RunId, { y: number; height: number }>());
  const drag = useRef<{
    runId: RunId;
    order: string;
    beforeRunId: RunId | null | undefined;
    rows: ReadonlyArray<QueueRowLayout>;
  } | null>(null);
  const [translation] = useState(() => new Animated.Value(0));
  const queuedRuns = workflow?.queuedRuns ?? [];
  const order = queuedRuns.map(({ run }) => run.id).join(",");

  useEffect(() => {
    if (drag.current && drag.current.order !== order) {
      drag.current = null;
      setDraggedRunId(null);
      setPreviewBeforeRunId(undefined);
      setDragRows(null);
      translation.setValue(0);
    }
  }, [order, translation]);

  const hadQueuedRuns = useRef(queuedRuns.length > 0);
  useEffect(() => {
    if (queuedRuns.length > 0) {
      hadQueuedRuns.current = true;
      return;
    }
    if (hadQueuedRuns.current) navigation.goBack();
  }, [navigation, queuedRuns.length]);

  const move = async (runId: RunId, beforeRunId: RunId | null) => {
    if (busyRef.current || !workflow?.canReorder) return;
    busyRef.current = true;
    setBusyRunId(runId);
    void Haptics.selectionAsync();
    await reorder({ ...target, input: { threadId: target.threadId, runId, beforeRunId } });
    busyRef.current = false;
    setBusyRunId(null);
  };

  // GOAT 2 resume_queue starts the held queue from its head and takes no run (a runId becomes
  // queued-run.start, which GOAT 2 hosts refuse), so a later message moves to the head first.
  const sendQueuedNow = async (runId: RunId, index: number) => {
    const head = queuedRuns[0]?.run.id;
    if (index > 0 && head !== undefined) {
      const moved = await reorderForSend({
        ...target,
        input: { threadId: target.threadId, runId, beforeRunId: head },
      });
      if (moved._tag === "Failure") return moved;
    }
    return resume({ ...target, input: { threadId: target.threadId } });
  };

  const act = async (runId: RunId, action: QueueAction) => {
    if (busyRef.current) return;
    const index = queuedRuns.findIndex(({ run }) => run.id === runId);
    if (index < 0) return;
    if (action === "up" && index > 0) {
      await move(runId, queuedRuns[index - 1]!.run.id);
      return;
    }
    if (action === "down" && index < queuedRuns.length - 1) {
      await move(runId, queuedRuns[index + 2]?.run.id ?? null);
      return;
    }
    if (action === "edit") {
      if (editBlockedReason !== null) return;
      const entry = queuedRuns[index]!;
      void Haptics.selectionAsync();
      beginQueuedRunEdit(
        threadKey,
        {
          runId,
          messageId: entry.messageId,
          originalText: entry.text,
          existingAttachments: entry.attachments,
          ...(entry.context ? { context: entry.context } : {}),
        },
        makeQueuedRunsAtom({
          threadId: target.threadId,
          snapshot: threadEnvironment.snapshotAtom(target.environmentId),
          detailStatus: environmentThreadDetails.statusAtom(target),
          runs: Atom.make(
            (get) => get(environmentThreadDetails.quietThreadAtom(target))?.projection.runs ?? null,
          ),
        }),
      );
      navigation.goBack();
      return;
    }
    if (action !== "steer" && action !== "remove") return;
    busyRef.current = true;
    setBusyRunId(runId);
    void Haptics.selectionAsync();
    const result =
      action === "remove"
        ? await cancel(buildCancelQueuedRunCommand({ ...target, runId }))
        : workflow?.canSendNow
          ? await sendQueuedNow(runId, index)
          : workflow?.activeRun && workflow.canPromoteToSteer
            ? await promote({
                ...target,
                input: {
                  threadId: target.threadId,
                  queuedRunId: runId,
                  targetRunId: workflow.activeRun.id,
                },
              })
            : null;
    busyRef.current = false;
    setBusyRunId(null);
    if (action === "steer" && result?._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      Dialog.alert(gt("Could not send the queued message"), gt("Try again."));
    }
  };

  const canReorder = workflow?.canReorder === true && queuedRuns.length > 1;
  const sourceLayout = dragRows?.find((row) => row.id === draggedRunId);
  const lastLayout = dragRows?.at(-1);
  const insertionOffset =
    previewBeforeRunId === undefined
      ? undefined
      : previewBeforeRunId === null
        ? lastLayout?.y === undefined || lastLayout.height === undefined
          ? undefined
          : lastLayout.y + lastLayout.height
        : dragRows?.find((row) => row.id === previewBeforeRunId)?.y;
  const queueRows = () =>
    queuedRuns.map(({ run }) => ({ id: run.id, ...rowLayouts.current.get(run.id) }));
  const content = (
    <ScrollView
      nestedScrollEnabled
      className="flex-1"
      scrollEnabled={draggedRunId === null}
      // UIKit must inset content beneath the floating translucent iOS header.
      contentInsetAdjustmentBehavior={Platform.OS === "ios" ? "automatic" : "never"}
      contentContainerClassName="px-5 pb-6"
      contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 16) + 8 }}
    >
      {workflow?.isHeld && queuedRuns.length > 0 ? (
        <View className="gap-2 py-3">
          <Text className="text-sm text-foreground-muted">Queue paused</Text>
          <Button
            label="Resume queue"
            disabled={resuming || busyRunId !== null}
            onPress={async () => {
              if (busyRef.current) return;
              busyRef.current = true;
              setResuming(true);
              const result = await resumeHeldQueue({
                thread: threadShell,
                draft: composerSettings,
                provider: serverConfig?.providers.find(
                  (provider) => provider.instanceId === composerInstanceId,
                ),
                createdAt: new Date().toISOString(),
                setRuntimeMode: setRuntimeModeCommand,
                setInteractionMode: setInteractionModeCommand,
                resumeQueue: resumeQueueCommand,
              });
              busyRef.current = false;
              setResuming(false);
              // A usage limit holds the queue until the composer's Resume thread continues the run.
              if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
                const error = squashAtomCommandFailure(result);
                Dialog.alert(
                  "Could not resume queue",
                  error instanceof Error ? error.message : "Try again.",
                );
              }
            }}
          />
        </View>
      ) : null}
      {queuedRuns.length === 0 ? (
        <Text className="pt-6 text-center text-sm text-foreground-muted">
          No messages waiting in this queue.
        </Text>
      ) : null}
      {queuedRuns.map(({ run, text, attachments, context, message }, index) => {
        const layout = dragRows?.find((row) => row.id === run.id);
        const offset =
          sourceLayout?.y !== undefined &&
          sourceLayout.height !== undefined &&
          layout?.y !== undefined &&
          insertionOffset !== undefined
            ? threadDragGapOffset(layout.y, sourceLayout.y, sourceLayout.height, insertionOffset)
            : 0;
        const controls = resolveThreadQueueRowControls({
          busy: busyRunId !== null || draggedRunId !== null,
          canPromoteToSteer: workflow?.canPromoteToSteer ?? false,
          canSendNow: workflow?.canSendNow ?? false,
          canReorder: workflow?.canReorder ?? false,
          editBlocked: editBlockedReason !== null,
          index,
          isEditing: editing?.runId === run.id,
          isGuestMessage: context?.guest !== undefined,
          queuedCount: queuedRuns.length,
          text,
        });
        const title =
          controls.displayText || (attachments.length > 0 ? "Attachments" : "Queued message");
        return (
          <QueueShiftedRow
            key={run.id}
            offset={offset}
            dragging={draggedRunId !== null}
            lifted={draggedRunId === run.id}
            onLayout={({ nativeEvent }) => rowLayouts.current.set(run.id, nativeEvent.layout)}
          >
            <Animated.View
              className="flex-row items-center border-b border-border bg-sheet"
              style={
                draggedRunId === run.id
                  ? { transform: [{ translateY: translation }], zIndex: 1, opacity: 0.85 }
                  : undefined
              }
            >
              {canReorder ? (
                // Keep the vertical handle outside the sideways swipeable so their pans do not race.
                <QueueDragHandle
                  disabled={busyRunId !== null}
                  title={title}
                  canMoveUp={controls.canMoveUp}
                  canMoveDown={controls.canMoveDown}
                  onStep={(action) => void act(run.id, action)}
                  onStart={() => {
                    const rows = queueRows();
                    const beforeRunId = resolveQueueDragBeforeRunId(rows, run.id, 0);
                    drag.current = { runId: run.id, order, beforeRunId, rows };
                    translation.setValue(0);
                    setDragRows(rows);
                    setPreviewBeforeRunId(beforeRunId);
                    setDraggedRunId(run.id);
                    void Haptics.selectionAsync();
                  }}
                  onMove={(y) => {
                    const current = drag.current;
                    if (current?.runId !== run.id || current.order !== order) return;
                    translation.setValue(y);
                    const before = resolveQueueDragBeforeRunId(current.rows, run.id, y);
                    if (current.beforeRunId !== before) {
                      current.beforeRunId = before;
                      setPreviewBeforeRunId(before);
                    }
                  }}
                  onEnd={(y, success) => {
                    const started = drag.current;
                    const stop = () => {
                      if (drag.current !== started) return;
                      drag.current = null;
                      setDraggedRunId(null);
                      setPreviewBeforeRunId(undefined);
                      setDragRows(null);
                      translation.setValue(0);
                    };
                    if (!success || started?.order !== order || started.runId !== run.id) {
                      stop();
                      return;
                    }
                    const before = resolveQueueDropBeforeRunId(started.rows, run.id, y);
                    if (before === undefined) {
                      stop();
                      return;
                    }
                    const source = started.rows.find((row) => row.id === run.id);
                    const tail = started.rows.at(-1);
                    const insertion =
                      before === null
                        ? tail?.y !== undefined && tail.height !== undefined
                          ? tail.y + tail.height
                          : undefined
                        : started.rows.find((row) => row.id === before)?.y;
                    if (
                      source?.y !== undefined &&
                      source.height !== undefined &&
                      insertion !== undefined
                    ) {
                      Animated.timing(translation, {
                        toValue: insertion - source.y - (insertion > source.y ? source.height : 0),
                        duration: 160,
                        useNativeDriver: true,
                      }).start();
                    }
                    setPreviewBeforeRunId(before);
                    void move(run.id, before).finally(stop);
                  }}
                />
              ) : null}
              <QueueRowSwipeable
                enabled={draggedRunId === null && busyRunId === null && controls.canDismiss}
                background={theme["--color-sheet"]}
                onRemove={() => void act(run.id, "remove")}
              >
                <View className="flex-row items-center">
                  <QueueAttachmentThumbnails
                    environmentId={target.environmentId}
                    attachments={attachments}
                    onPressPreview={setPreviewFile}
                  />
                  <Menu
                    accessibilityLabel={`Actions for queued message ${index + 1}`}
                    shouldOpenOnLongPress
                    style={{ flex: 1 }}
                    actions={[
                      ...(workflow?.canPromoteToSteer || workflow?.canSendNow
                        ? [
                            {
                              id: "steer",
                              title: workflow?.canSendNow ? gt("Send now") : gt("Steer now"),
                              attributes: { disabled: !controls.canSend },
                              image: Platform.OS === "ios" ? "arrow.turn.left.up" : "arrow_upward",
                            },
                          ]
                        : []),
                      {
                        id: "edit",
                        title: "Edit",
                        attributes: { disabled: !controls.canEdit },
                        image: Platform.OS === "ios" ? "pencil" : "edit",
                      },
                      { id: "up", title: "Move up", attributes: { disabled: !controls.canMoveUp } },
                      {
                        id: "down",
                        title: "Move down",
                        attributes: { disabled: !controls.canMoveDown },
                      },
                      {
                        id: "remove",
                        title: "Remove",
                        attributes: { disabled: !controls.canDismiss, destructive: true },
                      },
                    ]}
                    onPressAction={({ nativeEvent }) =>
                      void act(run.id, nativeEvent.event as QueueAction)
                    }
                  >
                    <Pressable
                      accessibilityRole="button"
                      accessibilityLabel={title}
                      accessibilityHint={
                        controls.canEdit
                          ? "Opens this message in the composer for editing"
                          : (editBlockedReason ?? undefined)
                      }
                      disabled={!controls.canEdit}
                      onPress={() => void act(run.id, "edit")}
                      className="min-h-14 flex-row items-center gap-2.5 py-2.5 active:opacity-70"
                    >
                      <Text
                        className={
                          controls.isEditing
                            ? "min-w-0 flex-1 text-sm text-foreground-muted"
                            : "min-w-0 flex-1 text-sm text-foreground"
                        }
                        numberOfLines={1}
                      >
                        {context?.guest === undefined ? null : (
                          <Text className="font-goat-medium text-adaptive-fuchsia-600-300">
                            {`${context.guest.name}  `}
                          </Text>
                        )}
                        {message ? (
                          <QueuedSender environmentId={target.environmentId} message={message} />
                        ) : null}
                        {title}
                      </Text>
                      {controls.isEditing ? (
                        <Text className="shrink-0 text-2xs uppercase tracking-wide text-primary">
                          Editing
                        </Text>
                      ) : null}
                    </Pressable>
                  </Menu>
                  {workflow?.canPromoteToSteer || workflow?.canSendNow ? (
                    // Outside the edit row and full row height, so a near miss never opens the editor.
                    <Pressable
                      accessibilityRole="button"
                      accessibilityLabel={
                        workflow?.canSendNow
                          ? gt("Send message {position} now", { position: index + 1 })
                          : gt("Steer with message {position} now", { position: index + 1 })
                      }
                      disabled={!controls.canSend}
                      onPress={() => void act(run.id, "steer")}
                      className="shrink-0 justify-center self-stretch pl-4 active:opacity-70 disabled:opacity-40"
                    >
                      <View className="min-h-9 flex-row items-center gap-1.5 rounded-full bg-primary px-4">
                        <SymbolView
                          name={workflow?.canSendNow ? "arrow.up" : "arrow.turn.left.up"}
                          size={13}
                          tintColorClassName="accent-primary-foreground"
                        />
                        <Text className="font-goat-medium text-sm text-primary-foreground">
                          {workflow?.canSendNow ? gt("Send now") : gt("Steer")}
                        </Text>
                      </View>
                    </Pressable>
                  ) : null}
                </View>
              </QueueRowSwipeable>
            </Animated.View>
          </QueueShiftedRow>
        );
      })}
    </ScrollView>
  );

  if (Platform.OS === "ios") {
    // Plain formSheets lack stack headers; host one in a nested native stack.
    return (
      <GestureHandlerRootView style={{ flex: 1 }}>
        <View collapsable={false} className="flex-1 bg-sheet">
          <ScreenStack style={{ flex: 1 }}>
            <Screen
              activityState={2}
              enabled
              isNativeStack
              screenId="thread-queue-sheet-native"
              scrollEdgeEffects={HEADER_SCROLL_EDGE_EFFECTS}
              style={{ backgroundColor: theme["--color-sheet"], flex: 1 }}
            >
              {content}
              <ScreenStackHeaderConfig
                backgroundColor={
                  NATIVE_LIQUID_GLASS_SUPPORTED ? "rgba(0,0,0,0)" : theme["--color-sheet-solid"]
                }
                color={theme["--color-foreground"]}
                headerRightBarButtonItems={[
                  {
                    type: "button",
                    icon: { name: "xmark", type: "sfSymbol" },
                    accessibilityLabel: "Close queued messages",
                    identifier: "thread-queue-close",
                    onPress: () => navigation.goBack(),
                  },
                ]}
                hideBackButton
                hideShadow={!NATIVE_LIQUID_GLASS_SUPPORTED}
                title="Queued"
                titleColor={theme["--color-foreground"]}
                titleFontSize={18}
                titleFontWeight="600"
                translucent={NATIVE_LIQUID_GLASS_SUPPORTED}
              />
            </Screen>
          </ScreenStack>
        </View>
        <FilePreviewModal source={previewFile} onRequestClose={() => setPreviewFile(null)} />
      </GestureHandlerRootView>
    );
  }

  return (
    <GestureHandlerRootView style={{ flex: 1 }}>
      <View collapsable={false} className="flex-1 bg-sheet">
        <NativeStackScreenOptions options={{ sheetCornerRadius: 28 }} />
        <AndroidSheetHeader title="Queued" onBack={() => navigation.goBack()} />
        <ScreenContent insetHorizontal={layout.usesSplitView}>{content}</ScreenContent>
      </View>
      <FilePreviewModal source={previewFile} onRequestClose={() => setPreviewFile(null)} />
    </GestureHandlerRootView>
  );
}

function QueueShiftedRow(props: {
  readonly offset: number;
  readonly dragging: boolean;
  readonly lifted: boolean;
  readonly onLayout: React.ComponentProps<typeof View>["onLayout"];
  readonly children: React.ReactNode;
}) {
  const { dragging, offset } = props;
  const style = useAnimatedStyle(() => ({
    transform: [
      {
        translateY: dragging
          ? withTiming(offset, { duration: 160, reduceMotion: ReduceMotion.System })
          : offset,
      },
    ],
  }));
  return (
    <Reanimated.View onLayout={props.onLayout} style={[style, { zIndex: props.lifted ? 1 : 0 }]}>
      {props.children}
    </Reanimated.View>
  );
}

function QueueRowSwipeable(props: {
  readonly enabled: boolean;
  readonly background: string;
  readonly onRemove: () => void;
  readonly children: React.ReactNode;
}) {
  const swipeableRef = useRef<SwipeableMethods | null>(null);
  return (
    <ReanimatedSwipeable
      ref={swipeableRef}
      enabled={props.enabled}
      friction={2}
      rightThreshold={40}
      overshootRight={false}
      // Require a clearly sideways swipe to avoid competing with sheet scroll and drag handles.
      failOffsetY={[-12, 12]}
      containerStyle={{ backgroundColor: props.background, flex: 1 }}
      childrenContainerStyle={{ backgroundColor: props.background }}
      onSwipeableOpen={(direction) => {
        if (direction !== "right") return;
        swipeableRef.current?.close();
        props.onRemove();
      }}
      renderRightActions={() => (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={REMOVE_QUEUED_MESSAGE_ACCESSIBILITY_LABEL}
          disabled={!props.enabled}
          onPress={() => {
            swipeableRef.current?.close();
            props.onRemove();
          }}
          className="items-center justify-center bg-danger active:opacity-70 disabled:opacity-40"
          style={{ width: REMOVE_ACTION_WIDTH }}
        >
          <SymbolView name="trash" size={16} tintColorClassName="accent-danger-foreground" />
          <Text className="pt-1 text-2xs font-goat-medium text-danger-foreground">Remove</Text>
        </Pressable>
      )}
    >
      {props.children}
    </ReanimatedSwipeable>
  );
}

function QueueAttachmentThumbnails(props: {
  readonly environmentId: EnvironmentId;
  readonly attachments: ReadonlyArray<ChatAttachment>;
  readonly onPressPreview: (source: FilePreviewSource) => void;
}) {
  const images = props.attachments.filter((attachment) => attachment.mimeType.startsWith("image/"));
  const gallery = images.map((attachment) => queueImagePreview(props.environmentId, attachment));
  const shown = images.slice(0, THUMBNAIL_LIMIT);
  const overflow = props.attachments.length - shown.length;
  if (props.attachments.length === 0) return null;
  return (
    <View className="shrink-0 flex-row items-center gap-1">
      {shown.map((attachment) => (
        <QueueAttachmentThumbnail
          key={attachment.id}
          environmentId={props.environmentId}
          attachment={attachment}
          onPress={() =>
            props.onPressPreview({ ...queueImagePreview(props.environmentId, attachment), gallery })
          }
        />
      ))}
      {overflow > 0 ? (
        <View className="h-6 min-w-6 items-center justify-center rounded bg-subtle px-1">
          <Text className="text-2xs tabular-nums text-foreground-muted">
            {shown.length === 0 ? `${overflow}` : `+${overflow}`}
          </Text>
        </View>
      ) : null}
    </View>
  );
}

function queueAttachmentResource(attachment: ChatAttachment) {
  return {
    _tag: "attachment",
    attachmentId: attachment.id,
    fileName: attachment.name,
    mimeType: attachment.mimeType,
    disposition: "inline",
  } as const;
}

function queueImagePreview(environmentId: EnvironmentId, attachment: ChatAttachment) {
  const resource = queueAttachmentResource(attachment);
  return {
    kind: "image",
    environmentId,
    resource,
    name: attachment.name,
    mimeType: attachment.mimeType,
    actionsSource: {
      name: attachment.name,
      mimeType: attachment.mimeType,
      environmentId,
      resource,
    },
  } as const;
}

function QueueAttachmentThumbnail(props: {
  readonly environmentId: EnvironmentId;
  readonly attachment: ChatAttachment;
  readonly onPress: () => void;
}) {
  const resource = queueAttachmentResource(props.attachment);
  const url = useAssetUrl(props.environmentId, resource);
  return (
    <Pressable
      accessibilityRole="imagebutton"
      accessibilityLabel={`Open ${props.attachment.name}`}
      hitSlop={6}
      onPress={props.onPress}
    >
      {url === null ? (
        <View className="h-6 w-6 rounded bg-subtle" />
      ) : (
        <Image
          source={assetImageSource(props.environmentId, resource, url)}
          cachePolicy="memory-disk"
          contentFit="cover"
          style={{ width: 24, height: 24, borderRadius: 4 }}
          accessibilityIgnoresInvertColors
        />
      )}
    </Pressable>
  );
}

function QueueDragHandle(props: {
  disabled: boolean;
  title: string;
  canMoveUp: boolean;
  canMoveDown: boolean;
  onStep: (action: "up" | "down") => void;
  onStart: () => void;
  onMove: (y: number) => void;
  onEnd: (y: number, success: boolean) => void;
}) {
  const onStart = useEffectEvent(() => props.onStart());
  const onMove = useEffectEvent((y: number) => props.onMove(y));
  const onEnd = useEffectEvent((y: number, success: boolean) => props.onEnd(y, success));
  // oxlint-disable-next-line react/capitalized-calls -- Gesture.Pan is a gesture factory, not a React component.
  const gesture = Gesture.Pan()
    .enabled(!props.disabled)
    .minDistance(0)
    .shouldCancelWhenOutside(false)
    .runOnJS(true)
    .onStart(() => onStart())
    .onUpdate((event) => onMove(event.translationY))
    .onFinalize((event, success) => onEnd(event.translationY, success));
  return (
    <GestureDetector gesture={gesture}>
      <View
        collapsable={false}
        accessible
        accessibilityRole="adjustable"
        accessibilityLabel={`Reorder ${props.title}`}
        accessibilityState={{ disabled: props.disabled }}
        accessibilityActions={[
          ...(props.canMoveUp ? [{ name: "decrement", label: "Move up" }] : []),
          ...(props.canMoveDown ? [{ name: "increment", label: "Move down" }] : []),
        ]}
        onAccessibilityAction={({ nativeEvent }) => {
          if (props.disabled) return;
          if (nativeEvent.actionName === "decrement" && props.canMoveUp) props.onStep("up");
          if (nativeEvent.actionName === "increment" && props.canMoveDown) props.onStep("down");
        }}
        className="h-12 w-8 items-center justify-center"
      >
        <SymbolView
          name="line.3.horizontal"
          size={16}
          tintColorClassName="accent-foreground-muted"
        />
      </View>
    </GestureDetector>
  );
}
