import assert from "node:assert/strict";
import { createServer } from "node:http";
import { describe, it } from "node:test";
import {
  connectRelayWebSocket,
  type RelayConnectOptions,
  type RelaySocket,
} from "../screen/ScreenRelay.ts";
import {
  ComputerUseHostFeed,
  HUD_PAUSE_REASON,
  HUD_TAKEOVER_REASON,
  isBrowserTabTargetId,
  isScreenResumeRequestOpened,
  sanitizeDesktopAppName,
  SCREEN_RESUME_SUMMARY,
  type BrowserTabFocusRequest,
} from "./ComputerUseHostFeed.ts";
import { extractAppFromTargetId, extractTabIdFromTargetId } from "./computerUseFeedModel.ts";
import type { ThreadCuaState } from "./computerUseFeedModel.ts";
import type { MiniHudState } from "./ComputerUseMiniHud.ts";

interface FakeSocketHarness {
  readonly url: string;
  readonly headers: Record<string, string> | undefined;
  readonly sent: Array<Record<string, unknown>>;
  closed: boolean;
  readonly socket: RelaySocket;
  open(): void;
  receive(frame: Record<string, unknown>): void;
  drop(): void;
}

function createFeedHarness(opts?: {
  autoAckCommands?: boolean;
  ackOk?: boolean;
  approvedAppsByThread?: Record<string, string[]>;
}) {
  const sockets: FakeSocketHarness[] = [];
  const states: MiniHudState[] = [];
  const focusedApps: string[] = [];
  const focusedTabs: BrowserTabFocusRequest[] = [];
  const timers = new Map<number, { run: () => void; ms: number }>();
  let nextTimerId = 1;
  let clockMs = 1_000;
  let seq = 1;

  const feed = new ComputerUseHostFeed({
    connect: (url, connectOptions?: RelayConnectOptions) => {
      const sent: Array<Record<string, unknown>> = [];
      const harness: FakeSocketHarness = {
        url,
        headers: connectOptions?.headers,
        sent,
        closed: false,
        socket: {
          send(text: string) {
            const frame = JSON.parse(text) as Record<string, unknown>;
            sent.push(frame);
            if (opts?.autoAckCommands !== false && typeof frame.reqId === "string") {
              let value: Record<string, unknown> | undefined;
              if (frame.type === "list_computer_use_apps" && typeof frame.threadId === "string") {
                const apps = opts?.approvedAppsByThread?.[frame.threadId] ?? [];
                value = {
                  computerUseApps: {
                    threadId: frame.threadId,
                    apps: apps.map((app) => ({ app })),
                  },
                };
              }
              harness.socket.onmessage?.({
                data: JSON.stringify({
                  type: "command_result",
                  reqId: frame.reqId,
                  ok: opts?.ackOk ?? true,
                  ...(value !== undefined ? { value } : {}),
                }),
              });
            }
          },
          close() {
            harness.closed = true;
          },
          onopen: null,
          onmessage: null,
          onclose: null,
          onerror: null,
        },
        open() {
          harness.socket.onopen?.({});
        },
        receive(frame) {
          harness.socket.onmessage?.({ data: JSON.stringify(frame) });
        },
        drop() {
          harness.closed = true;
          harness.socket.onclose?.({});
        },
      };
      sockets.push(harness);
      return harness.socket;
    },
    onState: (state) => {
      states.push(state);
    },
    focusTargetApp: (appName) => {
      focusedApps.push(appName);
    },
    focusBrowserTab: (req) => {
      focusedTabs.push(req);
    },
    now: () => clockMs,
    randomId: () => `id-${seq++}`,
    setTimer: (run, ms) => {
      const id = nextTimerId++;
      timers.set(id, { run, ms });
      return id;
    },
    clearTimer: (id) => {
      timers.delete(id as number);
    },
    retryMs: { min: 100, max: 400 },
  });

  return {
    feed,
    sockets,
    states,
    focusedApps,
    focusedTabs,
    timers,
    advanceClock(ms: number) {
      clockMs += ms;
    },
    fireNextTimer() {
      const first = timers.entries().next();
      if (first.done) return false;
      const [id, entry] = first.value;
      timers.delete(id);
      entry.run();
      return true;
    },
  };
}

