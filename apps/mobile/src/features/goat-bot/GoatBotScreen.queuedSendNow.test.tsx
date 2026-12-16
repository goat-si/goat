// @vitest-environment jsdom

import "./goatBotScreenTestHarness";
import type { BotProfile } from "@goat2/contracts";
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import {
  composer,
  render,
  screenSession,
  setupComposer,
  setupTaskNavigation,
} from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";
import { GoatBotQueuedSendNow } from "./GoatBotQueuedSendNow";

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

beforeEach(() => {
  setupTaskNavigation();
  setupComposer();
  screenSession.environmentId = "env";
  screenSession.threadId = "scout-thread";
});

it("does not carry an in-flight failure or busy state to a different target", async () => {
  vi.useFakeTimers();
  let reject!: (error: Error) => void;
  const send = vi.fn(
    () =>
      new Promise((_resolve, fail) => {
        reject = fail;
      }),
  );
  const notice = (threadId: string) => (
    <GoatBotQueuedSendNow
      environmentId={"env" as never}
      threadId={threadId}
      shell={botThread("queued", "codex")}
      onSendNow={send}
      maySend
    />
  );
  const view = await render(notice("first"));
  await act(async () => vi.advanceTimersByTime(1500));
  await act(async () => view.container.querySelector("button")?.click());
  await view.rerender(notice("second"));
  await act(async () => vi.advanceTimersByTime(1500));
  expect(view.container.querySelector("button")?.disabled).toBe(false);
  await act(async () => reject(new Error("old failure")));
  expect(view.container.textContent).toContain("Waiting in the queue");
  await view.unmount();
  vi.useRealTimers();
});

it.each(["running", "idle"] as const)("does not offer Send now when %s", async (status) => {
  vi.useFakeTimers();
  screenSession.chatShell = botThread(status, "codex");
  const view = await render(<GoatBotScreen visible member={scout} onSendQueuedNow={vi.fn()} />);
  await act(async () => vi.advanceTimersByTime(1500));
  expect(view.container.querySelector('[data-testid="goat-bot-queued-send-now"]')).toBeNull();
  await view.unmount();
  vi.useRealTimers();
});

it("does not offer Send now while a queued shell has an active run", async () => {
  vi.useFakeTimers();
  const shell = { runtime: { status: "queued", activeRunId: "run-1" } } as never;
  const view = await render(
    <GoatBotQueuedSendNow
      environmentId={"env" as never}
      threadId="thread"
      shell={shell}
      onSendNow={vi.fn()}
      maySend
    />,
  );
  await act(async () => vi.advanceTimersByTime(1500));
  expect(view.container.querySelector('[data-testid="goat-bot-queued-send-now"]')).toBeNull();
  await view.unmount();
  vi.useRealTimers();
});

afterEach(() => {
  screenSession.chatShell = null;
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
