// Regression coverage for #5821: GOAT Bot chat exposes a visible Stop control while a turn runs,
// dispatches a single interrupt for the displayed (environmentId, threadId, runId), handles
// in-flight/disabled/error states cleanly, preserves queued-message sending, and shares its guard
// with GoatBotDeferredSwitch ("Switch now").
import "./goatBotScreenTestHarness";
import { ChannelTaskId, type BotProfile } from "@goat2/contracts";
import { Cause } from "effect";
import { AsyncResult } from "effect/reactivity";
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

function botShell(
  status: "preparing" | "queued" | "starting" | "running" | "waiting" | "idle",
  runId: string | null = status === "idle" ? null : "run-42",
  instanceId = "claudeAgent",
) {
  return {
    environmentId: "env",
    id: "bot-thread",
    title: "GOAT",
    modelSelection: {
      instanceId,
      model: instanceId === "codex" ? "gpt-6.1-terra" : "claude-sonnet-4-6",
    },
    runtime: { status, activeRunId: runId },
  } as never;
}

const button = (c: HTMLElement, label: string) =>
  c.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);

const input = (c: HTMLElement) =>
  c.querySelector<HTMLInputElement>('input[aria-label="Message GOAT Bot"]');

beforeEach(() => {
  setupTaskNavigation();
  setupComposer();
  screenSession.environmentId = "env";
  screenSession.threadId = "bot-thread";
});

afterEach(() => {
  screenSession.chatShell = null;
  screenSession.chatActivityRun = null;
  screenSession.environmentId = null;
  screenSession.threadId = null;
  screenSession.sending = undefined;
  models.member = null;
});

const mainBot = {
  botId: "goat",
  name: "GOAT",
  role: "main",
  environmentId: "env",
  sessionThreadId: "bot-thread",
  state: "active",
  avatar: null,
} as unknown as BotProfile;

it("shows an enabled Stop button during an active turn, sends one interrupt, disables while pending, and returns to Live once idle", async () => {
  let resolveStop!: (value: { ok: true }) => void;
  const stopTurn = vi.fn(
    () =>
      new Promise<{ ok: true }>((resolve) => {
        resolveStop = resolve;
      }),
  );
  screenSession.chatShell = botShell("running", "run-42");

  const view = await render(<GoatBotScreen visible main={mainBot} onStopBotTurn={stopTurn} />);
  const stopBtn = button(view.container, "Stop GOAT's current turn");
  expect(stopBtn).not.toBeNull();
  expect(stopBtn?.disabled).toBe(false);
  expect(button(view.container, "Send message")).toBeNull();

  // Rapid double-tap dispatches exactly one interrupt and disables while pending.
  await act(async () => {
    stopBtn?.click();
    stopBtn?.click();
  });
  expect(stopTurn).toHaveBeenCalledTimes(1);
  expect(stopTurn).toHaveBeenCalledWith({
    environmentId: "env",
    threadId: "bot-thread",
    runId: "run-42",
  });
  const stoppingBtn = button(view.container, "Stopping GOAT's current turn");
  expect(stoppingBtn).not.toBeNull();
  expect(stoppingBtn?.disabled).toBe(true);

  // Even after the RPC resolves, Stop stays disabled until the host settles the run.
  await act(async () => {
    resolveStop({ ok: true });
  });
  expect(button(view.container, "Stopping GOAT's current turn")?.disabled).toBe(true);

  // Once the host reports idle, Stop disappears and Send returns.
  screenSession.chatShell = botShell("idle", null);
  await view.rerender(<GoatBotScreen visible main={mainBot} onStopBotTurn={stopTurn} />);
  expect(button(view.container, "Stop GOAT's current turn")).toBeNull();
  expect(button(view.container, "Stopping GOAT's current turn")).toBeNull();
  expect(button(view.container, "Start live voice")).not.toBeNull();

  await view.unmount();
});

it("re-enables Stop for retry when the interrupt request returns AsyncResult.failure or rejects", async () => {
  const stopTurn = vi
    .fn()
    .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("host error"))))
    .mockRejectedValueOnce(new Error("network down"))
    .mockResolvedValueOnce(AsyncResult.success(undefined));
  screenSession.chatShell = botShell("running", "run-99");

  const view = await render(<GoatBotScreen visible main={mainBot} onStopBotTurn={stopTurn} />);

  // First attempt returns AsyncResult.failure (real useAtomCommand failure shape) -> re-enables immediately.
  await act(async () => {
    button(view.container, "Stop GOAT's current turn")?.click();
  });
  expect(stopTurn).toHaveBeenCalledTimes(1);
  expect(button(view.container, "Stop GOAT's current turn")?.disabled).toBe(false);

  // Second attempt rejects -> re-enables immediately.
  await act(async () => {
    button(view.container, "Stop GOAT's current turn")?.click();
  });
  expect(stopTurn).toHaveBeenCalledTimes(2);
  expect(button(view.container, "Stop GOAT's current turn")?.disabled).toBe(false);

  // Third attempt succeeds -> stays pending/disabled until host settles.
  await act(async () => {
    button(view.container, "Stop GOAT's current turn")?.click();
  });
  expect(stopTurn).toHaveBeenCalledTimes(3);
  expect(button(view.container, "Stopping GOAT's current turn")?.disabled).toBe(true);

  await view.unmount();
});

