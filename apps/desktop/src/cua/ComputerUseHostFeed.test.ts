import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type { RelaySocket } from "../screen/ScreenRelay.ts";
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
import type { MiniHudState } from "./ComputerUseMiniHud.ts";

interface FakeSocketHarness {
  readonly url: string;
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
    connect: (url) => {
      const sent: Array<Record<string, unknown>> = [];
      const harness: FakeSocketHarness = {
        url,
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
  it("classifies browser tab vs desktop targetIds accurately", () => {
    assert.equal(isBrowserTabTargetId("tab:123"), true);
    assert.equal(isBrowserTabTargetId("browser-main"), true);
    assert.equal(isBrowserTabTargetId("webview:9"), true);
    assert.equal(isBrowserTabTargetId("app:Calculator"), false);
    assert.equal(isBrowserTabTargetId("550e8400-e29b-41d4-a716-446655440000"), false);
    assert.equal(isBrowserTabTargetId(""), false);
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
    // Rejects non-cua requests, app-approval requests, or other summaries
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
  it("resolves real host UUID targetId + empty cursor label + null-input goat_screen_run via list_computer_use_apps and focuses app on Take over", async () => {
    const h = createFeedHarness({
      approvedAppsByThread: { "t-local": ["Calculator"] },
    });
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok+1" });
    const ws = h.sockets[0]!;
    assert.equal(ws.url, "ws://127.0.0.1:4123/ws?token=tok%2B1");
    ws.open();

    // Remote card ignored; local live card watched
    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-remote", title: "Remote", status: "running", activeRunId: "r", archivedAt: null, machine: { nodeId: "n1" }, updatedAt: "2026-12-02T12:00:00Z" },
    });
    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-local", title: "Math task", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:01Z" },
    });
    assert.ok(ws.sent.some((f) => f.type === "subscribe_thread" && f.threadId === "t-local"));
    assert.ok(!ws.sent.some((f) => f.type === "subscribe_thread" && f.threadId === "t-remote"));

    // Host sends redacted goat_screen_run (input: null) and UUID desktop cursor with empty label
    ws.receive({
      type: "item_started",
      subId: "cua-hud-thread:t-local",
      threadId: "t-local",
      item: {
        id: "item-screen-1",
        type: "dynamic_tool",
        toolName: "goat_screen_run",
        input: null,
      },
    });
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-local",
      threadId: "t-local",
      snapshot: {
        identity: {
          environmentId: "local",
          runId: "r1",
          turnId: "u1",
          targetId: "550e8400-e29b-41d4-a716-446655440000",
          generation: 1,
          sequence: 1,
        },
        phase: "acting",
      },
    });
    await flushMicrotasks();

    assert.ok(ws.sent.some((f) => f.type === "list_computer_use_apps" && f.threadId === "t-local"));
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().phase, "acting");
    assert.equal(h.feed.getState().targetKind, "desktop");
    assert.equal(h.feed.getState().targetLabel, "Calculator");
    assert.equal(h.feed.getState().targetAppName, "Calculator");

    // Take over focuses the resolved desktop app and pauses the host
    const took = await h.feed.takeOver();
    assert.equal(took, true);
    assert.deepEqual(h.focusedApps, ["Calculator"]);
    assert.equal(h.feed.getState().phase, "paused");
    assert.equal(h.feed.getState().actionSummary, "You took over");

    // Resume then real run.finished hides HUD automatically
    await h.feed.resume();
    ws.receive({
      type: "thread_event",
      subId: "cua-hud-thread:t-local",
      threadId: "t-local",
      line: { type: "run.finished", runId: "r1", outcome: "completed" },
    });
    assert.equal(h.feed.getState().visible, false);
    h.feed.stop();
  });

  it("P1 regression: resumes real host 'Paused, you used the screen' approval request via resolve_request without emergency stop", async () => {
    const h = createFeedHarness();
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0]!;
    ws.open();

    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-1", title: "Calc", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:00Z" },
    });
    // Real host app-approval request.opened (with summary, resolved later -> app name remembered)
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

    // Human touches mouse/keyboard -> host opens real "Paused, you used the screen" approval (no toolName, no emergencyStopped)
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
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().phase, "paused");
    assert.equal(h.feed.getState().targetLabel, "Calculator");
    assert.equal(h.feed.getState().actionSummary, SCREEN_RESUME_SUMMARY);
    assert.equal(h.feed.getState().canResume, true);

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
    // Because there was no emergency stop, resume_computer_use is not spuriously needed
    assert.ok(!ws.sent.some((f) => f.type === "resume_computer_use"));
    h.feed.stop();
  });

  it("P2 regression: preserves Pause hold and Resume button across run end, socket reconnect, and initial computer_use_state", async () => {
    const h = createFeedHarness();
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws1 = h.sockets[0]!;
    ws1.open();

    // Two live threads, only one running CUA -> paused activeCount stays 1 (not 2)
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

    // Pause from HUD
    assert.equal(await h.feed.pause(), true);
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().phase, "paused");
    assert.equal(h.feed.getState().activeCount, 1);
    assert.equal(h.feed.getState().canResume, true);

    // Paused thread's run finishes -> HUD MUST stay visible with Resume because host is still stopped!
    ws1.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-cua", title: "CUA", status: "idle", activeRunId: null, archivedAt: null, updatedAt: "2026-12-02T12:00:02Z" },
    });
    ws1.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-other", title: "Chat", status: "idle", activeRunId: null, archivedAt: null, updatedAt: "2026-12-02T12:00:02Z" },
    });
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().phase, "paused");
    assert.equal(h.feed.getState().canResume, true);

    // Socket drops & reconnects -> host sends initial computer_use_state echoing HUD_PAUSE_REASON -> HUD rebuilds paused state!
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
    assert.equal(h.feed.getState().phase, "paused");
    assert.equal(h.feed.getState().actionSummary, "Paused");
    assert.equal(h.feed.getState().canResume, true);

    // Take over reason on initial connect also restores "You took over"
    ws2.receive({
      type: "computer_use_state",
      emergencyStopped: false,
    });
    assert.equal(h.feed.getState().visible, false);
    ws2.receive({
      type: "computer_use_state",
      emergencyStopped: true,
      reason: HUD_TAKEOVER_REASON,
      stoppedAt: 5_000,
    });
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().actionSummary, "You took over");

    // Explicit Stop hides cleanly
    assert.equal(await h.feed.stopAll(), true);
    assert.equal(h.feed.getState().visible, false);
    h.feed.stop();
  });

  it("hides on external Esc emergency stop, respects computerUseEnabled:false, and preserves WS state when tray hint clears", async () => {
    const h = createFeedHarness();
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0]!;
    ws.open();

    // Tray hint fallback before thread subscription catches up
    h.feed.updateTrayHint({ threadCount: 1, appCount: 1 });
    assert.equal(h.feed.getState().visible, true);

    // Browser tab cursor + clearing tray hint (main window closed) keeps HUD visible
    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-1", title: "Docs", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:00Z" },
    });
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-1",
      threadId: "t-1",
      snapshot: {
        identity: { environmentId: "local", runId: "r1", turnId: "u1", targetId: "tab:tb-7", generation: 1, sequence: 1 },
        phase: "acting",
        label: "Docs · Scrolling",
      },
    });
    h.feed.updateTrayHint(null);
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().targetKind, "browser");

    // Take over on browser tab focuses browser tab
    assert.equal(await h.feed.takeOver(), true);
    assert.deepEqual(h.focusedTabs, [{ threadId: "t-1", tabId: "tb-7" }]);
    await h.feed.resume();

    // Host settings disables computerUseEnabled -> HUD hides
    ws.receive({
      type: "settings",
      subId: "cua-hud-settings",
      settings: { computerUseEnabled: false },
    });
    assert.equal(h.feed.getState().visible, false);

    // Re-enabled -> visible again
    ws.receive({
      type: "settings",
      subId: "cua-hud-settings",
      settings: { computerUseEnabled: true },
    });
    assert.equal(h.feed.getState().visible, true);

    // External physical Esc emergency stop -> HUD hides cleanly
    ws.receive({
      type: "computer_use_state",
      emergencyStopped: true,
      reason: "Stopped by Esc key",
    });
    assert.equal(h.feed.getState().visible, false);
    h.feed.stop();
  });

  it("fails closed when pause command fails", async () => {
    const h = createFeedHarness({ ackOk: false });
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0]!;
    ws.open();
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

    const ok = await h.feed.pause();
    assert.equal(ok, false);
    assert.equal(h.feed.getState().phase, "acting");
    h.feed.stop();
  });
});
