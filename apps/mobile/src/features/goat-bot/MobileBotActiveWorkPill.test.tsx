// @vitest-environment jsdom
// Active Work live pill (Bot Chat, phone): one quiet pill naming the workers GOAT Bot left running, beside its own live
// status. Hidden at 0 and while the chat waits on the person; one task opens in one tap, several open a compact picker.
import type { ChannelTaskChip, ChannelTaskId, EnvironmentId, ThreadId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const motion = vi.hoisted(() => ({ appActive: true, reduced: false, repeatCalls: 0 }));

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; className?: string; testID?: string; accessibilityLabel?: string }) => (
    <div data-testid={props.testID} data-class={props.className} aria-label={props.accessibilityLabel}>
      {props.children}
    </div>
  ),
  Text: (props: { children?: ReactNode; className?: string }) => <span data-class={props.className}>{props.children}</span>,
  Pressable: (props: {
    children?: ReactNode;
    className?: string;
    testID?: string;
    accessibilityLabel?: string;
    accessibilityState?: { readonly expanded?: boolean };
    onPress?: () => void;
  }) => (
    <button
      data-testid={props.testID}
      data-class={props.className}
      aria-label={props.accessibilityLabel}
      aria-expanded={props.accessibilityState?.expanded}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    View: (props: { children?: ReactNode; className?: string; testID?: string }) => (
      <div data-testid={props.testID} data-class={props.className}>
        {props.children}
      </div>
    ),
  },
  cancelAnimation: () => {},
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
vi.mock("./MobileBotSvgChips", () => ({
  MobileSlackLogo: (props: { testID?: string }) => <i data-testid={props.testID} data-slack-logo="" />,
}));

import type { GoatBotKeptWork } from "./useKeptWhileOffline";
import { deriveSessionLiveStatus, mobileActiveWorkTarget, mobileBotActiveWork, type MobileBotActiveWork } from "./mobileBotLiveStatus";
import { MobileBotLiveStatusFooter } from "./MobileBotLiveStatusFooter";

let unmount: (() => Promise<void>) | null = null;
afterEach(async () => {
  await unmount?.();
  unmount = null;
  motion.appActive = true;
  motion.reduced = false;
  motion.repeatCalls = 0;
});

async function draw(element: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(element));
  unmount = () => act(async () => root.unmount());
  return container;
}

const ENV = "env-1" as EnvironmentId;
const taskId = (id: string) => id as ChannelTaskId;
const row = (id: string, title: string, status: string, worker?: { environmentId: EnvironmentId; threadId: ThreadId }) => ({
  kind: "task" as const,
  task: { taskId: taskId(id), title, status, updatedAt: "2026-12-06T00:00:00Z" },
  ...(worker ? { worker } : {}),
});
const kept = (rows: ReadonlyArray<ReturnType<typeof row>>): GoatBotKeptWork =>
  ({ scope: "s", list: { rows, remoteWork: [], mainMessageCount: 0 } }) as unknown as GoatBotKeptWork;
const chip = (id: string, title: string, status: string, worker?: { environmentId: EnvironmentId; threadId: ThreadId; host?: string }): ChannelTaskChip =>
  ({ taskId: taskId(id), kind: "work", title, status, ...(worker ? { worker } : {}) }) as unknown as ChannelTaskChip;

const one: MobileBotActiveWork[] = [{ taskId: taskId("a"), title: "Build APK", worker: { environmentId: ENV, threadId: "w-a" as ThreadId } }];
const two: MobileBotActiveWork[] = [...one, { taskId: taskId("b"), title: "Write release notes", worker: null }];

