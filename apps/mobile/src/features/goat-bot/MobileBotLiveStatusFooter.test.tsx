// @vitest-environment jsdom
import type { OrchestrationV2ProjectedTurnItem } from "@goat/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const motion = vi.hoisted(() => ({
  appActive: true,
  reduced: false,
  repeatCalls: 0,
  cancelCalls: 0,
}));

vi.mock("react-native", () => ({
  View: (props: {
    children?: ReactNode;
    className?: string;
    style?: unknown;
    testID?: string;
    accessibilityLabel?: string;
    accessibilityLiveRegion?: string;
  }) => (
    <div
      data-testid={props.testID}
      data-class={props.className}
      data-style={JSON.stringify(props.style ?? null)}
      aria-label={props.accessibilityLabel}
      data-live={props.accessibilityLiveRegion}
    >
      {props.children}
    </div>
  ),
  Text: (props: { children?: ReactNode; className?: string; style?: unknown }) => (
    <span data-class={props.className} data-style={JSON.stringify(props.style ?? null)}>
      {props.children}
    </span>
  ),
  Pressable: (props: {
    children?: ReactNode;
    className?: string;
    accessibilityLabel?: string;
    onPress?: () => void;
  }) => (
    <button
      data-class={props.className}
      aria-label={props.accessibilityLabel}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    View: (props: { children?: ReactNode; className?: string; style?: unknown; testID?: string }) => (
      <div
        data-testid={props.testID}
        data-class={props.className}
        data-style={JSON.stringify(props.style ?? null)}
      >
        {props.children}
      </div>
    ),
  },
  cancelAnimation: () => {
    motion.cancelCalls += 1;
  },
  Easing: { inOut: (fn: unknown) => fn, quad: (v: number) => v },
  ReduceMotion: { System: "system" },
  useAnimatedStyle: (style: () => object) => style(),
  useSharedValue: <T,>(initial: T) => {
    const shared = { value: initial, set: (next: T) => void (shared.value = next) };
    return shared;
  },
  withDelay: (_ms: number, value: unknown) => value,
  withRepeat: (value: unknown) => {
    motion.repeatCalls += 1;
    return value;
  },
  withSequence: (...values: unknown[]) => values[0],
  withTiming: <T,>(value: T) => value,
}));
vi.mock("../../lib/appState", () => ({
  useAppActive: () => motion.appActive,
  useReduceMotionEnabled: () => motion.reduced,
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({ fontSize: 13, lineHeight: 18 }),
}));

import * as DateTime from "effect/DateTime";

import { deriveMobileBotLiveStatus, mobileBotDeliveredResultAt } from "./mobileBotLiveStatus";
import { MobileBotLiveStatusFooter } from "./MobileBotLiveStatusFooter";

let unmount: (() => Promise<void>) | null = null;
afterEach(async () => {
  await unmount?.();
  unmount = null;
  motion.appActive = true;
  motion.reduced = false;
  motion.repeatCalls = 0;
  motion.cancelCalls = 0;
});

async function draw(element: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(element));
  unmount = () => act(async () => root.unmount());
  return {
    container,
    rerender: (next: ReactNode) => act(async () => root.render(next)),
  };
}

const runningItem = (type: string, extra: Record<string, unknown> = {}) =>
  ({
    position: 0,
    visibility: "local",
    sourceThreadId: "bot",
    sourceItemId: "item-1",
    item: { id: "item-1", type, status: "running", ...extra },
  }) as unknown as OrchestrationV2ProjectedTurnItem;

