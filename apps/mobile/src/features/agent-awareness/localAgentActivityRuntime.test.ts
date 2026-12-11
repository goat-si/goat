import { Atom, AtomRegistry } from "effect/reactivity";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import type { WatchApprovalReply } from "../watch/watchApprovalHook";
import type { LocalActivityThread } from "./localAgentActivity";
import {
  collectLocalAgentActivityInput,
  startLocalAgentActivity,
  startLocalAgentActivityLazily,
  type LocalAgentActivityInput,
  type LocalAgentActivityRuntimeDeps,
  type LocalActivityShell,
} from "./localAgentActivityRuntime";

/** Lets in-memory promise chains settle (no timers, no waiting on a child). */
async function settle(): Promise<void> {
  for (let turn = 0; turn < 20; turn += 1) await Promise.resolve();
}

const NOW = Date.parse("2026-12-12T10:00:00.000Z");

function thread(overrides: Partial<LocalActivityThread> & { readonly threadId: string }): LocalActivityThread {
  return {
    environmentId: "env-1",
    threadTitle: overrides.threadId,
    projectTitle: "goat",
    hasPendingApprovals: false,
    hasPendingUserInput: false,
    runStatus: null,
    runEndedAt: null,
    updatedAt: new Date(NOW - 1_000).toISOString(),
    ...overrides,
  };
}

const EMPTY: LocalAgentActivityInput = { threads: [], approvals: [], liveActivitiesEnabled: true };

function setup(initial: LocalAgentActivityInput = EMPTY) {
  const registry = AtomRegistry.make();
  const source = Atom.make<LocalAgentActivityInput>(initial).pipe(Atom.keepAlive);
  const appStateListeners = new Set<(state: string) => void>();
  const liveActivity = {
    publish: vi.fn(async (_snapshot: unknown) => {}),
    clear: vi.fn(async (_policy?: unknown) => {}),
    flush: vi.fn(async () => {}),
  };
  let decide: ((reply: WatchApprovalReply) => Promise<void>) | null = null;
  const stopListening = vi.fn();
  const watch = {
    syncSnapshot: vi.fn(async (_snapshot: unknown) => true),
    startListening: vi.fn(() => stopListening),
    dispose: vi.fn(),
  };
  const respondToApproval = vi.fn(async (_ref: unknown, _decision: "accept" | "decline") => {});
  let tokens = 0;
  const deps: LocalAgentActivityRuntimeDeps = {
    registry,
    source,
    liveActivity,
    liveActivitySupported: () => true,
    hasLiveActivity: () => false,
    createWatch: (onApprovalDecision) => {
      decide = onApprovalDecision;
      return watch;
    },
    respondToApproval,
    appState: {
      subscribe: (listener) => {
        appStateListeners.add(listener);
        return () => appStateListeners.delete(listener);
      },
    },
    now: () => NOW,
    newToken: () => `token-${++tokens}`,
  };
  return {
    registry,
    source,
    deps,
    liveActivity,
    watch,
    stopListening,
    respondToApproval,
    appStateListeners,
    reply: (reply: Partial<WatchApprovalReply>) =>
      decide!({
        v: 1,
        approvalId: "req-1",
        actionToken: "token-1",
        decision: "approve",
        environmentId: "env-1",
        threadId: "ask",
        nonce: "n",
        issuedAtMs: NOW,
        ...reply,
      }),
  };
}

let stops: Array<() => void> = [];
afterEach(() => {
  for (const stop of stops) stop();
  stops = [];
});
function start(deps: LocalAgentActivityRuntimeDeps) {
  const stop = startLocalAgentActivity(deps);
  stops.push(stop);
  return stop;
}