describe("mobileBotActiveWork", () => {
  it("is empty when nothing runs", () => {
    expect(mobileBotActiveWork(null, new Map())).toEqual([]);
    expect(mobileBotActiveWork(kept([row("d", "Done", "completed")]), new Map([["c", chip("c", "Old", "failed")]]))).toEqual([]);
  });

  it("lists each running task once, with its local worker thread when known", () => {
    const work = mobileBotActiveWork(
      kept([row("a", "Build APK", "running", { environmentId: ENV, threadId: "w-a" as ThreadId }), row("d", "Done", "completed")]),
      new Map([
        ["a", chip("a", "Build APK", "running")],
        ["b", chip("b", "Write release notes", "running", { environmentId: ENV, threadId: "w-b" as ThreadId, host: "mini" })],
        // Received or still being dispatched is not running yet (the web counts running workers only).
        ["c", chip("c", "Queued", "dispatching")],
        ["e", chip("e", "Just in", "received")],
      ]),
    );
    expect(work).toEqual([
      { taskId: "a", title: "Build APK", worker: { environmentId: ENV, threadId: "w-a" } },
      // A worker on another machine is not opened from here: the task's own screen is.
      { taskId: "b", title: "Write release notes", worker: null },
    ]);
  });

  it("opens the worker thread, else the task's own screen, else Home", () => {
    expect(mobileActiveWorkTarget(one[0]!, true)).toEqual({ kind: "thread", environmentId: ENV, threadId: "w-a" });
    expect(mobileActiveWorkTarget(two[1]!, true)).toEqual({ kind: "task", taskId: "b", title: "Write release notes" });
    expect(mobileActiveWorkTarget(two[1]!, false)).toEqual({ kind: "home" });
  });
});

describe("live status while the bot's computer is offline", () => {
  const base = {
    visible: true, chatShell: null, historyProjection: null, visibleTurnItems: [], streamingReplyCount: 0,
    reading: false, turnsWaitingCount: 0, activeWork: one, activity: null,
  } as const;

  it("shows no Active Work (nor any busy status) from a kept, possibly stale list while offline", () => {
    expect(deriveSessionLiveStatus({ ...base, connected: true })).toEqual({ kind: "background", count: 1 });
    expect(deriveSessionLiveStatus({ ...base, connected: false })).toBeNull();
  });
});

