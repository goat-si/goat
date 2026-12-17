import { LegendList, type LegendListRef } from "@legendapp/list/react-native";
import { SheetHeader } from "../../components/ui/SheetHeader";
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { Animated, Pressable, useWindowDimensions, View } from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { Gesture, GestureDetector, GestureHandlerRootView } from "react-native-gesture-handler";
import Reanimated, { ReduceMotion, useAnimatedStyle, withTiming } from "react-native-reanimated";
import { threadDragGapOffset } from "./threadDragGap";
import { SafeAreaProvider, SafeAreaView } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { deriveThreadArrangementSizing } from "../../lib/layout";
import { threadListEnvironmentsAtom } from "../../state/presentation";
import { environmentServerConfigsAtom } from "../../state/server";
import {
  launchSubagentRowsAtom,
  steadyNavigationThreadShellsAtom,
  steadyShellsHoldingAtom,
} from "../../state/threads";
import { useOlderSettledShelf, useOlderSettledShelfGrowth } from "../../state/olderSettledShelf";
import { pendingThreadOrderAtom, threadDropBusyAtom } from "../../state/thread-order";
import { queuedThreadKeysAtom } from "../../state/use-thread-outbox";
import { useThreadListActions } from "../home/useThreadListActions";
import { hiddenGoatBotThreadKeysAtom } from "./goatBotThreadVisibility";
import { threadArrangementSections } from "./threadArrangementSections";
import { heldPriorityKeys, subscribeHeldPriorityKeys } from "./threadListV2PriorityHolds";
import {
  createThreadMovePlanner,
  threadDragAction,
  type ThreadMoveDestination,
} from "./threadOrder";
import {
  THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
  THREAD_LIST_V2_SETTLED_PAGE_COUNT,
} from "./threadListV2";
import { useThreadListV2ShelfPreferences } from "./use-thread-list-v2-shelf-preferences";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { isRemoteMachineThread } from "../fleet/threadMachine";

const keyOf = (thread: EnvironmentThreadShell) => scopedThreadKey(thread.environmentId, thread.id);
type Section = "pinned" | "active" | "snoozed" | "settled";
type Destination = Exclude<ThreadMoveDestination, string>;
type Row = {
  key: string;
  section: Section;
  thread?: EnvironmentThreadShell;
  /** The Settled section's "Show more" row. */
  more?: true;
  offset: number;
  height: number;
};
type Drag = {
  orderVersion: string;
  sourceSection: Section;
  thread: EnvironmentThreadShell;
  startY: number;
  translation: number;
  destination: Destination | null;
};

function ArrangementRow(props: {
  height: number;
  offset: number;
  lifted: boolean;
  dragging: boolean;
  children: ReactNode;
}) {
  const { dragging, offset, lifted } = props;
  const style = useAnimatedStyle(() => ({
    transform: [
      {
        translateY: dragging
          ? withTiming(offset, { duration: 160, reduceMotion: ReduceMotion.System })
          : offset,
      },
    ],
    opacity: lifted ? 0 : 1,
  }));
  return (
    <Reanimated.View
      style={[{ height: props.height }, style]}
      className="flex-row items-center border-b border-border-subtle px-5"
    >
      {props.children}
    </Reanimated.View>
  );
}

interface DragHandleCallbacks {
  readonly onStart: () => void;
  readonly onMove: (translation: number) => void;
  readonly onEnd: (cancelled: boolean) => void;
}

function createDragHandleController(initial: DragHandleCallbacks) {
  let current = initial;
  const setHandlers = (next: DragHandleCallbacks) => {
    current = next;
  };
  const createGesture = (disabled: boolean) =>
    // oxlint-disable-next-line react/capitalized-calls -- Gesture.Pan is a gesture factory, not a React component.
    Gesture.Pan()
      .enabled(!disabled)
      .minDistance(0)
      .shouldCancelWhenOutside(false)
      .runOnJS(true)
      .onStart(() => current.onStart())
      .onUpdate((event) => current.onMove(event.translationY))
      .onEnd((event) => current.onMove(event.translationY))
      .onFinalize((_, success) => current.onEnd(!success));
  return { setHandlers, createGesture };
}