describe("local agent activity runtime (P9-3 wired to the run lifecycle)", () => {
  it("keeps one subscription when it is started again and stops everything it started", () => {
    const t = setup();
    start(t.deps);
    const stopSecond = start(t.deps);
    // The first runtime was stopped by the second start: one Watch listener and one source subscription remain.
    expect(t.watch.dispose).toHaveBeenCalledTimes(1);
    expect(t.appStateListeners.size).toBe(1);

    t.liveActivity.publish.mockClear();
    t.registry.set(t.source, { ...EMPTY, threads: [thread({ threadId: "run", runStatus: "running" })] });
    expect(t.liveActivity.publish).toHaveBeenCalledTimes(1);

    stopSecond();
    expect(t.appStateListeners.size).toBe(0);
    expect(t.stopListening).toHaveBeenCalledTimes(2);
    expect(t.watch.dispose).toHaveBeenCalledTimes(2);
    t.registry.set(t.source, { ...EMPTY, threads: [thread({ threadId: "run", runStatus: "queued" })] });
    expect(t.liveActivity.publish).toHaveBeenCalledTimes(1);
  });

  it("starts a card only for active work, shows how it ended, then ends it", () => {
    const done = thread({ threadId: "done", runStatus: "completed", runEndedAt: new Date(NOW - 1_000).toISOString() });
    const t = setup({ ...EMPTY, threads: [done] });
    start(t.deps);
    // Opening the app after work finished starts no card.
    expect(t.liveActivity.publish).not.toHaveBeenCalled();

    t.registry.set(t.source, { ...EMPTY, threads: [thread({ threadId: "run", runStatus: "running" })] });
    expect(t.liveActivity.publish).toHaveBeenCalledTimes(1);
    expect(t.liveActivity.publish.mock.calls[0]![0]).toMatchObject({ activeCount: 1 });

    t.registry.set(t.source, {
      ...EMPTY,
      threads: [thread({ threadId: "run", runStatus: "completed", runEndedAt: new Date(NOW).toISOString() })],
    });
    expect(t.liveActivity.publish).toHaveBeenCalledTimes(2);
    expect(t.liveActivity.publish.mock.calls[1]![0]).toMatchObject({ activeCount: 0 });

    t.registry.set(t.source, EMPTY);
    expect(t.liveActivity.clear).toHaveBeenCalledTimes(1);
    t.registry.set(t.source, { ...EMPTY, threads: [done] });
    expect(t.liveActivity.publish).toHaveBeenCalledTimes(2);
  });

  it("never publishes while the person turned Live Activities off, and ends a shown card at once", () => {
    const running = { ...EMPTY, threads: [thread({ threadId: "run", runStatus: "running" })] };
    const t = setup(running);
    start(t.deps);
    expect(t.liveActivity.publish).toHaveBeenCalledTimes(1);
    t.registry.set(t.source, { ...running, liveActivitiesEnabled: false });
    expect(t.liveActivity.clear.mock.calls).toEqual([["immediate"]]);
    t.registry.set(t.source, { ...running, threads: [thread({ threadId: "run", runStatus: "queued" })], liveActivitiesEnabled: false });
    expect(t.liveActivity.publish).toHaveBeenCalledTimes(1);
    t.registry.set(t.source, running);
    expect(t.liveActivity.publish).toHaveBeenCalledTimes(2);
  });

  it("takes over a card an earlier run left and ends it when nothing is active", () => {
    const t = setup(EMPTY);
    start({ ...t.deps, hasLiveActivity: () => true });
    expect(t.liveActivity.clear.mock.calls).toEqual([["default"]]);
  });

  it("ends a card an earlier run left at once when the person turned Live Activities off", () => {
    const t = setup({ ...EMPTY, liveActivitiesEnabled: false });
    start({ ...t.deps, hasLiveActivity: () => true });
    expect(t.liveActivity.clear.mock.calls).toEqual([["immediate"]]);
  });

  it("leaves the card alone until the person's preferences have loaded", () => {
    const running = [thread({ threadId: "run", runStatus: "running" })];
    const t = setup({ ...EMPTY, threads: running, liveActivitiesEnabled: null });
    start({ ...t.deps, hasLiveActivity: () => true });
    expect(t.liveActivity.clear).not.toHaveBeenCalled();
    expect(t.liveActivity.publish).not.toHaveBeenCalled();
    // The Watch does not wait for the Live Activity preference.
    expect(t.watch.syncSnapshot).toHaveBeenCalledTimes(1);
    t.registry.set(t.source, { ...EMPTY, threads: running, liveActivitiesEnabled: true });
    expect(t.liveActivity.publish).toHaveBeenCalledTimes(1);
    expect(t.liveActivity.clear).not.toHaveBeenCalled();
  });

  it("publishes nothing to the Live Activity on a build without it, and still feeds the Watch", () => {
    const t = setup({ ...EMPTY, threads: [thread({ threadId: "run", runStatus: "running" })] });
    start({ ...t.deps, liveActivitySupported: () => false });
    expect(t.liveActivity.publish).not.toHaveBeenCalled();
    expect(t.watch.syncSnapshot).toHaveBeenCalledTimes(1);
  });

  it("sends the Watch nothing new when what it shows did not change", () => {
    const t = setup({ ...EMPTY, threads: [thread({ threadId: "run", runStatus: "running" })] });
    start(t.deps);
    expect(t.watch.syncSnapshot).toHaveBeenCalledTimes(1);
    // A shell update that keeps the same phase (running -> waiting both read as Working) is no new Watch context.
    t.registry.set(t.source, { ...EMPTY, threads: [thread({ threadId: "run", runStatus: "waiting" })] });
    expect(t.watch.syncSnapshot).toHaveBeenCalledTimes(1);
    t.registry.set(t.source, { ...EMPTY, threads: [thread({ threadId: "run", runStatus: "queued" })] });
    expect(t.watch.syncSnapshot).toHaveBeenCalledTimes(2);
  });

  it("flushes the coalesced update when the app leaves the screen and reads again when it returns", () => {
    const t = setup({ ...EMPTY, threads: [thread({ threadId: "run", runStatus: "running" })] });
    start(t.deps);
    for (const listener of t.appStateListeners) listener("background");
    expect(t.liveActivity.flush).toHaveBeenCalledTimes(1);
    t.liveActivity.publish.mockClear();
    for (const listener of t.appStateListeners) listener("active");
    expect(t.liveActivity.publish).toHaveBeenCalledTimes(1);
  });

  it("answers a Watch reply only for an approval it advertised, with a token that stays put while it waits", async () => {
    const asking = {
      ...EMPTY,
      threads: [thread({ threadId: "ask", hasPendingApprovals: true, runStatus: "waiting" })],
      approvals: [{ environmentId: "env-1", threadId: "ask", requestId: "req-1" }],
    };
    const t = setup(asking);
    start(t.deps);
    expect(t.watch.syncSnapshot.mock.calls.at(-1)![0]).toMatchObject({
      pendingApprovalCount: 1,
      items: [{ approvalId: "req-1", actionToken: "token-1" }],
    });
    // A new snapshot keeps the token of an approval still waiting.
    t.registry.set(t.source, { ...asking, threads: [thread({ threadId: "ask", hasPendingApprovals: true, runStatus: "running" })] });
    expect(t.watch.syncSnapshot.mock.calls.at(-1)![0]).toMatchObject({ items: [{ actionToken: "token-1" }] });

    await expect(t.reply({ actionToken: "forged" })).rejects.toThrow();
    await expect(t.reply({ approvalId: "req-other" })).rejects.toThrow();
    await expect(t.reply({ threadId: "other" })).rejects.toThrow();
    expect(t.respondToApproval).not.toHaveBeenCalled();

    await t.reply({ decision: "deny" });
    expect(t.respondToApproval.mock.calls).toEqual([
      [{ environmentId: "env-1", threadId: "ask", requestId: "req-1" }, "decline"],
    ]);

    // Once the approval leaves the feed its token answers nothing.
    t.registry.set(t.source, { ...asking, approvals: [] });
    await expect(t.reply({})).rejects.toThrow();
    expect(t.respondToApproval).toHaveBeenCalledTimes(1);
  });
});

