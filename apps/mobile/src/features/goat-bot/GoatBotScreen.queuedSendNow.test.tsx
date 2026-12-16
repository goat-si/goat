// @vitest-environment jsdom

// Part 9 done-condition 10 on the phone: a bot switched to another provider while its turn runs keeps that turn (the
// host defers the switch to the next turn); the chat says so above the message box and offers Switch now, which stops
// the running turn so the switch applies at once. Red-first: written before GoatBotScreen showed the line.
import "./goatBotScreenTestHarness";
import type { BotProfile } from "@goat2/contracts";
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import {
  composer,
  models,
  render,
  screenSession,
  setupComposer,
  setupTaskNavigation,
} from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

const commands = vi.hoisted(() => ({
  calls: [] as Array<unknown>,
}));
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
  useReduceMotionEnabled: () => false,
}));
vi.mock("../../state/use-thread-detail", () => ({ useThreadVisibleTurnItems: () => [] }));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({ botRef: null }),
}));

const scout = {
  botId: "scout",
  name: "Scout",
  role: "member",
  environmentId: "env",
  sessionThreadId: "scout-thread",
  state: "active",
  avatar: null,
  defaultModelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-4-6" },
} as unknown as BotProfile;

function botThread(status: "running" | "idle" | "queued", instanceId: string) {
  return {
    environmentId: "env",
    id: "scout-thread",
    title: "Scout",
    modelSelection: {
      instanceId,
      model: instanceId === "codex" ? "gpt-6.1-terra" : "claude-sonnet-4-6",
    },
    runtime: { status, activeRunId: status === "running" ? "run-7" : null },
  } as never;
}

const stopTurn = async (target: unknown) => {
  commands.calls.push(target);
};
const line = (c: HTMLElement) =>
  c.querySelector<HTMLElement>('[data-testid="goat-bot-deferred-switch"]');

beforeEach(() => {
  setupTaskNavigation();
  setupComposer();
  commands.calls = [];
  screenSession.environmentId = "env";
  screenSession.threadId = "scout-thread";
  models.member = {
    label: "Claude Sonnet 4.6",
    accessibilityLabel: "Scout model: Claude Sonnet 4.6",
    title: "Scout's model",
    canChange: true,
    items: [],
    select: vi.fn(),
    next: {
      selection: { instanceId: "claudeAgent", model: "claude-sonnet-4-6" },
      providerLabel: "Claude",
    },
  };
});

afterEach(() => {
  screenSession.chatShell = null;
  models.member = null;
  screenSession.environmentId = null;
  screenSession.threadId = null;
});

it("offers Send now after a queued conversation remains waiting", async () => {
  vi.useFakeTimers();
  screenSession.chatShell = botThread("queued", "codex");
  const send = vi.fn(() => new Promise(() => {}));
  const view = await render(<GoatBotScreen visible member={scout} onSendQueuedNow={send} />);
  expect(view.container.querySelector('[data-testid="goat-bot-queued-send-now"]')).toBeNull();
  await act(async () => vi.advanceTimersByTime(1500));
  const notice = view.container.querySelector('[data-testid="goat-bot-queued-send-now"]');
  expect(notice?.textContent).toContain("Waiting in the queue");
  const button = notice?.querySelector("button");
  await act(async () => {
    button?.click();
    button?.click();
  });
  expect(send).toHaveBeenCalledTimes(1);
  expect(send).toHaveBeenCalledWith({ environmentId: "env", threadId: "scout-thread" });
  await view.unmount();
  vi.useRealTimers();
});

it("shows a failure and allows retry when resuming is rejected", async () => {
  vi.useFakeTimers();
  screenSession.chatShell = botThread("queued", "codex");
  const send = vi.fn(async () => ({ _tag: "Failure" }));
  const view = await render(<GoatBotScreen visible member={scout} onSendQueuedNow={send} />);
  await act(async () => vi.advanceTimersByTime(1500));
  const notice = view.container.querySelector('[data-testid="goat-bot-queued-send-now"]');
  const button = notice?.querySelector("button");
  await act(async () => button?.click());
  expect(notice?.textContent).toContain("Could not send the queued message");
  expect(button?.disabled).toBe(false);
  await view.unmount();
  vi.useRealTimers();
});

it("shows a waiting notice without an action when sending is unavailable", async () => {
  vi.useFakeTimers();
  composer.canSend = false;
  screenSession.chatShell = botThread("queued", "codex");
  const view = await render(<GoatBotScreen visible member={scout} onSendQueuedNow={vi.fn()} />);
  await act(async () => vi.advanceTimersByTime(1500));
  const notice = view.container.querySelector('[data-testid="goat-bot-queued-send-now"]');
  expect(notice?.textContent).toContain("Waiting in the queue");
  expect(notice?.querySelector("button")).toBeNull();
  await view.unmount();
  vi.useRealTimers();
});
