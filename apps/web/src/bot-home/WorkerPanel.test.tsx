// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import koCatalog from "../i18n/translations/ko.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { WorkerPanel } from "./WorkerPanel.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  close() {}
}

let cleanup: (() => void) | null = null;
beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-01T12:00:10.000Z"));
});
afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.useRealTimers();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function makeWorkerCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "worker",
    title: "Compile release",
    projectId: null,
    botId: "main",
    parent: { threadId: "t-main", byItemId: "sub-1" },
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "running",
    activeRunStartedAt: "2026-12-01T12:00:00.000Z",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T12:00:00.000Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

describe("WorkerPanel", () => {
  it("renders native <button type='button'> header controls (zero role='button' divs/svgs) and ticks elapsed time live while running", () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const cardsSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    )!;

    const runningCard = makeWorkerCard("t-w1");
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: runningCard });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });

    const onBack = vi.fn();
    const onOpen = vi.fn();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        <HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}>
          <WorkerPanel threadId="t-w1" onBack={onBack} onOpen={onOpen} />
        </HostProvider>,
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
      client.close();
    };

    // Zero non-semantic role="button" elements.
    expect(host.querySelectorAll('div[role="button"], svg[role="button"]')).toHaveLength(0);
    const backBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Back to Overview"]');
    const openBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "Open in Threads");
    const closeBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Close thread"]');
    expect(backBtn?.type).toBe("button");
    expect(openBtn?.type).toBe("button");
    expect(closeBtn?.type).toBe("button");

    act(() => {
      backBtn!.click();
      openBtn!.click();
      closeBtn!.click();
    });
    expect(onBack).toHaveBeenCalledTimes(2);
    expect(onOpen).toHaveBeenCalledTimes(1);

    // Live 1s elapsed tick while running: starts at 10s -> advances to 15s -> 1m 10s.
    const meta = host.querySelector<HTMLElement>("[data-worker-meta]");
    expect(meta?.textContent).toBe("Working · 10s · gpt-6.1-sol");

    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(meta?.textContent).toBe("Working · 15s · gpt-6.1-sol");

    act(() => {
      vi.advanceTimersByTime(55_000);
    });
    expect(meta?.textContent).toBe("Working · 1m 10s · gpt-6.1-sol");

    // Transitions to idle -> stops ticking and lets go of the shared second clock (no timer left behind).
    expect(vi.getTimerCount()).toBeGreaterThanOrEqual(1);
    const idleCard = makeWorkerCard("t-w1", { status: "idle", cardSeq: 2 });
    delete idleCard.activeRunStartedAt;
    act(() => {
      transport.emit({
        type: "card_changed",
        subId: cardsSub.subId,
        card: idleCard,
      });
      vi.advanceTimersByTime(50);
    });
    expect(meta?.textContent).toBe("Done · gpt-6.1-sol");
    expect(vi.getTimerCount()).toBe(0);
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(meta?.textContent).toBe("Done · gpt-6.1-sol");
  });
});

function mountPanel(client: HostClient, threadId: string, handlers: { onBack?: () => void; onOpen?: () => void } = {}) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}>
        <WorkerPanel threadId={threadId} onBack={handlers.onBack ?? vi.fn()} onOpen={handlers.onOpen ?? vi.fn()} />
      </HostProvider>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
    client.close();
  };
  return host;
}

function setup() {
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const cardsSub = transport.sent.find(
    (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
  )!;
  const threadSub = (threadId: string) =>
    transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread" && f.threadId === threadId,
    )!;
  return { transport, client, cardsSub, threadSub };
}

// HostClient wakes listeners on a timer; these tests run on fake timers.
function deliver(send: () => void) {
  act(() => {
    send();
    vi.advanceTimersByTime(50);
  });
}

