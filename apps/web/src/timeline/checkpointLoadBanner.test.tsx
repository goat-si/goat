// @vitest-environment jsdom
// "Checkpoints didn't load · Retry" shows only for a checkpoint list read that failed for good: a thread this client
// has no card for never reads one, and a busy host (too many diff reads in flight) is asked again until it answers.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
  }) => {
    const { createElement: h, Fragment } = require("react");
    return h("div", { "data-mock-legend-list": "" },
      props.data.map((item, index) => h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index }))),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : props.ListFooterComponent ?? null);
  },
}));
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { LogLine } from "../host/wire.ts";
import { CHECKPOINT_BUSY_RETRY_DELAYS_MS, useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import { V1I18n } from "../i18n.tsx";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver { observe() {} unobserve() {} disconnect() {} };
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () => ({ matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {}, addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }) as MediaQueryList;
}

function makeCard(id: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return { ...base, id, kind: "user", projectId: "proj-1", sideChatOf: undefined, ...overrides } as unknown as ThreadCard;
}

function runningTurnLines(threadId: string): LogLine[] {
  const t0 = "2026-12-01T00:00:00.000Z";
  const t1 = "2026-12-01T00:00:05.000Z";
  const t2 = "2026-12-01T00:00:10.000Z";
  return [
    makeLine(1, t0, { type: "input.accepted", inputId: "u-1", text: "Explain architecture", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(2, t0, { type: "run.started", runId: "r-1", inputIds: ["u-1"], generation: 1, engineRef: null }),
    makeLine(3, t1, { type: "item.completed", runId: "r-1", engineLocator: null, item: makeItem(threadId, "r-1", "a-1", t1, { type: "assistant_message", messageId: "a-1", text: "Architecture overview.", streaming: false }) }),
    makeLine(4, t1, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    makeLine(5, t2, { type: "input.accepted", inputId: "u-2", text: "Add helper", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(6, t2, { type: "run.started", runId: "r-2", inputIds: ["u-2"], generation: 1, engineRef: null }),
  ];
}

function twoTurnLines(threadId: string): LogLine[] {
  const t0 = "2026-12-01T00:00:00.000Z";
  const t1 = "2026-12-01T00:00:05.000Z";
  const t2 = "2026-12-01T00:00:10.000Z";
  const t3 = "2026-12-01T00:00:15.000Z";
  return [
    makeLine(1, t0, { type: "input.accepted", inputId: "u-1", text: "Explain architecture", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(2, t0, { type: "run.started", runId: "r-1", inputIds: ["u-1"], generation: 1, engineRef: null }),
    makeLine(3, t1, { type: "item.completed", runId: "r-1", engineLocator: null, item: makeItem(threadId, "r-1", "a-1", t1, { type: "assistant_message", messageId: "a-1", text: "Architecture overview.", streaming: false }) }),
    makeLine(4, t1, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    makeLine(5, t2, { type: "input.accepted", inputId: "u-2", text: "Add helper", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(6, t2, { type: "run.started", runId: "r-2", inputIds: ["u-2"], generation: 1, engineRef: null }),
    makeLine(7, t3, { type: "item.completed", runId: "r-2", engineLocator: null, item: makeItem(threadId, "r-2", "a-2", t3, { type: "assistant_message", messageId: "a-2", text: "Added helper.", streaming: false }) }),
    makeLine(8, t3, { type: "run.finished", runId: "r-2", outcome: "completed" }),
  ];
}

/** The thread's checkpoint list read (scope turn, no run): the read that feeds the "Checkpoints didn't load" banner. */
function turnListReads(client: HostClient): number {
  return vi.mocked(client.vcsDiff).mock.calls.filter(([input]) => input.scope === "turn" && input.runId === undefined).length;
}

const BUSY = "too many diff reads in flight";

describe("checkpoint load banner", () => {
  let container: HTMLDivElement;
  let root: Root;
  beforeEach(() => {
    useCheckpointRollbackStore.getState().resetForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  function render(client: HostClient, threadId: string, lines: LogLine[]) {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date(), desktop: false, build: null },
      children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId, lines, streaming: {}, cwd: "/repo", onOpenThread: vi.fn() }) }),
    } as Parameters<typeof HostProvider>[0]));
  }
  const banner = () => container.querySelector("[data-checkpoint-load-error]");

  it("never reads checkpoints for a thread this client has no card for", async () => {
    const client = new HostClient(new FakeHost(demoWorld(), { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockRejectedValue(new Error("no such thread"));
    await act(async () => {
      render(client, "child-without-card", twoTurnLines("child-without-card"));
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    expect(turnListReads(client)).toBe(0);
    expect(banner()).toBeNull();
  });

  it("asks a busy host again past the host client's own retries and loads without a banner", async () => {
    const world = demoWorld();
    const card = makeCard("t-busy-long");
    const lines = twoTurnLines(card.id);
    world.threads[card.id] = { card, lines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const real = client.vcsDiff.bind(client);
    // vcsDiff is mocked, so each refusal stands for a read the host client already asked again (vcsReadGate.ts).
    let busyAnswers = 2;
    vi.spyOn(client, "vcsDiff").mockImplementation((input) => {
      if (input.scope === "turn" && input.runId === undefined && busyAnswers > 0) { busyAnswers -= 1; return Promise.reject(new Error(BUSY)); }
      return real(input);
    });
    await act(async () => { render(client, card.id, lines); });
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 450)); });
    // The first read was refused: the old hook showed the banner here.
    expect(turnListReads(client)).toBeGreaterThanOrEqual(1);
    expect(banner()).toBeNull();
    await act(async () => {
      await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().checkpointsByThread[card.id]?.loaded).toBe(true), { timeout: 3000 });
    });
    expect(busyAnswers).toBe(0);
    expect(useCheckpointRollbackStore.getState().checkpointsByThread[card.id]?.error ?? null).toBeNull();
    expect(banner()).toBeNull();
  });

  it("still fails closed with the banner when the host stays busy past every retry", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: false });
    const world = demoWorld();
    const card = makeCard("t-busy-forever");
    const lines = twoTurnLines(card.id);
    world.threads[card.id] = { card, lines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const real = client.vcsDiff.bind(client);
    vi.spyOn(client, "vcsDiff").mockImplementation((input) =>
      input.scope === "turn" && input.runId === undefined ? Promise.reject(new Error(BUSY)) : real(input));
    await act(async () => { render(client, card.id, lines); });
    const total = CHECKPOINT_BUSY_RETRY_DELAYS_MS.reduce((sum, delay) => sum + delay, 0);
    await act(async () => { await vi.advanceTimersByTimeAsync(total / 2); });
    expect(banner()).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(total + 5000); });
    expect(banner()?.textContent).toContain("Checkpoints didn't load");
    expect(banner()?.getAttribute("data-checkpoint-load-error")).toBe("busy");
    // The first read plus every retry; the host client's own retries sit below this mocked vcsDiff.
    expect(turnListReads(client)).toBe(CHECKPOINT_BUSY_RETRY_DELAYS_MS.length + 1);
  });

  it("explains disk pressure and remote unreachable reasons in the checkpoint load banner (#5532)", async () => {
    const world = demoWorld();
    const card = makeCard("t-disk-pressure");
    const lines = twoTurnLines(card.id);
    world.threads[card.id] = { card, lines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockRejectedValue(new Error("This turn's checkpoint could not be taken (disk_pressure: low disk space on host)."));
    await act(async () => { render(client, card.id, lines); });
    await vi.waitFor(() => expect(banner()).not.toBeNull(), { timeout: 2000 });
    expect(banner()?.getAttribute("data-checkpoint-load-error")).toBe("disk_pressure");
    expect(banner()?.textContent).toContain("Checkpoints didn't load (low disk space on host)");

    const card2 = makeCard("t-remote-unreachable");
    world.threads[card2.id] = { card: card2, lines: twoTurnLines(card2.id) };
    const client2 = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client2, "vcsDiff").mockRejectedValue(new Error("Remote machine is unavailable (peer_unreachable)"));
    await act(async () => { render(client2, card2.id, twoTurnLines(card2.id)); });
    await vi.waitFor(() => expect(banner()?.getAttribute("data-checkpoint-load-error")).toBe("remote_unreachable"), { timeout: 2000 });
    expect(banner()?.textContent).toContain("Checkpoints didn't load (remote machine unreachable)");
  });

  it("never reads checkpoints or renders a load banner for a worker (subagent) thread", async () => {
    const world = demoWorld();
    const card = makeCard("t-worker-running", { kind: "worker", status: "running" });
    const lines = runningTurnLines(card.id);
    world.threads[card.id] = { card, lines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockRejectedValue(new Error("request timed out"));
    await act(async () => { render(client, card.id, lines); });
    await act(async () => { await Promise.resolve(); });
    expect(turnListReads(client)).toBe(0);
    expect(banner()).toBeNull();
    expect(container.textContent).not.toContain("Checkpoints didn't load");
  });

  it("suppresses transient run-in-progress checkpoint errors while a normal thread is running and reloads when it finishes", async () => {
    const world = demoWorld();
    const card = makeCard("t-running-reload", { status: "running" });
    const runningLines = runningTurnLines(card.id);
    const finishedLines = twoTurnLines(card.id);
    world.threads[card.id] = { card, lines: runningLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const real = client.vcsDiff.bind(client);
    let failWhileRunning = true;
    vi.spyOn(client, "vcsDiff").mockImplementation((input) => {
      if (input.scope === "turn" && input.runId === undefined && failWhileRunning) {
        return Promise.reject(new Error("request timed out"));
      }
      return real(input);
    });

    await act(async () => { render(client, card.id, runningLines); });
    await vi.waitFor(() => expect(turnListReads(client)).toBe(1), { timeout: 2000 });
    await act(async () => { await Promise.resolve(); });
    expect(banner()).toBeNull();
    expect(container.textContent).not.toContain("Checkpoints didn't load");
    expect(container.textContent).not.toContain("run still in progress");

    // Once the run finishes, checkpoints reload automatically with no error banner.
    failWhileRunning = false;
    await act(async () => { render(client, card.id, finishedLines); });
    await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().checkpointsByThread[card.id]?.loaded).toBe(true), { timeout: 2000 });
    expect(turnListReads(client)).toBeGreaterThanOrEqual(2);
    expect(useCheckpointRollbackStore.getState().checkpointsByThread[card.id]?.error ?? null).toBeNull();
    expect(banner()).toBeNull();
  });

  it("surfaces genuine post-run checkpoint errors with Retry once a running thread goes idle", async () => {
    const world = demoWorld();
    const card = makeCard("t-running-then-idle-fail", { status: "running" });
    const runningLines = runningTurnLines(card.id);
    const finishedLines = twoTurnLines(card.id);
    world.threads[card.id] = { card, lines: runningLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockRejectedValue(new Error("request timed out"));

    await act(async () => { render(client, card.id, runningLines); });
    await vi.waitFor(() => expect(turnListReads(client)).toBe(1), { timeout: 2000 });
    await act(async () => { await Promise.resolve(); });
    expect(banner()).toBeNull();

    await act(async () => { render(client, card.id, finishedLines); });
    await vi.waitFor(() => expect(banner()).not.toBeNull(), { timeout: 2000 });
    expect(banner()?.getAttribute("data-checkpoint-load-error")).toBe("timeout");
    expect(banner()?.textContent).toContain("Checkpoints didn't load (request timed out)");
    expect(banner()?.querySelector("button")?.textContent).toContain("Retry");
  });

  it("hides a stale pre-run timeout banner when a new run starts instead of relabelling it run still in progress", async () => {
    const world = demoWorld();
    const card = makeCard("t-stale-then-running");
    const idleLines = twoTurnLines(card.id);
    const nextRunningLines = [
      ...idleLines,
      makeLine(9, "2026-12-01T00:00:20.000Z", { type: "input.accepted", inputId: "u-3", text: "Continue", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
      makeLine(10, "2026-12-01T00:00:20.000Z", { type: "run.started", runId: "r-3", inputIds: ["u-3"], generation: 1, engineRef: null }),
    ];
    world.threads[card.id] = { card, lines: idleLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockRejectedValue(new Error("request timed out"));

    await act(async () => { render(client, card.id, idleLines); });
    await vi.waitFor(() => expect(banner()?.getAttribute("data-checkpoint-load-error")).toBe("timeout"), { timeout: 2000 });

    await act(async () => { render(client, card.id, nextRunningLines); });
    expect(banner()).toBeNull();
    expect(container.textContent).not.toContain("run still in progress");
  });

  it("still surfaces non-transient disk pressure errors while a normal thread is running", async () => {
    const world = demoWorld();
    const card = makeCard("t-running-disk-pressure", { status: "running" });
    const runningLines = runningTurnLines(card.id);
    world.threads[card.id] = { card, lines: runningLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockRejectedValue(new Error("This turn's checkpoint could not be taken (disk_pressure: low disk space on host)."));

    await act(async () => { render(client, card.id, runningLines); });
    await vi.waitFor(() => expect(banner()).not.toBeNull(), { timeout: 2000 });
    expect(banner()?.getAttribute("data-checkpoint-load-error")).toBe("disk_pressure");
    expect(banner()?.textContent).toContain("Checkpoints didn't load (low disk space on host)");
  });
});
