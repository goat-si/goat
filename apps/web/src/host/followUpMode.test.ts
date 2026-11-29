// followUpMode.ts: every composer path sends with the thread's own follow-up rule (the host takes steer, followup and collect).
import { expect, it } from "vitest";
import { followUpModeOf } from "./followUpMode.ts";

it("sends with the thread's follow-up rule: steer, collect, else follow-up", () => {
  expect(followUpModeOf({ followUpMode: "steer" })).toBe("steer");
  expect(followUpModeOf({ followUpMode: "collect" })).toBe("collect");
  expect(followUpModeOf({ followUpMode: "followup" })).toBe("followup");
  expect(followUpModeOf({ followUpMode: "later" })).toBe("followup");
  expect(followUpModeOf(null)).toBe("followup");
});