// Work Peek (UX-AGENT-ACTION-01, owner D3/D4 2026-12-04): the bot chat no longer shows task cards, so the right panel says
// what the task is for, where it is, how to stop it and what came of it, and never shows a loading view as an empty one.
describe("WorkerPanel Work Peek", () => {
  it("shows the goal, the latest step and a Stop that says what stays while the task runs", async () => {
    setWebLocaleForTest("en");
    const { transport, client, cardsSub, threadSub } = setup();
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeWorkerCard("t-w1") });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    const host = mountPanel(client, "t-w1");
    const subId = threadSub("t-w1").subId;
    deliver(() => {
      transport.emit({ type: "thread_event", subId, threadId: "t-w1", line: { v: 1, seq: 1, at: "2026-12-01T12:00:00Z", type: "input.accepted", inputId: "in-1", clientRequestId: "cr-1", text: "Build the release and attach the notes", mode: "followup", from: { kind: "user" } } });
      transport.emit({ type: "thread_event", subId, threadId: "t-w1", line: { v: 1, seq: 2, at: "2026-12-01T12:00:01Z", type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null } });
      transport.emit({ type: "thread_event", subId, threadId: "t-w1", line: makeLine(3, "2026-12-01T12:00:01.500Z", { type: "input.delivered", inputId: "in-1", runId: "r-1", as: "turn", outcome: "accepted" }) });
      transport.emit({ type: "thread_event", subId, threadId: "t-w1", line: makeLine(4, "2026-12-01T12:00:02.000Z", { type: "item.completed", runId: "r-1", engineLocator: null, item: makeItem("t-w1", "r-1", "cmd-1", "2026-12-01T12:00:02.000Z", { type: "command_execution", input: "pnpm build", exitCode: 0, output: "ok" }) }) });
      transport.emit({ type: "thread_caught_up", subId, threadId: "t-w1", cursor: { epoch: "e1", seq: 4 } });
    });

    expect(host.querySelector("[data-worker-goal]")?.textContent).toContain("Build the release and attach the notes");
    // The goal shows once: the activity list leaves out the brief it already shows.
    expect(host.querySelector("[data-worker-panel]")?.textContent ?? "").not.toContain("Build the release and attach the notes");
    expect(host.querySelector("[data-worker-step]")?.textContent).toContain("Ran pnpm build");
    const stop = host.querySelector<HTMLButtonElement>("button[data-worker-stop]");
    expect(stop?.textContent).toBe("Stop");
    expect(host.querySelector("[data-worker-stop-note]")?.textContent).toBe("Finished steps and changed files stay.");
    expect(host.querySelector("[data-worker-result]")).toBeNull();

    const command = vi.spyOn(client, "command").mockResolvedValue({ type: "command_result", reqId: "q1", ok: true } as never);
    await act(async () => {
      stop!.click();
    });
    expect(command).toHaveBeenCalledWith({ type: "stop_thread", threadId: "t-w1" });
  });

  it("says why Stop did not work instead of failing quietly", async () => {
    setWebLocaleForTest("en");
    const { transport, client, cardsSub } = setup();
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeWorkerCard("t-w1") });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    const host = mountPanel(client, "t-w1");
    vi.spyOn(client, "command").mockResolvedValue({ type: "command_result", reqId: "q1", ok: false, error: { code: "unavailable", reason: "not_connected", message: "Not connected to the host.", retryable: true } } as never);
    await act(async () => {
      host.querySelector<HTMLButtonElement>("button[data-worker-stop]")!.click();
    });
    expect(host.querySelector('[role="alert"][data-worker-stop-error]')?.textContent).toBe("Couldn't stop: Not connected to the host.");
  });

  it("shows the result first when the task is done, and the next step when it failed", () => {
    setWebLocaleForTest("en");
    const { transport, client, cardsSub } = setup();
    const done = makeWorkerCard("t-done", { status: "idle", latestRunOutcome: "completed", latestAnswerExcerpt: "v2.93 built; notes attached." });
    delete done.activeRunStartedAt;
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: done });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    const host = mountPanel(client, "t-done");
    expect(host.querySelector("button[data-worker-stop]")).toBeNull();
    expect(host.querySelector("[data-worker-result-outcome]")?.textContent).toBe("Done");
    expect(host.querySelector("[data-worker-result]")?.textContent).toContain("v2.93 built; notes attached.");
    cleanup?.();
    cleanup = null;

    const failed = makeWorkerCard("t-failed", { status: "failed", latestRunOutcome: "failed", latestAnswerExcerpt: "" });
    delete failed.activeRunStartedAt;
    const second = setup();
    second.transport.emit({ type: "card_changed", subId: second.cardsSub.subId, card: failed });
    second.transport.emit({ type: "cards_caught_up", subId: second.cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    const failedHost = mountPanel(second.client, "t-failed");
    expect(failedHost.querySelector("[data-worker-result-outcome]")?.textContent).toBe("Failed");
    expect(failedHost.querySelector("[data-worker-result]")?.textContent).toContain("Open the thread to see what went wrong.");
  });

  it("says a task stopped because the bot's tools changed, with the host's reason (PRD part7/index done-condition 2)", () => {
    setWebLocaleForTest("en");
    const { transport, client, cardsSub } = setup();
    const stopped = makeWorkerCard("t-tools", { status: "idle", latestRunOutcome: "tools_changed", latestRunReason: "Stopped: Scout's tools changed", latestAnswerExcerpt: "Half of the release notes." });
    delete stopped.activeRunStartedAt;
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: stopped });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    const host = mountPanel(client, "t-tools");
    expect(host.querySelector("button[data-worker-stop]")).toBeNull();
    expect(host.querySelector("[data-worker-result-outcome]")?.textContent).toBe("Stopped: tools changed");
    expect(host.querySelector("[data-worker-result]")?.textContent).toContain("Stopped: Scout's tools changed");
  });

  it("tells loading, a missing task and a failed load apart, with a way out of each", () => {
    setWebLocaleForTest("en");
    const { transport, client, cardsSub, threadSub } = setup();
    const onBack = vi.fn();
    const host = mountPanel(client, "t-w1", { onBack });
    // Cards not caught up yet: loading, never an empty panel.
    expect(host.querySelector('[data-worker-state="loading"][role="status"]')?.textContent).toBe("Loading task…");

    // Caught up and the card is not there: the task is gone, with a way back.
    deliver(() => {
      transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    });
    const missing = host.querySelector('[data-worker-state="missing"]');
    expect(missing?.textContent).toContain("This task is no longer available.");
    act(() => {
      missing!.querySelector<HTMLButtonElement>("button")!.click();
    });
    expect(onBack).toHaveBeenCalledTimes(1);

    // The card arrives, its log is still loading: say so.
    deliver(() => {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeWorkerCard("t-w1", { cardSeq: 2 }) });
    });
    expect(host.querySelector('[data-worker-state="loading-activity"][role="status"]')?.textContent).toBe("Loading activity…");

    // The thread subscription fails: an alert with the reason and a Retry that asks the host again.
    const retry = vi.spyOn(client, "retryThreadView");
    deliver(() => {
      transport.emit({ type: "error", subId: threadSub("t-w1").subId, code: "unavailable", message: "Remote machine is unavailable." } as HostFrame);
    });
    const alert = host.querySelector('[data-worker-state="error"][role="alert"]');
    expect(alert?.textContent).toContain("Couldn't load this task's activity.");
    expect(alert?.textContent).toContain("Remote machine is unavailable.");
    act(() => {
      alert!.querySelector<HTMLButtonElement>("button")!.click();
    });
    expect(retry).toHaveBeenCalledWith("t-w1");
  });
});