describe("Active Work pill in the live status footer", () => {
  const pill = (c: HTMLElement) => c.querySelector<HTMLButtonElement>('[data-testid="goat-bot-active-work"]');

  it("is hidden with no active work and while the chat waits on the person", async () => {
    const empty = await draw(
      <MobileBotLiveStatusFooter status={null} botName="GOAT Bot" inView activeWork={[]} onOpenActiveWork={() => {}} onOpenWork={() => {}} />,
    );
    expect(pill(empty)).toBeNull();
    await unmount?.();
    const waiting = await draw(
      <MobileBotLiveStatusFooter status={null} botName="GOAT Bot" inView activeWork={one} onOpenActiveWork={() => {}} onOpenWork={() => {}} />,
    );
    expect(pill(waiting)).toBeNull();
  });

  it("shows one task with its title and opens it in one tap", async () => {
    const open = vi.fn();
    const c = await draw(
      <MobileBotLiveStatusFooter status={{ kind: "background", count: 1 }} botName="GOAT Bot" inView activeWork={one} onOpenActiveWork={open} onOpenWork={() => {}} />,
    );
    expect(pill(c)?.textContent).toBe("1 task running · Build APK");
    expect(pill(c)?.getAttribute("aria-label")).toBe("Open running task Build APK");
    expect(pill(c)?.getAttribute("data-class")).toContain("min-h-[44px]");
    expect(c.querySelector('[data-testid="goat-bot-active-work-dot"]')).not.toBeNull();
    expect(c.textContent).not.toContain("Working · 1");
    await act(async () => pill(c)?.click());
    expect(open).toHaveBeenCalledWith(one[0]);
  });

  it("sums several tasks as +N and opens a compact picker that jumps to the chosen one", async () => {
    const open = vi.fn();
    const openWork = vi.fn();
    const c = await draw(
      <MobileBotLiveStatusFooter status={{ kind: "background", count: 2 }} botName="GOAT Bot" inView activeWork={two} onOpenActiveWork={open} onOpenWork={openWork} />,
    );
    expect(pill(c)?.textContent).toBe("2 tasks running · Build APK +1");
    expect(c.querySelector('[data-testid="goat-bot-active-work-picker"]')).toBeNull();
    await act(async () => pill(c)?.click());
    expect(open).not.toHaveBeenCalled();
    expect(pill(c)?.getAttribute("aria-expanded")).toBe("true");
    const rows = [...c.querySelectorAll<HTMLButtonElement>('[data-testid="goat-bot-active-work-item"]')];
    expect(rows.map((r) => r.textContent)).toEqual(["Build APK", "Write release notes"]);
    await act(async () => rows[1]?.click());
    expect(open).toHaveBeenCalledWith(two[1]);
    expect(c.querySelector('[data-testid="goat-bot-active-work-picker"]')).toBeNull();
    await act(async () => pill(c)?.click());
    await act(async () => c.querySelector<HTMLButtonElement>('[data-testid="goat-bot-active-work-all"]')?.click());
    expect(openWork).toHaveBeenCalledTimes(1);
  });

  it("never reopens the picker on its own when the count drops to one and grows again", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    const footer = (work: MobileBotActiveWork[]) => (
      <MobileBotLiveStatusFooter status={{ kind: "background", count: work.length }} botName="GOAT Bot" inView activeWork={work} onOpenActiveWork={() => {}} onOpenWork={() => {}} />
    );
    await act(async () => root.render(footer(two)));
    unmount = () => act(async () => root.unmount());
    await act(async () => pill(container)?.click());
    expect(container.querySelector('[data-testid="goat-bot-active-work-picker"]')).not.toBeNull();
    await act(async () => root.render(footer(one)));
    await act(async () => root.render(footer(two)));
    expect(container.querySelector('[data-testid="goat-bot-active-work-picker"]')).toBeNull();
  });

  it("counts a Slack conversation the bot is answering, marked with Slack's logo on the pill and in the list", async () => {
    const c0 = await draw(
      <MobileBotLiveStatusFooter status={{ kind: "background", count: 2 }} botName="GOAT Bot" inView onOpenActiveWork={() => {}} onOpenWork={() => {}}
        activeWork={[{ taskId: taskId("s"), title: "Slack: deploy status?", worker: { environmentId: ENV, threadId: "thr_slack_ab12" as ThreadId } }, ...one]} />,
    );
    expect(c0.querySelector('[data-testid="goat-bot-active-work-slack"]')).not.toBeNull();
    await act(async () => pill(c0)?.click());
    expect(c0.querySelectorAll('[data-testid="goat-bot-active-work-item-slack"]').length).toBe(1);
  });

  it("sits beside the bot's own Thinking line while its turn runs", async () => {
    const c = await draw(
      <MobileBotLiveStatusFooter status={{ kind: "phase", phase: "thinking", label: "Thinking" }} botName="GOAT Bot" inView activeWork={one} onOpenActiveWork={() => {}} onOpenWork={() => {}} />,
    );
    expect(c.querySelector('[data-testid="goat-bot-live-status"]')?.textContent).toBe("Thinking");
    expect(pill(c)?.textContent).toBe("1 task running · Build APK");
  });

  it("pulses only while motion is allowed", async () => {
    await draw(
      <MobileBotLiveStatusFooter status={{ kind: "background", count: 1 }} botName="GOAT Bot" inView activeWork={one} onOpenActiveWork={() => {}} onOpenWork={() => {}} />,
    );
    expect(motion.repeatCalls).toBe(1);
    await unmount?.();
    motion.repeatCalls = 0;
    motion.reduced = true;
    await draw(
      <MobileBotLiveStatusFooter status={{ kind: "background", count: 1 }} botName="GOAT Bot" inView activeWork={one} onOpenActiveWork={() => {}} onOpenWork={() => {}} />,
    );
    expect(motion.repeatCalls).toBe(0);
  });
});
