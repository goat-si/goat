// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LogLine, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import { blankCard } from "../host/fakeHost.ts";
import { ThreadComposerBannerStack } from "./ThreadComposerBannerStack.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-04T10:00:00.000Z";

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  if (typeof Range !== "undefined" && typeof Range.prototype.getBoundingClientRect !== "function") {
    Range.prototype.getBoundingClientRect = () => ({
      x: 0,
      y: 0,
      width: 0,
      height: 0,
      top: 0,
      right: 0,
      bottom: 0,
      left: 0,
      toJSON: () => ({}),
    }) as DOMRect;
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  host.remove();
});

function makeCard(patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    ...blankCard("t-stack", "user", "Banner stack thread", AT, {
      botId: null,
      parent: null,
      model: "gpt-6-astra",
      cwd: "/tmp/repo",
    }),
    status: "running",
    activeRunId: "run-1",
    activeRunStartedAt: AT,
    ...patch,
  };
}

describe("ThreadComposerBannerStack", () => {
  it("disables usage-limit retry while the turn is running and re-enables it when the turn ends", async () => {
    const onRetry = vi.fn(async () => null);
    const render = (isRunning: boolean) => act(() => root.render(createElement(ThreadComposerBannerStack, {
      threadId: "t-stack", card: makeCard(), cards: {}, lines: [], runningItems: {}, agents: [],
      isRunning, fenced: false, parentAwaitingUser: false, hasBlockingTopDrawer: false,
      composerHasContent: false, stoppingBackgroundWork: false, currentCheckoutBranch: null,
      restoringBranch: false, onOpenThread: vi.fn(), onStopBackgroundWork: vi.fn(async () => {}), onRestoreBranch: vi.fn(),
      usageLimit: { requestId: "usage_limit:1:r1", runId: "r1", summary: "Rate limited", resetAt: null, resetUnknown: false },
      onRetryUsageLimit: onRetry,
    })));
    const retry = () => [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Retry now")!;
    render(true);
    expect(retry().disabled).toBe(true);
    retry().click();
    expect(onRetry).not.toHaveBeenCalled();
    render(false);
    expect(retry().disabled).toBe(false);
    await act(async () => retry().click());
    expect(onRetry).toHaveBeenCalledWith("r1");
  });

  it("offers recovery actions and keeps a refused dismissal visible", async () => {
    const onRetry = vi.fn(async () => null);
    const onDismiss = vi.fn(async () => "Host refused the request");
    const onChangeModel = vi.fn();
    act(() => root.render(createElement(ThreadComposerBannerStack, {
      threadId: "t-stack", card: makeCard(), cards: {}, lines: [], runningItems: {}, agents: [],
      isRunning: false, fenced: false, parentAwaitingUser: false, hasBlockingTopDrawer: false,
      composerHasContent: false, stoppingBackgroundWork: false, currentCheckoutBranch: null,
      restoringBranch: false, onOpenThread: vi.fn(), onStopBackgroundWork: vi.fn(async () => {}), onRestoreBranch: vi.fn(),
      usageLimit: { requestId: "usage_limit:1:r1", runId: "r1", summary: "Rate limited", resetAt: null, resetUnknown: false },
      onRetryUsageLimit: onRetry, onDismissUsageLimit: onDismiss, onChangeModel,
    })));
    expect(host.textContent).toContain("Usage limit reached");
    expect(host.textContent).not.toContain("Choose an option above");
    const button = (name: string) => [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === name)!;
    await act(async () => button("Retry now").click());
    expect(onRetry).toHaveBeenCalledWith("r1");
    act(() => button("Change model").click());
    expect(onChangeModel).toHaveBeenCalledOnce();
    await act(async () => button("Not now").click());
    expect(onDismiss).toHaveBeenCalledWith("usage_limit:1:r1");
    expect(host.textContent).toContain("Host refused the request");
    const close = host.querySelector<HTMLButtonElement>('[aria-label="Dismiss usage limit"]');
    expect(close).not.toBeNull();
    vi.useFakeTimers();
    try {
      act(() => close?.click());
      await act(async () => { await vi.advanceTimersByTimeAsync(220); });
      expect(onDismiss).toHaveBeenCalledTimes(2);
      expect(host.textContent).toContain("Host refused the request");
    } finally { vi.useRealTimers(); }
  });

  it("renders GOAT 2 card.startHold copy, respects fenced, and renders runStop states", () => {
    const onStopHeldTurn = vi.fn();
    const baseProps = {
      threadId: "t-stack",
      cards: {},
      lines: [],
      runningItems: {},
      agents: [],
      isRunning: true,
      fenced: false,
      parentAwaitingUser: false,
      hasBlockingTopDrawer: false,
      composerHasContent: false,
      stoppingBackgroundWork: false,
      currentCheckoutBranch: null,
      restoringBranch: false,
      onOpenThread: vi.fn(),
      onStopBackgroundWork: vi.fn(async () => {}),
      onSendGoalCommand: vi.fn(async () => {}),
      onRestoreBranch: vi.fn(),
      onStopHeldTurn,
    };

    const heldCard = makeCard({
      startHold: {
        runId: "run-1",
        reason: "unowned_turn",
        nativeTurnId: "native-42",
      },
    });
    act(() => {
      root.render(createElement(ThreadComposerBannerStack, { ...baseProps, card: heldCard }));
    });
    expect(host.textContent).toContain("Waiting for another Codex turn");
    expect(host.textContent).toContain("turn native-42");

    const stopBtn = [...host.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Stop that turn",
    );
    expect(stopBtn).toBeDefined();
    act(() => {
      stopBtn?.click();
    });
    // Clicking "Stop that turn" opens the confirmation AlertDialog; confirming calls onStopHeldTurn.
    const confirmBtn = [...document.body.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Stop turn",
    );
    expect(confirmBtn).toBeDefined();
    act(() => {
      confirmBtn?.click();
    });
    expect(onStopHeldTurn).toHaveBeenCalledOnce();

    // stoppingHeldTurn shows pending label while stop_held_turn is in flight.
    act(() => {
      root.render(
        createElement(ThreadComposerBannerStack, {
          ...baseProps,
          card: heldCard,
          stoppingHeldTurn: true,
        }),
      );
    });
    expect(host.textContent).toContain("Stopping...");

    // restart_survivor renders its distinct title and description.
    act(() => {
      root.render(
        createElement(ThreadComposerBannerStack, {
          ...baseProps,
          card: makeCard({
            startHold: { runId: "run-1", reason: "restart_survivor", nativeTurnId: "old-9" },
          }),
        }),
      );
    });
    expect(host.textContent).toContain("Waiting for an earlier Codex turn");
    expect(host.textContent).toContain("turn old-9");

    // runStop renders Stopping... and unresponsive states.
    act(() => {
      root.render(
        createElement(ThreadComposerBannerStack, {
          ...baseProps,
          card: makeCard(),
          runStop: {
            state: "stopping",
            runId: "run-1",
            requestedAt: AT,
            background: false,
            cloud: false,
            forceStopSupported: false,
          },
        }),
      );
    });
    expect(host.textContent).toContain("Stopping");

    act(() => {
      root.render(
        createElement(ThreadComposerBannerStack, {
          ...baseProps,
          card: makeCard(),
          runStop: {
            state: "unresponsive",
            runId: "run-1",
            requestedAt: AT,
            background: false,
            cloud: false,
            forceStopSupported: false,
          },
        }),
      );
    });
    expect(host.textContent).toContain("Agent not responding to Stop");
    expect(host.textContent).toContain("The provider has not confirmed the stop yet.");
    expect(host.textContent).not.toContain("OpenCode server");

    act(() => {
      root.render(
        createElement(ThreadComposerBannerStack, {
          ...baseProps,
          card: makeCard(),
          providerDriver: "opencode",
          runStop: {
            state: "unresponsive",
            runId: "run-1",
            requestedAt: AT,
            background: false,
            cloud: false,
            forceStopSupported: false,
          },
        }),
      );
    });
    expect(host.textContent).toContain("The OpenCode server has not confirmed the stop yet.");

    // Fenced drops both banners even if props carry them.
    act(() => {
      root.render(
        createElement(ThreadComposerBannerStack, {
          ...baseProps,
          fenced: true,
          card: heldCard,
          runStop: {
            state: "stopping",
            runId: "run-1",
            requestedAt: AT,
            background: false,
            cloud: false,
            forceStopSupported: false,
          },
        }),
      );
    });
    expect(host.textContent).not.toContain("Waiting for another Codex turn");
    expect(host.textContent).not.toContain("Stopping");
  });

  // Owner report 2026-12-05 (Desk A, viewed from the phone): "No response from the model ·
  // Nothing since 6:27:47 PM" while the agent was working. The host ends silence with any event,
  // so a silence notice this view already contradicts is stale and stays hidden.
  it("hides a silence notice while an item runs or the thread worked after it, and shows a real stall", () => {
    const props = {
      threadId: "t-stack",
      cards: {},
      agents: [],
      isRunning: true,
      fenced: false,
      parentAwaitingUser: false,
      hasBlockingTopDrawer: false,
      composerHasContent: false,
      stoppingBackgroundWork: false,
      currentCheckoutBranch: null,
      restoringBranch: false,
      onOpenThread: vi.fn(),
      onStopBackgroundWork: vi.fn(async () => {}),
      onSendGoalCommand: vi.fn(async () => {}),
      onRestoreBranch: vi.fn(),
      card: makeCard({ providerWait: { state: "silent", runId: "run-1", since: "2026-12-04T10:00:00.000Z" } }),
    };
    // The line of the event the host last saw lands a few milliseconds after "since".
    const line = (at: string, type = "item.completed") =>
      ({
        v: 1,
        seq: 7,
        at,
        type,
        runId: "run-1",
        item: { id: `exec-${at}`, type: "command_execution", status: "completed", input: "ls" },
      }) as unknown as LogLine;
    const lastSeen = [line("2026-12-04T10:00:00.004Z")];
    const command = {
      id: "exec-1",
      type: "command_execution",
      status: "running",
      input: "cargo test",
    } as unknown as TurnItem;
    const retryRow = { id: "provider-retry:run-1:1", type: "error", status: "running" } as unknown as TurnItem;
    const render = (lines: LogLine[], runningItems: Record<string, TurnItem>) =>
      act(() => {
        root.render(createElement(ThreadComposerBannerStack, { ...props, lines, runningItems }));
      });

    render(lastSeen, {});
    expect(host.textContent).toContain("No response from the model");
    // A provider retry row is no work of the agent.
    render(lastSeen, { [retryRow.id]: retryRow });
    expect(host.textContent).toContain("No response from the model");
    // A command in flight.
    render(lastSeen, { [command.id]: command });
    expect(host.textContent).not.toContain("No response from the model");
    // The agent kept working after "since" (a newer item).
    render([...lastSeen, line("2026-12-04T10:04:30.000Z")], {});
    expect(host.textContent).not.toContain("No response from the model");
    // A pin or title change is no work of the thread.
    render([...lastSeen, line("2026-12-04T10:04:30.000Z", "thread.changed")], {});
    expect(host.textContent).toContain("No response from the model");
  });

  it("renders 1-click Pause, Resume, and Clear goal actions wired to onGoalControl without chat injection", () => {
    const onGoalControl = vi.fn(async () => {});
    const onSendGoalCommand = vi.fn(async () => {});
    const baseProps = {
      threadId: "t-goal",
      cards: {},
      lines: [],
      runningItems: {},
      agents: [],
      fenced: false,
      parentAwaitingUser: false,
      hasBlockingTopDrawer: false,
      composerHasContent: false,
      stoppingBackgroundWork: false,
      currentCheckoutBranch: null,
      restoringBranch: false,
      onOpenThread: vi.fn(),
      onStopBackgroundWork: vi.fn(async () => {}),
      onGoalControl,
      onSendGoalCommand,
      onRestoreBranch: vi.fn(),
    };

    // Active goal while running shows Pause + Clear (not Resume).
    act(() => {
      root.render(
        createElement(ThreadComposerBannerStack, {
          ...baseProps,
          isRunning: true,
          card: makeCard({
            id: "t-goal",
            goal: { objective: "Ship 1-click controls", status: "active" },
          }),
        }),
      );
    });
    const activeButtons = [...host.querySelectorAll("button")].map((b) => b.textContent?.trim());
    expect(activeButtons).toContain("Pause");
    expect(activeButtons).toContain("Clear");
    expect(activeButtons).not.toContain("Resume");

    act(() => {
      [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Pause")?.click();
    });
    expect(onGoalControl).toHaveBeenCalledWith("pause", "Failed to pause goal.");
    expect(onSendGoalCommand).not.toHaveBeenCalled();

    // Paused goal while idle shows Resume + Clear (not Pause).
    act(() => {
      root.render(
        createElement(ThreadComposerBannerStack, {
          ...baseProps,
          isRunning: false,
          card: makeCard({
            id: "t-goal",
            status: "idle",
            activeRunId: null as unknown as string,
            goal: { objective: "Ship 1-click controls", status: "paused" },
          }),
        }),
      );
    });
    const pausedButtons = [...host.querySelectorAll("button")].map((b) => b.textContent?.trim());
    expect(pausedButtons).toContain("Resume");
    expect(pausedButtons).toContain("Clear");
    expect(pausedButtons).not.toContain("Pause");

    act(() => {
      [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Resume")?.click();
      [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Clear")?.click();
    });
    expect(onGoalControl).toHaveBeenCalledWith("resume", "Failed to resume goal.");
    expect(onGoalControl).toHaveBeenCalledWith("clear", "Failed to clear goal.");
    expect(onSendGoalCommand).not.toHaveBeenCalled();
  });
});
