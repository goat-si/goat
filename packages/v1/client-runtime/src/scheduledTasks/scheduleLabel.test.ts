import { afterEach, expect, it } from "vite-plus/test";
import { scheduleLabel } from "./scheduleLabel.ts";

const labels = {
  webhook: "On webhook",
  minutes: (count: number) => `Every ${count} min`,
  seconds: (count: number) => `Every ${count} sec`,
  daily: "Daily",
  weekdays: "Weekdays",
  locale: "en",
  at: (days: string, time: string) => `${days} at ${time}`,
};
const monWedFri = { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 3, 5] } as const;
const listFormat = Intl.ListFormat;

afterEach(() => {
  Object.defineProperty(Intl, "ListFormat", { value: listFormat, configurable: true, writable: true });
});

it("lists localized weekdays", () => {
  expect(scheduleLabel(monWedFri, "UTC", null, undefined, labels)).toMatch(/^Mon, Wed, Fri at 09:00/);
});

it("lists localized weekdays on Hermes, which has no Intl.ListFormat", () => {
  Object.defineProperty(Intl, "ListFormat", { value: undefined, configurable: true, writable: true });
  expect(scheduleLabel(monWedFri, "UTC", null, undefined, labels)).toMatch(/^Mon, Wed, Fri at 09:00/);
});
