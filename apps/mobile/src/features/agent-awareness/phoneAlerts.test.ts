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
  PRIVATE_ALERT_TITLE,
  alertPreviewLine,
  claimAlertEvent,
  formatPrivateLocalTitleBody,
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

  it("with full previews, heads an alert with the thread and a short status, the computer's preview below", () => {
    const copy = phoneAlertCopy("ko");
    const reply = phoneAlertNotification(
      "env",
      { eventId: "e", kind: "bot_reply", threadId: "t", viaPush: false, preview: "PR이 열렸습니다" },
      { title: "GOAT" },
      copy,
      "full",
    );
    expect(reply).toMatchObject({ title: "GOAT · 답장", body: "PR이 열렸습니다" });
    const failed = phoneAlertNotification(
      "env",
      { eventId: "e", kind: "turn_failed", threadId: "t", viaPush: false },
      { title: "배포 스크립트 ".repeat(10) },
      copy,
      "full",
    );
    expect(failed.title.endsWith("… · 실패")).toBe(true);
    expect(Array.from(failed.title.split(" · ")[0] ?? "").length).toBeLessThanOrEqual(36);
    expect(failed.body).toBe("");
    const untitled = phoneAlertNotification(
      "env",
      { eventId: "e", kind: "turn_completed", threadId: "t", viaPush: false },
      { title: "  " },
      phoneAlertCopy("en"),
      "full",
    );
    expect(untitled.title).toBe("Finished");
  });

  it("by default shows only GOAT and a fixed text for the kind, with opaque ids as data", () => {
    const copy = phoneAlertCopy("en");
    const alert = {
      eventId: "e9",
      kind: "bot_reply" as const,
      threadId: "thr_secret",
      botId: "main",
      viaPush: false,
      preview: "Your bank password is hunter2",
    };
    const shown = phoneAlertNotification("env", alert, { title: "Payroll migration" }, copy);
    expect(shown.title).toBe(PRIVATE_ALERT_TITLE);
    expect(shown.body).toBe("New bot reply");
    expect(shown.data).toEqual({
      v: 1,
      kind: "bot_reply",
      eventId: "e9",
      environmentId: "env",
      threadId: "thr_secret",
      local: true,
      botId: "main",
    });
    expect(JSON.stringify(shown)).not.toContain("hunter2");
    expect(JSON.stringify(shown)).not.toContain("Payroll");
    const bodies = (["needs_you", "turn_completed", "turn_failed"] as const).map(
      (kind) => phoneAlertNotification("env", { ...alert, kind }, { title: "Payroll migration" }, copy).body,
    );
    expect(bodies).toEqual(["Needs your attention", "Turn finished", "Turn failed"]);
  });

  it("words every local alert in one place: generic unless the device chose full previews", () => {
    const copy = phoneAlertCopy("ko");
    const payload = { kind: "needs_you" as const, heading: "Scout has a question", preview: "Deploy to prod?" };
    expect(formatPrivateLocalTitleBody("safe_generic", payload, copy)).toEqual({ title: "GOAT", body: "확인이 필요합니다" });
    expect(formatPrivateLocalTitleBody("full", payload, copy)).toEqual({ title: "Scout has a question", body: "Deploy to prod?" });
    expect(formatPrivateLocalTitleBody("full", { kind: "turn_completed", heading: "Scout finished" }, copy)).toEqual({
      title: "Scout finished",
      body: "",
    });
    // A value from a newer or damaged preference still hides content.
    expect(formatPrivateLocalTitleBody("other" as never, payload, copy).title).toBe("GOAT");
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
      phoneAlertCopy("en"),
    );
    expect(claimAlertEvent("e3")).toBe(true);
    expect(pushRepeatsShownAlert({ request: { content: { data: local.data } } })).toBe(false);
  });

  it("uses the push's collapse id for finished turns and bot replies so iOS keeps one banner", () => {
    const copy = phoneAlertCopy("en");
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
      for (const kind of ["needs_you", "bot_reply", "turn_completed", "turn_failed"] as const) {
        expect(copy.generic[kind].trim().length).toBeGreaterThan(0);
        expect(Array.from(copy.generic[kind]).length).toBeLessThanOrEqual(32);
      }
    }
  });
});
