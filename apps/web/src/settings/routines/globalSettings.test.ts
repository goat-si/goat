import { describe, expect, it } from "vitest";
import { CREATABLE_SCHEDULE_TYPES, sanitizeRoutinesGlobalSettings } from "./globalSettings.ts";

describe("routine schedule types offered for new routines", () => {
  it("does not offer Webhook while goat2-host refuses webhook routines", () => {
    expect(CREATABLE_SCHEDULE_TYPES).toEqual(["interval", "fixed_time"]);
  });

  it("falls back to Interval when a stored default is Webhook", () => {
    expect(sanitizeRoutinesGlobalSettings({ defaultScheduleType: "webhook" }).defaultScheduleType).toBe("interval");
    expect(sanitizeRoutinesGlobalSettings({ defaultScheduleType: "fixed_time" }).defaultScheduleType).toBe("fixed_time");
  });
});
