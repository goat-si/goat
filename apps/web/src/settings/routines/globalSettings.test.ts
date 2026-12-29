import { describe, expect, it } from "vitest";
import { sanitizeRoutinesGlobalSettings } from "./globalSettings.ts";

describe("routine schedule types offered for new routines", () => {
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