describe("local agent activity input", () => {
  const shell = (overrides: Partial<LocalActivityShell>): LocalActivityShell => ({
    environmentId: "env-1",
    id: "t-1",
    projectId: "p-1",
    title: "Fix the build",
    archivedAt: null,
    sideChatOf: null,
    hasPendingApprovals: false,
    hasPendingUserInput: false,
    latestRun: { status: "running", completedAt: null },
    updatedAt: new Date(NOW).toISOString(),
    ...overrides,
  });

  it("reads only connected machines' visible threads and the approvals waiting on the person", () => {
    const input = collectLocalAgentActivityInput({
      shells: [
        shell({}),
        shell({ id: "t-offline", environmentId: "env-offline" }),
        shell({ id: "t-archived", archivedAt: new Date(NOW).toISOString() }),
        shell({ id: "t-side", sideChatOf: "t-1" }),
        shell({ id: "t-idle", latestRun: null }),
      ],
      connectedEnvironmentIds: ["env-1"],
      projectTitle: (environmentId, projectId) => `${environmentId}/${projectId}`,
      decisionFeed: (environmentId) =>
        environmentId !== "env-1"
          ? null
          : {
              items: [
                { status: "open", routedTo: "person", pending: { threadId: "t-1", requestId: "req-1", approval: { kind: "command" } } },
                { status: "open", routedTo: "parent", pending: { threadId: "t-1", requestId: "req-parent", approval: { kind: "command" } } },
                { status: "answered", pending: { threadId: "t-1", requestId: "req-done", approval: { kind: "command" } } },
                { status: "open", pending: { threadId: "t-1", requestId: "req-question" } },
                { status: "open" },
              ],
            },
      liveActivitiesEnabled: true,
      nowMs: NOW,
    });
    expect(input.threads).toEqual([
      {
        environmentId: "env-1",
        threadId: "t-1",
        threadTitle: "Fix the build",
        projectTitle: "env-1/p-1",
        hasPendingApprovals: false,
        hasPendingUserInput: false,
        runStatus: "running",
        runEndedAt: null,
        updatedAt: new Date(NOW).toISOString(),
      },
    ]);
    expect(input.approvals).toEqual([{ environmentId: "env-1", threadId: "t-1", requestId: "req-1" }]);
    expect(input.liveActivitiesEnabled).toBe(true);
  });
});

