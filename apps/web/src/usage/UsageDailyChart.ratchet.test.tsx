import { expect, it } from "vitest";
import { stackedSmoothLinePaths } from "./UsageDailyChart";

it("preserves the exact SVG path for a linear band", () => {
  expect(stackedSmoothLinePaths([0, 3], [[0, 100]])).toEqual(["M0,100 C1,66.667 2,33.333 3,0"]);
});