async function flushMicrotasks(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

describe("ComputerUseHostFeed helpers", () => {
  it("classifies real host browser UUIDs vs desktop target_<hex> and window:<id> accurately", () => {
    // Real browser tab ids (crypto.randomUUID from AutomationPorts.ts:241) and prefixed ids
    const tabUuid = "550e8400-e29b-41d4-a716-446655440000";
    assert.equal(isBrowserTabTargetId(tabUuid), true);
    assert.equal(extractTabIdFromTargetId(tabUuid), tabUuid);
    assert.equal(isBrowserTabTargetId("tab:123"), true);
    assert.equal(extractTabIdFromTargetId("tab:123"), "123");
    assert.equal(isBrowserTabTargetId("browser-main"), true);
    assert.equal(isBrowserTabTargetId("webview:9"), true);
    assert.equal(isBrowserTabTargetId("custom-tab-id", new Set(["custom-tab-id"])), true);

    // Real desktop target ids (target_<hex> from child.rs:1390, window:<id> from engine.rs:883)
    assert.equal(isBrowserTabTargetId("target_0123456789abcdef0123456789abcdef"), false);
    assert.equal(isBrowserTabTargetId("window:4711"), false);
    assert.equal(isBrowserTabTargetId("app:Calculator"), false);
    assert.equal(isBrowserTabTargetId(""), false);

    // DF-503: 4-tuple JSON-array runtimeTabId strings emitted by AutomationPorts.ts / tabs.rs
    const runtimeTupleNullEpoch = JSON.stringify(["goat2-local", "thr_123", null, tabUuid]);
    const runtimeTupleWithEpoch = JSON.stringify(["goat2-local", "thr_123", "epoch-9", "tab-42"]);
    const runtimeTupleTabPrefix = JSON.stringify(["tab", "env1", null, "tab-99"]);
    assert.equal(isBrowserTabTargetId(runtimeTupleNullEpoch), true);
    assert.equal(extractTabIdFromTargetId(runtimeTupleNullEpoch), tabUuid);
    assert.equal(extractAppFromTargetId(runtimeTupleNullEpoch), undefined);
    assert.equal(isBrowserTabTargetId(runtimeTupleWithEpoch), true);
    assert.equal(extractTabIdFromTargetId(runtimeTupleWithEpoch), "tab-42");
    assert.equal(isBrowserTabTargetId(runtimeTupleTabPrefix), true);
    assert.equal(extractTabIdFromTargetId(runtimeTupleTabPrefix), "tab-99");
    // Malformed / non-4-tuple JSON arrays must not misclassify as browser tabs
    assert.equal(isBrowserTabTargetId("[]"), false);
    assert.equal(isBrowserTabTargetId('["a","b"]'), false);
    assert.equal(isBrowserTabTargetId("[1,2,3,4]"), false);
    assert.equal(isBrowserTabTargetId('["","thr",null,"tab-1"]'), false);
    assert.equal(isBrowserTabTargetId('["env","thr",null,""]'), false);
    assert.equal(isBrowserTabTargetId('["env","thr",123,"tab-1"]'), false);
    assert.equal(isBrowserTabTargetId("[not-json"), false);

    // Never derive app names from opaque desktop target ids or numeric window ids
    assert.equal(extractAppFromTargetId("target_0123456789abcdef0123456789abcdef"), undefined);
    assert.equal(extractAppFromTargetId("window:4711"), undefined);
    assert.equal(extractAppFromTargetId(tabUuid), undefined);
    assert.equal(extractAppFromTargetId("Calculator"), undefined);
    assert.equal(extractAppFromTargetId("app:Calculator"), "Calculator");
  });

  it("matches the exact real RequestOpened shape for 'Paused, you used the screen'", () => {
    assert.equal(
      isScreenResumeRequestOpened({
        type: "request.opened",
        requestId: "cua_abc123",
        runId: "run-1",
        itemId: null,
        kind: "approval",
        summary: SCREEN_RESUME_SUMMARY,
        context: "GOAT's computer use stopped sending input to apps when you used the mouse or keyboard.",
        origin: "engine",
      }),
      true,
    );
    assert.equal(
      isScreenResumeRequestOpened({
        type: "request.opened",
        requestId: "req_123",
        kind: "approval",
        summary: SCREEN_RESUME_SUMMARY,
      }),
      false,
    );
    assert.equal(
      isScreenResumeRequestOpened({
        type: "request.opened",
        requestId: "cua_app1",
        kind: "approval",
        computerUseApp: { app: "Calculator" },
        summary: "Allow Calculator?",
      }),
      false,
    );
  });

  it("sanitizes desktop app names against option injection and control characters", () => {
    assert.equal(sanitizeDesktopAppName("Calculator"), "Calculator");
    assert.equal(sanitizeDesktopAppName("  Visual Studio Code "), "Visual Studio Code");
    assert.equal(sanitizeDesktopAppName("-flag"), undefined);
    assert.equal(sanitizeDesktopAppName("App\nName"), undefined);
    assert.equal(sanitizeDesktopAppName("   "), undefined);
    assert.equal(sanitizeDesktopAppName("a".repeat(129)), undefined);
  });
});

describe("ComputerUseHostFeed real-host wire shapes & actions", () => {
  it("bounds remembered apps and browser IDs even when every old entry is pinned", () => {
    const h = createFeedHarness();
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0];
    assert.ok(ws);
    ws.open();
    ws.receive({ type: "card_changed", subId: "cua-hud-cards", card: { id: "t", activeRunId: "r", status: "running", updatedAt: "1" } });
    const internals = h.feed as unknown as { threads: Map<string, ThreadCuaState> };
    const event = (line: Record<string, unknown>) => ws.receive({ type: "thread_event", subId: "cua-hud-thread:t", threadId: "t", line });
    for (let i = 0; i < 140; i++) {
      event({ type: "request.opened", requestId: `app-${i}`, kind: "approval", computerUseApp: { app: `App ${i}` } });
      event({ type: "request.opened", requestId: `tab-${i}`, kind: "handoff", handoff: { target: { kind: "browser", tabId: `opaque-${i}` } } });
    }
    const thread = internals.threads.get("t");
    assert.ok(thread);
    assert.equal(thread.knownApps.length, 128);
    assert.equal(thread.knownBrowserTabIds.size, 128);
    assert.equal(thread.knownApps[0], "App 12");
    assert.equal(thread.knownBrowserTabIds.has("opaque-0"), false);
    assert.equal(thread.knownBrowserTabIds.has("opaque-139"), true);
    h.feed.stop();
  });

  it("only reconciles watches when card eligibility or ordering changes", () => {
    const h = createFeedHarness();
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0];
    assert.ok(ws);
    ws.open();
    const internals = h.feed as unknown as { reconcileThreadWatches: () => void };
    const original = internals.reconcileThreadWatches.bind(h.feed);
    let reconciliations = 0;
    internals.reconcileThreadWatches = () => { reconciliations++; original(); };
    const card = { id: "t", title: "one", activeRunId: "r", status: "running", updatedAt: "1" };
    ws.receive({ type: "card_changed", subId: "cua-hud-cards", card });
    ws.receive({ type: "card_changed", subId: "cua-hud-cards", card: { ...card, title: "two" } });
    assert.equal(reconciliations, 1);
    ws.receive({ type: "card_changed", subId: "cua-hud-cards", card: { ...card, updatedAt: "2" } });
    assert.equal(reconciliations, 2);
    h.feed.stop();
  });
  it("R2-P1 regression: handles real desktop target_<hex> and window:<id> cursors without leaking opaque ids to label or open -a", async () => {
    const h = createFeedHarness({
      approvedAppsByThread: { "t-single": ["Calculator"], "t-multi": ["Calendar", "Finder"] },
    });
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok+1" });
    const ws = h.sockets[0]!;
    assert.equal(ws.url, "ws://127.0.0.1:4123/ws");
    assert.equal(new URL(ws.url).searchParams.get("token"), null);
    assert.equal(ws.headers?.["Authorization"], "Bearer tok+1");
    ws.open();

    // Case 1: Desktop target_<hex> with single unambiguous approved app from list_computer_use_apps
    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-single", title: "Math task", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:01Z" },
    });
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-single",
      threadId: "t-single",
      snapshot: {
        identity: {
          environmentId: "local",
          runId: "r1",
          turnId: "u1",
          targetId: "target_0123456789abcdef0123456789abcdef",
          generation: 1,
          sequence: 1,
        },
        phase: "acting",
      },
    });
    await flushMicrotasks();

    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().targetKind, "desktop");
    assert.equal(h.feed.getState().targetLabel, "Calculator");
    assert.equal(h.feed.getState().targetAppName, "Calculator");

    assert.equal(await h.feed.takeOver(), true);
    assert.deepEqual(h.focusedApps, ["Calculator"]);
    await h.feed.resume();

    // End first thread; start second thread with window:4711 and MULTIPLE always-allowed apps
    ws.receive({
      type: "thread_event",
      subId: "cua-hud-thread:t-single",
      threadId: "t-single",
      line: { type: "run.finished", runId: "r1", outcome: "completed" },
    });
    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-multi", title: "Desktop workflow", status: "running", activeRunId: "r2", archivedAt: null, updatedAt: "2026-12-02T12:00:02Z" },
    });
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-multi",
      threadId: "t-multi",
      snapshot: {
        identity: {
          environmentId: "local",
          runId: "r2",
          turnId: "u2",
          targetId: "window:4711",
          generation: 1,
          sequence: 1,
        },
        phase: "acting",
      },
    });
    await flushMicrotasks();

    // Must NOT show "4711" and must NOT guess an arbitrary app from multi-app list!
    assert.equal(h.feed.getState().targetLabel, "Desktop workflow");
    assert.equal(h.feed.getState().targetAppName, undefined);
    assert.equal(await h.feed.takeOver(), true);
    // Still only ["Calculator"] from Case 1 — never called open -a 4711 or open -a Finder!
    assert.deepEqual(h.focusedApps, ["Calculator"]);

    h.feed.stop();
  });

  it("R2-P1 regression: classifies real bare-UUID browser tab cursors as browser and never backfills desktop apps", async () => {
    const tabUuid = "550e8400-e29b-41d4-a716-446655440000";
    const h = createFeedHarness({
      approvedAppsByThread: { "t-browser": ["Finder"] },
    });
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0]!;
    ws.open();

    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-browser", title: "Docs research", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:01Z" },
    });
    // Redacted goat_screen_run (input: null) arrives first, then bare UUID browser cursor
    ws.receive({
      type: "item_started",
      subId: "cua-hud-thread:t-browser",
      threadId: "t-browser",
      item: { id: "item-1", type: "dynamic_tool", toolName: "goat_screen_run", input: null },
    });
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-browser",
      threadId: "t-browser",
      snapshot: {
        identity: {
          environmentId: "local",
          runId: "r1",
          turnId: "u1",
          targetId: tabUuid,
          generation: 1,
          sequence: 1,
        },
        phase: "acting",
      },
    });
    await flushMicrotasks();

    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().targetKind, "browser");
    assert.equal(h.feed.getState().targetLabel, "Docs research");
    assert.equal(h.feed.getState().targetAppName, undefined);
    assert.equal(h.feed.getState().targetTabId, tabUuid);
    assert.ok(!ws.sent.some((f) => f.type === "list_computer_use_apps"));

    // Take over focuses the browser tab and NEVER calls focusTargetApp("Finder")
    assert.equal(await h.feed.takeOver(), true);
    assert.deepEqual(h.focusedApps, []);
    assert.deepEqual(h.focusedTabs, [{ threadId: "t-browser", tabId: tabUuid }]);
    h.feed.stop();
  });

  it("DF-503 regression: classifies 4-tuple JSON-array runtimeTabId cursor as browser without desktop takeover", async () => {
    const innerTabId = "550e8400-e29b-41d4-a716-446655440000";
    const runtimeTabId = JSON.stringify(["goat2-local", "t-browser-tuple", null, innerTabId]);
    const h = createFeedHarness({
      approvedAppsByThread: { "t-browser-tuple": ["Finder"] },
    });
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0]!;
    ws.open();

    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-browser-tuple", title: "Browser session", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-06T12:00:01Z" },
    });
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-browser-tuple",
      threadId: "t-browser-tuple",
      snapshot: {
        identity: {
          environmentId: "goat2-local",
          runId: "r1",
          turnId: "u1",
          targetId: runtimeTabId,
          generation: 1,
          sequence: 1,
        },
        phase: "acting",
      },
    });
    await flushMicrotasks();

    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().targetKind, "browser");
    assert.equal(h.feed.getState().targetAppName, undefined);
    assert.equal(h.feed.getState().targetTabId, innerTabId);
    assert.ok(!ws.sent.some((f) => f.type === "list_computer_use_apps"));
    assert.equal(await h.feed.takeOver(), true);
    assert.deepEqual(h.focusedApps, []);
    assert.deepEqual(h.focusedTabs, [{ threadId: "t-browser-tuple", tabId: innerTabId }]);
    h.feed.stop();
  });

  it("P1 & P3 regression: resumes real 'Paused, you used the screen' request via resolve_request with stable pausedAtMs", async () => {
    const h = createFeedHarness();
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0]!;
    ws.open();

    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-1", title: "Calc", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:00Z" },
    });
    // Real host app-approval request.opened (remembered even after resolved)
    ws.receive({
      type: "thread_event",
      subId: "cua-hud-thread:t-1",
      threadId: "t-1",
      line: {
        type: "request.opened",
        requestId: "cua_allow_calc",
        runId: "r1",
        itemId: null,
        kind: "approval",
        computerUseApp: { app: "Calculator" },
        summary: "Allow GOAT to use Calculator",
      },
    });
    assert.equal(h.feed.getState().phase, "needs_you");
    assert.equal(h.feed.getState().actionSummary, "Allow GOAT to use Calculator");

    ws.receive({
      type: "thread_event",
      subId: "cua-hud-thread:t-1",
      threadId: "t-1",
      line: { type: "request.resolved", requestId: "cua_allow_calc", outcome: "accept" },
    });

    // Opaque desktop target_<hex> cursor picks up structured "Calculator" from computerUseApp
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-1",
      threadId: "t-1",
      snapshot: {
        identity: {
          environmentId: "local",
          runId: "r1",
          turnId: "u1",
          targetId: "target_deadbeefdeadbeefdeadbeefdeadbeef",
          generation: 1,
          sequence: 1,
        },
        phase: "acting",
      },
    });
    assert.equal(h.feed.getState().targetLabel, "Calculator");
    assert.equal(h.feed.getState().targetAppName, "Calculator");

    // Human touches mouse/keyboard -> real host "Paused, you used the screen" approval opens at t=6000
    h.advanceClock(5_000);
    ws.receive({
      type: "thread_event",
      subId: "cua-hud-thread:t-1",
      threadId: "t-1",
      line: {
        type: "request.opened",
        requestId: "cua_resume_999",
        runId: "r1",
        itemId: null,
        kind: "approval",
        summary: SCREEN_RESUME_SUMMARY,
        context: "GOAT's computer use stopped sending input to apps when you used the mouse or keyboard. Approve to resume it (for every conversation using the screen); Decline keeps it paused.",
        origin: "engine",
      },
    });
    const firstPausedAt = h.feed.getState().pausedAtMs;
    assert.equal(firstPausedAt, 6_000);
    assert.equal(h.feed.getState().phase, "paused");
    assert.equal(h.feed.getState().targetLabel, "Calculator");
    assert.equal(h.feed.getState().canResume, true);

    // Subsequent unrelated state update does NOT make pausedAtMs jump
    h.advanceClock(10_000);
    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-1", title: "Calc", status: "needs_you", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:10Z" },
    });
    assert.equal(h.feed.getState().pausedAtMs, firstPausedAt);

    const resumed = await h.feed.resume();
    assert.equal(resumed, true);
    assert.ok(
      ws.sent.some(
        (f) =>
          f.type === "resolve_request" &&
          f.threadId === "t-1" &&
          f.requestId === "cua_resume_999" &&
          f.outcome === "accept",
      ),
    );
    assert.ok(!ws.sent.some((f) => f.type === "resume_computer_use"));
    h.feed.stop();
  });

  it("P2 & P3 regression: preserves Pause hold across run end & reconnect, and hides on external Esc even during Pause", async () => {
    const h = createFeedHarness();
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws1 = h.sockets[0]!;
    ws1.open();

    ws1.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-cua", title: "CUA", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:01Z" },
    });
    ws1.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-other", title: "Chat", status: "running", activeRunId: "r2", archivedAt: null, updatedAt: "2026-12-02T12:00:00Z" },
    });
    ws1.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-cua",
      threadId: "t-cua",
      snapshot: {
        identity: { environmentId: "local", runId: "r1", turnId: "u1", targetId: "app:Calculator", generation: 1, sequence: 1 },
        phase: "acting",
        label: "Calculator · Clicking",
      },
    });

    assert.equal(await h.feed.pause(), true);
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().phase, "paused");
    assert.equal(h.feed.getState().activeCount, 1);

    // Paused thread's run finishes -> HUD stays visible with Resume
    ws1.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-cua", title: "CUA", status: "idle", activeRunId: null, archivedAt: null, updatedAt: "2026-12-02T12:00:02Z" },
    });
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().canResume, true);

    // Socket drops & reconnects -> host echoes HUD_PAUSE_REASON -> paused state rebuilt
    ws1.drop();
    assert.equal(h.fireNextTimer(), true);
    const ws2 = h.sockets[1]!;
    ws2.open();
    ws2.receive({
      type: "computer_use_state",
      emergencyStopped: true,
      reason: HUD_PAUSE_REASON,
      stoppedAt: 4_000,
    });
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().actionSummary, "Paused");

    // External Esc / tray Stop arriving WHILE paused clears pauseHold and hides HUD immediately!
    ws2.receive({
      type: "computer_use_state",
      emergencyStopped: true,
      reason: "Stopped by Esc key",
      stoppedAt: 5_000,
    });
    assert.equal(h.feed.getState().visible, false);

    // Take over reason on connect also restores "You took over"
    ws2.receive({
      type: "computer_use_state",
      emergencyStopped: true,
      reason: HUD_TAKEOVER_REASON,
      stoppedAt: 6_000,
    });
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().actionSummary, "You took over");

    assert.equal(await h.feed.stopAll(), true);
    assert.equal(h.feed.getState().visible, false);
    h.feed.stop();
  });

  it("respects computerUseEnabled:false, preserves WS state when tray hint clears, and fails closed on pause failure", async () => {
    const h = createFeedHarness({ ackOk: false });
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0]!;
    ws.open();

    h.feed.updateTrayHint({ threadCount: 1, appCount: 1 });
    assert.equal(h.feed.getState().visible, true);

    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-1", title: "Calc", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:00Z" },
    });
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-1",
      threadId: "t-1",
      snapshot: {
        identity: { environmentId: "local", runId: "r1", turnId: "u1", targetId: "app:Calculator", generation: 1, sequence: 1 },
        phase: "acting",
        label: "Calculator · Clicking",
      },
    });
    h.feed.updateTrayHint(null);
    assert.equal(h.feed.getState().visible, true);

    // Pause fails closed when host rejects command
    assert.equal(await h.feed.pause(), false);
    assert.equal(h.feed.getState().phase, "acting");

    // Host disables computerUseEnabled -> HUD hides
    ws.receive({
      type: "settings",
      subId: "cua-hud-settings",
      settings: { computerUseEnabled: false },
    });
    assert.equal(h.feed.getState().visible, false);
    assert.ok(ws.sent.some((frame) => frame.type === "unsubscribe" && frame.subId === "cua-hud-thread:t-1"));

    ws.receive({
      type: "settings",
      subId: "cua-hud-settings",
      settings: { computerUseEnabled: true },
    });
    assert.ok(ws.sent.filter((frame) => frame.type === "subscribe_thread" && frame.threadId === "t-1").length >= 2);
    ws.receive({
      type: "agent_cursor", subId: "cua-hud-thread:t-1", threadId: "t-1",
      snapshot: { identity: { environmentId: "local", runId: "r1", turnId: "u1", targetId: "app:Calculator", generation: 1, sequence: 1 }, phase: "acting", label: "Calculator · Clicking" },
    });
    assert.equal(h.feed.getState().visible, true);
    h.feed.stop();
  });

  it("strips ?token= from WS URL, passes Authorization Bearer header, and never logs tokens on connect error", () => {
    const calls: Array<{ url: string; headers: Record<string, string> | undefined }> = [];
    const logs: string[] = [];
    const secretToken = "feed-secret-tok+42";
    const h = createFeedHarness();
    h.feed.updateTarget({
      wsUrl: "ws://127.0.0.1:4123/ws?foo=bar&token=stale-query-tok&token=second-stale",
      token: secretToken,
    });
    const ws = h.sockets[0]!;
    const parsed = new URL(ws.url);
    assert.equal(parsed.pathname, "/ws");
    assert.equal(parsed.searchParams.get("foo"), "bar");
    assert.equal(parsed.searchParams.get("token"), null);
    assert.equal(ws.url.includes(secretToken), false);
    assert.equal(ws.url.includes("stale-query-tok"), false);
    assert.equal(ws.headers?.["Authorization"], `Bearer ${secretToken}`);
    h.feed.stop();

    const failingFeed = new ComputerUseHostFeed({
      connect: (url, options?: RelayConnectOptions) => {
        calls.push({ url, headers: options?.headers });
        throw new Error(`boom with ${secretToken}`);
      },
      onState: () => {},
      log: (msg) => logs.push(msg),
      setTimer: () => 1,
      clearTimer: () => {},
    });
    failingFeed.updateTarget({
      wsUrl: "ws://127.0.0.1:4123/ws?token=must-strip",
      token: secretToken,
    });
    assert.equal(calls.length, 1);
    assert.equal(calls[0]!.url, "ws://127.0.0.1:4123/ws");
    assert.equal(calls[0]!.headers?.["Authorization"], `Bearer ${secretToken}`);
    assert.equal(logs.some((line) => line.includes(secretToken)), false);
    assert.equal(logs.some((line) => line.includes("must-strip")), false);
    failingFeed.stop();
  });

  it("sends Authorization Bearer header on real loopback HTTP upgrade without ?token= on the wire", async () => {
    let receivedUrl: string | undefined;
    let receivedAuth: string | undefined;
    const server = createServer();
    const upgraded = new Promise<void>((resolve) => {
      server.on("upgrade", (req, sock) => {
        receivedUrl = req.url;
        receivedAuth = req.headers.authorization;
        sock.destroy();
        resolve();
      });
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const address = server.address();
    assert.ok(address && typeof address === "object");

    const feed = new ComputerUseHostFeed({
      connect: connectRelayWebSocket,
      onState: () => {},
      log: () => {},
      retryMs: { min: 60_000, max: 60_000 },
    });

    try {
      feed.updateTarget({
        wsUrl: `ws://127.0.0.1:${address.port}/ws?token=must-be-stripped`,
        token: "cua-feed-wire-token",
      });
      await upgraded;
      assert.equal(receivedUrl, "/ws");
      assert.equal(receivedUrl?.includes("token"), false);
      assert.equal(receivedAuth, "Bearer cua-feed-wire-token");
    } finally {
      feed.stop();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });
});