describe("starting the local agent activity from the app session", () => {
  it("starts once the module loads and stops what it started", async () => {
    const registry = AtomRegistry.make();
    const stopInner = vi.fn();
    const start = vi.fn((_registry: AtomRegistry.AtomRegistry) => stopInner);
    const stop = startLocalAgentActivityLazily(registry, async () => start);
    await vi.waitFor(() => expect(start).toHaveBeenCalledWith(registry));
    stop();
    expect(stopInner).toHaveBeenCalledTimes(1);
  });

  it("never starts when the session ends before the module loads", async () => {
    const registry = AtomRegistry.make();
    const start = vi.fn((_registry: AtomRegistry.AtomRegistry) => () => {});
    let load!: (value: typeof start) => void;
    const stop = startLocalAgentActivityLazily(
      registry,
      () => new Promise<typeof start>((resolve) => (load = resolve)),
    );
    stop();
    load(start);
    await settle();
    expect(start).not.toHaveBeenCalled();
  });

  it("reports a module that fails to load without throwing", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const stop = startLocalAgentActivityLazily(AtomRegistry.make(), async () => {
      throw new Error("missing");
    });
    await vi.waitFor(() => expect(warn).toHaveBeenCalledTimes(1));
    stop();
    warn.mockRestore();
  });
});