function DragHandle(props: {
  title: string;
  disabled: boolean;
  onStart: () => void;
  onMove: (translation: number) => void;
  onEnd: (cancelled: boolean) => void;
  onStep: (direction: "up" | "down") => void;
  sectionActions: readonly { name: "pinned" | "active" | "settled"; label: string }[];
  onSectionMove: (section: "pinned" | "active" | "settled") => void;
  canMoveUp: boolean;
  canMoveDown: boolean;
}) {
  const { onStart, onMove, onEnd } = props;
  const [controller] = useState(() => createDragHandleController({ onStart, onMove, onEnd }));
  useLayoutEffect(() => {
    controller.setHandlers({ onStart, onMove, onEnd });
  }, [controller, onStart, onMove, onEnd]);
  const gesture = useMemo(
    () => controller.createGesture(props.disabled),
    [controller, props.disabled],
  );
  return (
    <GestureDetector gesture={gesture}>
      <View
        collapsable={false}
        accessible
        accessibilityRole="adjustable"
        accessibilityLabel={`Reorder ${props.title}`}
        accessibilityHint="Move up and Move down reorder within this section. Other actions move between sections."
        accessibilityState={{ disabled: props.disabled }}
        accessibilityActions={[
          ...props.sectionActions,
          ...(props.canMoveUp ? [{ name: "decrement", label: "Move up" }] : []),
          ...(props.canMoveDown ? [{ name: "increment", label: "Move down" }] : []),
        ]}
        onAccessibilityAction={({ nativeEvent }) => {
          if (props.disabled) return;
          const sectionAction = props.sectionActions.find(
            (action) => action.name === nativeEvent.actionName,
          );
          if (sectionAction) props.onSectionMove(sectionAction.name);
          if (nativeEvent.actionName === "decrement" && props.canMoveUp) props.onStep("up");
          if (nativeEvent.actionName === "increment" && props.canMoveDown) props.onStep("down");
        }}
        style={{
          width: 48,
          height: 48,
          alignItems: "center",
          justifyContent: "center",
          opacity: props.disabled ? 0.3 : 1,
        }}
      >
        <SymbolView
          name="line.3.horizontal"
          size={22}
          tintColorClassName="accent-foreground-muted"
        />
      </View>
    </GestureDetector>
  );
}

