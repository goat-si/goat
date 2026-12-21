import { secondTick } from "@goat2/client/clock";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { generalElapsed, generalStepName, generalTime, generalWorkCopy, projectGeneralWork, type GeneralState } from "@goat2/client-runtime/goat2/general-work-timeline";
import { botTaskWait, type BotWorkTask } from "@goat2/client-runtime/goatBot";
import { AuthOrchestrationOperateScope, type BotThreadRow, type ChannelUpdateTaskViewInput } from "@goat2/contracts";
import * as Option from "effect/Option";
import { lazy, Suspense, useState, useSyncExternalStore } from "react";
import { Pressable, ScrollView, Text, View } from "react-native";
import { AdaptiveOverlayFrame, AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { useFormattingLocale, useSafeGT } from "../../i18n/safeGT";
import { useReduceMotionEnabled } from "../../lib/appState";
import { useThreadShell } from "../../state/entities";
import { useEnvironmentScope } from "../../state/session";
import { useThreadDetail, useThreadVisibleTurnItems } from "../../state/use-thread-detail";
import type { MobileTaskChips } from "./mobileBotTaskStatus";
import { localizedTaskWait } from "./mobileBotTaskCopy";
import Animated, { FadeIn, ReduceMotion } from "react-native-reanimated";
import { SafeAreaProvider, SafeAreaView } from "react-native-safe-area-context";

const ThreadActions = lazy(async () => ({ default: (await import("./MobileGeneralThreadActions")).MobileGeneralThreadActions }));
const noTick = () => () => {};
type Worker = BotWorkTask["threads"][number];

export function choreWorker(entry: BotWorkTask | undefined | null, rows: readonly BotThreadRow[]) {
  const first = entry?.threads[0];
  if (!first || !entry || entry.threads.length !== 1 || entry.remote.length || entry.subagents.length) return null;
  const match = rows.find(row => row.kind === "coding" && row.taskId === entry.row.task.taskId &&
    row.environmentId === first.environmentId && row.threadId === first.threadId);
  return match?.kind === "coding" && match.workKind === "chore" ? first : null;
}

export function MobileGeneralWorkTimeline(props: {
  entry: BotWorkTask;
  worker: Worker;
  chips: MobileTaskChips;
  connected: boolean;
  visible: boolean;
  canUpdate: boolean;
  update: (input: ChannelUpdateTaskViewInput) => void;
  onBack: () => void;
  onDetails: () => void;
}) {
  const { entry: { row }, worker, connected } = props;
  const { task, view } = row;
  const copy = generalWorkCopy(useFormattingLocale());
  const gt = useSafeGT();
  const reduceMotion = useReduceMotionEnabled();
  const shell = useThreadShell(scopeThreadRef(worker.environmentId, worker.threadId));
  const mayOperate = useEnvironmentScope(worker.environmentId, AuthOrchestrationOperateScope);
  const detail = useThreadDetail(worker);
  const rows = useThreadVisibleTurnItems(worker);
  const [selection, select] = useState<{ id: string; run: string | null } | null>(null);
  const projection = Option.getOrNull(detail.data);
  const active = shell?.runtime?.activeRunId;
  // Home can lag behind the worker subscription in either direction. A finished run
  // older than the task's latest start belongs to the previous attempt.
  const latest = active ? projection?.runs.find(r => r.id === active) : projection?.runs.at(-1);
  const listedLive = task.status === "running" || task.status === "dispatching" || task.status === "received";
  const ended = generalTime(latest?.completedAt);
  const stale = !active && ended !== null && ended < Date.parse(task.completedAt ?? task.updatedAt);
  const run = stale && (listedLive || task.completedAt) ? undefined : latest;
  const wait = botTaskWait(row, props.chips.get(task.taskId));
  const error = detail.status === "deleted" || Option.isSome(detail.error);
  const terminal = run?.status === "completed" || run?.status === "failed" || run?.status === "interrupted";
  const liveRun = !terminal && (active || run?.status === "running" || run?.status === "starting");
  const state: GeneralState = !connected || error ? "unknown"
    : wait || task.status === "waiting_input" || run?.status === "waiting" ? "waiting"
    : liveRun ? "working"
    : task.status === "failed" || run?.status === "failed" ? "failed"
    : task.status === "cancelled" || run?.status === "interrupted" ? "stopped"
    : run?.status === "completed" ? "completed"
    : listedLive ? "working" : "unknown";
  const live = state === "working" || state === "waiting";
  const runId = active ?? run?.id ?? null;
  const now = useSyncExternalStore(live && props.visible ? secondTick.subscribe : noTick, secondTick.getSnapshot);
  const start = generalTime(run && run.id === runId ? run.startedAt : null);
  const end = live ? now : generalTime(run?.completedAt);
  const elapsed = start !== null && end !== null ? generalElapsed(end - start) : "";
  const timeline = projectGeneralWork({
    kind: "chore", state, now, runId, items: rows.map(row => row.item),
  });
  if (!timeline) return null;
  const { steps, result } = timeline;
  const selected = selection?.run === runId ? selection.id : null;
  const step = steps.find(s => s.id === selected);
  const ownThread = String(worker.threadId) === task.taskId;
  const close = () => select(null);
  return (
    <View className="flex-1 bg-screen">
      <View className="flex-row items-center justify-between">
        <Pressable accessibilityRole="button" onPress={props.onBack} className="min-h-14 min-w-14 justify-center">
          <Text className="text-foreground">‹ {copy.back}</Text>
        </Pressable>
        <Pressable accessibilityRole="button" onPress={props.onDetails} className="min-h-14 min-w-14 justify-center">
          <Text className="text-foreground-muted">{copy.details}</Text>
        </Pressable>
      </View>
      <ScrollView className="flex-1" contentContainerClassName="pt-2 pb-8">
        <Text accessibilityRole="header" className="text-lg font-semibold text-foreground">{task.title}</Text>
        <View className="flex-row items-center gap-2 py-1">
          <View className="size-2 rounded-full bg-foreground-muted" />
          <Text className="shrink text-foreground-muted tabular-nums">
            {!connected ? copy.offline : error ? copy.loadError : wait ? localizedTaskWait(wait, gt) : copy[state]}{elapsed && " · " + elapsed}
          </Text>
        </View>
        <View className="flex-row flex-wrap gap-5">
          {ownThread ? connected && shell && mayOperate && (
            <Suspense fallback={null}><ThreadActions thread={shell} /></Suspense>
          ) : connected && props.canUpdate && <>
            <Pressable accessibilityRole="button" className="min-h-14 min-w-14 justify-center" onPress={() => props.update({ taskId: task.taskId, pinned: !view.pinnedAt })}>
              <Text className="text-foreground">{view.pinnedAt ? copy.unpin : copy.pin}</Text>
            </Pressable>
            <Pressable accessibilityRole="button" className="min-h-14 min-w-14 justify-center" onPress={() => props.update({ taskId: task.taskId, done: !view.doneAt })}>
              <Text className="text-foreground">{view.doneAt ? copy.reopen : copy.done}</Text>
            </Pressable>
          </>}
        </View>
        {steps.map((s, index) => {
          const title = generalStepName(s, copy);
          const next = steps[index + 1];
          return (
            <Pressable key={s.id} accessibilityRole="button" accessibilityLabel={title + ", " + (s.state === "upcoming" ? copy.upcoming : s.state === "done" ? copy.completed : copy[state])}
              className="min-h-16 flex-row items-center gap-3 active:opacity-75" onPress={() => select({ id: s.id, run: runId })}>
              <View className="w-6 items-center justify-center self-stretch">
                {s.state === "done" ? <Text className="font-medium text-foreground-muted">✓</Text>
                  : s.state === "active" && !reduceMotion
                  ? <Animated.View entering={FadeIn.duration(900).reduceMotion(ReduceMotion.System)} className="size-2.5 rounded-full bg-foreground" />
                  : <View className={s.state === "upcoming" ? "size-2.5 rounded-full border border-foreground-muted" : "size-2.5 rounded-full bg-foreground"} />}
                {next && <View className={next.state === "upcoming" ? "absolute top-11 h-10 border-l border-dashed border-border" : "absolute top-11 h-10 w-px bg-border"} />}
              </View>
              <Text numberOfLines={1} className={s.state === "active" ? "flex-1 font-medium text-foreground" : "flex-1 text-foreground-muted"}>{title}</Text>
              {s.count > 0 && <Text className="text-xs text-foreground-muted tabular-nums">×{s.count}{s.elapsedMs !== null && " · " + generalElapsed(s.elapsedMs)}</Text>}
            </Pressable>
          );
        })}
        {result && <Pressable accessibilityRole="button" className="min-h-12 gap-1 rounded-xl border border-border p-4" onPress={() => select({ id: "result", run: runId })}>
          <Text className="font-medium text-foreground">{result.files.join(", ") || copy.result}</Text>
          {!!result.text && <Text numberOfLines={2} className="text-foreground-muted">{result.text}</Text>}
        </Pressable>}
        <Text className="pt-4 text-sm text-foreground-muted">{copy.note}</Text>
      </ScrollView>
      <AdaptiveSheetContainer layout="window" visible={props.visible && (!!step || (selected === "result" && !!result))} transparent animationType={reduceMotion ? "none" : "slide"} onRequestClose={close}>
        <SafeAreaProvider style={{ flex: 1 }}>
          <View className="flex-1 bg-backdrop">
            {/* Any tap outside the card closes it, on either side of a fold and beside a capped card. */}
            <Pressable accessibilityLabel={copy.close} onPress={close} className="absolute inset-0" />
            <AdaptiveOverlayFrame className="justify-end">
            <View pointerEvents="none" className="flex-1" />
            <View className="max-h-[75%] w-full max-w-[640px] self-center rounded-t-3xl bg-screen px-5 pb-8 pt-3" accessibilityViewIsModal>
              <SafeAreaView edges={["bottom", "left", "right"]} style={{ flexShrink: 1 }}>
                <View className="h-1 w-9 self-center rounded-full bg-border" />
                <View className="flex-row items-center justify-between gap-3">
                  <Text className="flex-1 font-semibold text-foreground">{step ? generalStepName(step, copy) : copy.result}</Text>
                  <Pressable accessibilityRole="button" className="min-h-14 min-w-14 justify-center" onPress={close}>
                    <Text className="text-foreground">{copy.close}</Text>
                  </Pressable>
                </View>
                <ScrollView contentContainerClassName="gap-3 pb-4">
                  <Text selectable className="text-foreground">{step ? step.details.join("\n\n") || step.label || task.title :
                    selected === "result" && result ? [...result.files, result.text].join("\n\n") : ""}</Text>
                </ScrollView>
              </SafeAreaView>
            </View>
            </AdaptiveOverlayFrame>
          </View>
        </SafeAreaProvider>
      </AdaptiveSheetContainer>
    </View>
  );
}
