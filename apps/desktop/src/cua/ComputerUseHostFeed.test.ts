import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type { RelaySocket } from "../screen/ScreenRelay.ts";
import {
  ComputerUseHostFeed,
  isBrowserTabTargetId,
  sanitizeDesktopAppName,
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

function createFeedHarness(opts?: { autoAckCommands?: boolean; ackOk?: boolean }) {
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
              harness.socket.onmessage?.({
                data: JSON.stringify({
                  type: "command_result",
                  reqId: frame.reqId,
                  ok: opts?.ackOk ?? true,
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

describe("ComputerUseHostFeed helpers", () => {
  it("classifies browser tab vs desktop targetIds accurately", () => {
    assert.equal(isBrowserTabTargetId("tab:123"), true);
    assert.equal(isBrowserTabTargetId("browser-main"), true);
    assert.equal(isBrowserTabTargetId("webview:9"), true);
    assert.equal(isBrowserTabTargetId("app:Calculator"), false);
    assert.equal(isBrowserTabTargetId("Calculator"), false);
    assert.equal(isBrowserTabTargetId(""), false);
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

describe("ComputerUseHostFeed state derivation & direct WS actions", () => {
  it("subscribes to local live cards, tracks desktop & browser cursors, and hides when resting/ended", () => {
    const h = createFeedHarness();
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok+1" });
    assert.equal(h.sockets.length, 1);
    const ws = h.sockets[0]!;
    assert.equal(ws.url, "ws://127.0.0.1:4123/ws?token=tok%2B1");

    ws.open();
    assert.deepEqual(
      ws.sent.map((f) => f.type),
      ["subscribe_cards", "subscribe_settings"],
    );

    // Remote and archived cards are ignored; local live card is watched
    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-remote", title: "Remote", status: "running", activeRunId: "r", archivedAt: null, machine: { nodeId: "n1" }, updatedAt: "2026-12-02T12:00:00Z" },
    });
    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-local", title: "Local work", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:01Z" },
    });
    assert.ok(ws.sent.some((f) => f.type === "subscribe_thread" && f.threadId === "t-local"));
    assert.ok(!ws.sent.some((f) => f.type === "subscribe_thread" && f.threadId === "t-remote"));

    // Desktop app cursor shows HUD
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-local",
      threadId: "t-local",
      snapshot: {
        identity: { environmentId: "local", runId: "r1", turnId: "u1", targetId: "app:Calculator#42", generation: 1, sequence: 1 },
        phase: "acting",
        label: "GOAT · Calculator · Clicking 123 + 456",
      },
    });
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().phase, "acting");
    assert.equal(h.feed.getState().targetKind, "desktop");
    assert.equal(h.feed.getState().targetLabel, "Calculator");
    assert.equal(h.feed.getState().targetAppName, "Calculator");
    assert.equal(h.feed.getState().actionSummary, "Clicking 123 + 456");

    // Browser tab cursor with needsYou outranks acting desktop cursor
    h.advanceClock(2_000);
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-local",
      threadId: "t-local",
      snapshot: {
        identity: { environmentId: "local", runId: "r1", turnId: "u1", targetId: "tab:tab-9", generation: 1, sequence: 2 },
        phase: "acting",
        needsYou: true,
        label: "GitHub · Sign in required",
      },
    });
    assert.equal(h.feed.getState().phase, "needs_you");
    assert.equal(h.feed.getState().targetKind, "browser");
    assert.equal(h.feed.getState().targetLabel, "GitHub");
    assert.equal(h.feed.getState().targetTabId, "tab-9");
    assert.equal(h.feed.getState().startedAtMs, 1_000);

    // Run ends -> HUD hides automatically
    ws.receive({
      type: "thread_event",
      subId: "cua-hud-thread:t-local",
      threadId: "t-local",
      line: { type: "run.completed" },
    });
    assert.equal(h.feed.getState().visible, false);
    h.feed.stop();
  });

  it("supports Pause, Resume (including cua.screen_resume), Take Over (desktop & browser), and Stop", async () => {
    const h = createFeedHarness();
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0]!;
    ws.open();

    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-1", title: "Calc", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:00Z" },
    });
    ws.receive({
      type: "item_started",
      subId: "cua-hud-thread:t-1",
      threadId: "t-1",
      item: {
        id: "item-1",
        type: "dynamic_tool",
        toolName: "goat_screen_run",
        input: { code: 'const app = screen.app("Calculator"); await app.click(1, 2);', title: "Clicking 123 + 456" },
      },
    });
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().targetAppName, "Calculator");
    assert.equal(h.feed.getState().actionSummary, "Clicking 123 + 456");

    // Pause -> sends stop_computer_use and holds HUD in paused state
    h.advanceClock(5_000);
    const paused = await h.feed.pause();
    assert.equal(paused, true);
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().phase, "paused");
    assert.equal(h.feed.getState().canResume, true);
    assert.equal(h.feed.getState().actionSummary, "Paused");
    assert.ok(ws.sent.some((f) => f.type === "stop_computer_use" && f.reason === "Paused from Computer Use HUD"));

    // Open cua.screen_resume request + Resume -> resolves request AND resumes emergency stop
    ws.receive({
      type: "thread_event",
      subId: "cua-hud-thread:t-1",
      threadId: "t-1",
      line: { type: "request.opened", requestId: "req-resume-1", toolName: "cua.screen_resume" },
    });
    const resumed = await h.feed.resume();
    assert.equal(resumed, true);
    assert.ok(
      ws.sent.some(
        (f) =>
          f.type === "resolve_request" &&
          f.threadId === "t-1" &&
          f.requestId === "req-resume-1" &&
          f.outcome === "accept",
      ),
    );
    assert.ok(ws.sent.some((f) => f.type === "resume_computer_use"));
    assert.equal(h.feed.getState().phase, "acting");

    // Take over on desktop app -> pauses host & focuses Calculator
    const tookDesktop = await h.feed.takeOver();
    assert.equal(tookDesktop, true);
    assert.deepEqual(h.focusedApps, ["Calculator"]);
    assert.equal(h.feed.getState().phase, "paused");
    assert.equal(h.feed.getState().actionSummary, "You took over");

    // Resume, then switch to browser tab cursor and Take over -> focuses browser tab
    await h.feed.resume();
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
    const tookTab = await h.feed.takeOver();
    assert.equal(tookTab, true);
    assert.deepEqual(h.focusedTabs, [{ threadId: "t-1", tabId: "tb-7" }]);

    // Stop -> emergency stops and hides HUD
    const stopped = await h.feed.stopAll();
    assert.equal(stopped, true);
    assert.equal(h.feed.getState().visible, false);
    h.feed.stop();
  });

  it("hides on external Esc emergency stop, respects computerUseEnabled:false, and preserves WS state when tray hint clears", () => {
    const h = createFeedHarness();
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws = h.sockets[0]!;
    ws.open();

    // Tray hint fallback before thread subscription catches up
    h.feed.updateTrayHint({ threadCount: 1, appCount: 1 });
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().targetLabel, "Computer Use");

    // Live WS cursor takes over; clearing tray hint (main window closed) keeps HUD visible!
    ws.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-1", title: "Notes", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:00Z" },
    });
    ws.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-1",
      threadId: "t-1",
      snapshot: {
        identity: { environmentId: "local", runId: "r1", turnId: "u1", targetId: "app:Notes", generation: 1, sequence: 1 },
        phase: "acting",
        label: "Notes · Typing summary",
      },
    });
    h.feed.updateTrayHint(null);
    assert.equal(h.feed.getState().visible, true);
    assert.equal(h.feed.getState().targetLabel, "Notes");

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

  it("reconnects after socket drop and fails closed when pause command fails", async () => {
    const h = createFeedHarness({ ackOk: false });
    h.feed.updateTarget({ wsUrl: "ws://127.0.0.1:4123/ws", token: "tok" });
    const ws1 = h.sockets[0]!;
    ws1.open();
    ws1.receive({
      type: "card_changed",
      subId: "cua-hud-cards",
      card: { id: "t-1", title: "Calc", status: "running", activeRunId: "r1", archivedAt: null, updatedAt: "2026-12-02T12:00:00Z" },
    });
    ws1.receive({
      type: "agent_cursor",
      subId: "cua-hud-thread:t-1",
      threadId: "t-1",
      snapshot: {
        identity: { environmentId: "local", runId: "r1", turnId: "u1", targetId: "app:Calculator", generation: 1, sequence: 1 },
        phase: "acting",
        label: "Calculator · Clicking",
      },
    });

    // Host rejects stop_computer_use -> pause returns false and does NOT fake paused state
    const ok = await h.feed.pause();
    assert.equal(ok, false);
    assert.equal(h.feed.getState().phase, "acting");

    // Socket drops -> HUD hides and reconnect timer fires
    ws1.drop();
    assert.equal(h.feed.getState().visible, false);
    assert.equal(h.fireNextTimer(), true);
    assert.equal(h.sockets.length, 2);
    h.feed.stop();
  });
});