describe("WorkerPanel remote tasks and overlapping stops (terra P1/P2)", () => {
  it("shows the remote card under its machine key and stops it on its own machine, never the same-id local task", async () => {
    setWebLocaleForTest("en");
    const { transport, client, cardsSub } = setup();
    const machine = { nodeId: "peer-1", name: "Mac Studio" };
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeWorkerCard("t-same", { title: "Local twin", status: "idle" }) });
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeWorkerCard("t-same", { title: "Remote twin", machine }) });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    const host = mountPanel(client, threadKey("t-same", machine));
    expect(host.querySelector("[data-panel-title]")?.textContent).toBe("Remote twin");
    const command = vi.spyOn(client, "command").mockResolvedValue({ type: "command_result", reqId: "q1", ok: true } as never);
    await act(async () => {
      host.querySelector<HTMLButtonElement>("button[data-worker-stop]")!.click();
    });
    expect(command).toHaveBeenCalledWith({ type: "stop_thread", threadId: "t-same", machine });
  });

  it("keeps each task's stop state when a stop of another task settles later", async () => {
    setWebLocaleForTest("en");
    const { transport, client, cardsSub } = setup();
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeWorkerCard("t-a", { title: "A" }) });
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeWorkerCard("t-b", { title: "B" }) });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    const settle: Record<string, (r: unknown) => void> = {};
    vi.spyOn(client, "command").mockImplementation(((body: { threadId: string }) => new Promise((resolve) => { settle[body.threadId] = resolve; })) as never);
    const refused = (message: string) => ({ type: "command_result", reqId: "q", ok: false, error: { code: "refused", message } });

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const show = (threadId: string) => act(() => {
      root.render(
        <HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}>
          <WorkerPanel threadId={threadId} onBack={vi.fn()} onOpen={vi.fn()} />
        </HostProvider>,
      );
    });
    cleanup = () => { act(() => root.unmount()); host.remove(); client.close(); };
    const stopButton = () => host.querySelector<HTMLButtonElement>("button[data-worker-stop]")!;

    show("t-a");
    act(() => stopButton().click());
    show("t-b");
    expect(stopButton().disabled).toBe(false);
    act(() => stopButton().click());
    expect(stopButton().textContent).toBe("Stopping…");

    // A settles after B started: B stays pending and shows nothing of A's answer.
    await act(async () => { settle["t-a"]!(refused("A refused")); });
    expect(stopButton().disabled).toBe(true);
    expect(host.querySelector("[data-worker-stop-error]")).toBeNull();

    await act(async () => { settle["t-b"]!(refused("B refused")); });
    expect(stopButton().disabled).toBe(false);
    expect(host.querySelector("[data-worker-stop-error]")?.textContent).toBe("Couldn't stop: B refused");

    // Back on A: its own answer is still there.
    show("t-a");
    expect(host.querySelector("[data-worker-stop-error]")?.textContent).toBe("Couldn't stop: A refused");
  });

  it("localizes header Back to Overview and Close thread aria-labels in Korean", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        <HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}>
          <WorkerPanel threadId="t-missing" onBack={vi.fn()} onOpen={vi.fn()} />
        </HostProvider>,
      );
    });
    cleanup = () => { act(() => root.unmount()); host.remove(); client.close(); };

    expect(host.querySelector(`button[aria-label="${koCatalog["botHome.peekBack"]}"]`)).not.toBeNull();
    expect(host.querySelector(`button[aria-label="${koCatalog["botHome.peekCloseThread"]}"]`)).not.toBeNull();
  });

  it("collapses tool batches by default, expands on click, and humanizes goat-direct.goat_call and /bin/zsh -lc steps", () => {
    setWebLocaleForTest("en");
    const { transport, client, cardsSub, threadSub } = setup();
    const doneCard = makeWorkerCard("t-w-fold", { status: "idle", latestRunOutcome: "completed", latestAnswerExcerpt: "Finished checks." });
    delete doneCard.activeRunStartedAt;
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: doneCard });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    const host = mountPanel(client, "t-w-fold");
    const subId = threadSub("t-w-fold").subId;
    deliver(() => {
      transport.emit({ type: "thread_event", subId, threadId: "t-w-fold", line: { v: 1, seq: 1, at: "2026-12-01T12:00:00Z", type: "input.accepted", inputId: "in-1", clientRequestId: "cr-1", text: "Check repo status", mode: "followup", from: { kind: "user" } } });
      transport.emit({ type: "thread_event", subId, threadId: "t-w-fold", line: { v: 1, seq: 2, at: "2026-12-01T12:00:01Z", type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null } });
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-w-fold",
        line: makeLine(3, "2026-12-01T12:00:02Z", {
          type: "item.completed",
          runId: "r-1",
          engineLocator: null,
          item: makeItem("t-w-fold", "r-1", "cmd-1", "2026-12-01T12:00:02Z", {
            type: "command_execution",
            input: '/bin/zsh -lc "cd ~/.cache/goat2/scratch && git status -s"',
            exitCode: 0,
            output: "ok",
          }),
        }),
      });
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-w-fold",
        line: makeLine(4, "2026-12-01T12:00:04Z", {
          type: "item.completed",
          runId: "r-1",
          engineLocator: null,
          item: makeItem("t-w-fold", "r-1", "mcp-1", "2026-12-01T12:00:04Z", {
            type: "dynamic_tool",
            toolName: "goat-direct.goat_call",
            input: { path: "thread.read", args: { threadId: "thr_1" } },
          }),
        }),
      });
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-w-fold",
        line: makeLine(5, "2026-12-01T12:00:06Z", {
          type: "run.finished",
          runId: "r-1",
          outcome: "completed",
        }),
      });
      transport.emit({ type: "thread_caught_up", subId, threadId: "t-w-fold", cursor: { epoch: "e1", seq: 5 } });
    });

    // Collapsed by default: fold button shows closed state + step count, zero step rows rendered yet.
    const foldBtn = host.querySelector<HTMLButtonElement>('button[data-worker-fold="closed"]');
    expect(foldBtn).not.toBeNull();
    expect(foldBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(foldBtn?.textContent).toContain("2 steps");
    expect(host.querySelectorAll("[data-worker-step-row]")).toHaveLength(0);

    // Click expands humanized steps without raw wire IDs or shell boilerplate.
    act(() => {
      foldBtn!.click();
    });
    expect(foldBtn?.getAttribute("aria-expanded")).toBe("true");
    const rows = [...host.querySelectorAll<HTMLElement>("[data-worker-step-row]")].map((el) => el.textContent ?? "");
    expect(rows).toHaveLength(2);
    expect(rows[0]).toBe("Ran git status -s");
    expect(rows[0]).not.toContain("/bin/zsh");
    expect(rows[1]).toBe("Read a GOAT thread");
    expect(rows[1]).not.toContain("goat-direct");
  });

  it("drives Latest step from live view.running tool items with humanized labels and anchors activity scroll to bottom", () => {
    setWebLocaleForTest("en");
    const { transport, client, cardsSub, threadSub } = setup();
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeWorkerCard("t-w-live") });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    const host = mountPanel(client, "t-w-live");
    const scrollEl = host.querySelector<HTMLElement>('[data-worker-panel="t-w-live"]')!;
    let scrollTopValue = 0;
    Object.defineProperty(scrollEl, "scrollHeight", { configurable: true, get: () => 900 });
    Object.defineProperty(scrollEl, "clientHeight", { configurable: true, get: () => 300 });
    Object.defineProperty(scrollEl, "scrollTop", {
      configurable: true,
      get: () => scrollTopValue,
      set: (v: number) => { scrollTopValue = v; },
    });

    const subId = threadSub("t-w-live").subId;
    deliver(() => {
      transport.emit({ type: "thread_event", subId, threadId: "t-w-live", line: { v: 1, seq: 1, at: "2026-12-01T12:00:00Z", type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null } });
      transport.emit({ type: "thread_caught_up", subId, threadId: "t-w-live", cursor: { epoch: "e1", seq: 1 } });
      transport.emit({
        type: "item_started",
        subId,
        threadId: "t-w-live",
        runId: "r-1",
        item: {
          ...makeItem("t-w-live", "r-1", "live-mcp-1", "2026-12-01T12:00:02Z", {
            type: "dynamic_tool",
            toolName: "goat-direct.goat_call",
            input: { path: "pull_request.checks", args: { url: "https://github.com/org/repo/pull/1" } },
          }),
          status: "running",
        },
      } as HostFrame);
    });

    const latest = host.querySelector("[data-worker-step]")?.textContent ?? "";
    expect(latest).not.toContain("goat-direct.goat_call");
    expect(latest.toLowerCase()).toContain("check");
    // Auto-anchored to the bottom-most latest work on open.
    expect(scrollTopValue).toBe(900);

    // Manual scroll up unpins auto-scroll on subsequent updates.
    scrollTopValue = 120;
    act(() => {
      scrollEl.dispatchEvent(new Event("scroll"));
    });
    deliver(() => {
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-w-live",
        line: makeLine(3, "2026-12-01T12:00:05Z", {
          type: "item.completed",
          runId: "r-1",
          engineLocator: null,
          item: makeItem("t-w-live", "r-1", "cmd-2", "2026-12-01T12:00:05Z", {
            type: "command_execution",
            input: "pnpm test",
            exitCode: 0,
            output: "ok",
          }),
        }),
      });
    });
    expect(scrollTopValue).toBe(120);
  });
});


