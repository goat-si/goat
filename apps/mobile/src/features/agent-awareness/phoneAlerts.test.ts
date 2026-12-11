import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("expo-notifications", () => ({
  AndroidImportance: { DEFAULT: 3, HIGH: 4 },
  AndroidNotificationVisibility: { PRIVATE: 0, PUBLIC: 1 },
}));

import {
  PHONE_ALERT_LOCALES,
  claimAlertEvent,
  parsePhoneAlert,
  phoneAlertChannelId,
  phoneAlertNotification,
  pushRepeatsShownAlert,
  resetClaimedAlertEventsForTests,
  phoneAlertCopy,
  phoneShowsAlert,
} from "./phoneAlerts";

describe("phone alerts from the computer", () => {
  it("reads only the alert kinds a phone shows, with sane ids", () => {
    const frame = { type: "phone_alert", eventId: "e1", kind: "turn_failed", threadId: "t1", viaPush: false };
    expect(parsePhoneAlert(frame)).toEqual({ eventId: "e1", kind: "turn_failed", threadId: "t1", viaPush: false });
    expect(parsePhoneAlert({ ...frame, kind: "dismiss" })).toBeNull();
    expect(parsePhoneAlert({ ...frame, threadId: "" })).toBeNull();
    expect(parsePhoneAlert({ ...frame, viaPush: "yes" })).toBeNull();
    expect(parsePhoneAlert({ ...frame, botId: 7 })).toEqual(parsePhoneAlert(frame));
  });

  it("leaves an alert to the push only in the background with this run's registration", () => {
    const alert = { eventId: "e", kind: "needs_you" as const, threadId: "t", viaPush: true };
    expect(phoneShowsAlert(alert, { appActive: false, pushRegisteredThisRun: true })).toBe(false);
    expect(phoneShowsAlert(alert, { appActive: true, pushRegisteredThisRun: true })).toBe(true);
    expect(phoneShowsAlert(alert, { appActive: false, pushRegisteredThisRun: false })).toBe(true);
    expect(phoneShowsAlert({ ...alert, viaPush: false }, { appActive: false, pushRegisteredThisRun: true })).toBe(true);
    expect(phoneAlertChannelId("needs_you")).toBe("needs_you");
    expect(phoneAlertChannelId("turn_failed")).toBe("turn_updates");
  });

  it("shows one banner per event whichever of push and socket alert comes first", () => {
    resetClaimedAlertEventsForTests();
    const push = (eventId: string) => ({
      request: { content: { data: { v: 1, kind: "needs_you", eventId, environmentId: "env", threadId: "t" } } },
    });
    // The push came first: it claims the event, and the socket alert is then dropped.
    expect(pushRepeatsShownAlert(push("e1"))).toBe(false);
    expect(claimAlertEvent("e1")).toBe(false);
    // The socket alert came first: the push repeating it is hidden.
    expect(claimAlertEvent("e2")).toBe(true);
    expect(pushRepeatsShownAlert(push("e2"))).toBe(true);
    // The phone's own local alert passes the handler untouched.
    const local = phoneAlertNotification("env", { eventId: "e3", kind: "needs_you", threadId: "t", viaPush: false }, "T", {
      needsYou: "N",
      finished: "F",
      failed: "X",
      botReplied: "B",
    });
    expect(claimAlertEvent("e3")).toBe(true);
    expect(pushRepeatsShownAlert({ request: { content: { data: local.data } } })).toBe(false);
  });

  it("uses the push's collapse id for finished turns and bot replies so iOS keeps one banner", () => {
    const copy = { needsYou: "N", finished: "F", failed: "X", botReplied: "B" };
    const at = (kind: "turn_completed" | "bot_reply" | "needs_you", threadId = "thr_1") =>
      phoneAlertNotification("env", { eventId: "e", kind, threadId, viaPush: true }, "T", copy).identifier;
    expect(at("turn_completed")).toBe("goat-turn:thr_1");
    expect(at("bot_reply")).toBe("goat-bot-reply");
    expect(at("needs_you")).toBe("local-env-e");
    expect(at("turn_completed", "t".repeat(80))).toBe("local-env-e");
  });

  it("has headings for every locale the app ships", () => {
    const config = JSON.parse(NodeFS.readFileSync(NodePath.resolve(__dirname, "../../../gt.config.json"), "utf8"));
    expect([...PHONE_ALERT_LOCALES].sort()).toEqual(["en", ...config.locales].sort());
    expect(phoneAlertCopy("ko_KR").needsYou).toBe("확인 필요");
    expect(phoneAlertCopy("pt-PT").finished).toBe("Concluído");
    expect(phoneAlertCopy("xx").botReplied).toBe("Bot replied");
  });
});