it("preserves queued-message sending while a turn runs when the user types text", async () => {
  const stopTurn = vi.fn();
  screenSession.chatShell = botShell("running", "run-42");

  const view = await render(<GoatBotScreen visible main={mainBot} onStopBotTurn={stopTurn} />);
  expect(button(view.container, "Stop GOAT's current turn")).not.toBeNull();
  expect(button(view.container, "Send message")).toBeNull();

  // Typing text switches back to Send so a follow-up message can be queued.
  const box = input(view.container);
  expect(box).not.toBeNull();
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    setter?.call(box, "Also check the tests");
    box?.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(button(view.container, "Stop GOAT's current turn")).toBeNull();
  const sendBtn = button(view.container, "Send message");
  expect(sendBtn).not.toBeNull();
  expect(sendBtn?.disabled).toBe(false);

  // Clearing the box restores Stop while the turn is still running.
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    setter?.call(box, "");
    box?.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(button(view.container, "Stop GOAT's current turn")).not.toBeNull();

  await view.unmount();
});

it("shares the stop guard with GoatBotDeferredSwitch so Switch now and Stop only interrupt once", async () => {
  let resolveStop!: (value: { ok: true }) => void;
  const stopTurn = vi.fn(
    () =>
      new Promise<{ ok: true }>((resolve) => {
        resolveStop = resolve;
      }),
  );
  screenSession.threadId = "scout-thread";
  screenSession.chatShell = botShell("running", "run-7", "codex");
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

  const view = await render(<GoatBotScreen visible member={scout} onStopBotTurn={stopTurn} />);
  const switchNow = button(view.container, "Stop the current turn and switch to Claude now");
  const stopBtn = button(view.container, "Stop Scout's current turn");
  expect(switchNow).not.toBeNull();
  expect(stopBtn).not.toBeNull();

  // Clicking Switch now AND Stop in the same tick dispatches only a single interrupt.
  await act(async () => {
    switchNow?.click();
    stopBtn?.click();
  });
  expect(stopTurn).toHaveBeenCalledTimes(1);
  expect(stopTurn).toHaveBeenCalledWith({
    environmentId: "env",
    threadId: "scout-thread",
    runId: "run-7",
  });
  expect(button(view.container, "Stop the current turn and switch to Claude now")?.disabled).toBe(
    true,
  );
  expect(button(view.container, "Stopping Scout's current turn")?.disabled).toBe(true);

  await act(async () => {
    resolveStop({ ok: true });
  });
  await view.unmount();
});

it("disables Stop when the user cannot act in the chat and hides Stop in task views", async () => {
  const stopTurn = vi.fn();
  composer.canSend = false;
  screenSession.chatShell = botShell("running", "run-42");

  const readOnly = await render(<GoatBotScreen visible main={mainBot} onStopBotTurn={stopTurn} />);
  const stopBtn = button(readOnly.container, "Stop GOAT's current turn");
  expect(stopBtn).not.toBeNull();
  expect(stopBtn?.disabled).toBe(true);
  await act(async () => {
    stopBtn?.click();
  });
  expect(stopTurn).not.toHaveBeenCalled();
  await readOnly.unmount();

  composer.canSend = true;
  screenSession.supportsTaskThreads = true;
  const taskView = await render(
    <GoatBotScreen visible main={mainBot} taskId={ChannelTaskId.make("task-1")} onStopBotTurn={stopTurn} />,
  );
  expect(button(taskView.container, "Stop GOAT's current turn")).toBeNull();
  expect(button(taskView.container, "Send message")).not.toBeNull();
  await taskView.unmount();
});

it("targets the displayed conversation thread rather than sendThreadId when they differ", async () => {
  const stopTurn = vi.fn().mockResolvedValue({ ok: true });
  screenSession.environmentId = "env-shown";
  screenSession.threadId = "tab-thread-2";
  screenSession.sending = { environmentId: "env-main", threadId: "main-thread" };
  screenSession.chatShell = botShell("running", "run-tab");

  const view = await render(<GoatBotScreen visible main={mainBot} onStopBotTurn={stopTurn} />);
  await act(async () => {
    button(view.container, "Stop GOAT's current turn")?.click();
  });
  expect(stopTurn).toHaveBeenCalledTimes(1);
  expect(stopTurn).toHaveBeenCalledWith({
    environmentId: "env-shown",
    threadId: "tab-thread-2",
    runId: "run-tab",
  });
  await view.unmount();
});

it("hides Stop once the resident projection marks the active run's provider turn as ended", async () => {
  const stopTurn = vi.fn();
  screenSession.chatShell = botShell("running", "run-42");
  screenSession.chatActivityRun = { runId: "run-42", turnEnded: true };

  const view = await render(<GoatBotScreen visible main={mainBot} onStopBotTurn={stopTurn} />);
  expect(button(view.container, "Stop GOAT's current turn")).toBeNull();
  expect(button(view.container, "Start live voice")).not.toBeNull();
  await view.unmount();
});
