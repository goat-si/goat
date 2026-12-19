import { describe, expect, it } from "vitest";
import { CREATABLE_SCHEDULE_TYPES, sanitizeRoutinesGlobalSettings } from "./globalSettings.ts";

describe("routine schedule types offered for new routines", () => {
  it("offers interval, fixed time, and webhook", () => {
    expect(CREATABLE_SCHEDULE_TYPES).toEqual(["interval", "fixed_time", "webhook"]);
    expect(CREATABLE_SCHEDULE_TYPES).toContain("webhook");
  });

  it("accepts webhook as the stored default and rejects an unknown schedule type", () => {
    expect(sanitizeRoutinesGlobalSettings({ defaultScheduleType: "webhook" })).toMatchObject({
      defaultScheduleType: "webhook",
      defaultIntervalMinutes: 30,
      defaultTimeOfDay: "09:00",
      defaultNotificationPolicy: "important_updates",
    });
    expect(sanitizeRoutinesGlobalSettings({ defaultScheduleType: "fixed_time" }).defaultScheduleType).toBe(
      "fixed_time",
    );
    expect(sanitizeRoutinesGlobalSettings({ defaultScheduleType: "interval" }).defaultScheduleType).toBe("interval");
    expect(sanitizeRoutinesGlobalSettings({ defaultScheduleType: "cron" }).defaultScheduleType).toBe("interval");
    expect(sanitizeRoutinesGlobalSettings({ defaultScheduleType: "Webhook" }).defaultScheduleType).toBe("interval");
  });
});