export function ThreadArrangementSheet(props: { onClose: () => void }) {
  const { appearance } = useAppearancePreferences();
  const { fontScale } = useWindowDimensions();
  const { rowHeight, headerHeight } = deriveThreadArrangementSizing({
    baseFontSize: appearance.baseFontSize,
    fontScale,
  });
  const allThreads = useAtomValue(steadyNavigationThreadShellsAtom);
  const threads = useMemo(
    () => allThreads.filter((thread) => !isRemoteMachineThread(thread)),
    [allThreads],
  );
  const launchOwners = useAtomValue(launchSubagentRowsAtom);
  const hiddenBotThreadKeys = useAtomValue(hiddenGoatBotThreadKeysAtom);
  const configs = useAtomValue(environmentServerConfigsAtom);
  const listEnvironments = useAtomValue(threadListEnvironmentsAtom);
  const queuedThreadKeys = useAtomValue(queuedThreadKeysAtom);
  const pendingOrder = useAtomValue(pendingThreadOrderAtom);
  const dropBusy = useAtomValue(threadDropBusyAtom);
  const holdingRows = useAtomValue(steadyShellsHoldingAtom);
  const { moveThread } = useThreadListActions();
  const { workingShelfEnabled } = useThreadListV2ShelfPreferences();
  const [now, setNow] = useState(() => new Date().toISOString());
  const [expanded, setExpanded] = useState({ snoozed: false, settled: false });
  const [settledVisibleCount, setSettledVisibleCount] = useState(
    THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
  );
  // Older settled threads load in pages, as in the thread list.
  const olderSettledShelf = useOlderSettledShelf({
    scopes: [...configs.keys()].map((environmentId) => ({ environmentId, projectIds: null })),
    expanded: expanded.settled,
    visibleCount: settledVisibleCount,
  });
  useEffect(() => {
    const wakeAt = Math.min(
      ...threads.flatMap((thread) => {
        const at = Date.parse(thread.snoozedUntil ?? "");
        return at > Date.parse(now) ? [at] : [];
      }),
    );
    if (!Number.isFinite(wakeAt)) return;
    const timer = setTimeout(
      () => setNow(new Date().toISOString()),
      Math.min(Math.max(0, wakeAt - Date.now()) + 1, 2_147_483_647),
    );
    return () => clearTimeout(timer);
  }, [threads, now]);
  // Rows a thread list holds in Priority stay out of arranging; they change as lists clear them.
  const heldPriority = useSyncExternalStore(subscribeHeldPriorityKeys, heldPriorityKeys);
  const sections = useMemo(
    () =>
      threadArrangementSections({
        threads,
        now,
        queuedThreadKeys,
        pendingOrder,
        hiddenBotThreadKeys,
        workingShelfEnabled,
        launchOwners,
        settlementEnvironmentIds: new Set(
          [...configs].flatMap(([id, config]) =>
            config.environment.capabilities.threadSettlement ? [id] : [],
          ),
        ),
        snoozeEnvironmentIds: new Set(
          [...configs].flatMap(([id, config]) =>
            config.environment.capabilities.threadSnooze ? [id] : [],
          ),
        ),
      }),
    [
      threads,
      configs,
      now,
      queuedThreadKeys,
      pendingOrder,
      workingShelfEnabled,
      hiddenBotThreadKeys,
      launchOwners,
      // oxlint-disable-next-line react/memo-dependencies -- the sections read held rows from their store; this snapshot changes with it
      heldPriority,
    ],
  );
  const listedSettled = sections.settled.filter(olderSettledShelf.isListed);
  useOlderSettledShelfGrowth(olderSettledShelf, listedSettled);
  const visibleSettled = listedSettled.slice(0, settledVisibleCount);
  const settledCount = sections.settled.length + olderSettledShelf.unloadedCount(threads);
  const planners = useMemo(() => {
    const planner = (section: "pinned" | "active") =>
      createThreadMovePlanner({
        ordered: sections[section],
        allThreads: threads,
        section,
        reorderableEnvironmentIds:
          section === "pinned"
            ? listEnvironments.pinReorderEnvironmentIds
            : workingShelfEnabled
              ? new Set()
              : listEnvironments.activeReorderEnvironmentIds,
      });
    return { pinned: planner("pinned"), active: planner("active") };
  }, [sections, threads, listEnvironments, workingShelfEnabled]);
  const rows = useMemo(() => {
    const result: Row[] = [];
    let offset = 0;
    for (const section of ["pinned", "active", "snoozed", "settled"] as const) {
      if (section === "snoozed" && sections[section].length === 0) continue;
      result.push({ key: section, section, offset, height: headerHeight });
      offset += headerHeight;
      if ((section === "snoozed" || section === "settled") && !expanded[section]) continue;
      for (const thread of section === "settled" ? visibleSettled : sections[section]) {
        result.push({ key: keyOf(thread), section, thread, offset, height: rowHeight });
        offset += rowHeight;
      }
      if (section === "settled" && settledCount > visibleSettled.length) {
        result.push({ key: "settled-more", section, more: true, offset, height: rowHeight });
        offset += rowHeight;
      }
    }
    return result;
  }, [sections, expanded, visibleSettled, settledCount, rowHeight, headerHeight]);
  const list = useRef<LegendListRef>(null);
  const geometry = useRef({ height: 0, offset: 0 });
  const drag = useRef<Drag | null>(null);
  const frame = useRef<number | null>(null);
  const [preview, setPreview] = useState<Drag | null>(null);
  const [translateY] = useState(() => new Animated.Value(0));
  const latest = useRef({ rows, planners, moveThread });
  useLayoutEffect(() => {
    latest.current = { rows, planners, moveThread };
  });

  function stop() {
    if (frame.current !== null) cancelAnimationFrame(frame.current);
    frame.current = null;
    drag.current = null;
    setPreview(null);
  }
  const orderVersion = rows
    .map(
      (row) => `${row.key}:${row.height}:${row.thread?.pinOrderKey}:${row.thread?.activeOrderKey}`,
    )
    .join("|");
  useEffect(() => {
    // oxlint-disable-next-line react/exhaustive-effect-dependencies, react/set-state-in-effect -- A changed thread order cancels the in-progress drag and clears its preview; stop only touches refs and state setters.
    stop();
  }, [orderVersion]);
  useEffect(
    () => () => {
      if (frame.current !== null) cancelAnimationFrame(frame.current);
    },
    [],
  );

  function update(translation: number) {
    const current = drag.current;
    if (current === null) return;
    current.translation = translation;
    const { height, offset } = geometry.current;
    const y = current.startY + translation;
    translateY.setValue(Math.max(0, Math.min(height - rowHeight, y - rowHeight / 2)));
    const contentY = Math.max(0, y + offset);
    const target =
      latest.current.rows.find((row) => contentY < row.offset + row.height) ??
      latest.current.rows.at(-1);
    let destination: Destination | null = null;
    if (
      target &&
      y >= 0 &&
      y <= height &&
      (target.section === "pinned" || target.section === "active" || target.section === "settled")
    ) {
      const candidate: Destination = {
        section: target.section,
        targetId: target.thread ? target.key : null,
        placement:
          !target.thread || contentY < target.offset + target.height / 2 ? "before" : "after",
      };
      if (target.section === "settled") {
        if (
          current.sourceSection !== "settled" &&
          configs.get(current.thread.environmentId)?.environment.capabilities.threadSettlement
        )
          destination = { section: "settled", targetId: null, placement: "before" };
      } else if (latest.current.planners[target.section](keyOf(current.thread), candidate) !== null)
        destination = candidate;
    }
    const prevDest = current.destination;
    const prevTargetId = prevDest?.targetId;
    const nextTargetId = destination?.targetId;
    const prevSection = prevDest?.section;
    const nextSection = destination?.section;
    const prevPlacement = prevDest?.placement;
    const nextPlacement = destination?.placement;
    if (
      prevTargetId !== nextTargetId ||
      prevSection !== nextSection ||
      prevPlacement !== nextPlacement
    ) {
      current.destination = destination;
      setPreview({ ...current });
    }
  }
  function start(row: Row) {
    if (!row.thread || preview !== null) return;
    drag.current = {
      orderVersion,
      sourceSection: row.section,
      thread: row.thread,
      startY: row.offset + row.height / 2 - geometry.current.offset,
      translation: 0,
      destination: null,
    };
    setPreview({ ...drag.current });
    update(0);
    // oxlint-disable-next-line react/purity -- runs in an event handler (oxc#27309)
    let last = performance.now();
    const tick = () => {
      const current = drag.current;
      if (!current) return;
      const timestamp = performance.now();
      const dt = Math.min(timestamp - last, 32);
      last = timestamp;
      const bounds = geometry.current;
      const y = current.startY + current.translation;
      const speed =
        y < 48
          ? -Math.min(1, (48 - y) / 48)
          : y > bounds.height - 48
            ? Math.min(1, (y - bounds.height + 48) / 48)
            : 0;
      const tail = latest.current.rows.at(-1);
      const maximum = Math.max(0, (tail ? tail.offset + tail.height : 0) - bounds.height);
      const offset = Math.max(0, Math.min(maximum, bounds.offset + speed * dt * 0.5));
      if (offset !== bounds.offset) {
        bounds.offset = offset;
        void list.current?.scrollToOffset({ offset, animated: false });
        update(current.translation);
      }
      frame.current = requestAnimationFrame(tick);
    };
    frame.current = requestAnimationFrame(tick);
  }
  const visiblePreview = preview?.orderVersion === orderVersion ? preview : null;
  const sourceRow = visiblePreview
    ? rows.find((row) => row.key === keyOf(visiblePreview.thread))
    : undefined;
  const destination = visiblePreview?.destination;
  const targetRow = destination
    ? rows.find(
        (row) =>
          row.section === destination.section &&
          row.key === (destination.targetId ?? destination.section),
      )
    : undefined;
  const insertionOffset = targetRow
    ? targetRow.offset +
      (!targetRow.thread || destination?.placement === "after" ? targetRow.height : 0)
    : sourceRow?.offset;
  return (
    <AdaptiveSheetContainer
      className="flex-1 bg-screen"
      visible
      animationType="slide"
      presentationStyle="fullScreen"
      onRequestClose={props.onClose}
    >
      <GestureHandlerRootView style={{ flex: 1 }}>
        {/* A Modal is its own native hierarchy, so measure its own safe area, including side
            insets for the camera, instead of the presenting screen's. */}
        <SafeAreaProvider style={{ flex: 1 }}>
          <View className="flex-1 bg-screen">
            <SafeAreaView style={{ flex: 1 }}>
              <SheetHeader
                presentation="inline"
                title="Arrange threads"
                onClose={props.onClose}
                accessibilityLabel="Close arrange threads"
              />
              <Text className="px-5 pb-3 text-sm text-foreground-muted">
                Drag to reorder, pin, or settle. Changes save when you drop.
              </Text>
              <View
                onLayout={(event) => {
                  geometry.current.height = event.nativeEvent.layout.height;
                }}
                className="flex-1"
                style={{ overflow: "hidden" }}
              >
                <LegendList
                  key={`${rowHeight}:${headerHeight}`}
                  recycleItems={false} // Animated gap state must stay with its thread.
                  estimatedItemSize={rowHeight} // Thread rows use this height; headers have their own fixed height.
                  getFixedItemSize={(row) => row.height}
                  alwaysRender={sourceRow ? { keys: [sourceRow.key] } : undefined}
                  extraData={{ visiblePreview, sourceRow, insertionOffset, planners, configs, expanded, dropBusy, pendingOrder, holdingRows, listEnvironments, olderSettledShelf, settledCount, visibleSettled, sections, moveThread }}
                  ref={list}
                  data={rows}
                  keyExtractor={(row) => row.key}
                  scrollEnabled={visiblePreview === null}
                  onScroll={(event) => {
                    geometry.current.offset = event.nativeEvent.contentOffset.y;
                  }}
                  scrollEventThrottle={16}
                  renderItem={({ item }) => {
                    const thread = item.thread;
                    const planner =
                      item.section === "pinned" || item.section === "active"
                        ? planners[item.section]
                        : null;
                    const capabilities =
                      thread && configs.get(thread.environmentId)?.environment.capabilities;
                    const sectionActions = thread
                      ? (["pinned", "active", "settled"] as const).flatMap<{
                          name: "pinned" | "active" | "settled";
                          label: string;
                        }>((section) => {
                          if (section === item.section) return [];
                          const label = threadDragAction(item.section, section);
                          if (!label) return [];
                          if (section === "settled")
                            return capabilities?.threadSettlement ? [{ name: section, label }] : [];
                          if (
                            ((section === "pinned" || thread.pinnedAt != null) &&
                              !capabilities?.threadPinning) ||
                            (section === "active" &&
                              item.section === "settled" &&
                              !capabilities?.threadSettlement) ||
                            (section === "active" &&
                              item.section === "snoozed" &&
                              !capabilities?.threadSnooze)
                          )
                            return [];
                          return planners[section](item.key, {
                            section,
                            targetId: null,
                            placement: "before",
                          })
                            ? [{ name: section, label }]
                            : [];
                        })
                      : [];
                    return (
                      <ArrangementRow
                        height={item.height}
                        dragging={visiblePreview !== null}
                        lifted={item.key === sourceRow?.key}
                        offset={
                          sourceRow && insertionOffset !== undefined
                            ? threadDragGapOffset(
                                item.offset,
                                sourceRow.offset,
                                sourceRow.height,
                                insertionOffset,
                              )
                            : 0
                        }
                      >
                        {thread ? (
                          <>
                            <Text numberOfLines={2} className="flex-1 text-base">
                              {thread.title}
                            </Text>
                            <DragHandle
                              title={thread.title}
                              disabled={
                                dropBusy ||
                                pendingOrder !== null ||
                                holdingRows ||
                                !(
                                  listEnvironments.pinReorderEnvironmentIds.has(
                                    thread.environmentId,
                                  ) ||
                                  listEnvironments.activeReorderEnvironmentIds.has(
                                    thread.environmentId,
                                  )
                                )
                              }
                              sectionActions={sectionActions}
                              onSectionMove={(section) => {
                                void moveThread(thread, {
                                  section,
                                  targetId: null,
                                  placement: "before",
                                });
                              }}
                              canMoveUp={planner?.(item.key, "up") != null}
                              canMoveDown={planner?.(item.key, "down") != null}
                              onStep={(direction) => {
                                void moveThread(thread, direction);
                              }}
                              onStart={() => start(item)}
                              onMove={update}
                              onEnd={(cancelled) => {
                                const current = drag.current;
                                if (cancelled || !current?.destination) {
                                  stop();
                                  return;
                                }
                                if (frame.current !== null) cancelAnimationFrame(frame.current);
                                frame.current = null;
                                drag.current = null;
                                void moveThread(current.thread, current.destination).finally(stop);
                              }}
                            />
                          </>
                        ) : item.more ? (
                          <Pressable
                            disabled={olderSettledShelf.loading}
                            className="flex-1 justify-center self-stretch"
                            onPress={() => {
                              olderSettledShelf.retry();
                              setSettledVisibleCount(
                                (count) => count + THREAD_LIST_V2_SETTLED_PAGE_COUNT,
                              );
                            }}
                          >
                            <Text className="text-sm text-foreground-muted">
                              {olderSettledShelf.loading
                                ? "Loading"
                                : olderSettledShelf.failed
                                  ? "Could not load older threads. Retry"
                                  : `Show more (${settledCount - visibleSettled.length} settled hidden)`}
                            </Text>
                          </Pressable>
                        ) : (
                          <Pressable
                            disabled={item.section === "pinned" || item.section === "active"}
                            className="flex-1 justify-center self-stretch"
                            onPress={() => {
                              const section = item.section;
                              if (section === "snoozed" || section === "settled")
                                setExpanded((value) => ({ ...value, [section]: !value[section] }));
                            }}
                          >
                            <Text className="text-sm font-goat-semibold text-foreground-muted">
                              {item.section[0]!.toUpperCase() + item.section.slice(1)} (
                              {item.section === "settled"
                                ? settledCount
                                : sections[item.section].length}
                              )
                            </Text>
                          </Pressable>
                        )}
                      </ArrangementRow>
                    );
                  }}
                />
                {visiblePreview ? (
                  <Animated.View
                    pointerEvents="none"
                    className="absolute left-5 right-5 justify-center rounded-xl border border-border bg-screen px-4"
                    style={{ top: 0, height: rowHeight, transform: [{ translateY }] }}
                  >
                    <Text
                      numberOfLines={visiblePreview.destination?.section ? 1 : 2}
                      className="text-base font-goat-medium"
                    >
                      {visiblePreview.thread.title}
                    </Text>
                    {visiblePreview.destination?.section ? (
                      <Text className="text-xs text-foreground-muted">
                        {threadDragAction(
                          visiblePreview.sourceSection,
                          visiblePreview.destination.section,
                        )}
                      </Text>
                    ) : null}
                  </Animated.View>
                ) : null}
              </View>
            </SafeAreaView>
          </View>
        </SafeAreaProvider>
      </GestureHandlerRootView>
    </AdaptiveSheetContainer>
  );
}
