import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { DEFAULT_HOST_NOTIFICATION_SETTINGS } from "@goat2/client/notifications";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("expo-notifications", () => ({
  AndroidImportance: { DEFAULT: 3, HIGH: 4 },
  AndroidNotificationVisibility: { PRIVATE: 0, PUBLIC: 1 },
}));

import {
  LIVE_ALERT_LOCALES,
  allowsLiveThreadAlert,
  createLiveThreadAlertTracker,
  liveAlertCopy,
  liveAlertNotification,
  type LiveThreadAlert,
  type LiveThreadShellLike,
} from "./liveThreadAlerts";

const thread = (
  id: string,
  source: Partial<LiveThreadShellLike["source"]> = {},
  parentThreadId: string | null = null,
): LiveThreadShellLike => ({
  environmentId: "env",
  id,
  title: "T " + id,
  lineage: { parentThreadId },
  source: { status: "idle", pendingRuntimeRequest: null, ...source },
});

const alert = (overrides: Partial<LiveThreadAlert>): LiveThreadAlert => ({
  kind: "turn_completed",
  environmentId: "env",
  threadId: "t",
  title: "T",
  eventId: "e",
  botSession: false,
  durationMs: null,
  ...overrides,
});

describe("live thread alert tracker", () => {
  it("measures a turn from the start it saw to its completion and leaves subagent turns to their parent", () => {
    const tracker = createLiveThreadAlertTracker();
    tracker.observe("env", [thread("t", { status: "running", activityRunStartedAt: "2026-12-11T00:00:00Z" }), thread("c", {}, "t")]);
    const alerts = tracker.observe("env", [
      thread("t", { latestRunCompletedAt: "2026-12-11T00:02:00Z" }),
      thread("c", { latestRunCompletedAt: "2026-12-11T00:02:00Z" }, "t"),
    ]);
    expect(alerts).toEqual([expect.objectContaining({ kind: "turn_completed", threadId: "t", durationMs: 120_000 })]);
  });

  it("starts over after the connection ends, so a reconnect never replays what happened while away", () => {
    const tracker = createLiveThreadAlertTracker();
    tracker.observe("env", [thread("t")]);
    tracker.forget("env");
    expect(tracker.observe("env", [thread("t", { pendingRuntimeRequest: { id: "r" } })])).toEqual([]);
  });

  it("reports a failed turn as failed, a bot's as well", () => {
    const tracker = createLiveThreadAlertTracker();
    tracker.observe("env", [thread("b", { botSession: true })]);
    const [failed] = tracker.observe("env", [thread("b", { botSession: true, status: "failed", latestRunCompletedAt: "2026-12-11T00:00:00Z" })]);
    expect(failed?.kind).toBe("turn_failed");
  });
});

describe("the computer's notification settings decide", () => {
  const settings = (patch: object, goatBotAlerts = "needs_you_and_results") => ({
    notifications: { ...DEFAULT_HOST_NOTIFICATION_SETTINGS, ...patch },
    goatBotAlerts,
  });
  const noon = new Date("2026-12-11T12:00:00Z");

  it("long-only finished turns need a minute of work; an unmeasured turn does not count as long", () => {
    const long = settings({ turnCompleteMode: "long_only" });
    expect(allowsLiveThreadAlert(alert({ durationMs: 59_000 }), long, noon)).toBe(false);
    expect(allowsLiveThreadAlert(alert({ durationMs: null }), long, noon)).toBe(false);
    expect(allowsLiveThreadAlert(alert({ durationMs: 60_000 }), long, noon)).toBe(true);
    expect(allowsLiveThreadAlert(alert({ kind: "turn_failed" }), long, noon)).toBe(true);
  });

  it("bot alerts off silences a bot's asks; needs-you-only keeps asks and drops replies", () => {
    expect(allowsLiveThreadAlert(alert({ kind: "needs_you", botSession: true }), settings({}, "off"), noon)).toBe(false);
    expect(allowsLiveThreadAlert(alert({ kind: "needs_you", botSession: true }), settings({}, "needs_you"), noon)).toBe(true);
    expect(allowsLiveThreadAlert(alert({ kind: "bot_reply", botSession: true }), settings({}, "needs_you"), noon)).toBe(false);
  });

  it("quiet hours hold finished turns and let asks through when asks are exempt", () => {
    const quiet = settings({
      quietHours: { enabled: true, start: "00:00", end: "23:59", timezone: "UTC" },
      muteExemptNeedsYou: true,
    });
    expect(allowsLiveThreadAlert(alert({}), quiet, noon)).toBe(false);
    expect(allowsLiveThreadAlert(alert({ kind: "needs_you" }), quiet, noon)).toBe(true);
  });
});

describe("alert copy", () => {
  it("covers every locale the app ships", () => {
    const config = JSON.parse(NodeFS.readFileSync(NodePath.resolve(__dirname, "../../../gt.config.json"), "utf8"));
    expect([...LIVE_ALERT_LOCALES].sort()).toEqual(["en", ...config.locales].sort());
    expect(liveAlertCopy("ko_KR").needsYou).toBe("확인 필요");
    expect(liveAlertCopy("pt-PT").finished).toBe("Concluído");
    expect(liveAlertCopy("xx").botReplied).toBe("Bot replied");
  });

  it("posts a push doorbell so taps, foreground silencing and dismissal treat it as a push", () => {
    const n = liveAlertNotification(alert({ kind: "needs_you", eventId: "ask:t:r", botId: "main" }), liveAlertCopy("en"));
    expect(n).toEqual({
      identifier: "local-env-ask:t:r",
      title: "Needs you",
      body: "T",
      data: { v: 1, kind: "needs_you", eventId: "ask:t:r", environmentId: "env", threadId: "t", botId: "main" },
    });
  });
});
