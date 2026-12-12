import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("expo-notifications", () => ({
  AndroidImportance: { DEFAULT: 3, HIGH: 4 },
  AndroidNotificationVisibility: { PRIVATE: 0, PUBLIC: 1 },
}));

import {
  ALERT_PREVIEW_MAX_CHARS,
  PHONE_ALERT_LOCALES,
  alertPreviewLine,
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

  it("reads the computer's preview as one bounded plain line, and ignores one that is not text", () => {
    const frame = { type: "phone_alert", eventId: "e1", kind: "bot_reply", threadId: "t1", viaPush: false };
    expect(parsePhoneAlert({ ...frame, preview: "  PR #12\nis open " })?.preview).toBe("PR #12");
    expect(parsePhoneAlert({ ...frame, preview: 42 })).toEqual(parsePhoneAlert(frame));
    expect(parsePhoneAlert({ ...frame, preview: "```\ncode\n```" })).not.toHaveProperty("preview");
    const long = parsePhoneAlert({ ...frame, preview: "가".repeat(400) })?.preview ?? "";
    expect(Array.from(long)).toHaveLength(ALERT_PREVIEW_MAX_CHARS);
    expect(long.endsWith("…")).toBe(true);
  });

  it("takes the first meaningful line of an answer without Markdown", () => {
    expect(alertPreviewLine("\n## **Done**: opened [PR #12](https://example.test/12) with `cargo test`\nmore")).toBe(
      "Done: opened PR #12 with cargo test",
    );
    expect(alertPreviewLine("```ts\nconst a = 1;\n```\n---\n- [x] 1. Fixed\tthe build")).toBe("Fixed the build");
    expect(alertPreviewLine("")).toBeNull();
    expect(alertPreviewLine(undefined)).toBeNull();
  });

  it("heads an alert with the thread and a short status on one line, the first line of the reply below", () => {
    const copy = phoneAlertCopy("ko");
    const reply = phoneAlertNotification(
      "env",
      { eventId: "e", kind: "bot_reply", threadId: "t", viaPush: false, preview: "PR이 열렸습니다" },
      { title: "GOAT", cachedAnswer: "older answer" },
      copy,
    );
    expect(reply).toMatchObject({ title: "GOAT · 답장", body: "PR이 열렸습니다" });
    const failed = phoneAlertNotification(
      "env",
      { eventId: "e", kind: "turn_failed", threadId: "t", viaPush: false },
      { title: "배포 스크립트 ".repeat(10), cachedAnswer: null },
      copy,
    );
    expect(failed.title.endsWith("… · 실패")).toBe(true);
    expect(Array.from(failed.title.split(" · ")[0] ?? "").length).toBeLessThanOrEqual(36);
    expect(failed.body).toBe("");
    const untitled = phoneAlertNotification(
      "env",
      { eventId: "e", kind: "turn_completed", threadId: "t", viaPush: false },
      { title: "  " },
      phoneAlertCopy("en"),
    );
    expect(untitled.title).toBe("Finished");
  });

  it("leaves an alert to the push only in the background with a registration", () => {
    const alert = { eventId: "e", kind: "needs_you" as const, threadId: "t", viaPush: true };
    expect(phoneShowsAlert(alert, { appActive: false, pushRegistered: true })).toBe(false);
    expect(phoneShowsAlert(alert, { appActive: true, pushRegistered: true })).toBe(true);
    expect(phoneShowsAlert(alert, { appActive: false, pushRegistered: false })).toBe(true);
    expect(phoneShowsAlert({ ...alert, viaPush: false }, { appActive: false, pushRegistered: true })).toBe(true);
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
    const local = phoneAlertNotification(
      "env",
      { eventId: "e3", kind: "needs_you", threadId: "t", viaPush: false },
      { title: "T" },
      { needsYou: "N", finished: "F", failed: "X", replied: "R" },
    );
    expect(claimAlertEvent("e3")).toBe(true);
    expect(pushRepeatsShownAlert({ request: { content: { data: local.data } } })).toBe(false);
  });

  it("uses the push's collapse id for finished turns and bot replies so iOS keeps one banner", () => {
    const copy = { needsYou: "N", finished: "F", failed: "X", replied: "R" };
    const at = (kind: "turn_completed" | "bot_reply" | "needs_you", threadId = "thr_1") =>
      phoneAlertNotification("env", { eventId: "e", kind, threadId, viaPush: true }, { title: "T" }, copy).identifier;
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
    expect(phoneAlertCopy("xx").replied).toBe("Replied");
    for (const locale of PHONE_ALERT_LOCALES) {
      const copy = phoneAlertCopy(locale);
      for (const status of [copy.needsYou, copy.finished, copy.failed, copy.replied]) {
        expect(status.trim().length).toBeGreaterThan(0);
        expect(Array.from(status).length).toBeLessThanOrEqual(16);
      }
    }
  });
});
