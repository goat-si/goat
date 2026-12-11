import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("expo-notifications", () => ({
  AndroidImportance: { DEFAULT: 3, HIGH: 4 },
  AndroidNotificationVisibility: { PRIVATE: 0, PUBLIC: 1 },
}));

import {
  PHONE_ALERT_LOCALES,
  parsePhoneAlert,
  phoneAlertChannelId,
  phoneAlertCopy,
  phoneShowsAlert,
} from "./phoneAlerts";

describe("phone alerts from the computer", () => {
  it("reads only the alert kinds a phone shows, with sane ids", () => {
    const frame = { type: "phone_alert", eventId: "e1", kind: "turn_failed", threadId: "t1", pushed: false };
    expect(parsePhoneAlert(frame)).toEqual({ eventId: "e1", kind: "turn_failed", threadId: "t1", pushed: false });
    expect(parsePhoneAlert({ ...frame, kind: "dismiss" })).toBeNull();
    expect(parsePhoneAlert({ ...frame, threadId: "" })).toBeNull();
    expect(parsePhoneAlert({ ...frame, pushed: "yes" })).toBeNull();
    expect(parsePhoneAlert({ ...frame, botId: 7 })).toEqual(parsePhoneAlert(frame));
  });

  it("leaves an alert to the push only when the relay delivered it and reaches this phone", () => {
    const alert = { eventId: "e", kind: "needs_you" as const, threadId: "t", pushed: true };
    expect(phoneShowsAlert(alert, true)).toBe(false);
    expect(phoneShowsAlert(alert, false)).toBe(true);
    expect(phoneShowsAlert({ ...alert, pushed: false }, true)).toBe(true);
    expect(phoneAlertChannelId("needs_you")).toBe("needs_you");
    expect(phoneAlertChannelId("turn_failed")).toBe("turn_updates");
  });

  it("has headings for every locale the app ships", () => {
    const config = JSON.parse(NodeFS.readFileSync(NodePath.resolve(__dirname, "../../../gt.config.json"), "utf8"));
    expect([...PHONE_ALERT_LOCALES].sort()).toEqual(["en", ...config.locales].sort());
    expect(phoneAlertCopy("ko_KR").needsYou).toBe("확인 필요");
    expect(phoneAlertCopy("pt-PT").finished).toBe("Concluído");
    expect(phoneAlertCopy("xx").botReplied).toBe("Bot replied");
  });
});