it("derives all 5 live status states without leaking raw tool names", () => {
  // 1. Waiting on person -> quiet (null).
  expect(
    deriveMobileBotLiveStatus({
      chatRunStatus: "running",
      hasPendingRequest: true,
      turnsWaitingCount: 0,
      reading: false,
      streamingReplyCount: 0,
      visibleTurnItems: [runningItem("command_execution", { input: "rm -rf /tmp/x" })],
      activeBackgroundCount: 2,
      activityWait: null,
    }),
  ).toBeNull();
  expect(
    deriveMobileBotLiveStatus({
      chatRunStatus: "running",
      hasPendingRequest: false,
      turnsWaitingCount: 1,
      reading: false,
      streamingReplyCount: 0,
      visibleTurnItems: [],
      activeBackgroundCount: 0,
      activityWait: null,
    }),
  ).toBeNull();

  // 2. Thinking: active run before tool or stream.
  expect(
    deriveMobileBotLiveStatus({
      chatRunStatus: "running",
      hasPendingRequest: false,
      turnsWaitingCount: 0,
      reading: false,
      streamingReplyCount: 0,
      visibleTurnItems: [],
      activeBackgroundCount: 0,
      activityWait: null,
    }),
  ).toEqual({ kind: "phase", phase: "thinking", label: "Thinking" });

  // 3. Tool working: active running tool, zero raw tool names.
  expect(
    deriveMobileBotLiveStatus({
      chatRunStatus: "running",
      hasPendingRequest: false,
      turnsWaitingCount: 0,
      reading: false,
      streamingReplyCount: 0,
      visibleTurnItems: [runningItem("command_execution", { input: "git status" })],
      activeBackgroundCount: 0,
      activityWait: null,
    }),
  ).toEqual({ kind: "phase", phase: "working", label: "Working" });

  // 4. Streaming / wrapping up.
  expect(
    deriveMobileBotLiveStatus({
      chatRunStatus: "running",
      hasPendingRequest: false,
      turnsWaitingCount: 0,
      reading: false,
      streamingReplyCount: 1,
      visibleTurnItems: [runningItem("command_execution")],
      activeBackgroundCount: 0,
      activityWait: null,
    }),
  ).toEqual({ kind: "phase", phase: "wrapping_up", label: "Wrapping up" });

  // 5. Idle with active background work.
  expect(
    deriveMobileBotLiveStatus({
      chatRunStatus: null,
      hasPendingRequest: false,
      turnsWaitingCount: 0,
      reading: false,
      streamingReplyCount: 0,
      visibleTurnItems: [],
      activeBackgroundCount: 3,
      activityWait: null,
    }),
  ).toEqual({ kind: "background", count: 3, label: "Working · 3" });

  // Idle with nothing running.
  expect(
    deriveMobileBotLiveStatus({
      chatRunStatus: null,
      hasPendingRequest: false,
      turnsWaitingCount: 0,
      reading: false,
      streamingReplyCount: 0,
      visibleTurnItems: [],
      activeBackgroundCount: 0,
      activityWait: null,
    }),
  ).toBeNull();
});

// Live repro 2026-12-06 00:22 KST: after the bot's goat_send_to_user result, "• • • Thinking" stayed under the answer
// while the model closed its turn.
const time = (second: number) => DateTime.makeUnsafe(Date.parse("2026-12-06T00:22:00.000Z") + second * 1000);
const turnItem = (id: string, type: string, second: number, extra: Record<string, unknown> = {}) =>
  ({
    position: 0,
    visibility: "local",
    sourceThreadId: "bot",
    sourceItemId: id,
    item: { id, type, runId: "run-1", status: "completed", startedAt: time(second), completedAt: time(second), ...extra },
  }) as unknown as OrchestrationV2ProjectedTurnItem;
const person = (id: string, second: number, extra: Record<string, unknown> = {}) =>
  turnItem(id, "user_message", second, { inputIntent: "turn_start", ...extra });
const result = (second: number) =>
  ({
    ...turnItem("user-notified:9", "assistant_message", second, { phase: "final_answer", streaming: false }),
    visibility: "synthetic",
  }) as OrchestrationV2ProjectedTurnItem;
const sendCall = turnItem("send", "dynamic_tool", 2);

it("finds the active run's delivered result, reopened by a steer, new words or a later tool", () => {
  const answered = [person("in-1", 1), result(3), sendCall];
  expect(mobileBotDeliveredResultAt(answered, "run-1")).toBe(DateTime.toEpochMillis(time(3)));
  expect(mobileBotDeliveredResultAt(answered, "run-2")).toBeNull();
  expect(mobileBotDeliveredResultAt([person("in-1", 1), turnItem("ack", "assistant_message", 2, { streaming: false })], "run-1")).toBeNull();
  // The engine's own final answer is not a delivered goat_send_to_user result.
  expect(
    mobileBotDeliveredResultAt([person("in-1", 1), turnItem("codex", "assistant_message", 2, { phase: "final_answer", streaming: false })], "run-1"),
  ).toBeNull();
  expect(mobileBotDeliveredResultAt([...answered, person("in-2", 4, { inputIntent: "steer" })], "run-1")).toBeNull();
  expect(mobileBotDeliveredResultAt([...answered, turnItem("c-2", "command_execution", 5)], "run-1")).toBeNull();
  // A follow-up still waiting in the queue does not reopen the run.
  expect(
    mobileBotDeliveredResultAt([...answered, person("in-3", 4, { status: "pending", inputIntent: "queued_turn", runId: "in-3" })], "run-1"),
  ).toBe(DateTime.toEpochMillis(time(3)));
});