it("starts a general task immediately and leaves coding and unknown kinds on Work Peek", () => {
  setWebLocaleForTest("en");
  const { transport, client, cardsSub } = setup();
  const card = makeWorkerCard("task", { botWorkKind: "general", activeRunId: "retry", latestAnswerExcerpt: "Old answer" });
  transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
  const host = mountPanel(client, "task");
  expect(host.textContent).toContain("Task started");
  expect(host.textContent).toContain("Getting ready");
  expect(host.textContent).not.toContain("Old answer");
  for (const [index, kind] of ["coding", "future-kind"].entries()) {
    deliver(() => transport.emit({ type: "card_changed", subId: cardsSub.subId, card: { ...card, botWorkKind: kind, cardSeq: index + 2 } }));
    expect(host.textContent).toContain("Open in Threads");
    expect(host.querySelector("[data-general-step]")).toBeNull();
  }
});

it("sends general task actions to the scoped machine and shows a refusal", async () => {
  setWebLocaleForTest("en");
  const { transport, client, cardsSub } = setup();
  const machine = { nodeId: "peer-1", name: "Studio" };
  const card = makeWorkerCard("t-same", { botWorkKind: "general", machine });
  vi.spyOn(client, "remoteThreadCommands").mockReturnValue(true);
  transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
  const host = mountPanel(client, threadKey(card.id, machine));
  const command = vi.spyOn(client, "command").mockResolvedValue({ type: "command_result", reqId: "q", ok: false });
  for (const [label, type] of [["Pin", "pin_thread"], ["Mark done", "settle_thread"], ["Stop", "stop_thread"]]) {
    await act(async () => [...host.querySelectorAll("button")].find(b => b.textContent?.trim() === label)!.click());
    expect(command).toHaveBeenLastCalledWith({ type, threadId: card.id, machine });
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
  }
});

it("does not turn a retained excerpt into a deliverable after an empty retry", () => {
  const { transport, client, cardsSub } = setup();
  const card = makeWorkerCard("retry", { botWorkKind: "general", status: "idle", latestRunOutcome: "completed", latestAnswerExcerpt: "Previous attempt" });
  transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
  const host = mountPanel(client, card.id);
  expect(host.textContent).not.toContain("Previous attempt");
  expect(host.querySelector(".gw-result")).toBeNull();
});
