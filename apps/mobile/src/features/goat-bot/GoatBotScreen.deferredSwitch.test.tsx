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

function botThread(status: "running" | "idle", instanceId: string) {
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

it("says a provider switch waits for the running turn and switches now by stopping it", async () => {
  screenSession.chatShell = botThread("running", "codex");
  const view = await render(<GoatBotScreen visible member={scout} onStopBotTurn={stopTurn} />);
  expect(line(view.container)?.textContent).toContain("Switching to Claude next turn");
  const now = [...(line(view.container)?.querySelectorAll("button") ?? [])].find(
    (b) => b.textContent === "Switch now",
  );
  expect(now?.getAttribute("aria-label")).toBe("Stop the current turn and switch to Claude now");
  await act(async () => now?.click());
  expect(commands.calls).toEqual([
    { environmentId: "env", threadId: "scout-thread", runId: "run-7" },
  ]);
  await view.unmount();
});

it("shows nothing when the turn already runs on the chosen provider or nothing runs", async () => {
  screenSession.chatShell = botThread("running", "claudeAgent");
  const same = await render(<GoatBotScreen visible member={scout} onStopBotTurn={stopTurn} />);
  expect(line(same.container)).toBeNull();
  await same.unmount();

  screenSession.chatShell = botThread("idle", "codex");
  const idle = await render(<GoatBotScreen visible member={scout} onStopBotTurn={stopTurn} />);
  expect(line(idle.container)).toBeNull();
  await idle.unmount();
});

it("keeps the notice but offers no Switch now to someone who cannot act in the chat", async () => {
  composer.canSend = false;
  screenSession.chatShell = botThread("running", "codex");
  const view = await render(<GoatBotScreen visible member={scout} onStopBotTurn={stopTurn} />);
  expect(line(view.container)?.textContent).toContain("Switching to Claude next turn");
  expect([...(line(view.container)?.querySelectorAll("button") ?? [])]).toHaveLength(0);
  await view.unmount();
});