it("stays quiet after a delivered result, and says Working only for a tool started after it", () => {
  const status = (visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>, resultDeliveredAt: number | null) =>
    deriveMobileBotLiveStatus({
      chatRunStatus: "running",
      hasPendingRequest: false,
      turnsWaitingCount: 0,
      reading: false,
      streamingReplyCount: 0,
      visibleTurnItems,
      activeBackgroundCount: 0,
      activityWait: null,
      resultDeliveredAt,
    });
  const at = DateTime.toEpochMillis(time(3));
  expect(status([result(3)], at)).toBeNull();
  expect(status([result(3), turnItem("send", "dynamic_tool", 2, { status: "running" })], at)).toBeNull();
  expect(status([result(3), turnItem("later", "command_execution", 5, { status: "running" })], at)).toEqual({
    kind: "phase",
    phase: "working",
    label: "Working",
  });
  expect(status([], null)).toEqual({ kind: "phase", phase: "thinking", label: "Thinking" });
});

it("renders bare borderless bouncing dots + phase label and stops motion when reduced motion or !inView", async () => {
  const view = await draw(
    <MobileBotLiveStatusFooter
      status={{ kind: "phase", phase: "thinking", label: "Thinking" }}
      botName="GOAT Bot"
      inView
      onOpenWork={() => {}}
    />,
  );
  const row = view.container.querySelector('[data-testid="goat-bot-live-status"]');
  expect(row).not.toBeNull();
  expect(row?.textContent).toBe("Thinking");
  // Bare and borderless: no card/pill border classes around the phase row.
  expect(row?.getAttribute("data-class") ?? "").not.toMatch(/\bborder\b|\bbg-/);
  expect(view.container.querySelectorAll('[data-testid="goat-bot-live-dot"]')).toHaveLength(3);
  expect(motion.repeatCalls).toBe(3);

  // !inView falls back to static calm dots without starting new loops.
  motion.repeatCalls = 0;
  motion.cancelCalls = 0;
  await view.rerender(
    <MobileBotLiveStatusFooter
      status={{ kind: "phase", phase: "working", label: "Working" }}
      botName="GOAT Bot"
      inView={false}
      onOpenWork={() => {}}
    />,
  );
  expect(row?.textContent).toBe("Working");
  expect(motion.repeatCalls).toBe(0);
  expect(motion.cancelCalls).toBeGreaterThanOrEqual(3);

  // Reduced motion keeps dots static even when inView is true.
  await unmount?.();
  motion.reduced = true;
  motion.repeatCalls = 0;
  const reduced = await draw(
    <MobileBotLiveStatusFooter
      status={{ kind: "phase", phase: "wrapping_up", label: "Wrapping up" }}
      botName="GOAT Bot"
      inView
      onOpenWork={() => {}}
    />,
  );
  expect(reduced.container.textContent).toBe("Wrapping up");
  expect(motion.repeatCalls).toBe(0);
});

it("renders a subtle clickable neutral Working · N chip when idle with background work", async () => {
  const openWork = vi.fn();
  const view = await draw(
    <MobileBotLiveStatusFooter
      status={{ kind: "background", count: 2, label: "Working · 2" }}
      botName="GOAT Bot"
      inView
      onOpenWork={openWork}
    />,
  );
  const chip = view.container.querySelector<HTMLButtonElement>("button");
  expect(chip).not.toBeNull();
  expect(chip?.textContent).toContain("Working · 2");
  expect(chip?.getAttribute("data-class")).toContain("min-h-[44px]");
  await act(async () => chip?.click());
  expect(openWork).toHaveBeenCalledTimes(1);
});

it("P1-5: stops infinite BouncingDot animations when useAppActive() is false (app in background)", async () => {
  motion.appActive = true;
  const view = await draw(
    <MobileBotLiveStatusFooter
      status={{ kind: "phase", phase: "working", label: "Working" }}
      botName="GOAT Bot"
      inView
      onOpenWork={() => {}}
    />,
  );
  expect(motion.repeatCalls).toBe(3);

  motion.repeatCalls = 0;
  motion.cancelCalls = 0;
  motion.appActive = false;
  await view.rerender(
    <MobileBotLiveStatusFooter
      status={{ kind: "phase", phase: "working", label: "Working" }}
      botName="GOAT Bot"
      inView
      onOpenWork={() => {}}
    />,
  );
  expect(motion.repeatCalls).toBe(0);
  expect(motion.cancelCalls).toBeGreaterThanOrEqual(3);

  // Mounting while already backgrounded must start 0 infinite loops.
  await unmount?.();
  motion.appActive = false;
  motion.repeatCalls = 0;
  await draw(
    <MobileBotLiveStatusFooter
      status={{ kind: "phase", phase: "thinking", label: "Thinking" }}
      botName="GOAT Bot"
      inView
      onOpenWork={() => {}}
    />,
  );
  expect(motion.repeatCalls).toBe(0);
});
